use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use system_tray::client::{ActivateRequest, Client};
use system_tray::item::StatusNotifierItem;
use system_tray::menu::{MenuItem, MenuType, ToggleState, ToggleType, TrayMenu};
use tokio::sync::broadcast::error::RecvError;

use crate::state::{Hub, Reading};

const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const DEFAULT_PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const CALL_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pixmap {
    pub width: i32,
    pub height: i32,
    #[serde(skip)]
    pub argb: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Art {
    pub name: Option<String>,
    pub theme_path: Option<String>,
    pub pixmaps: Vec<Pixmap>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub depth: u8,
    pub enabled: bool,
    pub separator: bool,
    pub checked: bool,
    pub parent: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrayItem {
    pub address: String,
    pub title: String,
    pub art: Art,
    pub menu_path: Option<String>,
    pub menu_only: bool,
    pub menu: Vec<Entry>,
}

fn flatten(items: &[MenuItem], depth: u8, out: &mut Vec<Entry>) {
    for item in items.iter().filter(|i| i.visible) {
        out.push(Entry {
            id: item.id,
            label: unmnemonic(item.label.as_deref().unwrap_or_default()),
            depth,
            enabled: item.enabled,
            separator: item.menu_type == MenuType::Separator,
            checked: item.toggle_type != ToggleType::CannotBeToggled
                && item.toggle_state == ToggleState::On,
            parent: !item.submenu.is_empty(),
        });
        flatten(&item.submenu, depth.saturating_add(1), out);
    }
}

pub fn unmnemonic(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        if c == '_' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

fn item(address: &str, sni: &StatusNotifierItem, menu: Option<&TrayMenu>) -> TrayItem {
    let title = sni
        .tool_tip
        .as_ref()
        .map(|t| t.title.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| sni.title.clone().filter(|t| !t.is_empty()))
        .unwrap_or_else(|| sni.id.clone());
    let mut entries = Vec::new();
    if let Some(menu) = menu {
        flatten(&menu.submenus, 0, &mut entries);
    }
    TrayItem {
        address: address.into(),
        title,
        art: Art {
            name: sni.icon_name.clone().filter(|n| !n.is_empty()),
            theme_path: sni.icon_theme_path.clone().filter(|n| !n.is_empty()),
            pixmaps: sni
                .icon_pixmap
                .iter()
                .flatten()
                .map(|p| Pixmap {
                    width: p.width,
                    height: p.height,
                    argb: p.pixels.clone(),
                })
                .collect(),
        },
        menu_path: sni.menu.clone(),
        menu_only: sni.item_is_menu,
        menu: entries,
    }
}

pub fn items(client: &Client) -> Vec<TrayItem> {
    let map = client.items();
    let map = map.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<TrayItem> = map
        .iter()
        .map(|(address, (sni, menu))| item(address, sni, menu.as_ref()))
        .collect();
    out.sort_by(|a, b| a.address.cmp(&b.address));
    out
}

pub async fn connect() -> Result<Arc<Client>> {
    Ok(Arc::new(
        Client::new().await.context("start the tray host")?,
    ))
}

pub async fn watch(client: Arc<Client>, hub: Arc<Hub>) {
    let mut events = client.subscribe();
    let mut count = usize::MAX;
    loop {
        let now = items(&client);
        if now.len() != count {
            count = now.len();
            log::info!("{count} tray items");
        }
        hub.update(|s| s.tray = Reading::Ready(now));
        match events.recv().await {
            Ok(_) => {}
            Err(RecvError::Lagged(n)) => log::warn!("tray: skipped {n} events"),
            Err(RecvError::Closed) => break,
        }
    }
    hub.update(|s| s.tray = Reading::Failed("the tray host stopped".into()));
}

fn find<'a>(all: &'a [TrayItem], address: &str) -> Result<&'a TrayItem> {
    all.iter()
        .find(|i| i.address == address)
        .ok_or_else(|| anyhow!("no tray item {address}, see `bar check`"))
}

pub fn object_path(registered: &[String], address: &str) -> String {
    registered
        .iter()
        .filter_map(|r| r.strip_prefix(address))
        .find(|path| path.starts_with('/'))
        .unwrap_or(DEFAULT_PATH)
        .to_string()
}

async fn call_item<B>(address: &str, method: &str, body: &B) -> Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let bus = zbus::Connection::session()
        .await
        .context("connect to the session bus")?;
    let registered: Vec<String> = zbus::Proxy::new(&bus, WATCHER, WATCHER_PATH, WATCHER)
        .await?
        .get_property("RegisteredStatusNotifierItems")
        .await
        .context("ask the tray watcher for its items")?;
    let path = object_path(&registered, address);
    let call = bus.call_method(
        Some(address),
        path.as_str(),
        Some(ITEM_INTERFACE),
        method,
        body,
    );
    tokio::time::timeout(CALL_TIMEOUT, call)
        .await
        .with_context(|| format!("the tray item did not answer {method}"))?
        .with_context(|| format!("{method} on {address}{path}"))?;
    Ok(())
}

pub async fn activate(address: &str) -> Result<()> {
    call_item(address, "Activate", &(0i32, 0i32)).await
}

pub async fn secondary(address: &str) -> Result<()> {
    call_item(address, "SecondaryActivate", &(0i32, 0i32)).await
}

pub async fn scroll(address: &str, delta: i32) -> Result<()> {
    call_item(address, "Scroll", &(delta, "vertical")).await
}

pub async fn about_to_show(client: &Client, address: &str) -> Result<()> {
    let all = items(client);
    let found = find(&all, address)?;
    let Some(menu) = found.menu_path.clone() else {
        return Ok(());
    };
    if let Err(e) = client
        .about_to_show_menuitem(found.address.clone(), menu, 0)
        .await
    {
        log::debug!("tray item {address} has no AboutToShow: {e}");
    }
    Ok(())
}

pub async fn choose(client: &Client, address: &str, id: i32) -> Result<()> {
    let all = items(client);
    let found = find(&all, address)?;
    let menu_path = found
        .menu_path
        .clone()
        .with_context(|| format!("tray item {address} has no menu"))?;
    client
        .activate(ActivateRequest::MenuItem {
            address: found.address.clone(),
            menu_path,
            submenu_id: id,
        })
        .await
        .context("choose the menu entry")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_called_at_the_path_it_registered() {
        let registered = [
            ":1.5/org/ayatana/NotificationItem/nm".to_string(),
            ":1.52".to_string(),
        ];
        assert_eq!(
            object_path(&registered, ":1.5"),
            "/org/ayatana/NotificationItem/nm"
        );
        assert_eq!(object_path(&registered, ":1.52"), DEFAULT_PATH);
        assert_eq!(object_path(&registered, ":1.9"), DEFAULT_PATH);
    }

    #[test]
    fn menu_labels_drop_the_mnemonic_marks() {
        assert_eq!(unmnemonic("_Quit"), "Quit");
        assert_eq!(unmnemonic("a__b"), "a_b");
        assert_eq!(unmnemonic("end_"), "end");
    }
}
