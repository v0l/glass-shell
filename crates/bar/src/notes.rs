use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use notifications::center::Entry;
use notifications::hub::Status;
use serde::Serialize;
use zbus::Connection;

use crate::state::{Hub, Reading};

const EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Notes {
    pub paused: bool,
    pub history: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Pause(bool),
    Forget(u32),
    Clear,
}

#[zbus::proxy(
    interface = "io.github.v0l.GlassShell.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Daemon {
    #[zbus(no_autostart)]
    fn status(&self) -> zbus::Result<String>;
    #[zbus(no_autostart)]
    fn history(&self) -> zbus::Result<String>;
    #[zbus(no_autostart)]
    fn set_paused(&self, paused: bool) -> zbus::Result<()>;
    #[zbus(no_autostart)]
    fn forget(&self, id: u32) -> zbus::Result<bool>;
    #[zbus(no_autostart)]
    fn clear_history(&self) -> zbus::Result<()>;
}

async fn daemon(bus: &Connection) -> Result<DaemonProxy<'_>> {
    Ok(DaemonProxy::builder(bus)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?)
}

pub async fn read(bus: &Connection) -> Result<Notes> {
    let daemon = daemon(bus).await?;
    let ask = "ask the glass-shell notification daemon";
    let status: Status = serde_json::from_str(&daemon.status().await.context(ask)?)?;
    let history = serde_json::from_str(&daemon.history().await.context(ask)?)?;
    Ok(Notes {
        paused: status.paused,
        history,
    })
}

pub async fn change(change: Change) -> Result<()> {
    let bus = Connection::session()
        .await
        .context("connect to the session bus")?;
    let daemon = daemon(&bus).await?;
    match change {
        Change::Pause(paused) => daemon.set_paused(paused).await?,
        Change::Forget(id) => {
            daemon.forget(id).await?;
        }
        Change::Clear => daemon.clear_history().await?,
    }
    Ok(())
}

pub async fn watch(hub: Arc<Hub>) {
    let bus = match Connection::session().await {
        Ok(bus) => bus,
        Err(e) => {
            log::error!("notifications: {e}");
            hub.update(|s| s.notes = Reading::Failed(e.to_string()));
            return;
        }
    };
    let mut there = None;
    loop {
        let next = Reading::of(read(&bus).await);
        let now = next.ready().is_some();
        if there != Some(now) {
            match &next {
                Reading::Failed(why) => log::warn!("no notification button: {why}"),
                _ => log::info!("notification daemon found"),
            }
            there = Some(now);
        }
        hub.update(|s| s.notes = next);
        tokio::time::sleep(EVERY).await;
    }
}
