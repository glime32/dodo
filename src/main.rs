mod journal;

use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::mem;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const AIDE: &str = "\
dodo : éteint le PC quand tous les Claude ont fini de répondre
ou attendent une action de ta part.

  dodo              surveille, éteint l'écran au bout de 10 s, puis le PC
  dodo etat         montre l'état des Claude et quitte
  dodo --annuler    arrête le dodo en cours

Options :
  -c, --calme DUREE   calme demandé avant d'éteindre (défaut 3 min ; 90s, 5m…)
  -e, --ecran         ne pas éteindre l'écran
      --essai         tout faire sauf éteindre le PC (et sans bloquer la veille)

Pendant l'attente le PC ne se met pas en veille. Laisse le capot ouvert.
Au moment d'éteindre, un message sans son part sur le téléphone (ntfy).
Journal : ~/.local/state/dodo/journal.log";

const SHELLS: [&str; 5] = ["zsh", "bash", "sh", "fish", "dash"];
const SEUIL_CPU: f64 = 3.0;
const AGENT_MAX: Duration = Duration::from_secs(30 * 60);
const MINUTE: Duration = Duration::from_secs(60);

struct Reglages {
    calme: Duration,
    bloque: Duration,
    pas: Duration,
    compte: Duration,
    enfant: f64,
    ecran: bool,
    essai: bool,
    comm: String,
    run: PathBuf,
    projets: PathBuf,
    palette: HashMap<String, String>,
}

struct Proc {
    pid: i32,
    ppid: i32,
    comm: String,
    ticks: u64,
    debut: u64,
}

struct Info {
    couleur: Option<String>,
    print: bool,
}

struct Session {
    nom: String,
    titre: String,
    icone: &'static str,
    texte: String,
    occupe: bool,
    activite: Option<SystemTime>,
}

struct Suivi {
    infos: HashMap<i32, Info>,
    cpu: HashMap<i32, VecDeque<(Instant, u64)>>,
    tck: f64,
}

fn secondes(nom: &str, defaut: f64) -> Duration {
    Duration::from_secs_f64(env::var(nom).ok().and_then(|v| v.parse().ok()).unwrap_or(defaut))
}

fn duree(s: &str) -> Option<Duration> {
    let s = s.trim();
    let fin = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let n: f64 = s[..fin].parse().ok()?;
    let mult = match s[fin..].trim() {
        "" | "m" | "min" => 60.0,
        "s" => 1.0,
        "h" => 3600.0,
        _ => return None,
    };
    Some(Duration::from_secs_f64(n * mult))
}

fn lisible(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {:02}", s / 3600, s % 3600 / 60)
    }
}

/// `~/.config/claude-window/couleurs`, lines like « bleu 59,130,246 »
fn palette() -> HashMap<String, String> {
    let texte = fs::read_to_string(maison().join(".config/claude-window/couleurs")).unwrap_or_default();
    texte
        .lines()
        .filter_map(|l| {
            let (nom, rgb) = l.trim().split_once(' ')?;
            Some((nom.to_string(), rgb.trim().replace(',', ";")))
        })
        .collect()
}

fn read_trim(p: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn mtime(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn age(t: SystemTime) -> Duration {
    t.elapsed().unwrap_or_default()
}

fn runtime() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })))
}

fn maison() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn heure(t: SystemTime, secondes: bool) -> String {
    let s = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    let mut tm: libc::tm = unsafe { mem::zeroed() };
    unsafe { libc::localtime_r(&s, &mut tm) };
    if secondes {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    } else {
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

fn journal(msg: &str) {
    let dir = maison().join(".local/state/dodo");
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(dir.join("journal.log")) {
        let _ = writeln!(f, "{} {msg}", heure(SystemTime::now(), true));
    }
}

fn lire_procs() -> Vec<Proc> {
    let mut v = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else { return v };
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let (Some(a), Some(b)) = (stat.find('('), stat.rfind(')')) else { continue };
        let f: Vec<&str> = stat[b + 1..].split_whitespace().collect();
        if f.len() < 20 {
            continue;
        }
        let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        v.push(Proc {
            pid,
            ppid: f[1].parse().unwrap_or(0),
            comm: stat[a + 1..b].to_string(),
            ticks: n(11) + n(12),
            debut: n(19),
        });
    }
    v
}

fn uptime() -> f64 {
    read_trim("/proc/uptime")
        .and_then(|s| s.split(' ').next()?.parse().ok())
        .unwrap_or(0.0)
}

fn variable(pid: i32, nom: &str) -> Option<String> {
    let data = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let pre = format!("{nom}=");
    data.split(|&b| b == 0)
        .find_map(|s| s.strip_prefix(pre.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
}

fn mode_print(pid: i32) -> bool {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|d| d.split(|&b| b == 0).any(|a| a == b"-p" || a == b"--print"))
        .unwrap_or(false)
}

fn transcription(projets: &Path, sid: &str) -> Option<PathBuf> {
    fs::read_dir(projets)
        .ok()?
        .flatten()
        .map(|e| e.path().join(format!("{sid}.jsonl")))
        .find(|p| p.exists())
}

/// Last write in the conversation or its subagents, and whether a subagent is still running.
fn ecritures(fichier: &Path) -> (Option<SystemTime>, bool) {
    let mut dernier = mtime(fichier);
    let mut agent = false;
    let dossier = fichier.with_extension("").join("subagents");
    let Ok(dir) = fs::read_dir(&dossier) else { return (dernier, agent) };
    for e in dir.flatten() {
        let p = e.path();
        let Some(nom) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if let Some(base) = nom.strip_suffix(".meta.json") {
            let recent = mtime(&dossier.join(format!("{base}.jsonl"))).is_some_and(|t| age(t) < AGENT_MAX);
            if recent && !fs::read_to_string(&p).unwrap_or_default().contains("\"finished\":true") {
                agent = true;
            }
        } else if nom.ends_with(".jsonl") {
            dernier = dernier.max(mtime(&p));
        }
    }
    (dernier, agent)
}

fn cpu(h: &VecDeque<(Instant, u64)>, fenetre: Duration, tck: f64) -> Option<(f64, Duration)> {
    let &(t1, n1) = h.back()?;
    let &(t0, n0) = h.iter().find(|(t, _)| t1.duration_since(*t) <= fenetre)?;
    let couvert = t1.duration_since(t0);
    if couvert.is_zero() {
        return None;
    }
    Some((n1.saturating_sub(n0) as f64 / tck / couvert.as_secs_f64() * 100.0, couvert))
}

fn observer(r: &Reglages, suivi: &mut Suivi) -> (Vec<Session>, Vec<Proc>) {
    let procs = lire_procs();
    let parents: HashMap<i32, i32> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut ancetres = HashSet::new();
    let mut p = std::process::id() as i32;
    while ancetres.insert(p) {
        match parents.get(&p) {
            Some(&pp) if pp > 0 => p = pp,
            _ => break,
        }
    }
    let up = uptime();
    let tck = suivi.tck;
    let maintenant = Instant::now();
    let garde = r.bloque.max(r.calme) + r.pas * 2;
    let vieux = |t: Option<SystemTime>| t.is_none_or(|t| age(t) >= r.bloque);
    let mut sessions = Vec::new();
    let mut vivants = HashSet::new();

    for p in procs.iter().filter(|p| p.comm == r.comm) {
        vivants.insert(p.pid);
        let info = suivi.infos.entry(p.pid).or_insert_with(|| Info {
            couleur: variable(p.pid, "CLAUDE_FRAME_COLOR").filter(|c| !c.is_empty()),
            print: mode_print(p.pid),
        });
        let h = suivi.cpu.entry(p.pid).or_default();
        h.push_back((maintenant, p.ticks));
        while h.len() > 2 && maintenant.duration_since(h[1].0) > garde {
            h.pop_front();
        }
        let enfant = procs.iter().any(|c| {
            c.ppid == p.pid
                && !ancetres.contains(&c.pid)
                && SHELLS.contains(&c.comm.as_str())
                && up - c.debut as f64 / tck >= r.enfant
        });

        let fichier = |ext: &str| info.couleur.as_ref().map(|c| r.run.join(format!("{c}{ext}")));
        let etat = fichier(".etat").and_then(read_trim).unwrap_or_default();
        let etat_t = fichier(".etat").and_then(|f| mtime(&f));
        let titre = fichier(".titre").and_then(read_trim).unwrap_or_default();
        let (ecrit, agent) = fichier(".session")
            .and_then(read_trim)
            .and_then(|sid| transcription(&r.projets, &sid))
            .map(|f| ecritures(&f))
            .unwrap_or((None, false));

        let (icone, texte, occupe) = if info.print {
            ("⏳", "claude -p en cours", true)
        } else if enfant {
            ("⏳", if etat == "travail" { "commande en cours" } else { "commande en fond" }, true)
        } else if agent {
            ("⏳", "sous-agent en cours", true)
        } else if info.couleur.is_some() {
            match etat.as_str() {
                "travail" => {
                    let cpu_bas = cpu(h, r.bloque, tck)
                        .is_some_and(|(pct, couvert)| couvert >= MINUTE.min(r.bloque / 2) && pct < SEUIL_CPU);
                    if vieux(ecrit) && vieux(etat_t) && cpu_bas {
                        ("·", "arrêté en plein travail ?", false)
                    } else {
                        ("⏳", "travaille", true)
                    }
                }
                "attente" => ("❗", "attend ton accord", false),
                "fini" => ("✓", "fini", false),
                _ => ("·", "libre", false),
            }
        } else {
            match cpu(h, r.calme, tck) {
                Some((pct, couvert)) if couvert >= MINUTE.min(r.calme / 2) => {
                    if pct < SEUIL_CPU {
                        ("·", "calme (hors du menu)", false)
                    } else {
                        ("⏳", "actif (hors du menu)", true)
                    }
                }
                _ => ("⏳", "hors du menu, j'observe", true),
            }
        };

        sessions.push(Session {
            nom: info.couleur.clone().unwrap_or_else(|| format!("pid {}", p.pid)),
            titre,
            icone,
            texte: texte.to_string(),
            occupe,
            activite: if info.couleur.is_some() { ecrit.max(etat_t) } else { None },
        });
    }
    suivi.infos.retain(|pid, _| vivants.contains(pid));
    suivi.cpu.retain(|pid, _| vivants.contains(pid));
    (sessions, procs)
}

fn tableau(sessions: &[Session], bas: &str, r: &Reglages) -> String {
    let mut s = format!(
        "dodo · éteint le PC quand tous les Claude ont fini · {}{}\n\n",
        heure(SystemTime::now(), false),
        if r.essai { " · essai, le PC restera allumé" } else { "" }
    );
    if sessions.is_empty() {
        s += "  Aucun Claude ouvert.\n";
    }
    // turquoise, contour-12…: the column fits the longest name
    let colonne = sessions.iter().map(|x| x.nom.chars().count()).max().unwrap_or(0).max(8);
    for x in sessions {
        let large = matches!(x.icone, "⏳" | "❗");
        let titre: String = x.titre.chars().take(32).collect();
        let marge = " ".repeat(colonne.saturating_sub(x.nom.chars().count()));
        let nom = match r.palette.get(&x.nom) {
            Some(rgb) => format!("\x1b[38;2;{rgb}m{}\x1b[0m{marge}", x.nom),
            None => format!("{}{marge}", x.nom),
        };
        s += &format!(
            "  {}{} {nom} {:<32}  {}\n",
            x.icone,
            if large { "" } else { " " },
            titre,
            x.texte
        );
    }
    if !bas.is_empty() {
        s += "\n";
        s += bas;
        s += "\n";
    }
    s
}

fn resume(sessions: &[Session]) -> String {
    if sessions.is_empty() {
        return "aucun Claude".into();
    }
    sessions.iter().map(|s| format!("{} {}", s.nom, s.texte)).collect::<Vec<_>>().join(", ")
}

fn fichier_pid() -> PathBuf {
    runtime().join("dodo.pid")
}

fn en_cours() -> Option<i32> {
    let pid: i32 = read_trim(fichier_pid())?.parse().ok()?;
    let comm = read_trim(format!("/proc/{pid}/comm"))?;
    (comm == "dodo" && pid != std::process::id() as i32).then_some(pid)
}

fn annuler() {
    match en_cours() {
        Some(pid) => {
            unsafe { libc::kill(pid, libc::SIGTERM) };
            println!("dodo arrêté (pid {pid}), le PC reste allumé.");
        }
        None => println!("Aucun dodo en cours."),
    }
}

fn signaux() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

fn attendre(set: &libc::sigset_t, d: Duration) -> Option<i32> {
    let fin = Instant::now() + d;
    loop {
        let reste = fin.saturating_duration_since(Instant::now());
        if reste.is_zero() {
            return None;
        }
        let ts = libc::timespec { tv_sec: reste.as_secs() as _, tv_nsec: reste.subsec_nanos() as _ };
        let s = unsafe { libc::sigtimedwait(set, std::ptr::null_mut(), &ts) };
        if s > 0 {
            return Some(s);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return None;
        }
    }
}

fn eteindre_ecran() {
    let _ = Command::new("kscreen-doctor")
        .args(["--dpms", "off"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn notifier(d: Duration) -> Option<Child> {
    Command::new("notify-send")
        .args(["-a", "dodo", "-i", "system-shutdown", "-t"])
        .arg((d.as_millis() as u64).to_string())
        .args(["-A", "annuler=Annuler", "-w"])
        .arg(format!("Extinction dans {}", lisible(d)))
        .arg("Tous les Claude ont fini ou attendent ta réponse.")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn fermer(notif: &mut Option<Child>) {
    if let Some(mut c) = notif.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn annule(notif: &mut Option<Child>) -> bool {
    let Some(c) = notif else { return false };
    if !matches!(c.try_wait(), Ok(Some(_))) {
        return false;
    }
    let mut sortie = String::new();
    if let Some(mut o) = c.stdout.take() {
        let _ = o.read_to_string(&mut sortie);
    }
    *notif = None;
    sortie.trim() == "annuler"
}

fn champ(json: &str, cle: &str) -> Option<String> {
    let i = json.find(&format!("\"{cle}\""))? + cle.len() + 2;
    let reste = json[i..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut v = String::new();
    let mut it = reste.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => return Some(v),
            '\\' => v.push(match it.next()? {
                'n' => '\n',
                't' => '\t',
                c => c,
            }),
            c => v.push(c),
        }
    }
    None
}

fn json(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o += "\\\"",
            '\\' => o += "\\\\",
            '\n' => o += "\\n",
            c if (c as u32) < 0x20 => o += &format!("\\u{:04x}", c as u32),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// ntfy priority 2 rings nothing and doesn't vibrate: the message just waits in the drawer.
fn telephone(r: &Reglages, sessions: &[Session]) {
    let cfg = fs::read_to_string(maison().join(".config/claude-usage/config.json")).unwrap_or_default();
    let Some(sujet) = champ(&cfg, "ntfy_topic").filter(|t| !t.is_empty()) else {
        journal("pas de sujet ntfy, rien envoyé au téléphone");
        journal::alerte("telephone", &[("envoye", false.into()), ("cause", "pas de sujet ntfy".into())]);
        return;
    };
    let serveur = champ(&cfg, "ntfy_server").unwrap_or_else(|| "https://ntfy.sh".into());
    let attente = sessions.iter().filter(|s| s.icone == "❗").count();
    let arretes = sessions.iter().filter(|s| s.texte.starts_with("arrêté")).count();
    let mut corps = match attente {
        0 => "Tous les Claude ont fini.".to_string(),
        1 => "1 Claude attend ton accord.".to_string(),
        n => format!("{n} Claude attendent ton accord."),
    };
    if arretes > 0 {
        corps += &format!(" {arretes} arrêté{} en plein travail ?", if arretes > 1 { "s" } else { "" });
    }
    // le même réglage que claude-hook : « couleur » ne laisse pas sortir les titres
    let couleur_seule = champ(&cfg, "ntfy_texte").as_deref() == Some("couleur");
    for s in sessions {
        let nom = if couleur_seule || s.titre.is_empty() { &s.nom } else { &s.titre };
        corps += &format!("\n{} {nom} ({})", s.icone, s.texte);
    }
    let quand = heure(SystemTime::now(), false);
    let titre = if r.essai {
        format!("Essai dodo : le PC aurait été éteint à {quand}")
    } else {
        format!("PC éteint à {quand}")
    };
    let charge = format!(
        "{{\"topic\":{},\"title\":{},\"message\":{},\"priority\":2}}",
        json(&sujet),
        json(&titre),
        json(&corps)
    );
    let enfant = Command::new("curl")
        .args(["-s", "-m", "10", "-o", "/dev/null", "-w", "%{http_code}", "-d", "@-"])
        .arg(&serveur)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let code = enfant.ok().and_then(|mut c| {
        c.stdin.take()?.write_all(charge.as_bytes()).ok()?;
        String::from_utf8(c.wait_with_output().ok()?.stdout).ok()
    });
    match code.as_deref() {
        Some("200") => {
            journal("message sans son envoyé au téléphone");
            journal::noter("telephone", &[("envoye", true.into())]);
        }
        autre => {
            let code = autre.unwrap_or("curl absent");
            journal(&format!("message au téléphone pas envoyé ({code})"));
            journal::erreur("telephone", &[("envoye", false.into()), ("code", code.into())]);
        }
    }
}

fn eteindre(r: &Reglages, sessions: &[Session]) {
    telephone(r, sessions);
    if r.essai {
        journal("(essai) extinction maintenant");
        return;
    }
    let _ = Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--unit=dodo-secours", "--on-active=180"])
        .args(["/usr/bin/systemctl", "poweroff"])
        .stderr(Stdio::null())
        .status();
    // KDE fermerait les fenêtres d'Helium une par une et il ne rouvrirait que la dernière
    if let Some(h) = env::var_os("HOME") {
        let _ = Command::new(std::path::Path::new(&h).join("claude/tools/fermer-helium.sh")).status();
    }
    let kde = Command::new("qdbus6")
        .args(["org.kde.Shutdown", "/Shutdown", "org.kde.Shutdown.logoutAndShutdown"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !kde {
        journal("KDE ne répond pas, systemctl poweroff");
        journal::alerte("kde_muet", &[("suite", "systemctl poweroff".into())]);
        let _ = Command::new("systemctl").arg("poweroff").status();
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut r = Reglages {
        calme: secondes("DODO_CALME", 180.0),
        bloque: secondes("DODO_BLOQUE", 600.0),
        pas: secondes("DODO_PAS", 20.0),
        compte: secondes("DODO_COMPTE", 60.0),
        enfant: secondes("DODO_ENFANT", 10.0).as_secs_f64(),
        ecran: false,
        essai: false,
        comm: env::var("DODO_COMM").unwrap_or_else(|_| "claude".into()),
        run: runtime().join("claude-couleurs"),
        projets: maison().join(".claude/projects"),
        palette: palette(),
    };
    let mut une_fois = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "etat" | "état" => une_fois = true,
            "--annuler" | "annuler" => return annuler(),
            "-c" | "--calme" => match it.next().and_then(|v| duree(v)) {
                Some(d) => r.calme = d,
                None => {
                    eprintln!("durée invalide (exemples : 3, 90s, 5m)");
                    exit(2);
                }
            },
            "-e" | "--ecran" => r.ecran = true,
            "--essai" => r.essai = true,
            "-h" | "--help" => {
                println!("{AIDE}");
                return;
            }
            _ => {
                eprintln!("option inconnue : {a}\n\n{AIDE}");
                exit(2);
            }
        }
    }
    let mut suivi = Suivi {
        infos: HashMap::new(),
        cpu: HashMap::new(),
        tck: unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64,
    };
    if une_fois {
        let (sessions, _) = observer(&r, &mut suivi);
        print!("{}", tableau(&sessions, "", &r));
        return;
    }
    if let Some(pid) = en_cours() {
        eprintln!("Un dodo tourne déjà (pid {pid}). Pour l'arrêter : dodo --annuler");
        exit(1);
    }
    if !r.essai && env::var_os("DODO_INHIBE").is_none() {
        let moi = env::current_exe().expect("chemin du programme");
        let err = Command::new("kde-inhibit")
            .args(["--power", "systemd-inhibit", "--what=sleep:handle-lid-switch"])
            .args(["--who=dodo", "--why=Attend que les Claude aient fini pour éteindre", "--mode=block"])
            .arg(moi)
            .args(&args)
            .env("DODO_INHIBE", "1")
            .exec();
        eprintln!("impossible de lancer kde-inhibit : {err}");
        exit(1);
    }

    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::prctl(libc::PR_SET_TIMERSLACK, 200_000_000u64);
    }
    let set = signaux();
    let _ = fs::write(fichier_pid(), std::process::id().to_string());
    journal(&format!("début (calme demandé : {})", lisible(r.calme)));
    journal::ouvrir("dodo", env!("CARGO_PKG_VERSION"));
    journal::noter("reglages", &[("calme_s", r.calme.as_secs().into()), ("compte_s", r.compte.as_secs().into()), ("ecran", r.ecran.into()), ("essai", r.essai.into())]);

    let debut = SystemTime::now();
    let mut dernier_occupe = debut;
    let mut ecran_a = (!r.ecran).then(|| Instant::now() + Duration::from_secs(10));
    let mut compte: Option<Instant> = None;
    let mut notif: Option<Child> = None;
    let mut dernier_texte = String::new();
    let mut dernier_resume = String::new();

    let raison = loop {
        let (sessions, procs) = observer(&r, &mut suivi);
        let occupe = sessions.iter().any(|s| s.occupe);
        if occupe {
            dernier_occupe = SystemTime::now();
        }
        let derniere = sessions.iter().filter_map(|s| s.activite).fold(dernier_occupe, SystemTime::max);
        let calme = age(derniere);
        let pret = !occupe && calme >= r.calme;

        let res = resume(&sessions);
        if res != dernier_resume {
            journal(&res);
            journal::noter(
                "fenetres",
                &[
                    ("occupees", sessions.iter().filter(|s| s.occupe).count().into()),
                    ("total", sessions.len().into()),
                    ("attendent", sessions.iter().filter(|s| s.icone == "❗").count().into()),
                    ("calme_s", calme.as_secs().into()),
                ],
            );
            dernier_resume = res;
        }

        if let Some(fin) = compte {
            if !pret {
                fermer(&mut notif);
                compte = None;
                journal("extinction repoussée : un Claude a repris");
                journal::noter("repoussee", &[("cause", "un Claude a repris".into())]);
            } else if annule(&mut notif) {
                break "annulé depuis la notification";
            } else if Instant::now() >= fin {
                fermer(&mut notif);
                journal(&format!("extinction : {dernier_resume}"));
                journal::noter("extinction", &[("attendu_s", age(debut).as_secs().into()), ("essai", r.essai.into())]);
                eteindre(&r, &sessions);
                print!("\x1b[H\x1b[2J{}", tableau(&sessions, "Extinction…", &r));
                let _ = std::io::stdout().flush();
                if r.essai {
                    break "fin de l'essai";
                }
                loop {
                    if attendre(&set, Duration::from_secs(3600)).is_some() {
                        exit(0);
                    }
                }
            }
        } else if pret {
            compte = Some(Instant::now() + r.compte);
            notif = notifier(r.compte);
            journal(&format!("tout est calme, extinction dans {}", lisible(r.compte)));
            journal::noter("compte_a_rebours", &[("calme_s", calme.as_secs().into()), ("dans_s", r.compte.as_secs().into())]);
        }

        let mut bas = if let Some(fin) = compte {
            format!("Tout est calme. Extinction dans {} s…", fin.saturating_duration_since(Instant::now()).as_secs())
        } else if occupe {
            let n = sessions.iter().filter(|s| s.occupe).count();
            format!("{n} Claude {} encore, j'attends.", if n > 1 { "travaillent" } else { "travaille" })
        } else {
            format!("Calme depuis {} · extinction après {} de calme.", lisible(calme), lisible(r.calme))
        };
        if ecran_a.is_some() {
            bas += "\nÉcran éteint dans 10 s.";
        }
        bas += "\nCtrl+C pour annuler. Laisse le capot ouvert.";
        let texte = tableau(&sessions, &bas, &r);
        if texte != dernier_texte {
            print!("\x1b[H\x1b[2J{texte}");
            let _ = std::io::stdout().flush();
            dernier_texte = texte;
        }

        if let Some(t) = ecran_a {
            if Instant::now() >= t {
                if !procs.iter().any(|p| p.comm == "ecran-noir") {
                    eteindre_ecran();
                }
                ecran_a = None;
            }
        }
        let mut pas = if compte.is_some() { Duration::from_secs(1) } else { r.pas };
        if let Some(t) = ecran_a {
            pas = pas.min(t.saturating_duration_since(Instant::now()));
        }
        match attendre(&set, pas) {
            Some(libc::SIGINT) => break "annulé (Ctrl+C)",
            Some(libc::SIGTERM) => break "annulé (dodo --annuler)",
            Some(_) => break "fenêtre fermée",
            None => {}
        }
    };
    fermer(&mut notif);
    journal(raison);
    journal::noter("arret", &[("cause", raison.into())]);
    let _ = fs::remove_file(fichier_pid());
    println!("\ndodo : {raison}, le PC reste allumé.");
}
