use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;

use crate::apps::{App, Env};

const TERMINAL_EXEC: &str = "xdg-terminal-exec";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Terminal {
    pub command: Vec<String>,
    pub source: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub argv: Vec<String>,
    pub dir: Option<PathBuf>,
}

pub fn terminal(configured: &[String], variable: Option<&str>, env: &Env) -> Option<Terminal> {
    let found = |command: Vec<String>, source| Some(Terminal { command, source });
    if !configured.is_empty() {
        return found(configured.to_vec(), "launcher.terminal");
    }
    if let Some(name) = variable.filter(|n| env.program(n).is_some()) {
        return found(vec![name.into(), "-e".into()], "TERMINAL");
    }
    env.program(TERMINAL_EXEC)?;
    found(vec![TERMINAL_EXEC.into()], TERMINAL_EXEC)
}

pub fn plan(app: &App, terminal: Option<&Terminal>) -> Result<Plan> {
    let mut argv = Vec::new();
    if app.terminal {
        let t = terminal.ok_or_else(|| {
            anyhow!(
                "{} runs in a terminal and none is known, set launcher.terminal",
                app.name
            )
        })?;
        argv.extend(t.command.iter().cloned());
    }
    argv.extend(app.exec.iter().cloned());
    if argv.is_empty() {
        bail!("{} has no command", app.id);
    }
    Ok(Plan {
        argv,
        dir: app.dir.clone(),
    })
}

pub fn command_plan(line: &str) -> Result<Plan> {
    if line.trim().is_empty() {
        bail!("Type a command first");
    }
    Ok(Plan {
        argv: vec!["sh".into(), "-c".into(), line.into()],
        dir: None,
    })
}

pub fn run_command(line: &str) -> Result<u32> {
    let ran = command_plan(line).and_then(|p| spawn(&p));
    match &ran {
        Ok(pid) => log::info!("ran a command as pid {pid}"),
        Err(e) => log::error!("the command was not run: {e:#}"),
    }
    ran
}

pub fn spawn(plan: &Plan) -> Result<u32> {
    let program = &plan.argv[0];
    let mut command = Command::new(program);
    command
        .args(&plan.argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(dir) = &plan.dir {
        command.current_dir(dir);
    }
    let child = command
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
    Ok(child.id())
}

pub fn launch(app: &App, terminal: Option<&Terminal>) -> Result<u32> {
    let launched = plan(app, terminal).and_then(|p| Ok((spawn(&p)?, p)));
    match launched {
        Ok((pid, p)) => {
            log::info!("launched {} as {} pid {pid}", app.id, p.argv[0]);
            Ok(pid)
        }
        Err(e) => {
            log::error!("launch {} failed: {e:#}", app.id);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exec: &[&str], terminal: bool) -> App {
        App {
            id: "a".into(),
            name: "A".into(),
            generic: String::new(),
            keywords: Vec::new(),
            exec: exec.iter().map(|s| s.to_string()).collect(),
            terminal,
            icon: None,
            dir: None,
            file: PathBuf::new(),
            desktop_names: Vec::new(),
        }
    }

    fn env() -> Env {
        Env {
            dirs: Vec::new(),
            locales: Vec::new(),
            desktops: Vec::new(),
            path: "/usr/bin:/bin".into(),
        }
    }

    #[test]
    fn the_terminal_comes_from_the_setting_then_the_variable() {
        let set = vec!["foot".to_string()];
        assert_eq!(
            terminal(&set, Some("sh"), &env()).unwrap().source,
            "launcher.terminal"
        );
        let from_env = terminal(&[], Some("sh"), &env()).unwrap();
        assert_eq!(from_env.command, ["sh", "-e"]);
        assert_ne!(
            terminal(&[], Some("no-such-terminal"), &env()).map(|t| t.source),
            Some("TERMINAL")
        );
    }

    #[test]
    fn a_terminal_app_is_wrapped_or_refused() {
        let t = Terminal {
            command: vec!["foot".into()],
            source: "launcher.terminal",
        };
        assert_eq!(
            plan(&app(&["htop"], true), Some(&t)).unwrap().argv,
            ["foot", "htop"]
        );
        assert_eq!(
            plan(&app(&["htop"], false), Some(&t)).unwrap().argv,
            ["htop"]
        );
        let refused = plan(&app(&["htop"], true), None).unwrap_err().to_string();
        assert!(refused.contains("launcher.terminal"), "{refused}");
    }

    #[test]
    fn a_program_that_cannot_start_is_an_error_naming_it() {
        let error = launch(&app(&["/no/such/program"], false), None).unwrap_err();
        assert!(format!("{error:#}").contains("/no/such/program"));
    }
}
