#!/bin/bash
# Essais de dodo avec de faux Claude : rien n'est éteint, ni l'écran ni le PC.
# Usage : tools/essai.sh [binaire] [dossier de travail]
set -u
BIN=$(realpath "${1:-$(dirname "$0")/../target/release/dodo}")
T=${2:-$(mktemp -d)}
mkdir -p "$T/bin"
: > "$T/appels"

for f in kscreen-doctor qdbus6 systemd-run systemctl kde-inhibit systemd-inhibit; do
    printf '#!/bin/sh\necho "%s $*" >> "%s/appels"\n' "$f" "$T" > "$T/bin/$f"
    chmod +x "$T/bin/$f"
done
cat > "$T/bin/notify-send" <<EOF
#!/bin/sh
echo "notify-send \$*" >> "$T/appels"
if [ -n "\${NOTIF_REPONSE:-}" ]; then sleep 1; echo "\$NOTIF_REPONSE"; exit 0; fi
exec sleep 30.17
EOF
chmod +x "$T/bin/notify-send"
cat > "$T/bin/curl" <<'EOF2'
#!/bin/sh
printf '%s\n' "$*" > "$HOME/curl-args"
cat > "$HOME/curl-corps"
printf 200
EOF2
chmod +x "$T/bin/curl"

declare -A DODO
prepare() {
    local d="$T/$1"
    rm -rf "$d"
    mkdir -p "$d/run/claude-couleurs" "$d/home/.claude/projects/-x"
    cp /usr/bin/bash "$T/bin/fc-$1"
    echo "s-$1" > "$d/run/claude-couleurs/essai.session"
    echo "Essai $1" > "$d/run/claude-couleurs/essai.titre"
    echo "$2" > "$d/run/claude-couleurs/essai.etat"
    echo '{}' > "$d/home/.claude/projects/-x/s-$1.jsonl"
}
claude() {
    CLAUDE_FRAME_COLOR=essai "$T/bin/fc-$1" -c "$2" &
}
lance() {
    local n=$1 d="$T/$1"
    shift
    env HOME="$d/home" XDG_RUNTIME_DIR="$d/run" PATH="$T/bin:$PATH" DODO_COMM="fc-$n" \
        DODO_PAS=0.5 DODO_CALME=2 DODO_COMPTE=${COMPTE:-2} DODO_BLOQUE=3 DODO_ENFANT=0.5 \
        "$BIN" --essai "$@" > "$d/sortie" 2>&1 &
    DODO[$n]=$!
}
journal() { cat "$T/$1/home/.local/state/dodo/journal.log" 2>/dev/null; }
ecrit() { echo "$2" > "$T/$1/run/claude-couleurs/essai.etat"; }

# A : travaille puis finit ; message au téléphone, couleurs
prepare A travail
mkdir -p "$T/A/home/.config/claude-usage" "$T/A/home/.config/claude-window"
echo '{"ntfy_topic": "sujet-essai", "ntfy_server": "https://ntfy.essai"}' > "$T/A/home/.config/claude-usage/config.json"
echo 'essai 1,2,3' > "$T/A/home/.config/claude-window/couleurs"
 claude A 'sleep 20.17; true'; lance A --ecran
# B : fini mais une commande tourne en fond 3 s
prepare B fini; claude B 'zsh -c "sleep 3; true" & sleep 20.17; true'; lance B --ecran
# C : fini mais un sous-agent travaille
prepare C fini
mkdir -p "$T/C/home/.claude/projects/-x/s-C/subagents"
echo '{}' > "$T/C/home/.claude/projects/-x/s-C/subagents/agent-1.jsonl"
echo '{"agentType":"x","finished":false}' > "$T/C/home/.claude/projects/-x/s-C/subagents/agent-1.meta.json"
claude C 'sleep 20.17; true'; lance C --ecran
# D : resté en « travail » après un Échap (rien d'écrit depuis 1 h)
prepare D travail
touch -d '-1 hour' "$T/D/run/claude-couleurs/essai.etat" "$T/D/home/.claude/projects/-x/s-D.jsonl"
claude D 'sleep 20.17; true'; lance D --ecran
# E : « Annuler » dans la notification
prepare E fini; mkdir -p "$T/E/home/.config/claude-usage"; cp "$T/A/home/.config/claude-usage/config.json" "$T/E/home/.config/claude-usage/"; claude E 'sleep 20.17; true'; NOTIF_REPONSE=annuler lance E --ecran
# F : un Claude repart pendant le compte à rebours
prepare F fini; claude F 'sleep 25.17; true'; COMPTE=4 lance F --ecran
# G : écran éteint au bout de 10 s, puis dodo --annuler
prepare G fini; claude G 'zsh -c "sleep 15.17; true" & sleep 20.17; true'; lance G
# H : Ctrl+C
prepare H travail; claude H 'zsh -c "sleep 15.17; true" & sleep 20.17; true'; lance H --ecran

sleep 1.5; ecrit A fini
sleep 1
echo '{"agentType":"x","finished":true}' > "$T/C/home/.claude/projects/-x/s-C/subagents/agent-1.meta.json"
kill -INT "${DODO[H]}"
sleep 1; ecrit F travail
sleep 1; ecrit F fini
sleep 8.5
env HOME="$T/G/home" XDG_RUNTIME_DIR="$T/G/run" "$BIN" --annuler > "$T/G/annuler"
sleep 1

ok=0 ko=0
verifie() {
    local n=$1 motif=$2 quoi=$3
    if journal "$n" | grep -q -- "$motif"; then
        ok=$((ok + 1))
    else
        ko=$((ko + 1))
        echo "ÉCHEC $n : $quoi"
        journal "$n" | sed 's/^/    /'
    fi
}
absent() {
    if journal "$1" | grep -q -- "$2"; then ko=$((ko + 1)); echo "ÉCHEC $1 : $3"; else ok=$((ok + 1)); fi
}
verifie A "essai travaille" "travail vu"
verifie A "(essai) extinction" "extinction après fini"
verifie B "commande en fond" "commande en fond vue"
verifie B "(essai) extinction" "extinction après la commande"
verifie C "sous-agent en cours" "sous-agent vu"
verifie C "(essai) extinction" "extinction après le sous-agent"
verifie D "arrêté en plein travail" "Claude interrompu repéré"
verifie D "(essai) extinction" "extinction malgré le travail interrompu"
verifie E "annulé depuis la notification" "annulation par la notification"
absent E "(essai) extinction" "ne doit pas éteindre"
verifie F "extinction repoussée" "reprise pendant le compte à rebours"
verifie F "(essai) extinction" "extinction après la reprise"
verifie G "annulé (dodo --annuler)" "dodo --annuler"
absent G "(essai) extinction" "ne doit pas éteindre"
verifie H "annulé (Ctrl+C)" "Ctrl+C"
if grep -q "kscreen-doctor --dpms off" "$T/appels"; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC G : écran pas éteint"; fi
if grep -qE "qdbus6|systemctl|systemd-run|inhibit" "$T/appels"; then ko=$((ko + 1)); echo "ÉCHEC : extinction appelée en essai"; else ok=$((ok + 1)); fi

verifie A "message sans son envoyé" "message au téléphone"
corps=$(cat "$T/A/home/curl-corps" 2>/dev/null)
for m in '"priority":2' '"topic":"sujet-essai"' '"title":"Essai dodo' 'Tous les Claude ont fini.' '✓ Essai A (fini)'; do
    if [[ $corps == *"$m"* ]]; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC A : message sans $m ($corps)"; fi
done
if grep -q "https://ntfy.essai" "$T/A/home/curl-args" && ! grep -q sujet-essai "$T/A/home/curl-args"; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC A : arguments de curl"; fi
if [ ! -e "$T/E/home/curl-corps" ]; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC E : message envoyé alors qu'annulé"; fi
if grep -q $'\e\[38;2;1;2;3messai\e\[0m' "$T/A/sortie"; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC A : nom pas en couleur"; fi

ordre() {
    journal B | grep -n -m1 "$1" | cut -d: -f1
}
if [ "$(ordre 'commande en fond')" -lt "$(ordre '(essai) extinction')" ]; then ok=$((ok + 1)); else ko=$((ko + 1)); echo "ÉCHEC B : ordre"; fi

tue() {
    local p
    for p in $(pgrep -P "$1"); do tue "$p"; done
    kill "$1" 2>/dev/null
}
for p in $(pgrep -f "$T/bin/fc-") "${DODO[@]}"; do tue "$p"; done
sleep 0.3
reste=$(pgrep -fc '[s]leep [0-9]+\.17|/bin/[f]c-')
[ "$reste" -eq 0 ] || echo "processus restants : $reste"
echo "$ok réussis, $ko échoués (dossier : $T)"
[ "$ko" -eq 0 ]
