# glass-shell

A desktop shell for Hyprland, in Rust on [glass_bench](https://github.com/v0l/glass_bench). So far it has `launcher`, an app launcher with a dmenu mode that replaces wmenu, and `osd`, the overlay for volume, microphone mute and brightness.

## Build and install

Needs a Rust toolchain, the libwayland and libxkbcommon development packages, and a compositor with the wlr layer shell.

```
cargo install --path crates/launcher
cargo install --path crates/osd
```

## Run

```
launcher                 # pick an app
launcher --dmenu         # pick a line from stdin, exit 1 on cancel
launcher --help          # headless commands: list, filter, plan, launch, check, config
```

Type to filter, arrows or Tab to move, Enter to take, Esc to close. Shift+Enter takes the typed text in dmenu mode.

Hyprland:

```
$menu = launcher
bind = $mainMod SHIFT, V, exec, cliphist list | launcher --dmenu -l 10 | cliphist decode | wl-copy
```

## Overlay

```
osd                      # run until killed, show a card on each change
osd --help               # headless commands: read, watch, show, check, config
```

It needs a PulseAudio compatible sound server (PipeWire with pipewire-pulse) and reads the backlight from `/sys/class/backlight`. It only reads, so keep your volume and brightness key bindings. A click hides the card. In Hyprland: `exec-once = osd`.

## Settings

`~/.config/glass-shell/config.toml` (or `--config`, or `GLASS_SHELL_CONFIG`) is read once, into an empty store. After that use `launcher config list` (or `osd config list`), `get`, `set`, `unset`, `import` and `export`.

```toml
[log]
level = "info"

[launcher]
width = 560                  # logical pixels
rows = 8
terminal = ["foot"]          # command prefix for terminal apps, else $TERMINAL or xdg-terminal-exec

[osd]
width = 320                  # logical pixels
margin = 64                  # distance from the bottom edge
timeout_ms = 1500
backlight = ""               # device name, empty picks firmware, then platform, then raw

[theme.colors]
accent = "#f0b453"           # any glass_bench theme table
```

Logs are in `~/.local/share/glass-shell/logs/`. `GLASS_SHELL_LOG=debug` sets the level and copies the log to stderr. Report problems in the repository's issues.

## Libraries

`log` with `flexi_logger` (rotating file, level at run time) and `log-panics`. Settings are in SQLite (`rusqlite`, `rusqlite_migration`) so later shell apps can share one store. Desktop entries come from `freedesktop-desktop-entry`, matching from `nucleo-matcher` (the Helix matcher), arguments from `clap`. The sound server is read with `pulseaudio` (pure Rust, no C libraries), backlight changes with `netlink-sys` and `kobject-uevent`.
