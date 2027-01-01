use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use tokio::sync::oneshot;

use crate::bluez::Bluez;
use crate::quick::Password;
use crate::state::{Hub, Reading, attempt};

const EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Adapter {
    pub name: String,
    pub alias: String,
    pub address: String,
    pub powered: bool,
    pub scanning: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Device {
    pub adapter: String,
    pub address: String,
    pub name: Option<String>,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub battery: Option<u8>,
    pub rssi: Option<i16>,
}

impl Device {
    pub fn id(&self) -> Id {
        Id {
            adapter: self.adapter.clone(),
            address: self.address.clone(),
        }
    }

    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.address)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Radio {
    pub adapters: Vec<Adapter>,
    pub devices: Vec<Device>,
}

impl Radio {
    pub fn device(&self, key: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id().key() == key)
    }

    pub fn powered(&self) -> bool {
        self.adapters.iter().any(|a| a.powered)
    }

    fn sorted(mut self) -> Radio {
        self.adapters.sort_by(|a, b| a.name.cmp(&b.name));
        self.devices.sort_by_cached_key(|d| {
            (
                !d.connected,
                !d.paired,
                d.name.is_none(),
                d.label().to_lowercase(),
                d.address.clone(),
            )
        });
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Id {
    pub adapter: String,
    pub address: String,
}

impl Id {
    pub fn key(&self) -> String {
        format!("{} {}", self.adapter, self.address)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Wanted {
    Pin,
    Passkey,
    Confirm(u32),
    Authorize,
    Show(String),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Prompt {
    pub address: String,
    pub name: String,
    pub wanted: Wanted,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Yes,
    No,
    Text(Password),
}

pub struct Talk {
    hub: Arc<Hub>,
    waiting: Mutex<Option<oneshot::Sender<Reply>>>,
}

impl Talk {
    pub fn new(hub: Arc<Hub>) -> Arc<Talk> {
        Arc::new(Talk {
            hub,
            waiting: Mutex::new(None),
        })
    }

    pub fn question(&self, address: &str, wanted: Wanted) -> oneshot::Receiver<Reply> {
        let (send, receive) = oneshot::channel();
        *self.waiting.lock().unwrap_or_else(|e| e.into_inner()) = Some(send);
        self.show(address, wanted);
        receive
    }

    pub fn show(&self, address: &str, wanted: Wanted) {
        log::info!("bluetooth: {address} asks to pair");
        self.hub.update(|s| {
            let name = s
                .bluetooth
                .ready()
                .and_then(|r| r.devices.iter().find(|d| d.address == address))
                .map_or(address, Device::label)
                .to_string();
            s.bt_prompt = Some(Prompt {
                address: address.into(),
                name,
                wanted,
            });
        });
    }

    pub fn answer(&self, reply: Reply) {
        let waiting = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let refused = reply == Reply::No;
        let sent = waiting.map(|to| to.send(reply));
        if sent.is_some() || refused {
            self.hub.update(|s| s.bt_prompt = None);
        }
    }

    pub fn settle(&self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.as_ref().is_none_or(|to| to.is_closed()) {
            waiting.take();
            self.hub.update(|s| s.bt_prompt = None);
        }
    }
}

pub trait Backend: Send + Sync {
    fn read(&self) -> Result<Radio>;
    fn power(&self, adapter: &str, on: bool) -> Result<()>;
    fn scan(&self, adapter: &str, on: bool) -> Result<()>;
    fn pair(&self, device: &Id) -> Result<()>;
    fn connect(&self, device: &Id) -> Result<()>;
    fn disconnect(&self, device: &Id) -> Result<()>;
    fn trust(&self, device: &Id, on: bool) -> Result<()>;
    fn remove(&self, device: &Id) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Power(String, bool),
    Scan(String, bool),
    Pair(Id),
    Connect(Id),
    Disconnect(Id),
    Trust(Id, bool),
    Remove(Id),
    Reply(Reply),
    Close,
}

impl Ask {
    fn doing(&self) -> String {
        match self {
            Ask::Power(a, true) => format!("turn {a} on"),
            Ask::Power(a, false) => format!("turn {a} off"),
            Ask::Scan(a, true) => format!("scan on {a}"),
            Ask::Scan(a, false) => format!("stop scanning on {a}"),
            Ask::Pair(d) => format!("pair {}", d.address),
            Ask::Connect(d) => format!("connect {}", d.address),
            Ask::Disconnect(d) => format!("disconnect {}", d.address),
            Ask::Trust(d, true) => format!("trust {}", d.address),
            Ask::Trust(d, false) => format!("stop trusting {}", d.address),
            Ask::Remove(d) => format!("remove {}", d.address),
            Ask::Reply(_) => "answer".into(),
            Ask::Close => "close".into(),
        }
    }

    fn run(&self, backend: &dyn Backend) -> Result<()> {
        match self {
            Ask::Power(a, on) => backend.power(a, *on),
            Ask::Scan(a, on) => backend.scan(a, *on),
            Ask::Pair(d) => backend.pair(d),
            Ask::Connect(d) => backend.connect(d),
            Ask::Disconnect(d) => backend.disconnect(d),
            Ask::Trust(d, on) => backend.trust(d, *on),
            Ask::Remove(d) => backend.remove(d),
            Ask::Reply(_) | Ask::Close => Ok(()),
        }
    }
}

pub fn refresh(backend: &dyn Backend, hub: &Hub) {
    let read = Reading::of(backend.read().map(Radio::sorted));
    hub.store("bluetooth", read, |s, read| s.bluetooth = read);
}

pub fn apply(backend: &dyn Backend, ask: &Ask, hub: &Hub) -> Result<()> {
    let doing = ask.doing();
    hub.update(|s| s.bt_note = Some(format!("Trying to {doing}")));
    let done = attempt("bluetooth", &doing, || {
        ask.run(backend).map_err(|e| format!("{e:#}"))
    });
    hub.update(|s| {
        s.bt_note = done
            .as_ref()
            .err()
            .map(|why| format!("Could not {doing}: {why}"));
        if matches!(ask, Ask::Pair(_)) {
            s.bt_prompt = None;
        }
    });
    refresh(backend, hub);
    done.map_err(anyhow::Error::msg)
}

pub fn watch(hub: Arc<Hub>, asks: Receiver<Ask>) {
    let talk = Talk::new(hub.clone());
    match Bluez::new(Some(talk.clone())) {
        Ok(bluez) => serve(Arc::new(bluez), &talk, &hub, asks),
        Err(e) => {
            log::warn!("bluetooth: {e:#}");
            hub.update(|s| s.bluetooth = Reading::Failed(format!("{e:#}")));
        }
    }
}

pub fn serve(backend: Arc<dyn Backend>, talk: &Talk, hub: &Arc<Hub>, asks: Receiver<Ask>) {
    loop {
        refresh(&*backend, hub);
        match asks.recv_timeout(EVERY) {
            Ok(Ask::Reply(reply)) => talk.answer(reply),
            Ok(Ask::Close) => {
                talk.answer(Reply::No);
                let scanning = hub.snapshot().bluetooth.ready().map(|r| {
                    let on = r.adapters.iter().filter(|a| a.scanning);
                    on.map(|a| a.name.clone()).collect::<Vec<_>>()
                });
                for adapter in scanning.into_iter().flatten() {
                    let _ = apply(&*backend, &Ask::Scan(adapter, false), hub);
                }
            }
            Ok(ask) => {
                let (backend, hub) = (backend.clone(), hub.clone());
                std::thread::spawn(move || {
                    let _ = apply(&*backend, &ask, &hub);
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
