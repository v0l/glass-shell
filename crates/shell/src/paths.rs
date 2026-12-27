use std::path::PathBuf;

use anyhow::{Context, Result};

const APP: &str = "glass-shell";
const SEED_ENV: &str = "GLASS_SHELL_CONFIG";

#[derive(Clone, Debug)]
pub struct Paths {
    pub seed: PathBuf,
    pub store: PathBuf,
    pub logs: PathBuf,
}

impl Paths {
    pub fn discover(seed: Option<PathBuf>) -> Result<Paths> {
        let dirs = xdg::BaseDirectories::with_prefix(APP);
        let config = dirs.get_config_home().context("no config home, set HOME")?;
        let data = dirs.get_data_home().context("no data home, set HOME")?;
        let seed = seed
            .or_else(|| std::env::var_os(SEED_ENV).map(PathBuf::from))
            .unwrap_or_else(|| config.join("config.toml"));
        Ok(Paths {
            seed,
            store: data.join("config.db"),
            logs: data.join("logs"),
        })
    }
}
