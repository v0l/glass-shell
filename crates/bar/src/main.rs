use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use bar::command::{self, Command, Runner, Tray};
use bar::devices::{self, Devices};
use bar::hardware::Hardware;
use bar::panel::{self, Kind, Line, View};
use bar::popup::{self, Popup, Popups};
use bar::quick;
use bar::remote::{self, PanelName};
use bar::state::{Hub, Reading, State};
use bar::strip::{Strip, layer};
use bar::{
    CLIENT, bluetooth, bluez, desktop, gauge, icons, net, nm, notes, power, still, system, todo,
    tray, wifi,
};
use clap::{Parser, Subcommand};
use glass_shell::app::{self, ConfigVerb, Session, out, out_json};
use glass_shell::audio::{Audio, Backend, Server};
use glass_shell::clock::clock_text;
use glass_shell::config::{BarSettings, Settings};
use glass_shell::logging::REVISION;
use glass_shell::popup::{Place, Placed};
use glass_shell::theme;
use glass_shell::theme::size::BAR_SCRIM_DP;
use glasswork::layer_run::{self, Options, Warm};
use tokio::runtime::Runtime;

const SETTLE: Duration = Duration::from_millis(500);

#[derive(Parser)]
#[command(version, about = "Top bar for glass-shell")]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(long, help = "Draw on the software Vulkan adapter")]
    software: bool,
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help = "Config file that seeds the store"
    )]
    config: Option<PathBuf>,
    #[arg(long, global = true, help = "Machine readable output")]
    json: bool,
}

#[derive(Subcommand)]
enum Verb {
    #[command(about = "Print what each item of the bar read")]
    Check {
        #[arg(long, help = "Also map the bar for a second and report its surfaces")]
        surface: bool,
    },
    #[command(about = "Draw the bar with the current readings to a PNG, off screen")]
    Still {
        file: PathBuf,
        #[arg(long, default_value_t = 1920, value_parser = clap::value_parser!(u32).range(1..))]
        width: u32,
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
    },
    #[command(about = "List the quick settings pages, or draw one to a PNG off screen")]
    Pages {
        #[arg(requires = "file")]
        name: Option<String>,
        file: Option<PathBuf>,
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
    },
    #[command(about = "Print what is read about Wi-Fi and the interfaces, changing nothing")]
    Network,
    #[command(about = "Print the Bluetooth adapters and devices, changing nothing")]
    Bluetooth,
    #[command(
        about = "Print the screens, power profiles, battery, power actions and media players found, changing nothing"
    )]
    Devices,
    #[command(about = "Print the lines a panel shows")]
    Panel {
        name: PanelName,
        #[arg(help = "Tray address, for the menu panel")]
        address: Option<String>,
    },
    #[command(about = "Open or close a panel of the running bar")]
    Toggle { name: PanelName },
    #[command(about = "Print the sound devices, application streams and card profiles")]
    Audio {
        #[arg(long, help = "Keep printing as they change")]
        follow: bool,
    },
    #[command(about = "Do what a click or scroll on the bar does")]
    Do {
        #[command(subcommand)]
        command: Command,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("bar", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let cx = app::start(
        "bar",
        env!("CARGO_PKG_VERSION"),
        cli.config.clone(),
        cli.json,
    )?;
    let code = match cli.command {
        None => show(&cx, cli.software),
        Some(Verb::Check { surface }) => check(&cx, surface, cli.software),
        Some(Verb::Still { file, width, scale }) => still(&cx, &file, width, scale),
        Some(Verb::Pages { name, file, scale }) => match name.zip(file) {
            Some((name, file)) => page_still(&cx, &name, &file, scale),
            None => list_pages(&cx),
        },
        Some(Verb::Network) => network_verb(&cx),
        Some(Verb::Bluetooth) => bluetooth_verb(&cx),
        Some(Verb::Devices) => devices_verb(&cx),
        Some(Verb::Panel { name, address }) => panel_verb(&cx, name, address),
        Some(Verb::Toggle { name }) => {
            runtime()?.block_on(remote::toggle(name))?;
            out("asked").map(|()| 0)
        }
        Some(Verb::Audio { follow }) => audio_verb(&cx, follow),
        Some(Verb::Do { command }) => act(&cx, command),
        Some(Verb::Config(verb)) => app::config(cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn runtime() -> Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("start the async runtime")
}

fn start_tray(runtime: &Runtime, hub: Arc<Hub>) -> Tray {
    let (send, receive) = tokio::sync::watch::channel(None);
    runtime.spawn(async move {
        match tray::connect().await {
            Ok(client) => {
                send.send_replace(Some(client.clone()));
                tray::watch(client, hub).await;
            }
            Err(e) => {
                log::warn!("{e:#}");
                hub.update(|s| s.tray = Reading::Failed(format!("{e:#}")));
            }
        }
    });
    receive
}

fn hardware(settings: &Settings) -> Hardware {
    Hardware::new(
        PathBuf::from("/sys"),
        PathBuf::from("/dev"),
        settings.osd.backlight.clone(),
    )
}

fn devices_verb(cx: &Session) -> Result<u8> {
    let devices = devices::read(&mut hardware(&cx.settings), true);
    let battery = Reading::of(runtime()?.block_on(power::read()));
    if cx.json {
        out_json(&serde_json::json!({ "devices": devices, "battery": battery }))?;
    } else {
        for line in describe_devices(&devices, &battery) {
            out(&line)?;
        }
    }
    Ok(u8::from(
        devices.failed() || matches!(battery, Reading::Failed(_)),
    ))
}

fn describe_devices(devices: &Devices, battery: &Reading<Option<power::Battery>>) -> Vec<String> {
    let mut all = brief("screens", &devices.screens, |s| {
        let mut lines: Vec<_> = s
            .found
            .iter()
            .map(|s| format!("{} {:?} {}% {}", s.id, s.via, s.percent, s.name))
            .collect();
        if lines.is_empty() {
            lines.push("none".into());
        }
        lines.extend(
            s.skipped
                .iter()
                .map(|s| format!("skipped {}: {}", s.name, s.why)),
        );
        lines
    });
    all.extend(brief("profiles", &devices.profiles, |p| {
        vec![match p {
            Some(p) => format!("{} of {}", p.active, p.offered.join(", ")),
            None => "none, power-profiles-daemon is not running".into(),
        }]
    }));
    all.extend(brief("battery", battery, |b| {
        vec![match b {
            Some(b) => format!("{}% {}", b.percent, b.flow.words()),
            None => "none".into(),
        }]
    }));
    all.extend(brief("actions", &devices.actions, |a| {
        vec![a.iter().map(|a| a.label()).collect::<Vec<_>>().join(", ")]
    }));
    all.extend(brief("players", &devices.players, |p| {
        if p.is_empty() {
            return vec!["none".into()];
        }
        p.iter()
            .map(|p| {
                let state = if p.playing { "playing" } else { "paused" };
                format!("{} {state} {:?} {:?}", p.id, p.title, p.artist)
            })
            .collect()
    }));
    all
}

fn read_all(runtime: &Runtime, cx: &Session) -> State {
    let settings = &cx.settings.bar;
    let desktop = match std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE") {
        Some(_) => Reading::of(desktop::read()),
        None => Reading::Failed("not running under Hyprland".into()),
    };
    let tray = runtime.block_on(async {
        match tray::connect().await {
            Ok(client) => {
                tokio::time::sleep(SETTLE).await;
                Reading::Ready(tray::items(&client))
            }
            Err(e) => Reading::Failed(format!("{e:#}")),
        }
    });
    let network = read_interfaces();
    State {
        demo: quick::DemoState::default(),
        desktop,
        tray,
        network: Reading::of(network),
        wifi: Reading::of(read_wifi()),
        wifi_pick: None,
        wifi_note: None,
        bluetooth: Reading::of(read_bluetooth()),
        bt_pick: None,
        bt_note: None,
        bt_prompt: None,
        devices: devices::read(&mut hardware(&cx.settings), true),
        audio: Reading::of(Server::new(CLIENT).read()),
        battery: Reading::of(runtime.block_on(power::read())),
        system: Reading::of(
            system::Sampler::new(PathBuf::from(&settings.fan_dir)).and_then(|mut s| s.read()),
        ),
        todo: Reading::of(todo::path(settings).and_then(|p| todo::read(&p))),
        notes: Reading::of(runtime.block_on(async {
            let bus = zbus::Connection::session().await?;
            notes::read(&bus).await
        })),
        open: None,
        asked: None,
        lit: None,
    }
}

fn read_interfaces() -> Result<net::Network> {
    let mut counters = net::Counters::default();
    net::read(&mut counters)?;
    std::thread::sleep(SETTLE);
    net::read(&mut counters)
}

fn read_wifi() -> Result<wifi::Radio> {
    let hub = Hub::default();
    wifi::refresh(&nm::Nm::new()?, &hub);
    match hub.snapshot().wifi {
        Reading::Ready(radio) => Ok(radio),
        Reading::Failed(why) => bail!(why),
        Reading::Waiting => bail!("nothing was read"),
    }
}

fn read_bluetooth() -> Result<bluetooth::Radio> {
    let hub = Hub::default();
    bluetooth::refresh(&bluez::Bluez::new(None)?, &hub);
    match hub.snapshot().bluetooth {
        Reading::Ready(radio) => Ok(radio),
        Reading::Failed(why) => bail!(why),
        Reading::Waiting => bail!("nothing was read"),
    }
}

fn bluetooth_verb(cx: &Session) -> Result<u8> {
    let read = Reading::of(read_bluetooth());
    if cx.json {
        out_json(&read)?;
    } else {
        for line in brief("bluetooth", &read, describe_bluetooth) {
            out(&line)?;
        }
    }
    Ok(u8::from(matches!(read, Reading::Failed(_))))
}

fn describe_bluetooth(radio: &bluetooth::Radio) -> Vec<String> {
    let mut lines = vec![format!(
        "{} adapters, {} devices",
        radio.adapters.len(),
        radio.devices.len()
    )];
    lines.extend(radio.adapters.iter().map(|a| {
        format!(
            "adapter {} {} {:?} {}",
            a.name,
            a.address,
            a.alias,
            if a.powered { "on" } else { "off" }
        )
    }));
    lines.extend(radio.devices.iter().map(|d| {
        format!(
            "device {} {} {:?}{}{}{}{}",
            d.adapter,
            d.address,
            d.label(),
            if d.paired { " paired" } else { "" },
            if d.trusted { " trusted" } else { "" },
            if d.connected { " connected" } else { "" },
            d.battery
                .map(|b| format!(" battery {b}%"))
                .unwrap_or_default(),
        )
    }));
    lines
}

fn network_verb(cx: &Session) -> Result<u8> {
    let state = State {
        network: Reading::of(read_interfaces()),
        wifi: Reading::of(read_wifi()),
        ..State::default()
    };
    if cx.json {
        out_json(&serde_json::json!({ "network": state.network, "wifi": state.wifi }))?;
    } else {
        for line in describe_network(&state) {
            out(&line)?;
        }
    }
    Ok(u8::from(
        matches!(state.network, Reading::Failed(_)) || matches!(state.wifi, Reading::Failed(_)),
    ))
}

fn describe_network(state: &State) -> Vec<String> {
    let mut all = brief("wifi", &state.wifi, |w| {
        let mut lines = vec![format!(
            "adapter {}, radio {}{}",
            if w.device { "found" } else { "none" },
            if w.enabled { "on" } else { "off" },
            if w.hardware_enabled {
                ""
            } else {
                ", off by a hardware switch"
            }
        )];
        lines.extend(w.networks.iter().map(|s| {
            format!(
                "{:?} {}%{}{}{}{}",
                s.ssid,
                s.strength,
                if s.secured { " secured" } else { " open" },
                if s.enterprise { " enterprise" } else { "" },
                if s.known { " saved" } else { "" },
                if s.active { " connected" } else { "" },
            )
        }));
        lines
    });
    all.extend(brief("network", &state.network, |n| {
        let mut lines = vec![format!(
            "default route {}",
            n.default.as_deref().unwrap_or("none")
        )];
        lines.extend(n.interfaces.iter().map(|i| {
            format!(
                "{} {:?} {} {:?} down {} up {}",
                i.name,
                i.kind,
                if i.up { "up" } else { "down" },
                i.addresses,
                panel::bytes_per_second(i.down_per_s),
                panel::bytes_per_second(i.up_per_s)
            )
        }));
        lines
    }));
    all
}

fn brief<T>(name: &str, reading: &Reading<T>, ready: impl Fn(&T) -> Vec<String>) -> Vec<String> {
    match reading {
        Reading::Waiting => vec![format!("{name}\twaiting")],
        Reading::Failed(why) => vec![format!("{name}\tfailed: {why}")],
        Reading::Ready(value) => ready(value)
            .into_iter()
            .map(|line| format!("{name}\t{line}"))
            .collect(),
    }
}

fn sound_lines(a: &Audio) -> Vec<String> {
    let mut lines = vec![format!("server {}", a.server)];
    for (kind, devices, default) in [
        ("sink", &a.sinks, &a.default_sink),
        ("source", &a.sources, &a.default_source),
    ] {
        lines.extend(devices.iter().map(|d| {
            format!(
                "{kind}:{} {}%{}{} ({})",
                d.name,
                d.percent,
                if d.muted { " muted" } else { "" },
                if &d.name == default { " default" } else { "" },
                d.description
            )
        }));
    }
    lines.extend(a.streams.iter().map(|s| {
        format!(
            "stream:{} {}%{} ({})",
            s.index,
            s.percent,
            if s.muted { " muted" } else { "" },
            s.name
        )
    }));
    for card in &a.cards {
        lines.push(format!("card {} ({})", card.name, card.description));
        lines.extend(card.profiles.iter().map(|p| {
            format!(
                "profile {} {}{}{} ({})",
                card.name,
                p.name,
                if p.name == card.active { " active" } else { "" },
                if p.available { "" } else { " unavailable" },
                p.description
            )
        }));
    }
    lines
}

fn audio_verb(cx: &Session, follow: bool) -> Result<u8> {
    let server = Server::new(CLIENT);
    let print = |audio: &Audio| -> Result<()> {
        if cx.json {
            return out_json(audio);
        }
        sound_lines(audio).iter().try_for_each(|line| out(line))
    };
    if !follow {
        print(&server.read()?)?;
        return Ok(0);
    }
    server.watch(&mut |next| {
        let printed = match next {
            Ok(audio) => print(&audio),
            Err(why) => out(&format!("failed: {why}")),
        };
        if let Err(e) = printed {
            log::info!("stop following the sound server: {e:#}");
            std::process::exit(0);
        }
    });
    Ok(0)
}

fn describe(state: &State) -> Vec<String> {
    let mut all = brief("desktop", &state.desktop, |d| {
        let mut lines: Vec<String> = d
            .monitors
            .iter()
            .map(|m| {
                format!(
                    "monitor {} shows {}{}",
                    m.name,
                    m.active,
                    if m.focused { ", focused" } else { "" }
                )
            })
            .collect();
        lines.extend(d.workspaces.iter().map(|w| {
            format!(
                "workspace {} on {} with {} windows",
                w.name, w.monitor, w.windows
            )
        }));
        lines.push(format!("title {:?}", d.title));
        lines
    });
    all.extend(brief("tray", &state.tray, |items| {
        let mut lines = vec![format!("{} items", items.len())];
        for i in items {
            let icon = match icons::resolve(&i.art, 20) {
                Ok(b) => format!("icon {}x{}", b.width, b.height),
                Err(e) => format!("{e:#}"),
            };
            lines.push(format!(
                "{} {:?}, {icon}, {} menu entries{}",
                i.address,
                i.title,
                i.menu.len(),
                if i.menu_only { ", menu only" } else { "" }
            ));
        }
        lines
    }));
    all.extend(describe_network(state));
    all.extend(brief("audio", &state.audio, sound_lines));
    all.extend(brief("bluetooth", &state.bluetooth, describe_bluetooth));
    all.extend(brief("battery", &state.battery, |b| {
        vec![match b {
            None => "none".into(),
            Some(b) => format!(
                "{}% {}{}",
                b.percent,
                b.flow.words(),
                b.remaining().map(|r| format!(", {r}")).unwrap_or_default()
            ),
        }]
    }));
    all.extend(brief("system", &state.system, |s| {
        vec![format!(
            "cpu {}% {:?} {}C, memory {}%, {} GPUs{}, fan control {}",
            s.cpu,
            s.cpu_sensor,
            s.cpu_temp.map_or("?".into(), |t| t.to_string()),
            s.memory_percent(),
            s.gpus.len(),
            s.gpus
                .iter()
                .map(|g| format!(
                    ", {} {}% {}C {} of {} bytes",
                    g.name,
                    g.busy,
                    g.temp.map_or("?".into(), |t| t.to_string()),
                    g.memory_used,
                    g.memory_total
                ))
                .collect::<String>(),
            s.fans.as_ref().map_or("absent", |f| f.profile.as_str())
        )]
    }));
    all.extend(brief("todo", &state.todo, |items| {
        vec![format!(
            "{} tasks, {} left",
            items.len(),
            items.iter().filter(|i| !i.done).count()
        )]
    }));
    all.extend(brief("notifications", &state.notes, |n| {
        vec![format!(
            "{} in history, paused {}",
            n.history.len(),
            n.paused
        )]
    }));
    all
}

fn failed(state: &State) -> bool {
    let under_hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    under_hyprland && matches!(state.desktop, Reading::Failed(_))
        || matches!(state.tray, Reading::Failed(_))
        || matches!(state.network, Reading::Failed(_))
        || matches!(state.audio, Reading::Failed(_))
        || matches!(state.battery, Reading::Failed(_))
        || matches!(state.system, Reading::Failed(_))
        || matches!(state.todo, Reading::Failed(_))
}

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let runtime = runtime()?;
    let state = read_all(&runtime, cx);
    let clock = clock_text(&cx.settings.bar.clock, &jiff::Zoned::now());
    let p = &cx.paths;
    if cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": cx.store.seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": cx.settings,
            "clock": clock,
            "items": state,
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        for line in describe(&state)
            .into_iter()
            .chain(gauge_lines(&state, &cx.settings.bar))
        {
            out(&line)?;
        }
        out(&format!("clock\t{clock}"))?;
    }
    if surface {
        let report = layer_run::probe(
            layer(cx.settings.bar.height),
            Options {
                software,
                ..Options::default()
            },
        )?;
        out(&format!("outputs\t{:?}", report.outputs))?;
        for s in report.surfaces {
            out(&format!("surface\t{s:?}"))?;
        }
    }
    Ok(if cx.store.seed_error.is_some() || failed(&state) {
        app::FAILED
    } else {
        0
    })
}

fn gauge_lines(state: &State, settings: &BarSettings) -> Vec<String> {
    let Some(system) = state.system.ready() else {
        return Vec::new();
    };
    gauge::gpus(system, settings)
        .into_iter()
        .map(|(_, g)| g)
        .chain(gauge::cpu(system, settings))
        .chain(gauge::ram(system, settings))
        .map(|g| format!("gauge\t{}", g.words()))
        .collect()
}

fn still(cx: &Session, file: &Path, width: u32, scale: f32) -> Result<u8> {
    anyhow::ensure!(
        scale.is_finite() && scale > 0.0,
        "--scale must be more than 0"
    );
    let runtime = runtime()?;
    let settings = cx.settings.bar.clone();
    let state = read_all(&runtime, cx);
    let output = state
        .desktop
        .ready()
        .and_then(|d| d.monitors.iter().find(|m| m.focused))
        .map(|m| m.name.clone())
        .unwrap_or_default();
    for line in gauge_lines(&state, &settings) {
        out(&line)?;
    }
    let mut strip = Strip::new(
        theme::pointer_look(&cx.settings.theme_text()?)?,
        output,
        Hub::new(state),
        Runner::to(std::sync::mpsc::channel().0),
        settings.clone(),
        Box::new(|_| {}),
    );
    let canvas = settings.height.max(BAR_SCRIM_DP);
    still::write(&mut strip, file, (width, settings.height), canvas, scale)?;
    out(&format!("wrote\t{}", file.display()))?;
    Ok(0)
}

fn list_pages(cx: &Session) -> Result<u8> {
    let pages = quick::PAGES.iter().map(|p| (p.name(), p.title()));
    if cx.json {
        let pages: Vec<_> = pages
            .map(|(name, title)| serde_json::json!({ "name": name, "title": title }))
            .collect();
        out_json(&pages)?;
    } else {
        for (name, title) in pages {
            out(&format!("{name}\t{title}"))?;
        }
    }
    Ok(0)
}

fn page_still(cx: &Session, name: &str, file: &Path, scale: f32) -> Result<u8> {
    let page = quick::PAGES
        .iter()
        .position(|p| p.name() == name)
        .with_context(|| format!("no page named {name:?}, see `bar pages`"))?;
    anyhow::ensure!(scale > 0.0, "--scale must be above 0");
    let settings = cx.settings.bar.clone();
    let look = theme::menu_look(&cx.settings.theme_text()?)?;
    let state = read_all(&runtime()?, cx);
    let hub = Hub::new(state);
    let today = jiff::Zoned::now().date();
    let view = View {
        page,
        ..View::default()
    };
    let shown = panel::lines(&Kind::Quick, &hub.snapshot(), &settings, today, view);
    let (width, height) = popup::size_of(&look, &Kind::Quick, &shown, &settings);
    let popup = Popup::new(
        look,
        Kind::Quick,
        hub,
        Runner::to(std::sync::mpsc::channel().0),
        settings.clone(),
        today,
    )
    .page(page)
    .pointer_first()
    .zoomed(settings.quick_zoom);
    let bleed = theme::bleed(&look.theme);
    let size = (
        width + (bleed.left + bleed.right) as u32,
        height + (bleed.top + bleed.bottom) as u32,
    );
    let mut placed = Placed::new(popup, Place::Inset(bleed), &look.theme);
    still::write(&mut placed, file, size, size.1, scale)?;
    out(&format!("{name}\t{width}x{height}\t{}", file.display()))?;
    Ok(0)
}

fn panel_verb(cx: &Session, name: PanelName, address: Option<String>) -> Result<u8> {
    let runtime = runtime()?;
    let state = read_all(&runtime, cx);
    let lines = panel::lines(
        &name.kind(address)?,
        &state,
        &cx.settings.bar,
        jiff::Zoned::now().date(),
        View::default(),
    );
    for line in lines {
        let text = match line {
            Line::Tiles(tiles) => tiles
                .iter()
                .map(|t| {
                    format!(
                        "tile\t{}\t{}\t{}\t{} samples",
                        t.name,
                        t.value,
                        t.sub,
                        t.history.len()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Line::Segments { options, selected } => options
                .iter()
                .enumerate()
                .map(|(i, (label, act))| {
                    let marked = if selected == Some(i) { "marked" } else { "" };
                    format!("segment\t{label}\t{marked}\t{act:?}")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Line::Graph { values, .. } => format!(
                "graph\t{} samples, last {}",
                values.len(),
                values.last().copied().unwrap_or_default()
            ),
            Line::Field(hint) => format!("field\t{hint}"),
            Line::Task { at, text, done } => format!("task\t{at}\t{done}\t{text}"),
            Line::Heading(t) => format!("heading\t{t}"),
            Line::Note(t) => format!("note\t{t}"),
            Line::Month(t) => format!("month\t{t}"),
            Line::Weekdays => "weekdays".into(),
            Line::Today(t) => format!("today\t{t}"),
            Line::Rule => "rule".into(),
            Line::Week { days, today } => format!(
                "week\t{}{}",
                days.join(" "),
                today
                    .map(|d| format!("\ttoday {}", days[d]))
                    .unwrap_or_default()
            ),
            Line::Level {
                target,
                percent,
                muted,
                ..
            } => format!("level\t{target:?} {percent}% muted {muted}"),
            Line::Toggle { label, on, .. } => format!("toggle\t{label}\t{on}"),
            Line::Slider {
                label, value, max, ..
            } => format!("slider\t{label}\t{value} of {max}"),
            Line::Password { hint, .. } => format!("password\t{hint}"),
            Line::Entry(e) => format!(
                "entry\t{}\t{}\t{}\t{:?}",
                e.label,
                e.detail,
                if e.marked { "marked" } else { "" },
                e.act
            ),
        };
        out(&text)?;
    }
    Ok(0)
}

fn act(cx: &Session, command: Command) -> Result<u8> {
    let runtime = runtime()?;
    let needs_tray = matches!(
        command,
        Command::TrayChoose { .. } | Command::TrayOpen { .. }
    );
    let tray = match needs_tray {
        true => {
            let tray = start_tray(&runtime, Hub::new(State::default()));
            std::thread::sleep(SETTLE);
            tray
        }
        false => tokio::sync::watch::channel(None).1,
    };
    command::run(&command, &cx.settings.bar, runtime.handle(), &tray)?;
    log::info!("ran {}", command.summary());
    out("done")?;
    Ok(0)
}

fn announce(hub: &Arc<Hub>) {
    let seen = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let weak = Arc::downgrade(hub);
    hub.watch(Arc::new(move || {
        let Some(hub) = weak.upgrade() else { return };
        let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
        for (name, line) in hub.snapshot().log_lines() {
            if let Some(line) = line
                && seen.insert(name)
            {
                log::info!("first {name} reading: {line}");
            }
        }
    }));
}

fn show(cx: &Session, software: bool) -> Result<u8> {
    let settings = cx.settings.bar.clone();
    let look = theme::pointer_look(&cx.settings.theme_text()?)?;
    let menus = theme::menu_look(&cx.settings.theme_text()?)?;
    let runtime = runtime()?;
    let hub = Hub::new(State::default());
    announce(&hub);
    runtime.spawn(desktop::watch(hub.clone()));
    runtime.spawn(power::watch(hub.clone()));
    runtime.spawn(notes::watch(hub.clone()));
    match todo::path(&settings) {
        Ok(path) => {
            let todo_hub = hub.clone();
            std::thread::spawn(move || todo::watch(todo_hub, path));
        }
        Err(e) => {
            hub.update(|s| s.todo = Reading::Failed(format!("{e:#}")));
        }
    }
    let (system_hub, fans) = (hub.clone(), PathBuf::from(&settings.fan_dir));
    std::thread::spawn(move || system::watch(system_hub, fans));
    let _remote = runtime
        .block_on(remote::serve(hub.clone()))
        .inspect_err(|e| log::warn!("bar toggle will not reach this bar: {e:#}"))
        .ok();
    let tray = start_tray(&runtime, hub.clone());
    let audio_hub = hub.clone();
    std::thread::spawn(move || {
        Server::new(CLIENT).watch(&mut |next| {
            audio_hub.update(|s| {
                s.audio = match next {
                    Ok(audio) => Reading::Ready(audio),
                    Err(why) => Reading::Failed(why),
                }
            });
        });
    });
    let net_hub = hub.clone();
    std::thread::spawn(move || net::watch(net_hub));
    let (wifi_hub, asks) = (hub.clone(), hub.wifi.listen());
    let (device_hub, device_asks) = (hub.clone(), hub.devices.listen());
    let found = hardware(&cx.settings);
    std::thread::spawn(move || devices::watch(found, device_hub, device_asks));
    std::thread::spawn(move || wifi::watch(wifi_hub, asks));
    let (bt_hub, asks) = (hub.clone(), hub.bluetooth.listen());
    std::thread::spawn(move || bluetooth::watch(bt_hub, asks));
    let runner = Runner::start(settings.clone(), runtime.handle().clone(), tray);
    let warm = Warm::default();
    app::or_software(software, |software| {
        let made = Rc::new(std::cell::Cell::new(false));
        let seen = made.clone();
        let popups = Rc::new(RefCell::new(Popups::new(
            menus,
            hub.clone(),
            runner.clone(),
            settings.clone(),
            software,
            warm.clone(),
        )));
        let (hub, runner, settings) = (hub.clone(), runner.clone(), settings.clone());
        let options = Options {
            title: "bar".into(),
            software,
            ..Options::default()
        };
        let done = layer_run::run(layer(settings.height), options, move |output| {
            seen.set(true);
            let popups = popups.clone();
            let mut strip = Strip::new(
                look,
                output.map(|o| o.name.clone()).unwrap_or_default(),
                hub.clone(),
                runner.clone(),
                settings.clone(),
                Box::new(move |request| popups.borrow_mut().toggle(request)),
            );
            if let Some((_, height)) = output.and_then(|o| o.logical) {
                strip.room_below(height.saturating_sub(settings.height));
            }
            strip
        });
        (done, made.get())
    })?;
    Ok(0)
}
