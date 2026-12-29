use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use glass_bench::layer_run::{self, KeyboardInteractivity, Layer, LayerOptions};
use glass_bench::lock_run::{self, Ending, Options};
use glass_shell::app::{self, ConfigVerb, Session, config, out, out_json};
use glass_shell::logging::REVISION;
use glass_shell::pam::Secret;
use glass_shell::theme;
use lock::auth::{self, Verdict};
use lock::finger::{self, Finger};
use lock::outputs;
use lock::screen::{Core, Inbox, Message, Screen};
use zeroizing_alloc::ZeroAlloc;

#[global_allocator]
static ALLOC: ZeroAlloc<std::alloc::System> = ZeroAlloc(std::alloc::System);

const LOCKED: &str = "locked";

#[derive(Parser)]
#[command(version, about = "Session lock screen for glass-shell")]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(short = 'f', long, help = "Return once the screens are locked")]
    daemonize: bool,
    #[arg(long, hide = true)]
    report_locked: bool,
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
    #[command(about = "Show the PAM service, fingerprint reader, fingers and outputs")]
    Check,
    #[command(about = "Check a password read from stdin with PAM, without locking")]
    Auth,
    #[command(about = "Wait for a finger and print each result, without locking")]
    Finger,
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("lock", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let cx = app::start(
        "lock",
        env!("CARGO_PKG_VERSION"),
        cli.config.clone(),
        cli.json,
    )?;
    let code = match cli.command {
        None if cli.daemonize => daemonize(&cx),
        None => lock_session(&cx, cli.software, cli.report_locked),
        Some(Verb::Check) => check(&cx),
        Some(Verb::Auth) => password(&cx),
        Some(Verb::Finger) => touch(&cx),
        Some(Verb::Config(verb)) => config(cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn daemonize(cx: &Session) -> Result<u8> {
    let exe = std::env::current_exe().context("find this program")?;
    let mut args: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|a| a != "-f" && a != "--daemonize")
        .collect();
    args.push("--report-locked".into());
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .context("start the lock screen")?;
    let pipe = child.stdout.take().context("no pipe to the lock screen")?;
    let line = BufReader::new(pipe).lines().next().transpose()?;
    if line.as_deref() == Some(LOCKED) {
        log::info!("lock screen {} covers every output", child.id());
        return Ok(0);
    }
    let status = child.wait()?;
    bail!(
        "the lock screen ended before locking, {status}, see {}",
        cx.paths.logs.display()
    )
}

fn lock_session(cx: &Session, software: bool, report: bool) -> Result<u8> {
    let (service, stack) = auth::service(&cx.settings.lock.pam_service)?;
    let user = auth::user()?;
    log::info!(
        "PAM service {service} from {}: {:?}",
        stack.path.display(),
        stack.auth
    );
    if stack.fingerprint() {
        log::warn!("PAM service {service} also uses the fingerprint reader");
    }
    let look = theme::look(&cx.settings.theme_text()?)?;
    let inbox = Inbox::default();
    let core = Core::new(auth::pam(service, user), inbox.clone());
    if report {
        let screens = outputs::compositor()?.outputs.len();
        core.borrow_mut().when_drawn(screens, || {
            let mut stdout = std::io::stdout();
            if let Err(e) = writeln!(stdout, "{LOCKED}").and_then(|()| stdout.flush()) {
                log::warn!("cannot report the lock: {e}");
            }
        });
    }
    if cx.settings.lock.fingerprint {
        let tries = cx.settings.lock.fingerprint_tries;
        std::thread::spawn(move || {
            finger::watch(tries, |f| inbox.post(Message::Finger(f)));
        });
    }
    let software = software || !hardware_draws();
    let settings = cx.settings.lock.clone();
    let (_, ending) = lock_run::run(
        Options {
            software,
            ..Options::default()
        },
        move |_| Screen::new(look, settings.clone(), core.clone()),
    )?;
    match ending {
        Ending::Unlocked => Ok(0),
        Ending::Compositor => Ok(app::FAILED),
    }
}

fn hardware_draws() -> bool {
    let unseen = LayerOptions {
        layer: Layer::Background,
        size: (1, 1),
        keyboard: KeyboardInteractivity::None,
        ..LayerOptions::default()
    };
    let brief = Options {
        max_frames: Some(1),
        ..Options::default()
    };
    match layer_run::probe(unseen, brief) {
        Ok(_) => true,
        Err(e) => {
            log::warn!("hardware surface failed, locking with software: {e:#}");
            false
        }
    }
}

fn check(cx: &Session) -> Result<u8> {
    let pam = auth::service(&cx.settings.lock.pam_service);
    let reader = finger::reader();
    let compositor = outputs::compositor();
    let locks = compositor.as_ref().is_ok_and(|c| c.session_lock);
    let p = &cx.paths;
    if cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": cx.store.seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": cx.settings,
            "pam_service": pam.as_ref().ok().map(|(name, _)| name),
            "pam_file": pam.as_ref().ok().map(|(_, stack)| &stack.path),
            "pam_auth": pam.as_ref().ok().map(|(_, stack)| &stack.auth),
            "pam_error": pam.as_ref().err().map(|e| format!("{e:#}")),
            "reader": reader.as_ref().ok().map(|r| &r.model),
            "scan_type": reader.as_ref().ok().map(|r| &r.scan_type),
            "fingers": reader.as_ref().ok().map(|r| &r.fingers),
            "reader_error": reader.as_ref().err().map(|e| format!("{e:#}")),
            "compositor": compositor.as_ref().ok(),
            "compositor_error": compositor.as_ref().err().map(|e| format!("{e:#}")),
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        match &pam {
            Ok((name, stack)) => {
                out(&format!("pam\t{name} from {}", stack.path.display()))?;
                for line in &stack.auth {
                    out(&format!("pam auth\t{line}"))?;
                }
            }
            Err(e) => out(&format!("pam\tnone, {e:#}"))?,
        }
        match &reader {
            Ok(r) => {
                out(&format!("reader\t{} ({})", r.model, r.scan_type))?;
                out(&format!("fingers\t{}", r.fingers.join(", ")))?;
            }
            Err(e) => out(&format!("reader\tnone, {e:#}"))?,
        }
        match &compositor {
            Ok(c) => {
                out(&format!("session lock\t{}", c.session_lock))?;
                for screen in &c.outputs {
                    out(&format!(
                        "output\t{} {:?} scale {}",
                        screen.name, screen.size, screen.scale
                    ))?;
                }
            }
            Err(e) => out(&format!("compositor\tnone, {e:#}"))?,
        }
    }
    Ok(if pam.is_err() || !locks {
        app::FAILED
    } else {
        0
    })
}

fn password(cx: &Session) -> Result<u8> {
    let (service, _) = auth::service(&cx.settings.lock.pam_service)?;
    let mut line = Secret::new(String::with_capacity(4096));
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("read the password")?;
    let secret = Secret::new(line.trim_end_matches('\n').to_string());
    let verdict = auth::authenticate(&service, &auth::user()?, secret);
    out(&match &verdict {
        Verdict::Accepted => format!("{service}\taccepted"),
        Verdict::Refused => format!("{service}\trefused"),
        Verdict::Broken(why) => format!("{service}\tbroken, {why}"),
    })?;
    Ok(if verdict == Verdict::Accepted {
        0
    } else {
        app::FAILED
    })
}

fn touch(cx: &Session) -> Result<u8> {
    let tries = cx.settings.lock.fingerprint_tries;
    let inbox = Inbox::default();
    let posts = inbox.clone();
    std::thread::spawn(move || finger::watch(tries, |f| posts.post(Message::Finger(f))));
    while let Some(message) = inbox.wait() {
        let Message::Finger(seen) = message else {
            continue;
        };
        out(&format!("{seen:?}"))?;
        match seen {
            Finger::Matched => return Ok(0),
            Finger::Off(_) => return Ok(app::FAILED),
            _ => {}
        }
    }
    Ok(app::FAILED)
}
