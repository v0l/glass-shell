# glass-shell

A desktop shell for Hyprland, in Rust on [glass_bench](https://github.com/v0l/glass_bench). So far it has `launcher`: an app launcher with a dmenu mode that replaces wmenu.

## Build and install

Needs a Rust toolchain, the libwayland and libxkbcommon development packages, and a compositor with the wlr layer shell.

```
cargo install --path crates/launcher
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

## Settings

`~/.config/glass-shell/config.toml` (or `--config`, or `GLASS_SHELL_CONFIG`) is read once, into an empty store. After that use `launcher config list`, `get`, `set`, `unset`, `import` and `export`.

```toml
[log]
level = "info"

[launcher]
width = 560                  # logical pixels
rows = 8
terminal = ["foot"]          # command prefix for terminal apps, else $TERMINAL or xdg-terminal-exec

[theme.colors]
accent = "#f0b453"           # any glass_bench theme table
```

Logs are in `~/.local/share/glass-shell/logs/`. `GLASS_SHELL_LOG=debug` sets the level and copies the log to stderr. Report problems in the repository's issues.

## Libraries

`log` with `flexi_logger` (rotating file, level at run time) and `log-panics`. Settings are in SQLite (`rusqlite`, `rusqlite_migration`) so later shell apps can share one store. Desktop entries come from `freedesktop-desktop-entry`, matching from `nucleo-matcher` (the Helix matcher), arguments from `clap`.
