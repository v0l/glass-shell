use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use glass_bench::layer_run::{
    self, Anchor, KeyboardInteractivity, Layer, LayerOptions, Options, Warm,
};
use glass_shell::app::{self, ConfigVerb, Session, config, out, out_json};
use glass_shell::icons;
use glass_shell::logging::REVISION;
use glass_shell::popup::{self, Closer, Place};
use glass_shell::theme;
use glass_shell::theme::size::{PALETTE_DP, ROW_ICON_DP};
use launcher::apps::{App, Catalog, Env, scan};
use launcher::launch::{run_command, Terminal, launch, plan, terminal};
use launcher::matching::{Searchable, rank};
use launcher::menu::{Accept, Choice, Menu, Outcome, Row, Words, surface_size};

const NOTHING: u8 = 1;
const RUN: &str = "Run a command";

#[derive(Parser)]
#[command(version, about = "App launcher and dmenu for glass-shell")]
struct Cli {
    #[command(subcommand)]
    command: Option<Verb>,
    #[arg(long, help = "Pick a line from stdin and print it, exit 1 on cancel")]
    dmenu: bool,
    #[arg(
        short,
        long,
        requires = "dmenu",
        help = "Text shown in the empty field"
    )]
    prompt: Option<String>,
    #[arg(short, long, help = "Rows shown, instead of launcher.rows")]
    lines: Option<u32>,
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
    #[command(about = "List the apps the launcher shows")]
    List,
    #[command(about = "Rank apps, or lines from stdin, for a query")]
    Filter {
        query: String,
        #[arg(long, help = "Rank lines from stdin")]
        dmenu: bool,
    },
    #[command(about = "Show the command an app would start")]
    Plan { id: String },
    #[command(about = "Start an app")]
    Launch { id: String },
    #[command(about = "Run a command line with sh, like Shift+Enter")]
    Run { line: String },
    #[command(about = "Show paths, settings, the terminal and skipped entries")]
    Check {
        #[arg(long, help = "Also map a blank overlay for a second and report it")]
        surface: bool,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

fn main() -> ExitCode {
    app::exit("launcher", run(Cli::parse()))
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let cx = app::start(
        "launcher",
        env!("CARGO_PKG_VERSION"),
        cli.config.clone(),
        cli.json,
    )?;
    let code = match cli.command {
        None if cli.dmenu => dmenu(&cx, cli.prompt, cli.lines, cli.software),
        None => apps_menu(&cx, cli.lines, cli.software),
        Some(Verb::List) => list(&cx),
        Some(Verb::Filter { query, dmenu }) => filter(&cx, &query, dmenu || cli.dmenu),
        Some(Verb::Plan { id }) => app_verb(&cx, &id, false),
        Some(Verb::Launch { id }) => app_verb(&cx, &id, true),
        Some(Verb::Run { line }) => run_verb(&cx, &line),
        Some(Verb::Check { surface }) => check(&cx, surface, cli.software),
        Some(Verb::Config(verb)) => config(cx, verb),
    }?;
    log::info!("done with code {code} after {:?}", started.elapsed());
    Ok(code)
}

fn catalog(env: &Env) -> Catalog {
    let started = Instant::now();
    let found = scan(env);
    log::info!(
        "{} apps, {} entries skipped, read in {:?}",
        found.apps.len(),
        found.skipped.len(),
        started.elapsed()
    );
    found
}

fn chosen_terminal(cx: &Session, env: &Env) -> Option<Terminal> {
    let variable = std::env::var("TERMINAL").ok();
    terminal(&cx.settings.launcher.terminal, variable.as_deref(), env)
}

fn list(cx: &Session) -> Result<u8> {
    let found = catalog(&Env::read());
    if cx.json {
        out_json(&found.apps)?;
    } else {
        for a in &found.apps {
            out(&format!("{}\t{}", a.id, a.name))?;
        }
    }
    Ok(0)
}

fn read_lines() -> Result<Vec<Vec<u8>>> {
    let lines = std::io::stdin()
        .lock()
        .split(b'\n')
        .collect::<std::io::Result<Vec<_>>>()
        .context("read stdin")?;
    log::info!("read {} lines from stdin", lines.len());
    Ok(lines)
}

fn shown_line(line: &[u8]) -> String {
    String::from_utf8_lossy(line).replace('\t', "   ")
}

fn filter(cx: &Session, query: &str, lines: bool) -> Result<u8> {
    let count;
    if lines {
        let lines = read_lines()?;
        let search: Vec<_> = lines
            .iter()
            .map(|l| Searchable::line(&shown_line(l)))
            .collect();
        let found = rank(&search, query);
        count = found.len();
        if cx.json {
            let text: Vec<_> = found
                .iter()
                .map(|i| String::from_utf8_lossy(&lines[*i]))
                .collect();
            out_json(&text)?;
        } else {
            let mut stdout = std::io::stdout().lock();
            for i in found {
                stdout.write_all(&lines[i])?;
                stdout.write_all(b"\n")?;
            }
        }
    } else {
        let apps = catalog(&Env::read()).apps;
        let search: Vec<_> = apps.iter().map(Searchable::app).collect();
        let found: Vec<_> = rank(&search, query).into_iter().map(|i| &apps[i]).collect();
        count = found.len();
        if cx.json {
            out_json(&found)?;
        } else {
            for a in found {
                out(&format!("{}\t{}", a.id, a.name))?;
            }
        }
    }
    log::info!("{count} matches");
    Ok(if count == 0 { NOTHING } else { 0 })
}

fn app_verb(cx: &Session, id: &str, start: bool) -> Result<u8> {
    let env = Env::read();
    let found = catalog(&env);
    let app = found
        .find(id)
        .ok_or_else(|| anyhow!("no app {id}, see `launcher list`"))?;
    let terminal = chosen_terminal(cx, &env);
    let planned = plan(app, terminal.as_ref())?;
    let pid = match start {
        true => Some(launch(app, terminal.as_ref())?),
        false => None,
    };
    if cx.json {
        out_json(&serde_json::json!({ "id": app.id, "plan": planned, "pid": pid }))?;
    } else {
        out(&format!("argv\t{:?}", planned.argv))?;
        if let Some(dir) = &planned.dir {
            out(&format!("dir\t{}", dir.display()))?;
        }
        if let Some(pid) = pid {
            out(&format!("pid\t{pid}"))?;
        }
    }
    Ok(0)
}

fn run_verb(cx: &Session, line: &str) -> Result<u8> {
    let pid = run_command(line)?;
    if cx.json {
        out_json(&serde_json::json!({ "pid": pid }))?;
    } else {
        out(&format!("pid\t{pid}"))?;
    }
    Ok(0)
}

fn missing_icons(apps: &[App]) -> Vec<&str> {
    apps.iter()
        .filter(|a| {
            let found = a.icon.as_deref().and_then(|name| {
                icons::find_file(name, None, ROW_ICON_DP as u16)
            });
            found.is_none()
        })
        .map(|a| a.id.as_str())
        .collect()
}

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let env = Env::read();
    let found = catalog(&env);
    let terminal = chosen_terminal(cx, &env);
    let missing = missing_icons(&found.apps);
    let p = &cx.paths;
    if cx.json {
        out_json(&serde_json::json!({
            "revision": REVISION,
            "seed": p.seed,
            "seed_error": cx.store.seed_error,
            "store": p.store,
            "logs": p.logs,
            "settings": cx.settings,
            "dirs": env.dirs,
            "locales": env.locales,
            "desktops": env.desktops,
            "apps": found.apps.len(),
            "skipped": found.skipped,
            "terminal": terminal,
            "without_icon": missing,
        }))?;
    } else {
        out(&format!("revision\t{REVISION}"))?;
        out(&format!("seed\t{}", p.seed.display()))?;
        if let Some(why) = &cx.store.seed_error {
            out(&format!("seed error\t{why}"))?;
        }
        out(&format!("store\t{}", p.store.display()))?;
        out(&format!("logs\t{}", p.logs.display()))?;
        out(&format!("locales\t{:?}", env.locales))?;
        out(&format!("desktops\t{:?}", env.desktops))?;
        for d in &env.dirs {
            out(&format!("dir\t{}", d.display()))?;
        }
        match &terminal {
            Some(t) => out(&format!("terminal\t{:?} from {}", t.command, t.source))?,
            None => out("terminal\tnone, set launcher.terminal")?,
        }
        out(&format!("apps\t{}", found.apps.len()))?;
        out(&format!("icons\t{}", found.apps.len() - missing.len()))?;
        for id in &missing {
            out(&format!("no icon\t{id}"))?;
        }
        for s in &found.skipped {
            out(&format!("skipped\t{}\t{}", s.file.display(), s.why))?;
        }
    }
    if surface {
        let look = theme::look(&cx.settings.theme_text()?)?;
        let launcher = &cx.settings.launcher;
        let words = Words {
            heading: "Applications".into(),
            prompt: String::new(),
            empty: String::new(),
            run: Some(RUN.into()),
        };
        let report = layer_run::probe(
            layer(surface_size(&look, launcher.width, launcher.rows, &words)),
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
    Ok(if cx.store.seed_error.is_some() {
        app::FAILED
    } else {
        0
    })
}

fn layer(size: (u32, u32)) -> LayerOptions {
    LayerOptions {
        layer: Layer::Overlay,
        anchor: Anchor::empty(),
        size,
        keyboard: KeyboardInteractivity::Exclusive,
        ..LayerOptions::default()
    }
}

struct Shown {
    rows: Rc<[Row]>,
    words: Words,
    count: u32,
}

fn show(
    cx: &Session,
    shown: Shown,
    software: bool,
    accept: impl FnMut(&Choice) -> Result<(), String> + 'static,
) -> Result<Outcome> {
    let look = theme::look(&cx.settings.theme_text()?)?;
    let pinned = shown.rows.iter().any(|r| r.pin.is_some());
    let width = match pinned {
        true => cx.settings.launcher.width.max(PALETTE_DP as u32),
        false => cx.settings.launcher.width,
    };
    let size = surface_size(&look, width, shown.count, &shown.words);
    let place = Place::Inset(theme::bleed(&look.theme));
    let warm = Warm::default();
    let accept = Rc::new(RefCell::new(accept));
    let finished = app::or_software(software, |software| {
        let (rows, words, accept) = (shown.rows.clone(), shown.words.clone(), accept.clone());
        let made = Rc::new(std::cell::Cell::new(false));
        let seen = made.clone();
        let options = Options {
            title: "launcher".into(),
            software,
            ..Options::default()
        };
        let done = popup::run(
            layer(size),
            options,
            (place, look.theme),
            &warm,
            Closer::default(),
            move |_| {
                seen.set(true);
                let accept = accept.clone();
                let accept: Accept = Box::new(move |c| (accept.borrow_mut())(c));
                Menu::new(look, rows.clone(), words.clone(), accept)
            },
        );
        (done, made.get())
    })?;
    let outcome = finished
        .apps
        .first()
        .and_then(|d| d.app().outcome())
        .cloned();
    Ok(outcome.unwrap_or(Outcome::Cancelled))
}

fn apps_menu(cx: &Session, lines: Option<u32>, software: bool) -> Result<u8> {
    let env = Env::read();
    let apps = catalog(&env).apps;
    let terminal = chosen_terminal(cx, &env);
    let rows: Rc<[Row]> = apps
        .iter()
        .map(|a| Row {
            lead: String::new(),
            title: a.name.clone(),
            detail: match a.generic.eq_ignore_ascii_case(&a.name) {
                true => String::new(),
                false => a.generic.clone(),
            },
            search: Searchable::app(a),
            pin: cx
                .settings
                .launcher
                .pinned
                .iter()
                .position(|id| id.strip_suffix(".desktop").unwrap_or(id) == a.id),
            icon: a.icon.clone(),
        })
        .collect();
    let shown = Shown {
        rows,
        words: Words {
            heading: "Applications".into(),
            prompt: "Type to filter".into(),
            empty: "No apps match".into(),
            run: Some(RUN.into()),
        },
        count: rows_shown(lines.unwrap_or(cx.settings.launcher.rows))?,
    };
    let outcome = show(cx, shown, software, move |choice| match choice {
        Choice::Item(i) => launch(&apps[*i], terminal.as_ref())
            .map(|_| ())
            .map_err(|e| format!("{e:#}")),
        Choice::Typed(_) => {
            log::warn!("nothing to start, no app matches the typed text");
            Err("No app matches".into())
        }
        Choice::Command(line) => run_command(line)
            .map(|_| ())
            .map_err(|e| format!("{e:#}")),
    })?;
    Ok(match outcome {
        Outcome::Chosen(_) => 0,
        Outcome::Cancelled => {
            log::info!("cancelled");
            NOTHING
        }
    })
}

fn rows_shown(rows: u32) -> Result<u32> {
    if rows == 0 {
        bail!("--lines must be at least 1");
    }
    Ok(rows)
}

fn dmenu(cx: &Session, prompt: Option<String>, lines: Option<u32>, software: bool) -> Result<u8> {
    let input = read_lines()?;
    let rows: Rc<[Row]> = input
        .iter()
        .map(|l| {
            let text = String::from_utf8_lossy(l);
            let (lead, title) = text.split_once('\t').unwrap_or(("", &text));
            Row {
                search: Searchable::line(&shown_line(l)),
                lead: lead.to_string(),
                title: title.replace('\t', "   "),
                detail: String::new(),
                pin: None,
                icon: None,
            }
        })
        .collect();
    let wanted = rows_shown(lines.unwrap_or(cx.settings.launcher.rows))?;
    let count = u32::try_from(rows.len())
        .unwrap_or(u32::MAX)
        .clamp(1, wanted);
    let shown = Shown {
        rows,
        words: Words {
            heading: String::new(),
            prompt: prompt.unwrap_or_else(|| "Filter".into()),
            empty: "No match. Enter prints what you typed".into(),
            run: None,
        },
        count,
    };
    match show(cx, shown, software, |_| Ok(()))? {
        Outcome::Cancelled => {
            log::info!("cancelled");
            Ok(NOTHING)
        }
        Outcome::Chosen(choice) => {
            let line = match &choice {
                Choice::Item(i) => {
                    log::info!("chose line {i}");
                    input[*i].as_slice()
                }
                Choice::Typed(t) | Choice::Command(t) => {
                    log::info!("chose the typed text");
                    t.as_bytes()
                }
            };
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(line)?;
            stdout.write_all(b"\n")?;
            Ok(0)
        }
    }
}
