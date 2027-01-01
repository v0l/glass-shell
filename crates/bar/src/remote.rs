use std::sync::Arc;

use std::time::Duration;

use anyhow::{Context, Result};
use clap::ValueEnum;
use zbus::{Connection, connection, fdo};

use crate::panel::Kind;
use crate::state::{Hub, Lit};

pub use glass_shell::bar::{NAME, PATH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum PanelName {
    Calendar,
    Volume,
    Battery,
    Network,
    Bluetooth,
    System,
    Todo,
    Notifications,
    Power,
    Menu,
    Quick,
}

impl PanelName {
    pub fn kind(self, address: Option<String>) -> Result<Kind> {
        Ok(match self {
            PanelName::Calendar => Kind::Calendar,
            PanelName::Volume => Kind::Volume,
            PanelName::Battery => Kind::Battery,
            PanelName::Network => Kind::Network,
            PanelName::Bluetooth => Kind::Bluetooth,
            PanelName::System => Kind::System,
            PanelName::Todo => Kind::Todo,
            PanelName::Notifications => Kind::Notifications,
            PanelName::Power => Kind::Power,
            PanelName::Quick => Kind::Quick,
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
    lights: u64,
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

    fn light(&mut self, panel: &str, millis: u32) -> fdo::Result<()> {
        let panel = PanelName::from_str(panel, true).map_err(fdo::Error::InvalidArgs)?;
        let kind = panel
            .kind(None)
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        self.lights += 1;
        let serial = self.lights;
        log::debug!("light {panel:?} for {millis}ms");
        let lit = (millis > 0).then_some(Lit { kind, serial });
        self.hub.update(|s| s.lit = lit);
        if millis > 0 {
            let hub = self.hub.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(millis.into())).await;
                hub.update(|s| {
                    s.lit.take_if(|l| l.serial == serial);
                });
            });
        }
        Ok(())
    }
}

pub async fn serve(hub: Arc<Hub>) -> Result<Connection> {
    connection::Builder::session()
        .context("find the session bus")?
        .serve_at(PATH, Bar { hub, lights: 0 })?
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
