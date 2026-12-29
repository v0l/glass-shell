use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use glass_bench::Theme;
use glass_bench::layer_run::{
    self, Anchor, KeyboardInteractivity, Layer, LayerOptions, Margins, Options, Warm,
};
use glass_shell::app::{self, ConfigVerb, Session, config, out, out_json};
use glass_shell::config::NotificationSettings;
use glass_shell::logging::REVISION;
use glass_shell::popup::{self, Place, Placed};
use glass_shell::theme::{self, EDGE_GAP};
use notifications::bus::{self, CONTROL, NAME, PATH};
use notifications::center::{DEFAULT_ACTION, Entry, Rules};
use notifications::hub::{Hub, Status};
use notifications::view::{Sizer, View};
use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};

const NOTHING: u8 = 1;

#[derive(Parser)]
#[command(
    version,
    about = "Notification daemon for glass-shell. With no command it runs the daemon"
)]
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
    #[command(about = "List the open notifications")]
    List,
    #[command(about = "List the closed notifications, newest first")]
    History,
    #[command(about = "Close a notification, or all of them")]
    Dismiss {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        id: Option<u32>,
        #[arg(long)]
        all: bool,
    },
    #[command(about = "Take an action of an open notification")]
    Action {
        id: u32,
        #[arg(default_value = DEFAULT_ACTION)]
        key: String,
    },
    #[command(about = "Remove one entry from the history, or all of it")]
    Forget {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        id: Option<u32>,
        #[arg(long)]
        all: bool,
    },
    #[command(about = "Hold popups back, critical ones still show")]
    Pause,
    #[command(about = "Show popups again")]
    Resume,
    #[command(about = "Show paths, settings and which daemon answers")]
    Check {
        #[arg(long, help = "Also map a blank overlay for a second and report it")]
        surface: bool,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("notifications", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let log_name = match cli.command {
        None => "notifications",
        Some(_) => "notifications-cli",
    };
    let cx = app::start(
        log_name,
        env!("CARGO_PKG_VERSION"),
        cli.config.clone(),
        cli.json,
    )?;
    let code = match cli.command {
        None => daemon(&cx, cli.software),
        Some(Verb::List) => entries(&cx, "List"),
        Some(Verb::History) => entries(&cx, "History"),
        Some(Verb::Dismiss { id: Some(id), .. }) => done(client()?.call("Dismiss", &(id,))?, id),
        Some(Verb::Dismiss { .. }) => {
            let count: u32 = client()?.call("DismissAll", &())?;
            out(&format!("dismissed {count}"))?;
            Ok(0)
        }
        Some(Verb::Action { id, key }) => done(client()?.call("Invoke", &(id, key))?, id),
        Some(Verb::Forget { id: Some(id), .. }) => done(client()?.call("Forget", &(id,))?, id),
        Some(Verb::Forget { .. }) => {
            client()?.call::<_, _, ()>("ClearHistory", &())?;
            Ok(0)
        }
        Some(Verb::Pause) => pause(true),
        Some(Verb::Resume) => pause(false),
        Some(Verb::Check { surface }) => check(&cx, surface, cli.software),
        Some(Verb::Config(verb)) => config(cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn owned(connection: &Connection) -> Result<bool> {
    let bus = DBusProxy::new(connection)?;
    Ok(bus.name_has_owner(NAME.try_into()?)?)
}

fn client() -> Result<Proxy<'static>> {
    let connection = Connection::session().context("connect to the session bus")?;
    if !owned(&connection)? {
        bail!("no notification daemon is running, start `notifications`");
    }
    Ok(Proxy::new(&connection, NAME, PATH, CONTROL)?)
}

fn done(found: bool, id: u32) -> Result<u8> {
    if !found {
        eprintln!("notifications: nothing to do for {id}, no such notification or action");
    }
    Ok(if found { 0 } else { NOTHING })
}

fn pause(paused: bool) -> Result<u8> {
    client()?.call::<_, _, ()>("SetPaused", &(paused,))?;
    Ok(0)
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\t'], " ")
}

fn entries(cx: &Session, method: &str) -> Result<u8> {
    let text: String = client()?.call(method, &())?;
    let entries: Vec<Entry> = serde_json::from_str(&text).context("read the daemon's answer")?;
    if cx.json {
        out_json(&entries)?;
        return Ok(0);
    }
    let zone = jiff::tz::TimeZone::system();
    for e in entries {
        let at = jiff::Timestamp::from_second(e.received)?.to_zoned(zone.clone());
        let actions: Vec<_> = e.note.actions.iter().map(|a| a.key.as_str()).collect();
        out(&format!(
            "{}\t{}\t{:?}\t{}\t{}\t{}\t{}",
            e.id,
            at.strftime("%H:%M:%S"),
            e.note.urgency,
            one_line(&e.note.app),
            one_line(&e.note.summary),
            one_line(&e.note.body),
            actions.join(",")
        ))?;
    }
    Ok(0)
}

fn daemon_status() -> Result<Option<(String, String, Option<Status>)>> {
    let connection = Connection::session().context("connect to the session bus")?;
    if !owned(&connection)? {
        return Ok(None);
    }
    let server = Proxy::new(&connection, NAME, PATH, NAME)?;
    let (name, _, version, _): (String, String, String, String) =
        server.call("GetServerInformation", &())?;
    let control = Proxy::new(&connection, NAME, PATH, CONTROL)?;
    let status = control
        .call::<_, _, String>("Status", &())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    Ok(Some((name, version, status)))
}

fn layer(width: u32, height: u32) -> LayerOptions {
    LayerOptions {
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM | Anchor::RIGHT,
        size: (width, height),
        margins: Margins {
            bottom: EDGE_GAP,
            right: EDGE_GAP,
            ..Margins::default()
        },
        keyboard: KeyboardInteractivity::None,
        ..LayerOptions::default()
    }
}

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let daemon = daemon_status();
    let p = &cx.paths;
    let (running, problem) = match &daemon {
        Ok(found) => (found.as_ref(), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    if cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": cx.store.seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": cx.settings,
            "bus_error": problem,
            "daemon": running.map(|(name, version, status)| serde_json::json!({
                "name": name,
                "version": version,
                "status": status,
            })),
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        out(&format!("settings\t{:?}", cx.settings.notifications))?;
        match running {
            Some((name, version, Some(s))) => out(&format!(
                "daemon\t{name} {version}, paused {}, open {}, held {}, history {}",
                s.paused, s.open, s.held, s.history
            ))?,
            Some((name, version, None)) => out(&format!(
                "daemon\t{name} {version}, not this one, stop it first"
            ))?,
            None => out(&format!(
                "daemon\t{}",
                problem.as_deref().unwrap_or("none running")
            ))?,
        }
    }
    if surface {
        let report = layer_run::probe(
            layer(cx.settings.notifications.width, 1),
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
    Ok(if cx.store.seed_error.is_some() || problem.is_some() {
        app::FAILED
    } else {
        0
    })
}

fn rules(s: &NotificationSettings) -> Rules {
    let timeout = |seconds: u32| (seconds > 0).then(|| Duration::from_secs(seconds.into()));
    Rules {
        low: timeout(s.timeout_low),
        normal: timeout(s.timeout_normal),
        critical: timeout(s.timeout_critical),
        history: s.history as usize,
    }
}

fn daemon(cx: &Session, software: bool) -> Result<u8> {
    let settings = &cx.settings.notifications;
    let look = theme::look(&cx.settings.theme_text()?)?;
    let (send, signals) = mpsc::channel();
    let hub = Arc::new(Hub::new(rules(settings), send));
    let connection = bus::serve(hub.clone())?;
    log::info!("serving {NAME}");
    let sender = connection.clone();
    std::thread::spawn(move || {
        if let Err(e) = bus::emit(&sender, signals) {
            log::error!("signals stopped: {e:#}");
        }
    });
    let timers = hub.clone();
    std::thread::spawn(move || timers.run_timers());
    let sizer = Rc::new(RefCell::new(Sizer::new(
        look,
        settings.width,
        settings.max_shown as usize,
    )));
    popups(&hub, &sizer, software, look.theme)
}

fn room(software: bool, warm: &Warm) -> Option<u32> {
    let options = Options {
        software,
        max_seconds: Some(0.0),
        ..Options::default()
    };
    match layer_run::probe_warm(layer(1, 1), options, warm) {
        Ok(report) => report
            .outputs
            .iter()
            .filter_map(|o| o.logical)
            .map(|(_, h)| h)
            .min(),
        Err(e) => {
            log::warn!("read the outputs: {e:#}");
            None
        }
    }
}

fn room_below(bleed: Margins) -> u32 {
    2 * EDGE_GAP.unsigned_abs() + bleed.bottom.unsigned_abs()
}

fn popups(hub: &Arc<Hub>, sizer: &Rc<RefCell<Sizer>>, software: bool, theme: Theme) -> ! {
    let warm = Warm::default();
    let bleed = theme::bleed(&theme);
    let place = Place::Inset(bleed);
    let mut software = software;
    let mut failed_at = None;
    loop {
        hub.wait_visible(failed_at.take());
        let limit = room(software, &warm).map(|h| h.saturating_sub(room_below(bleed)));
        let visible = hub.visible();
        let width = sizer.borrow().width;
        let fit = sizer.borrow_mut().fit(&visible, limit);
        if visible.is_empty() {
            continue;
        }
        let generation = hub.generation();
        let shown = app::or_software(software, |attempt| {
            let made = Rc::new(Cell::new(false));
            let (seen, hub, sizer) = (made.clone(), hub.clone(), sizer.clone());
            let options = Options {
                title: "notifications".into(),
                software: attempt,
                ..Options::default()
            };
            let done = popup::surface(
                place.layer(layer(width, fit.height)),
                options,
                &warm,
                move |_| {
                    seen.set(true);
                    let view = View::new(hub.clone(), sizer.clone(), limit, fit.height);
                    Placed::new(view, place, &theme)
                },
            );
            if done.is_ok() {
                software = attempt;
            }
            (done, made.get())
        });
        match shown {
            Ok(finished) => {
                log::info!(
                    "popup opened at {} px closed, room for {limit:?} px, {} surfaces",
                    fit.height,
                    finished.report.surfaces.len()
                );
                if !finished.apps.iter().any(|a| a.app.stale()) {
                    log::warn!("the compositor closed the popup, waiting for a change");
                    failed_at = Some(generation);
                }
            }
            Err(e) => {
                log::error!("popup: {e:#}");
                failed_at = Some(generation);
            }
        }
    }
}
