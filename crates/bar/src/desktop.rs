use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_lite::StreamExt;
use hyprland::data::{Client, Clients, Monitors, Workspaces};
use hyprland::dispatch::{Dispatch, DispatchType, WorkspaceIdentifierWithSpecial};
use hyprland::event_listener::{Event, EventStream};
use hyprland::shared::{HyprData, HyprDataActiveOptional, HyprDataVec};
use serde::Serialize;

use crate::state::{Hub, Reading};

const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Monitor {
    pub name: String,
    pub focused: bool,
    pub active: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Workspace {
    pub id: i32,
    pub name: String,
    pub monitor: String,
    pub windows: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Desktop {
    pub monitors: Vec<Monitor>,
    pub workspaces: Vec<Workspace>,
    pub title: String,
    pub urgent: BTreeSet<i32>,
}

impl Desktop {
    pub fn on(&self, output: &str) -> impl Iterator<Item = &Workspace> {
        self.workspaces
            .iter()
            .filter(move |w| w.id > 0 && w.monitor == output)
    }

    pub fn focused(&self, output: &str) -> Option<i32> {
        self.monitors
            .iter()
            .find(|m| m.name == output && m.focused)
            .map(|m| m.active)
    }

    fn keep_urgent(&mut self, before: &BTreeSet<i32>) {
        self.urgent.extend(before);
        let shown: Vec<i32> = self.monitors.iter().map(|m| m.active).collect();
        let exists: Vec<i32> = self.workspaces.iter().map(|w| w.id).collect();
        self.urgent
            .retain(|id| !shown.contains(id) && exists.contains(id));
    }
}

pub fn read() -> Result<Desktop> {
    let monitors: Vec<Monitor> = Monitors::get()
        .context("read the Hyprland monitors")?
        .to_vec()
        .into_iter()
        .map(|m| Monitor {
            name: m.name,
            focused: m.focused,
            active: m.active_workspace.id,
        })
        .collect();
    let mut workspaces: Vec<Workspace> = Workspaces::get()
        .context("read the Hyprland workspaces")?
        .to_vec()
        .into_iter()
        .map(|w| Workspace {
            id: w.id,
            name: w.name,
            monitor: w.monitor,
            windows: w.windows,
        })
        .collect();
    workspaces.sort_by_key(|w| w.id);
    let focused = monitors.iter().find(|m| m.focused).map(|m| m.active);
    let title = Client::get_active()
        .context("read the active Hyprland window")?
        .filter(|c| Some(c.workspace.id) == focused)
        .map(|c| c.title)
        .unwrap_or_default();
    Ok(Desktop {
        monitors,
        workspaces,
        title,
        urgent: BTreeSet::new(),
    })
}

fn publish(hub: &Hub, urgent: Option<i32>) {
    let mut next = Reading::of(read());
    hub.update(|s| {
        if let Reading::Ready(desktop) = &mut next {
            let mut before = s
                .desktop
                .ready()
                .map(|d| d.urgent.clone())
                .unwrap_or_default();
            before.extend(urgent);
            desktop.keep_urgent(&before);
        }
        s.desktop = next;
    });
}

fn workspace_of(address: &hyprland::shared::Address) -> Option<i32> {
    Clients::get()
        .ok()?
        .to_vec()
        .into_iter()
        .find(|c| &c.address == address)
        .map(|c| c.workspace.id)
}

pub async fn watch(hub: Arc<Hub>) {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        log::info!("no HYPRLAND_INSTANCE_SIGNATURE, workspaces and window title are hidden");
        hub.update(|s| s.desktop = Reading::Failed("not running under Hyprland".into()));
        return;
    }
    let mut failing = false;
    loop {
        let mut events = EventStream::new();
        publish(&hub, None);
        while let Some(event) = events.next().await {
            match event {
                Ok(Event::UrgentStateChanged(address)) => publish(&hub, workspace_of(&address)),
                Ok(_) => publish(&hub, None),
                Err(e) => {
                    if !failing {
                        log::warn!("Hyprland events: {e}");
                    }
                    failing = true;
                    break;
                }
            }
        }
        tokio::time::sleep(RETRY).await;
    }
}

fn dispatch(to: WorkspaceIdentifierWithSpecial<'_>) -> Result<()> {
    Dispatch::call(DispatchType::Workspace(to)).context("ask Hyprland to switch workspace")
}

pub fn switch(id: i32) -> Result<()> {
    dispatch(WorkspaceIdentifierWithSpecial::Id(id))
}

pub fn step(by: i32) -> Result<()> {
    dispatch(WorkspaceIdentifierWithSpecial::RelativeOpen(by))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_urgent_workspace_stays_marked_until_it_is_shown() {
        let ws = |id| Workspace {
            id,
            name: id.to_string(),
            monitor: "DP-1".into(),
            windows: 1,
        };
        let mut desktop = Desktop {
            monitors: vec![Monitor {
                name: "DP-1".into(),
                focused: true,
                active: 1,
            }],
            workspaces: vec![ws(1), ws(2)],
            ..Desktop::default()
        };
        desktop.keep_urgent(&BTreeSet::from([2, 9]));
        assert_eq!(desktop.urgent, BTreeSet::from([2]));
        desktop.monitors[0].active = 2;
        desktop.keep_urgent(&BTreeSet::new());
        assert!(desktop.urgent.is_empty());
    }
}
