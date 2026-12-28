use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bar::command::{self, Command, Runner, Tray};
use bar::panel::{self, Kind, Line};
use bar::popup::Popups;
use bar::state::{Hub, Reading, State};
use bar::strip::{Strip, clock_text};
use bar::{CLIENT, desktop, icons, net, power, tray};
use clap::{Parser, Subcommand, ValueEnum};
use glass_bench::layer_run::{self, Anchor, LayerOptions, Options, Target, Warm, Zone};
use glass_shell::anchor;
use glass_shell::app::{self, ConfigVerb, Session, out, out_json};
use glass_shell::audio;
use glass_shell::logging::REVISION;
use glass_shell::popup;
use glass_shell::theme;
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
    #[command(about = "Print the lines a panel shows")]
    Panel {
        name: PanelName,
        #[arg(help = "Tray address, for the menu panel")]
        address: Option<String>,
    },
    #[command(about = "Do what a click or scroll on the bar does")]
    Do {
        #[command(subcommand)]
        command: Command,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

#[derive(Clone, Copy, ValueEnum)]
enum PanelName {
    Calendar,
    Volume,
    Network,
    Menu,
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
        Some(Verb::Panel { name, address }) => panel_verb(&cx, name, address),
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

fn read_all(runtime: &Runtime) -> State {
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
    let mut counters = net::Counters::default();
    let network = net::read(&mut counters).and_then(|_| {
        std::thread::sleep(SETTLE);
        net::read(&mut counters)
    });
    State {
        desktop,
        tray,
        network: Reading::of(network),
        audio: Reading::of(audio::read(CLIENT)),
        battery: Reading::of(runtime.block_on(power::read())),
        open: None,
    }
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
    all.extend(brief("audio", &state.audio, |a| {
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
        lines
    }));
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
    all
}

fn failed(state: &State) -> bool {
    let under_hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    under_hyprland && matches!(state.desktop, Reading::Failed(_))
        || matches!(state.tray, Reading::Failed(_))
        || matches!(state.network, Reading::Failed(_))
        || matches!(state.audio, Reading::Failed(_))
        || matches!(state.battery, Reading::Failed(_))
}

fn layer(height: u32) -> LayerOptions {
    LayerOptions {
        anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
        size: (0, height),
        zone: Zone::Own,
        target: Target::Each,
        ..LayerOptions::default()
    }
}

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let runtime = runtime()?;
    let state = read_all(&runtime);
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
        for line in describe(&state) {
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

fn panel_verb(cx: &Session, name: PanelName, address: Option<String>) -> Result<u8> {
    let kind = match name {
        PanelName::Calendar => Kind::Calendar,
        PanelName::Volume => Kind::Volume,
        PanelName::Network => Kind::Network,
        PanelName::Menu => Kind::Menu(address.context("the menu panel needs a tray address")?),
    };
    let state = read_all(&runtime()?);
    let lines = panel::lines(
        &kind,
        &state,
        &cx.settings.bar,
        jiff::Zoned::now().date(),
        0,
    );
    for line in lines {
        let text = match line {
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
    let tray = start_tray(&runtime, hub.clone());
    let audio_hub = hub.clone();
    std::thread::spawn(move || {
        audio::watch(CLIENT, |next| {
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
    let runner = Runner::start(settings.clone(), runtime.handle().clone(), tray);
    let warm = Warm::default();
    let anchor = anchor::path();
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
        let anchor = anchor.clone();
        let done = popup::surface(layer(settings.height), options, &warm, move |output| {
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
            strip.anchor_at(anchor.clone());
            strip
        });
        (done, made.get())
    })?;
    Ok(0)
}
