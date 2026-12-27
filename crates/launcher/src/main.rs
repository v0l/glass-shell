use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use glass_bench::layer_run::{self, KeyboardInteractivity, Layer, LayerOptions, Margins, Options};
use glass_shell::config::{Settings, Store, parse_value};
use glass_shell::logging::{Log, REVISION};
use glass_shell::paths::Paths;
use glass_shell::theme;
use launcher::apps::{Catalog, Env, scan};
use launcher::launch::{Terminal, launch, plan, terminal};
use launcher::matching::{Searchable, rank};
use launcher::menu::{Accept, Choice, Menu, Outcome, Row, Words, surface_size};

const NOTHING: u8 = 1;
const FAILED: u8 = 2;
const EDGE_GAP: i32 = 8;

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
    #[command(about = "Show paths, settings, the terminal and skipped entries")]
    Check {
        #[arg(long, help = "Also map a blank overlay for a second and report it")]
        surface: bool,
    },
    #[command(subcommand, about = "Read and change settings")]
    Config(ConfigVerb),
}

#[derive(Subcommand)]
enum ConfigVerb {
    List,
    Get { key: String },
    Set { key: String, value: String },
    Unset { key: String },
    Export,
    Import { file: PathBuf },
}

struct Session {
    paths: Paths,
    store: Store,
    settings: Settings,
    json: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if log::log_enabled!(log::Level::Error) {
                log::error!("{e:#}");
                log::logger().flush();
            } else {
                eprintln!("launcher: {e:#}");
            }
            ExitCode::from(FAILED)
        }
    }
}

fn run(cli: Cli) -> Result<u8> {
    let started = Instant::now();
    let paths = Paths::discover(cli.config.clone())?;
    let log = Log::start(&paths.logs, "launcher")?;
    log::info!(
        "launcher {} ({REVISION}) on {} {}, seed {}, store {}, logs {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        paths.seed.display(),
        paths.store.display(),
        paths.logs.display()
    );
    let store = Store::open(&paths.store, &paths.seed)?;
    if let Some(why) = &store.seed_error {
        log::error!("{why}");
    }
    if store.seeded_now {
        log::info!("settings read from {}", paths.seed.display());
    }
    let settings = store.settings().context("read the settings")?;
    log.set_level(&settings.log.level)?;
    log::info!("settings {settings:?}");
    let cx = Session {
        paths,
        store,
        settings,
        json: cli.json,
    };
    let code = match cli.command {
        None if cli.dmenu => dmenu(&cx, cli.prompt, cli.lines, cli.software),
        None => apps_menu(&cx, cli.lines, cli.software),
        Some(Verb::List) => list(&cx),
        Some(Verb::Filter { query, dmenu }) => filter(&cx, &query, dmenu || cli.dmenu),
        Some(Verb::Plan { id }) => app_verb(&cx, &id, false),
        Some(Verb::Launch { id }) => app_verb(&cx, &id, true),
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

fn out(text: &str) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{text}").context("write to stdout")
}

fn out_json(value: &impl serde::Serialize) -> Result<()> {
    out(&serde_json::to_string_pretty(value)?)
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

fn check(cx: &Session, surface: bool, software: bool) -> Result<u8> {
    let env = Env::read();
    let found = catalog(&env);
    let terminal = chosen_terminal(cx, &env);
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
        for s in &found.skipped {
            out(&format!("skipped\t{}\t{}", s.file.display(), s.why))?;
        }
    }
    if surface {
        let look = theme::look(&cx.settings.theme_text()?)?;
        let launcher = &cx.settings.launcher;
        let report = layer_run::probe(
            layer(surface_size(&look, launcher.width, launcher.rows)),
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
        FAILED
    } else {
        0
    })
}

fn config(mut cx: Session, verb: ConfigVerb) -> Result<u8> {
    match verb {
        ConfigVerb::List => {
            let all = cx.store.list()?;
            if cx.json {
                let rows: Vec<_> = all
                    .iter()
                    .map(|(k, v, set)| serde_json::json!({ "key": k, "value": v, "set": set }))
                    .collect();
                out_json(&rows)?;
            } else {
                for (key, value, set) in all {
                    let from = if set { "set" } else { "default" };
                    out(&format!("{key} = {value}\t({from})"))?;
                }
            }
        }
        ConfigVerb::Get { key } => {
            let value = cx.store.get(&key)?;
            if cx.json {
                out_json(&value)?;
            } else {
                out(&value.to_string())?;
            }
        }
        ConfigVerb::Set { key, value } => cx.store.set(&key, parse_value(&value))?,
        ConfigVerb::Unset { key } => cx.store.unset(&key)?,
        ConfigVerb::Export => {
            if cx.json {
                out_json(&cx.store.settings()?)?;
            } else {
                out(cx.store.export()?.trim_end())?;
            }
        }
        ConfigVerb::Import { file } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("read {}", file.display()))?;
            cx.store.import(&text)?;
        }
    }
    Ok(0)
}

fn layer(size: (u32, u32)) -> LayerOptions {
    LayerOptions {
        layer: Layer::Overlay,
        size,
        margins: Margins {
            top: EDGE_GAP,
            right: EDGE_GAP,
            bottom: EDGE_GAP,
            left: EDGE_GAP,
        },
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
    let size = surface_size(&look, cx.settings.launcher.width, shown.count);
    let accept = Rc::new(RefCell::new(accept));
    let attempt = |software: bool| {
        let (rows, words, accept) = (shown.rows.clone(), shown.words.clone(), accept.clone());
        let made = Rc::new(std::cell::Cell::new(false));
        let seen = made.clone();
        let options = Options {
            title: "launcher".into(),
            software,
            ..Options::default()
        };
        let done = layer_run::run(layer(size), options, move |_| {
            seen.set(true);
            let accept = accept.clone();
            let accept: Accept = Box::new(move |c| (accept.borrow_mut())(c));
            Menu::new(look, rows.clone(), words.clone(), accept)
        });
        (done, made.get())
    };
    let (mut done, made) = attempt(software);
    if let Err(e) = &done
        && !software
        && !made
    {
        log::warn!("hardware surface failed, trying software: {e:#}");
        done = attempt(true).0;
    }
    let finished = done?;
    let outcome = finished.apps.first().and_then(Menu::outcome).cloned();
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
        })
        .collect();
    let shown = Shown {
        rows,
        words: Words {
            prompt: "Search apps".into(),
            empty: "No apps match".into(),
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
            prompt: prompt.unwrap_or_else(|| "Filter".into()),
            empty: "No match. Enter prints what you typed".into(),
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
                Choice::Typed(t) => {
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
