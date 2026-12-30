use std::io::BufRead;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use glass_shell::app::{self, ConfigVerb, Session, config, out, out_json};
use glass_shell::config::Settings;
use glass_shell::icons::{self, Bitmap};
use glass_shell::logging::REVISION;
use glass_shell::pam::Secret;
use glass_shell::{power, theme};
use glasswork::window::Options;
use glasswork::winit_run;
use greeter::greetd::{self, Attempt, Front, Outcome};
use greeter::screen::{Screen, World};
use greeter::sessions;

#[derive(Parser)]
#[command(name = "greeter", version, about = "Login screen for greetd")]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(long, global = true, help = "Draw on the software Vulkan adapter")]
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
    #[command(about = "Show the greetd socket, sessions, default user and background")]
    Check,
    #[command(about = "Sign in through greetd with a password read from stdin")]
    Login {
        user: String,
        #[arg(long, help = "Start this session once the password is accepted")]
        start: Option<String>,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("greeter", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let version = env!("CARGO_PKG_VERSION");
    let code = match cli.command {
        None => {
            let settings = app::settings_or_default("greeter", version, cli.config);
            show(&settings, cli.software)
        }
        Some(verb) => {
            let cx = app::start("greeter", version, cli.config, cli.json)?;
            match verb {
                Verb::Check => check(&cx),
                Verb::Login { user, start } => login(&cx, user, start),
                Verb::Config(verb) => config(cx, verb),
            }
        }
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn background(path: &str) -> Result<Option<Bitmap>> {
    if path.is_empty() {
        return Ok(None);
    }
    let path = Path::new(path);
    if path.extension().is_some_and(|e| e == "svg") {
        bail!("{} is not a png or jpeg", path.display());
    }
    icons::from_file(path, 0).map(Some)
}

fn show(settings: &Settings, software: bool) -> Result<u8> {
    let look = settings
        .theme_text()
        .and_then(|text| theme::look(&text))
        .or_else(|e| {
            log::error!("{e:#}, using the default look");
            theme::look("")
        })?;
    let catalog = sessions::read();
    for skipped in &catalog.skipped {
        log::info!("skipped {}: {}", skipped.file.display(), skipped.why);
    }
    log::info!(
        "{} sessions, greetd socket {:?}",
        catalog.apps.len(),
        greetd::socket()
    );
    let world = World {
        socket: greetd::socket(),
        power: Arc::new(|action| futures_lite::future::block_on(power::ask(action))),
    };
    let screen = Screen::new(
        look,
        settings.greeter.clone(),
        catalog.apps,
        background(&settings.greeter.background),
        world,
    );
    let drawn = screen.drawn();
    let options = Options {
        title: "glass-shell greeter".into(),
        size: None,
        software,
        max_frames: None,
        max_seconds: None,
    };
    match winit_run::run(screen, options) {
        Ok(_) => Ok(0),
        Err(e) if !software && !drawn.get() => {
            log::warn!("hardware surface failed, trying software: {e:#}");
            log::logger().flush();
            let exe = std::env::current_exe().context("find this program")?;
            let error = Command::new(exe)
                .args(std::env::args_os().skip(1))
                .arg("--software")
                .exec();
            Err(anyhow!(error).context("start again with --software"))
        }
        Err(e) => Err(e),
    }
}

fn check(cx: &Session) -> Result<u8> {
    let greeter = &cx.settings.greeter;
    let socket = greetd::socket();
    let greetd = greetd::connect(socket.as_deref()).map(|_| ());
    let catalog = sessions::read();
    let picked = sessions::pick(&catalog.apps, &greeter.session);
    let background = background(&greeter.background);
    let session_known = greeter.session.is_empty() || picked.is_some();
    let ready = greetd.is_ok() && !catalog.apps.is_empty() && session_known && background.is_ok();
    let chosen = catalog.apps.get(picked.unwrap_or(0)).map(|s| s.id.as_str());
    if cx.json {
        let rows = catalog
            .apps
            .iter()
            .map(|s| {
                let start = sessions::start(s).map_err(|e| format!("{e:#}"));
                serde_json::json!({
                    "id": s.id,
                    "name": s.name,
                    "file": s.file,
                    "cmd": start.as_ref().ok().map(|s| &s.cmd),
                    "env": start.as_ref().ok().map(|s| &s.env),
                    "error": start.as_ref().err(),
                })
            })
            .collect::<Vec<_>>();
        out_json(&serde_json::json!({
            "revision": REVISION,
            "ready": ready,
            "socket": socket,
            "greetd_error": greetd.as_ref().err().map(|e| format!("{e:#}")),
            "session_dirs": sessions::dirs(),
            "sessions": rows,
            "skipped": catalog.skipped,
            "session": chosen,
            "session_known": session_known,
            "user": greeter.user,
            "background": greeter.background,
            "background_size": background.as_ref().ok().and_then(|b| b.as_ref()).map(|b| [b.width, b.height]),
            "background_error": background.as_ref().err().map(|e| format!("{e:#}")),
            "seed_error": cx.store.seed_error,
        }))?;
    } else {
        match &greetd {
            Ok(()) => out(&format!(
                "greetd\tok {}",
                socket.unwrap_or_default().display()
            ))?,
            Err(e) => out(&format!("greetd\t{e:#}"))?,
        }
        for s in &catalog.apps {
            out(&format!(
                "session\t{}\t{}\t{}",
                s.id,
                s.name,
                s.exec.join(" ")
            ))?;
        }
        for s in &catalog.skipped {
            out(&format!("skipped\t{}\t{}", s.file.display(), s.why))?;
        }
        if !session_known {
            out(&format!("error\tno session called {}", greeter.session))?;
        }
        out(&format!("chosen\t{}", chosen.unwrap_or("none")))?;
        out(&format!("user\t{}", greeter.user))?;
        match &background {
            Ok(None) => out("background\tnone")?,
            Ok(Some(b)) => out(&format!("background\t{}x{}", b.width, b.height))?,
            Err(e) => out(&format!("background\t{e:#}"))?,
        }
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
    }
    Ok(if ready { 0 } else { app::FAILED })
}

struct Terminal;

fn line() -> Option<Secret> {
    let mut line = Secret::default();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => {
            let end = line.trim_end_matches(['\n', '\r']).len();
            line.truncate(end);
            Some(line)
        }
    }
}

impl Front for Terminal {
    fn note(&mut self, text: &str, _: bool) {
        eprintln!("{text}");
    }

    fn ask(&mut self, prompt: &str, _: bool) -> Option<Secret> {
        eprintln!("{prompt}");
        line()
    }
}

fn login(cx: &Session, user: String, start: Option<String>) -> Result<u8> {
    let start = match start {
        None => None,
        Some(wanted) => {
            let catalog = sessions::read();
            let at = sessions::pick(&catalog.apps, &wanted)
                .with_context(|| format!("no session called {wanted}"))?;
            Some(sessions::start(&catalog.apps[at])?)
        }
    };
    let attempt = Attempt {
        user,
        password: line().context("no password on stdin")?,
        start,
    };
    let outcome = greetd::login(greetd::socket().as_deref(), attempt, &mut Terminal);
    let (word, code) = match &outcome {
        Outcome::Started => ("started".to_string(), 0),
        Outcome::Accepted => ("accepted".to_string(), 0),
        Outcome::Refused => ("refused".to_string(), 1),
        Outcome::Cancelled => ("cancelled".to_string(), app::FAILED),
        Outcome::Failed(why) => (why.clone(), app::FAILED),
    };
    if cx.json {
        out_json(&serde_json::json!({ "outcome": word, "ok": code == 0 }))?;
    } else {
        out(&word)?;
    }
    Ok(code)
}
