use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result};
use auth_agent::agent::{self, Job};
use auth_agent::flow::{Flow, Note, Outcome, Request, Secret, Start, User};
use auth_agent::helper;
use auth_agent::prompt::{Prompt, surface_size};
use clap::{Parser, Subcommand};
use glass_bench::layer_run::{self, KeyboardInteractivity, Layer, LayerOptions, Options, Warm};
use glass_shell::app::{self, ConfigVerb, Session, config, or_software, out, out_json};
use glass_shell::logging::REVISION;
use glass_shell::popup::{self, Closer, Place};
use glass_shell::theme::{self, size::WINDOW_SCRIM};

const PAM_SERVICES: [&str; 2] = ["/etc/pam.d/polkit-1", "/usr/lib/pam.d/polkit-1"];

#[derive(Parser)]
#[command(version, about = "Polkit authentication agent for glass-shell")]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(long, help = "Draw on the software Vulkan adapter")]
    software: bool,
    #[arg(
        long,
        help = "No window: print each step and read answers from stdin, one per line"
    )]
    headless: bool,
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
    #[command(about = "Show paths, settings, the session and the PAM stack polkit uses")]
    Check {
        #[arg(long, help = "Also map a blank overlay for a second and report it")]
        surface: bool,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("auth-agent", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let cx = app::start(
        "auth-agent",
        env!("CARGO_PKG_VERSION"),
        cli.config.clone(),
        cli.json,
    )?;
    let code = match cli.command {
        None => listen(&cx, cli.headless, cli.software),
        Some(Verb::Check { surface }) => check(&cx, surface, cli.software),
        Some(Verb::Config(verb)) => config(cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn pam_stack() -> Option<(&'static str, Vec<String>)> {
    PAM_SERVICES.into_iter().find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        let auth = text
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("auth") || l.starts_with("@include common-auth"))
            .map(str::to_string)
            .collect();
        Some((path, auth))
    })
}

fn layer(size: (u32, u32)) -> LayerOptions {
    LayerOptions {
        layer: Layer::Overlay,
        size,
        keyboard: KeyboardInteractivity::Exclusive,
        ..LayerOptions::default()
    }
}

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let session = agent::session_id();
    let pam = pam_stack();
    let p = &cx.paths;
    let fingerprint = pam
        .as_ref()
        .is_some_and(|(_, auth)| auth.iter().any(|l| l.contains("pam_fprintd")));
    if cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": cx.store.seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": cx.settings,
            "session": session.as_ref().ok(),
            "locale": agent::locale(),
            "pam_service": pam.as_ref().map(|(path, _)| path),
            "pam_auth": pam.as_ref().map(|(_, auth)| auth),
            "fingerprint": fingerprint,
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        match &session {
            Ok((id, from)) => out(&format!("session\t{id} from {from}"))?,
            Err(e) => out(&format!("session\tnone, {e:#}"))?,
        }
        out(&format!("locale\t{}", agent::locale()))?;
        match &pam {
            Some((path, auth)) => {
                out(&format!("pam\t{path}"))?;
                for line in auth {
                    out(&format!("pam auth\t{line}"))?;
                }
            }
            None => out("pam\tno polkit-1 service file")?,
        }
        out(&format!("fingerprint\t{fingerprint}"))?;
    }
    if surface {
        let look = theme::look(&cx.settings.theme_text()?)?;
        let sample = Request {
            action: "org.freedesktop.policykit.exec".into(),
            message: "Authentication is needed".into(),
            command: Some("/usr/bin/true".into()),
            details: Vec::new(),
            cookie: Secret::new(String::new()),
            users: vec![User {
                uid: 0,
                name: "root".into(),
            }],
            preferred: 0,
        };
        let size = surface_size(&look, cx.settings.auth.width, &sample);
        let place = Place::Centred {
            size,
            scrim: WINDOW_SCRIM,
        };
        let report = layer_run::probe(
            place.layer(layer(size)),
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
    Ok(if cx.store.seed_error.is_some() || session.is_err() {
        app::FAILED
    } else {
        0
    })
}

fn show(cx: &Session, job: &Job, start: &Start, software: bool, warm: &Warm) -> Result<Outcome> {
    let look = theme::look(&cx.settings.theme_text()?)?;
    let size = surface_size(&look, cx.settings.auth.width, &job.request);
    let place = Place::Centred {
        size,
        scrim: WINDOW_SCRIM,
    };
    let finished = or_software(software, |software| {
        let (request, start, inbox) = (job.request.clone(), start.clone(), job.inbox.clone());
        let made = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = made.clone();
        let options = Options {
            title: "auth-agent".into(),
            software,
            ..Options::default()
        };
        let done = popup::run(
            layer(size),
            options,
            (place, look.theme),
            warm,
            Closer::default(),
            move |_| {
                seen.set(true);
                let flow = Flow::new(request.clone(), start.clone(), inbox.clone());
                Prompt::new(look, flow)
            },
        );
        (done, made.get())
    })?;
    Ok(finished
        .apps
        .iter()
        .find_map(|p| p.app().flow_state().outcome())
        .unwrap_or(Outcome::Dismissed))
}

fn say(json: bool, event: &str, text: &str) -> Result<()> {
    if json {
        out(&serde_json::json!({ "event": event, "text": text }).to_string())
    } else {
        out(&format!("{event}\t{text}"))
    }
}

fn answer() -> Result<Option<Secret>> {
    let mut line = Secret::new(String::new());
    let read = std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("read the answer")?;
    if line.ends_with('\n') {
        line.pop();
    }
    Ok((read > 0).then_some(line))
}

fn narrate(cx: &Session, job: &Job, start: &Start) -> Result<Outcome> {
    let json = cx.json;
    let mut flow = Flow::new(job.request.clone(), start.clone(), job.inbox.clone());
    say(json, "action", &flow.request().action)?;
    say(json, "message", &flow.request().message)?;
    say(json, "user", &flow.request().users[flow.selected()].name)?;
    let mut shown: Option<Note> = None;
    while flow.outcome().is_none() {
        let Some(message) = flow.inbox().wait() else {
            flow.dismiss();
            break;
        };
        if !flow.handle(message) {
            continue;
        }
        if flow.note() != shown.as_ref() {
            shown = flow.note().cloned();
            match &shown {
                Some(Note::Info(text)) => say(json, "info", text)?,
                Some(Note::Error(text)) => say(json, "error", text)?,
                None => {}
            }
        }
        if flow.stopped() {
            flow.dismiss();
        } else if let Some(asked) = flow.asked() {
            say(json, "prompt", &asked.text)?;
            match answer()? {
                Some(secret) => {
                    shown = None;
                    flow.submit(secret);
                }
                None => flow.dismiss(),
            }
        }
    }
    Ok(flow.outcome().unwrap_or(Outcome::Dismissed))
}

fn listen(cx: &Session, headless: bool, software: bool) -> Result<u8> {
    let (session, from) = agent::session_id()?;
    log::info!("session {session} from {from}, locale {}", agent::locale());
    match pam_stack() {
        Some((path, auth)) => log::info!("{path}: {auth:?}"),
        None => log::warn!("no polkit-1 PAM service file"),
    }
    theme::look(&cx.settings.theme_text()?)?;
    let jobs = agent::serve(session)?;
    let start = helper::polkit();
    let warm = Warm::default();
    while let Ok(job) = jobs.recv_blocking() {
        if job.reply.is_closed() {
            log::info!("{} was withdrawn while queued", job.request.action);
            continue;
        }
        let began = Instant::now();
        let outcome = if headless {
            narrate(cx, &job, &start)
        } else {
            show(cx, &job, &start, software, &warm)
        };
        match outcome {
            Ok(outcome) => {
                log::info!(
                    "{} answered {outcome:?} after {:?}",
                    job.request.action,
                    began.elapsed()
                );
                if headless {
                    say(cx.json, "result", &format!("{outcome:?}"))?;
                }
                if job.reply.send_blocking(outcome).is_err() {
                    log::info!("polkit no longer waits for {}", job.request.action);
                }
            }
            Err(e) => log::error!("prompt for {}: {e:#}", job.request.action),
        }
    }
    Ok(0)
}
