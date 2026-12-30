use std::path::PathBuf;

use anyhow::{Context, Result};
use glass_shell::apps::{App, Catalog, Env, scan};

const DIR: &str = "wayland-sessions";

#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub cmd: Vec<String>,
    pub env: Vec<String>,
}

pub fn dirs() -> Vec<PathBuf> {
    xdg::BaseDirectories::new()
        .get_data_dirs()
        .into_iter()
        .map(|dir| dir.join(DIR))
        .collect()
}

pub fn read() -> Catalog {
    scan(&Env {
        dirs: dirs(),
        ..Env::read()
    })
}

pub fn pick(sessions: &[App], wanted: &str) -> Option<usize> {
    let id = wanted.strip_suffix(".desktop").unwrap_or(wanted);
    sessions.iter().position(|s| s.id == id)
}

pub fn start(session: &App) -> Result<Start> {
    let cmd = session
        .exec
        .iter()
        .map(|arg| {
            shlex::try_quote(arg)
                .map(|a| a.into_owned())
                .with_context(|| format!("the Exec line of {} cannot be quoted", session.id))
        })
        .collect::<Result<_>>()?;
    let desktop = session.desktop_names.first().unwrap_or(&session.id);
    let mut env = vec![
        "XDG_SESSION_TYPE=wayland".to_string(),
        format!("XDG_SESSION_DESKTOP={desktop}"),
    ];
    if !session.desktop_names.is_empty() {
        env.push(format!(
            "XDG_CURRENT_DESKTOP={}",
            session.desktop_names.join(":")
        ));
    }
    Ok(Start { cmd, env })
}
