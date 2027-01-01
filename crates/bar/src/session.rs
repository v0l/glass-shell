use anyhow::{Context, Result};
use clap::ValueEnum;
use glass_shell::config::BarSettings;
use glass_shell::power::{self, Logind};
use hyprland::dispatch::{Dispatch, DispatchType};
use serde::Serialize;

use crate::command::start_program;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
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

pub async fn run(action: Power, settings: &BarSettings) -> Result<()> {
    match action {
        Power::Lock => start_program(&settings.lock).map(|_| ()),
        Power::LogOut => Dispatch::call_async(DispatchType::Exit)
            .await
            .context("ask Hyprland to exit"),
        Power::Suspend => power::ask(Logind::Suspend).await,
        Power::Reboot => power::ask(Logind::Reboot).await,
        Power::ShutDown => power::ask(Logind::PowerOff).await,
    }
}
