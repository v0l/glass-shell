use anyhow::{Context, Result};
use clap::ValueEnum;
use glass_shell::config::BarSettings;
use hyprland::dispatch::{Dispatch, DispatchType};
use serde::Serialize;
use zbus::Connection;

use crate::command::start_program;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ValueEnum)]
pub enum Power {
    Lock,
    Suspend,
    LogOut,
    Reboot,
    ShutDown,
}

impl Power {
    pub const ALL: [Power; 5] = [
        Power::Lock,
        Power::Suspend,
        Power::LogOut,
        Power::Reboot,
        Power::ShutDown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Power::Lock => "Lock",
            Power::Suspend => "Suspend",
            Power::LogOut => "Log out",
            Power::Reboot => "Reboot",
            Power::ShutDown => "Shut down",
        }
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    fn suspend(&self, interactive: bool) -> zbus::Result<()>;
    fn reboot(&self, interactive: bool) -> zbus::Result<()>;
    fn power_off(&self, interactive: bool) -> zbus::Result<()>;
}

async fn logind(action: Power) -> Result<()> {
    let bus = Connection::system()
        .await
        .context("connect to the system bus")?;
    let login = LoginProxy::new(&bus).await?;
    match action {
        Power::Suspend => login.suspend(true).await,
        Power::Reboot => login.reboot(true).await,
        _ => login.power_off(true).await,
    }
    .with_context(|| format!("ask logind to {}", action.label().to_lowercase()))
}

pub async fn run(action: Power, settings: &BarSettings) -> Result<()> {
    match action {
        Power::Lock => start_program(&settings.lock).map(|_| ()),
        Power::LogOut => Dispatch::call_async(DispatchType::Exit)
            .await
            .context("ask Hyprland to exit"),
        Power::Suspend | Power::Reboot | Power::ShutDown => logind(action).await,
    }
}
