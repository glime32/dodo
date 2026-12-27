# dodo

Je vais dormir, et le PC s'éteint quand toutes les fenêtres Claude Code ont fini de travailler. Pour KDE Plasma. [English version](README.md)

```
dodo              surveille, éteint l'écran au bout de 10 s, puis le PC
dodo etat         montre l'état des Claude et quitte
dodo --annuler    arrête le dodo en cours
dodo -c 5m        demande 5 min de calme au lieu de 3
dodo --essai      fait tout sauf éteindre
```

Une fenêtre compte comme occupée si Claude répond, si une de ses commandes tourne en fond ou si un sous-agent travaille. Après 3 min de calme, une notification laisse 1 min pour annuler. Ensuite KDE ferme la session et éteint, donc les fenêtres reviennent au démarrage. Si ça se bloque, une minuterie éteint quand même.

Écrit en Rust, sans autre dépendance que libc. Il se réveille toutes les 20 s et coupe l'écran pour ménager la batterie. La veille est bloquée pendant l'attente ; fermer le capot met quand même en veille.

## Installer

**Télécharger :** [dernière version](https://github.com/glime32/dodo/releases/latest), déjà compilé pour Linux x86-64.

```sh
git clone https://github.com/glime32/dodo
cd dodo
cargo build --release
install -m 755 target/release/dodo ~/.local/bin/
```

Il lit l'état des fenêtres écrit par [claude-launcher-kde](https://github.com/glime32/claude-launcher-kde). Un Claude lancé sans lui est jugé à son usage du processeur.

Pour recevoir un message sans son sur le téléphone à l'extinction, mettre `ntfy_topic` dans `~/.config/claude-usage/config.json`. Sinon, rien n'est envoyé.

`tools/essai.sh` lance 27 vérifications avec de faux Claude : rien n'est éteint.
