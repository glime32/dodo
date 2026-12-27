# dodo

I go to bed, and the computer shuts down when every Claude Code window has finished its work. For KDE Plasma. [Version française](README.fr.md)

```
dodo              watch, turn the screen off after 10 s, then the computer
dodo etat         print the state of each Claude and quit
dodo --annuler    stop the running dodo
dodo -c 5m        ask for 5 quiet minutes instead of 3
dodo --essai      do everything except shutting down
```

A window counts as busy while Claude answers, while one of its commands runs in the background or while a sub-agent works. After 3 quiet minutes, a notification leaves one minute to cancel. Then KDE closes the session and shuts down, so windows come back at the next start. If that gets stuck, a timer powers off anyway.

It is written in Rust with no dependency but libc. It wakes up every 20 seconds and turns the screen off to save the battery. Sleep is blocked while it waits; closing the lid still suspends.

## Install

**Download:** [latest release](https://github.com/glime32/dodo/releases/latest), built for Linux x86-64.

```sh
git clone https://github.com/glime32/dodo
cd dodo
cargo build --release
install -m 755 target/release/dodo ~/.local/bin/
```

It reads the window states written by [claude-launcher-kde](https://github.com/glime32/claude-launcher-kde). A Claude started without it is judged by its CPU use.

To get a silent message on your phone when it shuts down, put `ntfy_topic` in `~/.config/claude-usage/config.json`. Without it, nothing is sent.

`tools/essai.sh` runs 27 checks with fake Claudes: nothing is shut down. The interface is in French.
