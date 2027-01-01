# glass-shell

A desktop shell for Hyprland, in Rust on [glasswork](https://github.com/v0l/glasswork). So far it has `launcher` (an app launcher with a dmenu mode that replaces wmenu), `bar` (a top bar), `notifications` (a notification daemon), `osd` (the overlay for volume, microphone mute and brightness), `greeter` (a login screen for greetd) and `auth-agent` (the polkit password prompt that replaces hyprpolkitagent).

## Build and install

Needs a Rust toolchain, the libwayland, libxkbcommon, libpolkit-agent-1, libpolkit-gobject-1, libdbus and PAM development packages (`libpolkit-agent-1-dev libpolkit-gobject-1-dev libdbus-1-dev libpam0g-dev` on Debian), and a compositor with the wlr layer shell.

```
cargo install --path crates/launcher
cargo install --path crates/bar
cargo install --path crates/osd
cargo install --path crates/notifications
cargo install --path crates/auth-agent
cargo install --path crates/lock
cargo install --path crates/greeter
```

## Run

```
launcher                 # pick an app
launcher --dmenu         # pick a line from stdin, exit 1 on cancel
launcher --help          # headless commands: list, filter, plan, launch, run, check, config
```

Type to filter, arrows or Tab to move, Enter to take, Esc to close. Shift+Enter takes the typed text in dmenu mode.

Hyprland:

```
$menu = launcher
bind = $mainMod SHIFT, V, exec, cliphist list | launcher --dmenu -l 10 | cliphist decode | wl-copy
```

## Password prompt

Start `auth-agent` once per login, in place of hyprpolkitagent (polkit takes one agent per session):

```
exec-once = auth-agent
```

It asks whatever PAM asks, so fingerprint works when `/etc/pam.d/polkit-1` has it. Enter sends, Esc cancels, Tab switches user. `auth-agent check` shows the session and the PAM lines, `auth-agent --headless` answers requests on the terminal, one line per answer, and `auth-agent config` works like the launcher's.

## Lock screen

`lock` locks every output and unlocks with your password or an enrolled finger (`fprintd-enroll`). Try `lock check` first: it prints the PAM service, the reader, the enrolled fingers and the outputs, without locking. `lock auth` checks a password from stdin and `lock finger` waits for a finger, also without locking.

Wire it to swayidle in place of swaylock. `-f` returns once the screens are covered, so the lock is up before sleep:

```
exec-once = swayidle -w timeout 600 'lock -f' before-sleep 'lock -f' lock 'lock -f'
```

The PAM service is `lock.pam_service`, or else the first of `glass-shell-lock`, `swaylock`, `hyprlock` and `login` that does not use `pam_fprintd`, since `lock` talks to fprintd itself.

### A stuck lock

If `lock` crashes the session stays locked. Switch to another terminal with Ctrl+Alt+F3, log in, and start a new lock screen, then switch back and enter your password:

```sh
hyprctl --instance 0 keyword misc:allow_session_lock_restore 1
hyprctl --instance 0 dispatch exec "$HOME/.cargo/bin/lock"
```

Do not leave that option on in `hyprland.conf`: Hyprland then lets a second `lock` take over one that is still running. `loginctl terminate-session <id>` (ids from `loginctl`) ends the session instead, losing open work. The log is `~/.local/share/glass-shell/logs/lock_rCURRENT.log`.

## Login screen

`greeter` runs under [greetd](https://git.sr.ht/~kennylevinsen/greetd) in the [cage](https://github.com/cage-kiosk/cage) kiosk compositor. greetd does PAM and starts the session. Put the binary where greetd's user can run it:

```
sudo install -m755 ~/.cargo/bin/greeter /usr/local/bin/greeter
```

Then in `/etc/greetd/config.toml`, with the user your distribution made for greetd (`greeter`, or `_greetd` on Debian):

```toml
[terminal]
vt = 1

[default_session]
command = "cage -d -s -- /usr/local/bin/greeter --config /etc/greetd/glass-shell.toml"
user = "greeter"
```

`/etc/greetd/glass-shell.toml` is optional:

```toml
[greeter]
background = "/usr/share/backgrounds/login.jpg"  # png or jpeg
user = "ana"                 # filled in already
session = "hyprland"         # file name in wayland-sessions, else the first by name
```

The file is read once. To change a setting later, run `sudo -u greeter -H greeter config set greeter.user bo`. That user needs a writable home for the settings and logs.

`greeter check` shows the socket, sessions and settings it would use, and `greeter login NAME` signs in from the terminal with the password on stdin.

## Overlay

```
osd                      # run until killed, show a card on each change
osd --help               # headless commands: read, watch, show, check, config
```

It needs a PulseAudio compatible sound server (PipeWire with pipewire-pulse) and reads the backlight from `/sys/class/backlight`. It only reads, so keep your volume and brightness key bindings. A click hides the card. In Hyprland: `exec-once = osd`.

## Notifications

`notifications` replaces dunst. It owns `org.freedesktop.Notifications` on the session bus, so stop dunst or mako first.

```
notifications              # the daemon
notifications --help       # list, history, dismiss, action, forget, pause, resume, check, config
```

Popups show at the top right. `notifications config set notifications.position bottom-left` moves them (or `top-right`, `top-left`, `top-center`, `bottom-right`, `bottom-center`), after a restart of the daemon. The newest sits nearest that edge of the screen, critical ones first.

Click a popup for its default action (or to dismiss it), right click or the cross to dismiss, buttons take their action. Timers stop while the pointer is over the popups. Critical ones stay until dismissed and show even when paused. History is kept while the daemon runs.

```
exec-once = notifications
```

## Bar

```
bar                      # one bar per output
bar check                # what each item read; --surface also maps the bar
bar still bar.png        # draw the bar with the current readings off screen; --width 5120
bar panel volume         # the lines a panel shows: calendar, volume, battery, network, system, todo, notifications, power, menu ADDRESS
bar toggle todo          # open or close a panel of the running bar
bar toggle quick         # quick settings, for a keybind
bar audio                # sound devices, app streams and card profiles; --follow keeps printing
bar pages                # the quick settings pages; `bar pages network net.png` draws one
bar network              # Wi-Fi networks, interfaces and addresses as read, changing nothing
bar bluetooth            # Bluetooth adapters and devices as read, changing nothing
bar do mute sink:NAME    # what a click does; bar do --help lists them
```

It shows an Applications button, workspaces and the window title (Hyprland), GPU, CPU, fan and memory readings (load, temperature and memory used of the total, each a cell that fills and turns orange when high), tray, network, Bluetooth, volume, battery, todo, notifications, clock and a power menu. Applications runs `bar.launcher`. Click any of them for its panel; power actions ask first. Right click a tray icon for its menu. Scroll over workspaces or volume to step them, or over the fan reading to change profile. Middle click volume to mute or the bell to pause notifications, click the battery for its state and time left.

The network item shows the wired or Wi-Fi icon, the signal strength and the address, or offline. Its panel and the quick settings network page list Wi-Fi networks: click one to connect, type its password if asked, disconnect or forget it, and switch Wi-Fi on and off. Wi-Fi needs NetworkManager; passwords are handed to it and kept by it.

The Bluetooth item is shown when there is an adapter. Its panel (also `bar toggle bluetooth`) and quick settings page switch it on and off, scan, pair (asking for the PIN or to confirm the code), connect, disconnect, trust and remove, and show battery levels where the device reports one. It needs BlueZ.

The todo list is `~/.local/share/todo.txt`, one task per line, ticked ones starting with `x `. The notification button needs `notifications` running. NVIDIA readings come from NVML, AMD from sysfs, fan profiles from `fan_dir`.

In Hyprland: `exec-once = bar` and `bind = $mainMod, T, exec, bar toggle todo`. Run it instead of the Quickshell bar, not beside it, because only one of them can own the tray.

```toml
[bar]
height = 30
clock = "%a %-d %b  %H:%M"
volume_step = 2
volume_max = 150
panel_width = 340            # panels
quick_width = 380            # quick settings, before the zoom
quick_zoom = 140             # percent, so it reads from a distance
quick_position = "item"      # under its bar item, or left, center, right
menu_width = 208             # tray and power menus
launcher = ["launcher"]
network_editor = ["nm-connection-editor"]
mixer = ["pavucontrol"]
lock = ["sh", "-c", "command -v hyprlock >/dev/null && exec hyprlock || exec swaylock -f"]
system_monitor = ["alacritty", "-e", "btop"]
todo_file = ""               # empty for ~/.local/share/todo.txt
fan_dir = "/run/desktop-fans"
stats = ["gpu-load", "gpu-temp", "gpu-memory", "cpu-load", "cpu-temp", "fans", "memory"]  # what to show
warn_load = 90               # percent, orange from here
warn_memory = 90             # percent of RAM or VRAM
warn_temp_margin = 10        # degrees below the limit the device reports
warn_temp = 85               # degrees, for a device that reports no limit
```

The quick settings Power page has screen brightness, power profile, battery, and lock, suspend, log out, reboot and shut down, each asked again first. The Media page controls MPRIS players. Only what the machine has is shown, and `bar devices` prints what was found without changing anything. External monitors are set over DDC/CI, which needs the `i2c-dev` module and read and write access to `/dev/i2c-*`. Power profiles need power-profiles-daemon. Libraries: `ddc-i2c`, `ppd` and `mpris`.

## Settings

`~/.config/glass-shell/config.toml` (or `--config`, or `GLASS_SHELL_CONFIG`) is read once, into an empty store shared by the apps. After that use `launcher config list` (or `osd config list`), `get`, `set`, `unset`, `import` and `export`. An unknown key is an error that names it.

```toml
[log]
level = "info"

[launcher]
width = 320                  # logical pixels, at least 580 when apps are pinned
rows = 8
pinned = []                  # desktop ids shown first, such as ["firefox", "Alacritty"]
terminal = ["foot"]          # command prefix for terminal apps, else $TERMINAL or xdg-terminal-exec

[auth]
width = 460                  # password prompt, logical pixels

[osd]
width = 200                  # length of the volume capsule, logical pixels
margin = 4                   # gap from the right edge
timeout_ms = 1500
backlight = ""               # device name, empty picks firmware, then platform, then raw

[notifications]
position = "top-right"       # top or bottom, then -left, -center or -right
width = 300                  # logical pixels
max_shown = 5
history = 100
timeout_low = 5              # seconds, 0 stays; used when the sender asks for no time
timeout_normal = 8
timeout_critical = 0

[theme.colors]               # ink, paper, accent, on_accent
accent = "#ffd68c"

[theme.palette]              # "#rrggbb" or "#rrggbbaa"
tint = "#0a1c22d1"           # also sheen, well, shade, bar, control,
                             # control_hover, muted, critical, alarm, data1, data2, data3

[theme.radii]                # panel, row, field
panel = 18
```

`theme.tokens`, `theme.panel`, `theme.list_row` and `theme.text_input` from older versions are ignored with a warning.

## Blur

The surfaces are translucent and Hyprland blurs what is behind them. Add to `hyprland.conf`:

```
layerrule = blur on, match:namespace ^(bar|bar-panel|launcher|notifications|osd|auth-agent)$
layerrule = ignore_alpha 0.5, match:namespace ^(bar|bar-panel|launcher|notifications|osd|auth-agent)$
```

`ignore_alpha` keeps shadows and dimming sharp. Without these rules the surfaces stay readable, only unblurred.

Logs are in `~/.local/share/glass-shell/logs/`. `GLASS_SHELL_LOG=debug` sets the level and copies the log to stderr. Report problems in the repository's issues.

## Libraries

`greeter` talks to greetd with `greetd_ipc` 0.10.3 (greetd's own protocol crate, GPL-3.0-only, last released June 2024), quotes session commands with `shlex` (MIT or Apache-2.0) and draws through `winit`.

`lock` uses `nonstick` for PAM (maintained, safe, and it wipes its C answers, where `pam` and `pam-client` have had no release for years) and `zeroizing-alloc` so freed Rust copies of the password are wiped too. It talks to fprintd with `zbus`.

`log` with `flexi_logger` (rotating file, level at run time) and `log-panics`. Settings are in SQLite (`rusqlite`, `rusqlite_migration`) so later shell apps can share one store. Wi-Fi goes to NetworkManager over D-Bus with `nmrs` (MIT, maintained, built on `zbus`), which is what Debian, Ubuntu and Fedora desktops run; it sits behind `wifi::Backend` so iwd can follow. Bluetooth goes to BlueZ with `bluer` (BSD-2-Clause, the BlueZ project's own Rust library, on libdbus), behind `bluetooth::Backend`; `bluez-async` was passed over as it is built for GATT and has no pairing agent. Desktop entries come from `freedesktop-desktop-entry`, matching from `nucleo-matcher` (the Helix matcher), arguments from `clap`, time from `jiff`. The notification daemon serves the session bus with `zbus` and reads notification markup with `quick-xml`.

The bar reads Hyprland with `hyprland` (the community IPC crate, typed replies and events, GPL-3.0-or-later), the tray with `system-tray` (StatusNotifier host, watcher and menus), UPower with `zbus`, interfaces and traffic with `netdev`, and sound with `pulseaudio` (pure Rust, speaks to PipeWire's PulseAudio server, so no libpipewire at build time). Theme icons come from `freedesktop-icons`, The clipboard comes from `wl-clipboard-rs`. System readings come from `sysinfo` (MIT), `nvml-wrapper` (MIT or Apache-2.0) and `amdgpu-sysfs` (LGPL-3.0-or-later); the todo file is watched with `notify`.

The prompt talks to polkit through `zbus_polkit` (the D-Bus agent) and `polkit-agent` (libpolkit-agent's own helper session, so the helper protocol stays polkit's), and uses `zeroize` for the answers and cookies it holds.

The overlay reads sound through the same client as the bar, and follows the backlight with `netlink-sys` and `kobject-uevent`.
