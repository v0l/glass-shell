use std::cell::Cell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand, ValueEnum};
use glass_shell::app::{self, ConfigVerb, Session, out, out_json};
use glass_shell::audio::{Backend, Server};
use glass_shell::backlight::{self, Plan};
use glass_shell::bar;
use glass_shell::logging::REVISION;
use glass_shell::popup::{self, Place, Placed};
use glass_shell::theme;
use glasswork::Theme;
use glasswork::layer_run::{self, Anchor, Layer, LayerOptions, Margins, Options, Warm};
use osd::card::{Overlay, surface_size, words};
use osd::hub::Hub;
use osd::state::{self, Card, Tracker};

const NAME: &str = "osd";
const CLIENT: &std::ffi::CStr = c"glass-shell osd";
static LIGHT: Mutex<()> = Mutex::new(());

#[derive(Parser)]
#[command(
    version,
    about = "Volume, microphone and brightness overlay for glass-shell. With no command it runs until killed"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(long, global = true, help = "Draw on the software Vulkan adapter")]
    software: bool,
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        default_value = "/sys",
        help = "Where the backlight class is read from"
    )]
    sysfs: PathBuf,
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

#[derive(Clone, Copy, ValueEnum)]
enum Which {
    Volume,
    Microphone,
    Brightness,
}

#[derive(Subcommand)]
enum Verb {
    #[command(about = "Print the sink, microphone and backlight as read now")]
    Read,
    #[command(about = "Print each change that would show a card, without drawing")]
    Watch {
        #[arg(long, help = "Stop after this many changes")]
        count: Option<usize>,
        #[arg(long, help = "Stop after this long")]
        seconds: Option<u64>,
    },
    #[command(about = "Show one card with the current reading")]
    Show { which: Which },
    #[command(about = "Show paths, settings and readings")]
    Check {
        #[arg(long, help = "Also map a blank overlay for a second and report it")]
        surface: bool,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

struct Run {
    cx: Session,
    sysfs: PathBuf,
    software: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    app::exit(NAME, run(cli))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let cx = app::start(NAME, env!("CARGO_PKG_VERSION"), cli.config, cli.json)?;
    let run = Run {
        cx,
        sysfs: cli.sysfs,
        software: cli.software,
    };
    let code = match cli.command {
        None => daemon(&run),
        Some(Verb::Read) => read(&run),
        Some(Verb::Watch { count, seconds }) => watch(&run, count, seconds),
        Some(Verb::Show { which }) => show(&run, which),
        Some(Verb::Check { surface }) => check(&run, surface),
        Some(Verb::Config(verb)) => app::config(run.cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn log_plan(plan: &Plan) {
    match &plan.chosen {
        Some(d) => log::info!(
            "backlight {} ({:?}) {}/{}",
            d.name,
            d.kind,
            d.brightness,
            d.max
        ),
        None => log::info!("no backlight to follow"),
    }
    for r in &plan.rejected {
        log::info!("rejected backlight {}: {}", r.name, r.why);
    }
}

fn changes(run: &Run) -> Result<Receiver<Card>> {
    let (send, receive) = mpsc::channel();
    let sound = send.clone();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            let mut tracker = Tracker::default();
            let mut connected = false;
            Server::new(CLIENT).watch(&mut |read| {
                let audio = read.ok();
                if let Some(a) = &audio
                    && !connected
                {
                    log::info!(
                        "sound server {}: {:?}, {:?}",
                        a.server,
                        state::volume(a),
                        state::microphone(a)
                    );
                }
                connected = audio.is_some();
                for card in tracker.audio(audio.as_ref()) {
                    let _ = sound.send(card);
                }
            });
        })
        .context("start the audio thread")?;
    let (sysfs, wanted) = (run.sysfs.clone(), run.cx.settings.osd.backlight.clone());
    std::thread::Builder::new()
        .name("backlight".into())
        .spawn(move || {
            let mut tracker = Tracker::default();
            let mut chosen = None;
            let followed = backlight::follow(&sysfs, &wanted, |plan| {
                let name = plan.chosen.as_ref().map(|d| d.name.clone());
                if chosen.as_ref() != Some(&name) {
                    log_plan(&plan);
                    chosen = Some(name);
                }
                if let Some(card) = tracker.backlight(plan.chosen.as_ref()) {
                    let _ = send.send(card);
                }
            });
            if let Err(e) = followed {
                log::error!("brightness changes are not followed: {e:#}");
            }
        })
        .context("start the backlight thread")?;
    Ok(receive)
}

fn timeout(run: &Run) -> Duration {
    Duration::from_millis(u64::from(run.cx.settings.osd.timeout_ms))
}

fn place(run: &Run) -> Result<(Place, Theme)> {
    let theme = theme::theme(&run.cx.settings.theme_text()?)?;
    Ok((Place::Inset(theme::bleed(&theme)), theme))
}

fn layer(run: &Run) -> Result<LayerOptions> {
    let (place, _) = place(run)?;
    let length = run.cx.settings.osd.width;
    let gap = i32::try_from(run.cx.settings.osd.margin).unwrap_or(i32::MAX);
    Ok(place.layer(LayerOptions {
        layer: Layer::Overlay,
        anchor: Anchor::RIGHT,
        size: surface_size(length),
        margins: Margins {
            right: gap,
            ..Margins::default()
        },
        ..LayerOptions::default()
    }))
}

fn surface(run: &Run, hub: &Arc<Hub>, warm: &Warm) -> Result<()> {
    let (place, theme) = place(run)?;
    let options = layer(run)?;
    let done = app::or_software(run.software, |software| {
        let made = Rc::new(Cell::new(false));
        let (seen, hub) = (made.clone(), hub.clone());
        let how = Options {
            title: NAME.into(),
            software,
            ..Options::default()
        };
        let done = popup::surface(options.clone(), how, warm, move |_| {
            seen.set(true);
            Placed::new(Overlay::new(hub.clone(), theme), place, &theme)
        });
        (done, made.get())
    });
    hub.set_wake(None);
    done.map(|_| ())
}

fn daemon(run: &Run) -> Result<u8> {
    let hub = Arc::new(Hub::default());
    let cards = changes(run)?;
    let (post, timeout) = (hub.clone(), timeout(run));
    std::thread::Builder::new()
        .name("cards".into())
        .spawn(move || {
            for card in cards {
                log::info!("changed {card:?}");
                let lasts = lit_for(&card, timeout);
                post.post(card, timeout);
                light(lasts);
            }
        })
        .context("start the card thread")?;
    let warm = Warm::default();
    loop {
        hub.wait();
        if let Err(e) = surface(run, &hub, &warm) {
            log::error!("the overlay could not be shown: {e:#}");
            hub.dismiss();
        }
        darken(&hub);
    }
}

fn lit_for(card: &Card, timeout: Duration) -> Duration {
    match card {
        Card::Volume { .. } => timeout,
        _ => Duration::ZERO,
    }
}

fn light(lasts: Duration) {
    let _order = LIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    send_light(lasts);
}

fn darken(hub: &Hub) {
    let _order = LIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    if hub.live(Instant::now()).is_none() {
        send_light(Duration::ZERO);
    }
}

fn send_light(lasts: Duration) {
    if let Err(e) = bar::light("volume", lasts) {
        log::warn!("the bar's volume item was not lit: {e}");
    }
}

fn line(card: &Card) -> String {
    let (name, value) = words(card);
    format!("{name}\t{value}\t{}", card.device())
}

fn watch(run: &Run, count: Option<usize>, seconds: Option<u64>) -> Result<u8> {
    let cards = changes(run)?;
    let end = seconds.map(|s| Instant::now() + Duration::from_secs(s));
    let mut seen = 0;
    while count.is_none_or(|c| seen < c) {
        let card = match end {
            Some(end) => cards.recv_timeout(end.saturating_duration_since(Instant::now())),
            None => cards.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let card = match card {
            Ok(card) => card,
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => return Err(anyhow!("nothing left to watch")),
        };
        seen += 1;
        log::info!("changed {card:?}");
        if run.cx.json {
            out(&serde_json::to_string(&card)?)?;
        } else {
            out(&line(&card))?;
        }
    }
    log::info!("{seen} changes");
    Ok(0)
}

struct Readings {
    cards: Vec<Card>,
    sound_error: Option<String>,
    backlight: Plan,
}

fn readings(run: &Run) -> Result<Readings> {
    let backlight = backlight::plan(&run.sysfs, &run.cx.settings.osd.backlight)?;
    log_plan(&backlight);
    let mut cards = Vec::new();
    let sound_error = match Server::new(CLIENT).read() {
        Ok(a) => {
            cards.extend(state::volume(&a));
            cards.extend(state::microphone(&a));
            None
        }
        Err(e) => {
            log::warn!("audio: {e:#}");
            Some(format!("{e:#}"))
        }
    };
    cards.extend(backlight.chosen.as_ref().map(state::brightness));
    log::info!("read {cards:?}");
    Ok(Readings {
        cards,
        sound_error,
        backlight,
    })
}

fn print(found: &Readings) -> Result<()> {
    for card in &found.cards {
        out(&line(card))?;
    }
    if let Some(why) = &found.sound_error {
        out(&format!("sound error\t{why}"))?;
    }
    if let Some(d) = &found.backlight.chosen {
        out(&format!(
            "backlight\t{}\t{:?}\t{}/{}",
            d.name, d.kind, d.brightness, d.max
        ))?;
    } else {
        out("backlight\tnone")?;
    }
    for r in &found.backlight.rejected {
        out(&format!("rejected backlight\t{}\t{}", r.name, r.why))?;
    }
    Ok(())
}

fn json(found: &Readings) -> serde_json::Value {
    serde_json::json!({
        "cards": found.cards,
        "sound_error": found.sound_error,
        "backlight": found.backlight,
    })
}

fn failed_if(bad: bool) -> u8 {
    if bad { app::FAILED } else { 0 }
}

fn read(run: &Run) -> Result<u8> {
    let found = readings(run)?;
    if run.cx.json {
        out_json(&json(&found))?;
    } else {
        print(&found)?;
    }
    Ok(failed_if(found.sound_error.is_some()))
}

fn show(run: &Run, which: Which) -> Result<u8> {
    let card = readings(run)?
        .cards
        .into_iter()
        .find(|c| {
            matches!(
                (which, c),
                (Which::Volume, Card::Volume { .. })
                    | (Which::Microphone, Card::Microphone { .. })
                    | (Which::Brightness, Card::Brightness { .. })
            )
        })
        .context("nothing to show, see `osd read`")?;
    out(&line(&card))?;
    let hub = Arc::new(Hub::default());
    let lasts = lit_for(&card, timeout(run));
    hub.post(card, timeout(run));
    light(lasts);
    surface(run, &hub, &Warm::default())?;
    darken(&hub);
    Ok(0)
}

fn check(run: &Run, probe: bool) -> Result<u8> {
    let found = readings(run)?;
    let p = &run.cx.paths;
    let seed_error = &run.cx.store.seed_error;
    if run.cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": run.cx.settings,
            "readings": json(&found),
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        out(&format!("settings\t{:?}", run.cx.settings.osd))?;
        print(&found)?;
    }
    if probe {
        let how = Options {
            software: run.software,
            ..Options::default()
        };
        let report = layer_run::probe(layer(run)?, how)?;
        out(&format!("outputs\t{:?}", report.outputs))?;
        for s in report.surfaces {
            out(&format!("surface\t{s:?}"))?;
        }
    }
    Ok(failed_if(
        found.sound_error.is_some() || seed_error.is_some(),
    ))
}
