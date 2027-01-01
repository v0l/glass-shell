use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::Serialize;

use crate::nm::Nm;
use crate::quick::Password;
use crate::state::{Hub, Reading};

const EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Spot {
    pub ssid: String,
    pub strength: u8,
    pub secured: bool,
    pub enterprise: bool,
    pub known: bool,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Radio {
    pub device: bool,
    pub enabled: bool,
    pub hardware_enabled: bool,
    pub networks: Vec<Spot>,
}

impl Radio {
    pub fn spot(&self, ssid: &str) -> Option<&Spot> {
        self.networks.iter().find(|s| s.ssid == ssid)
    }

    pub fn active(&self) -> Option<&Spot> {
        self.networks.iter().find(|s| s.active)
    }
}

pub trait Backend {
    fn read(&self) -> Result<Radio>;
    fn scan(&self) -> Result<()>;
    fn enable(&self, on: bool) -> Result<()>;
    fn connect(&self, ssid: &str, password: Option<&str>) -> Result<()>;
    fn disconnect(&self) -> Result<()>;
    fn forget(&self, ssid: &str) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Scan,
    Enable(bool),
    Connect(String, Option<Password>),
    Disconnect,
    Forget(String),
}

impl Ask {
    fn doing(&self) -> String {
        match self {
            Ask::Scan => "scan".into(),
            Ask::Enable(true) => "turn Wi-Fi on".into(),
            Ask::Enable(false) => "turn Wi-Fi off".into(),
            Ask::Connect(ssid, _) => format!("connect to {ssid}"),
            Ask::Disconnect => "disconnect".into(),
            Ask::Forget(ssid) => format!("forget {ssid}"),
        }
    }

    fn run(&self, backend: &dyn Backend) -> Result<()> {
        match self {
            Ask::Scan => backend.scan(),
            Ask::Enable(on) => backend.enable(*on),
            Ask::Connect(ssid, password) => {
                backend.connect(ssid, password.as_ref().map(|p| p.0.as_str()))
            }
            Ask::Disconnect => backend.disconnect(),
            Ask::Forget(ssid) => backend.forget(ssid),
        }
    }
}

pub fn refresh(backend: &dyn Backend, hub: &Hub) {
    let read = backend.read().map(|mut radio| {
        radio.networks.retain(|s| !s.ssid.is_empty());
        radio
            .networks
            .sort_by_key(|s| (!s.active, u8::MAX - s.strength, s.ssid.clone()));
        radio
    });
    let read = Reading::of(read);
    let failed = match &read {
        Reading::Failed(why) => Some(why.clone()),
        _ => None,
    };
    if hub.update(|s| s.wifi = read)
        && let Some(why) = failed
    {
        log::warn!("wifi: {why}");
    }
}

pub fn apply(backend: &dyn Backend, ask: &Ask, hub: &Hub) -> Result<()> {
    let doing = ask.doing();
    let started = Instant::now();
    log::info!("wifi: {doing}");
    hub.update(|s| s.wifi_note = Some(format!("Trying to {doing}")));
    let done = ask.run(backend).map_err(|e| {
        let why = format!("{e:#}");
        match ask {
            Ask::Connect(_, Some(p)) if !p.0.is_empty() => why.replace(p.0.as_str(), "<redacted>"),
            _ => why,
        }
    });
    match &done {
        Ok(()) => log::info!("wifi: {doing} done after {:?}", started.elapsed()),
        Err(why) => log::error!("wifi: {doing} failed after {:?}: {why}", started.elapsed()),
    }
    hub.update(|s| {
        s.wifi_note = done
            .as_ref()
            .err()
            .map(|why| format!("Could not {doing}: {why}"));
        if done.is_ok() && matches!(ask, Ask::Connect(..) | Ask::Disconnect | Ask::Forget(_)) {
            s.wifi_pick = None;
        }
    });
    refresh(backend, hub);
    done.map_err(anyhow::Error::msg)
}

pub fn watch(hub: Arc<Hub>, asks: Receiver<Ask>) {
    match Nm::new() {
        Ok(nm) => serve(&nm, &hub, asks),
        Err(e) => {
            log::warn!("wifi: {e:#}");
            hub.update(|s| s.wifi = Reading::Failed(format!("{e:#}")));
        }
    }
}

pub fn serve(backend: &dyn Backend, hub: &Hub, asks: Receiver<Ask>) {
    loop {
        refresh(backend, hub);
        match asks.recv_timeout(EVERY) {
            Ok(ask) => {
                let _ = apply(backend, &ask, hub);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
