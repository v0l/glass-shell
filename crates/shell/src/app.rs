use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Subcommand;
use glasswork::Scale;

use crate::config::{Settings, Store, parse_value};
use crate::logging::{Log, REVISION};
use crate::paths::Paths;

pub const FAILED: u8 = 2;

#[derive(Subcommand)]
pub enum ConfigVerb {
    List,
    Get { key: String },
    Set { key: String, value: String },
    Unset { key: String },
    Export,
    Import { file: PathBuf },
}

pub struct Session {
    pub paths: Paths,
    pub store: Store,
    pub settings: Settings,
    pub json: bool,
}

pub fn start(name: &str, version: &str, seed: Option<PathBuf>, json: bool) -> Result<Session> {
    let paths = Paths::discover(seed)?;
    let log = Log::start(&paths.logs, name)?;
    banner(name, version, &paths);
    let (store, settings) = load(&paths)?;
    log.set_level(&settings.log.level)?;
    Ok(Session {
        paths,
        store,
        settings,
        json,
    })
}

pub fn settings_or_default(name: &str, version: &str, seed: Option<PathBuf>) -> Settings {
    let paths = match Paths::discover(seed) {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("{name}: using the default settings, {e:#}");
            return Settings::default();
        }
    };
    let log = Log::start(&paths.logs, name)
        .inspect_err(|e| eprintln!("{name}: no log, {e:#}"))
        .ok();
    banner(name, version, &paths);
    let settings = match load(&paths) {
        Ok((_, settings)) => settings,
        Err(e) => {
            log::error!("using the default settings: {e:#}");
            Settings::default()
        }
    };
    if let Some(log) = log
        && let Err(e) = log.set_level(&settings.log.level)
    {
        log::error!("{e:#}");
    }
    settings
}

fn banner(name: &str, version: &str, paths: &Paths) {
    log::info!(
        "{name} {version} ({REVISION}) on {} {}, seed {}, store {}, logs {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        paths.seed.display(),
        paths.store.display(),
        paths.logs.display()
    );
}

fn load(paths: &Paths) -> Result<(Store, Settings)> {
    let store = Store::open(&paths.store, &paths.seed)?;
    if let Some(why) = &store.seed_error {
        log::error!("{why}");
    }
    if store.seeded_now {
        log::info!("settings read from {}", paths.seed.display());
    }
    let settings = store.settings().context("read the settings")?;
    log::info!("settings {settings:?}");
    Ok((store, settings))
}

pub fn exit(name: &str, result: Result<u8>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if log::log_enabled!(log::Level::Error) {
                log::error!("{e:#}");
                log::logger().flush();
            } else {
                eprintln!("{name}: {e:#}");
            }
            ExitCode::from(FAILED)
        }
    }
}

pub fn out(text: &str) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{text}").context("write to stdout")
}

pub fn out_json(value: &impl serde::Serialize) -> Result<()> {
    out(&serde_json::to_string_pretty(value)?)
}

pub fn config(mut cx: Session, verb: ConfigVerb) -> Result<u8> {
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

pub fn scale(width: u32, height: u32, factor: f64) -> Scale {
    let factor = factor as f32;
    Scale {
        factor,
        width_dp: width as f32 / factor,
        height_dp: height as f32 / factor,
    }
}

pub fn or_software<T>(
    software: bool,
    mut attempt: impl FnMut(bool) -> (Result<T>, bool),
) -> Result<T> {
    let (done, made) = attempt(software);
    match done {
        Err(e) if !software && !made => {
            log::warn!("hardware surface failed, trying software: {e:#}");
            attempt(true).0
        }
        done => done,
    }
}
