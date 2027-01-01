use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use anyhow::{Context, Result};
use clap::Subcommand;
use glass_shell::audio::{Backend, Server, Target};
use glass_shell::config::BarSettings;
use serde::Serialize;
use system_tray::client::Client;
use tokio::runtime::Handle;
use tokio::sync::watch;
use wl_clipboard_rs::copy::{MimeType, Options, Source};

use crate::session::{self, Power};
use crate::{CLIENT, desktop, notes, system, todo, tray};

#[derive(Clone, Debug, PartialEq, Serialize, Subcommand)]
pub enum Command {
    #[command(about = "Add a task to the todo list")]
    TodoAdd { text: String },
    #[command(about = "Tick or untick a task, counted from 0")]
    TodoToggle { at: usize },
    #[command(about = "Remove a task, counted from 0")]
    TodoRemove { at: usize },
    #[command(about = "Remove the ticked tasks")]
    TodoClear,
    #[command(about = "Pause or resume notifications")]
    NotesPause {
        #[arg(action = clap::ArgAction::Set)]
        paused: bool,
    },
    #[command(about = "Remove one notification from the history")]
    NotesForget { id: u32 },
    #[command(about = "Clear the notification history")]
    NotesClear,
    #[command(about = "Lock, suspend, log out, reboot or shut down")]
    Power { action: Power },
    #[command(about = "Choose a fan profile")]
    FanProfile { profile: String },
    #[command(about = "Step the fan profile, -1 or 1")]
    FanStep {
        #[arg(allow_hyphen_values = true)]
        by: i32,
    },
    #[command(about = "Open the system monitor")]
    SystemMonitor,
    #[command(about = "Switch to a workspace")]
    Workspace { id: i32 },
    #[command(about = "Step through the open workspaces, -1 or 1")]
    WorkspaceStep {
        #[arg(allow_hyphen_values = true)]
        by: i32,
    },
    #[command(about = "Set a volume, target is sink:NAME, source:NAME or stream:INDEX")]
    Volume { target: Target, percent: u32 },
    #[command(about = "Mute or unmute a target")]
    Mute { target: Target },
    #[command(about = "Make a sink or source the default")]
    Default { target: Target },
    #[command(about = "Switch a sound card to a profile")]
    Profile { card: String, profile: String },
    #[command(about = "Left click a tray item")]
    TrayActivate { address: String },
    #[command(about = "Middle click a tray item")]
    TraySecondary { address: String },
    #[command(about = "Scroll over a tray item")]
    TrayScroll {
        address: String,
        #[arg(allow_hyphen_values = true)]
        delta: i32,
    },
    #[command(about = "Ask a tray item to fill its menu")]
    TrayOpen { address: String },
    #[command(about = "Open the mixer from bar.mixer")]
    Mixer,
    #[command(about = "Choose an entry of a tray menu")]
    TrayChoose { address: String, id: i32 },
    #[command(about = "Copy text to the clipboard")]
    Copy { text: String },
    #[command(about = "Open the network editor from bar.network_editor")]
    EditNetwork,
}

impl Command {
    pub fn summary(&self) -> String {
        match self {
            Command::Copy { .. } => "copy an address".into(),
            Command::TodoAdd { .. } => "add a task".into(),
            other => format!("{other:?}"),
        }
    }
}

pub type Tray = watch::Receiver<Option<Arc<Client>>>;

async fn client(mut tray: Tray) -> Result<Arc<Client>> {
    let found = tray
        .wait_for(Option::is_some)
        .await
        .context("the tray host is not running")?;
    found.clone().context("the tray host is not running")
}

pub fn spawn_program(argv: &[String]) -> Result<std::process::Child> {
    let (program, rest) = argv.split_first().context("no program set")?;
    std::process::Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("start {program}"))
}

pub fn start_program(argv: &[String]) -> Result<u32> {
    let mut child = spawn_program(argv)?;
    let pid = child.id();
    std::thread::spawn(move || child.wait());
    Ok(pid)
}

pub fn run(command: &Command, settings: &BarSettings, runtime: &Handle, tray: &Tray) -> Result<()> {
    match command {
        Command::Workspace { id } => desktop::switch(*id),
        Command::WorkspaceStep { by } => desktop::step(*by),
        Command::Volume { .. }
        | Command::Mute { .. }
        | Command::Default { .. }
        | Command::Profile { .. } => sound(&Server::new(CLIENT), command, settings),
        Command::TrayActivate { address } => runtime.block_on(tray::activate(address)),
        Command::TraySecondary { address } => runtime.block_on(tray::secondary(address)),
        Command::TrayScroll { address, delta } => runtime.block_on(tray::scroll(address, *delta)),
        Command::TrayOpen { address } => runtime
            .block_on(async { tray::about_to_show(&*client(tray.clone()).await?, address).await }),
        Command::Mixer => start_program(&settings.mixer).map(|_| ()),
        Command::TrayChoose { address, id } => runtime
            .block_on(async { tray::choose(&*client(tray.clone()).await?, address, *id).await }),
        Command::Copy { text } => {
            let mut options = Options::new();
            options.foreground(false);
            options
                .copy(
                    Source::Bytes(text.clone().into_bytes().into()),
                    MimeType::Text,
                )
                .context("copy to the clipboard")
        }
        Command::EditNetwork => start_program(&settings.network_editor).map(|_| ()),
        Command::TodoAdd { text } => change_todo(settings, &todo::Change::Add(text.clone())),
        Command::TodoToggle { at } => change_todo(settings, &todo::Change::Toggle(*at)),
        Command::TodoRemove { at } => change_todo(settings, &todo::Change::Remove(*at)),
        Command::TodoClear => change_todo(settings, &todo::Change::ClearDone),
        Command::NotesPause { paused } => {
            runtime.block_on(notes::change(notes::Change::Pause(*paused)))
        }
        Command::NotesForget { id } => runtime.block_on(notes::change(notes::Change::Forget(*id))),
        Command::NotesClear => runtime.block_on(notes::change(notes::Change::Clear)),
        Command::Power { action } => runtime.block_on(session::run(*action, settings)),
        Command::FanProfile { profile } => system::set_profile(settings.fan_dir.as_ref(), profile),
        Command::FanStep { by } => {
            let now = jiff::Timestamp::now().as_second() as f64;
            let fans = system::read_fans(settings.fan_dir.as_ref(), now)
                .context("the fan control is not running")?;
            system::set_profile(
                settings.fan_dir.as_ref(),
                system::stepped(&fans.profile, *by),
            )
        }
        Command::SystemMonitor => start_program(&settings.system_monitor).map(|_| ()),
    }
}

pub fn sound(backend: &dyn Backend, command: &Command, settings: &BarSettings) -> Result<()> {
    match command {
        Command::Volume { target, percent } => {
            backend.set_volume(target, (*percent).min(settings.volume_max))
        }
        Command::Mute { target } => backend.toggle_mute(target),
        Command::Default { target } => backend.set_default(target),
        Command::Profile { card, profile } => backend.set_profile(card, profile),
        other => anyhow::bail!("{} is not a sound command", other.summary()),
    }
}

fn change_todo(settings: &BarSettings, change: &todo::Change) -> Result<()> {
    todo::change(&todo::path(settings)?, change)
}

#[derive(Clone)]
pub struct Runner(Sender<Command>);

impl Runner {
    pub fn start(settings: BarSettings, runtime: Handle, tray: Tray) -> Runner {
        let (send, receive) = channel::<Command>();
        std::thread::spawn(move || {
            for command in receive {
                log::info!("run {}", command.summary());
                if let Err(e) = run(&command, &settings, &runtime, &tray) {
                    log::error!("{}: {e:#}", command.summary());
                }
            }
        });
        Runner(send)
    }

    pub fn to(send: Sender<Command>) -> Runner {
        Runner(send)
    }

    pub fn send(&self, command: Command) {
        if self.0.send(command).is_err() {
            log::error!("the command thread has stopped");
        }
    }
}
