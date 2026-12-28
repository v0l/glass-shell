use std::sync::Arc;

use anyhow::{Context, Result};
use clap::ValueEnum;
use zbus::{Connection, connection, fdo};

use crate::panel::Kind;
use crate::state::Hub;

pub const NAME: &str = "io.github.v0l.GlassShell.Bar";
pub const PATH: &str = "/io/github/v0l/GlassShell/Bar";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum PanelName {
    Calendar,
    Volume,
    Network,
    System,
    Todo,
    Notifications,
    Power,
    Menu,
}

impl PanelName {
    pub fn kind(self, address: Option<String>) -> Result<Kind> {
        Ok(match self {
            PanelName::Calendar => Kind::Calendar,
            PanelName::Volume => Kind::Volume,
            PanelName::Network => Kind::Network,
            PanelName::System => Kind::System,
            PanelName::Todo => Kind::Todo,
            PanelName::Notifications => Kind::Notifications,
            PanelName::Power => Kind::Power,
            PanelName::Menu => Kind::Menu(address.context("the menu panel needs a tray address")?),
        })
    }

    fn name(self) -> String {
        self.to_possible_value()
            .map(|v| v.get_name().to_string())
            .unwrap_or_default()
    }
}

struct Bar {
    hub: Arc<Hub>,
}

#[zbus::interface(name = "io.github.v0l.GlassShell.Bar")]
impl Bar {
    fn toggle(&self, panel: &str) -> fdo::Result<()> {
        let panel = PanelName::from_str(panel, true).map_err(fdo::Error::InvalidArgs)?;
        let kind = panel
            .kind(None)
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        log::info!("asked to toggle {panel:?}");
        self.hub.update(|s| s.asked = Some(kind));
        Ok(())
    }
}

pub async fn serve(hub: Arc<Hub>) -> Result<Connection> {
    connection::Builder::session()
        .context("find the session bus")?
        .serve_at(PATH, Bar { hub })?
        .name(NAME)?
        .build()
        .await
        .context("take the bar's name on the session bus")
}

pub async fn toggle(panel: PanelName) -> Result<()> {
    let bus = Connection::session()
        .await
        .context("connect to the session bus")?;
    bus.call_method(Some(NAME), PATH, Some(NAME), "Toggle", &(panel.name(),))
        .await
        .context("is the bar running?")?;
    Ok(())
}
