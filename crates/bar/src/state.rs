use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use glass_shell::audio::Audio;
use serde::Serialize;

use crate::desktop::Desktop;
use crate::devices::Devices;
use crate::net::Network;
use crate::notes::Notes;
use crate::panel::Kind;
use crate::power::Battery;
use crate::system::Stats;
use crate::todo::Item;
use crate::tray::TrayItem;
use crate::wifi::Radio;
use crate::{bluetooth, wifi};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reading<T> {
    #[default]
    Waiting,
    Ready(T),
    Failed(String),
}

impl<T> Reading<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Reading::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub fn of(result: anyhow::Result<T>) -> Reading<T> {
        match result {
            Ok(v) => Reading::Ready(v),
            Err(e) => Reading::Failed(format!("{e:#}")),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct State {
    pub desktop: Reading<Desktop>,
    pub tray: Reading<Vec<TrayItem>>,
    pub network: Reading<Network>,
    pub wifi: Reading<Radio>,
    #[serde(skip)]
    pub wifi_pick: Option<String>,
    #[serde(skip)]
    pub wifi_note: Option<String>,
    pub bluetooth: Reading<bluetooth::Radio>,
    #[serde(skip)]
    pub bt_pick: Option<String>,
    #[serde(skip)]
    pub bt_note: Option<String>,
    #[serde(skip)]
    pub bt_prompt: Option<bluetooth::Prompt>,
    pub devices: Devices,
    pub audio: Reading<Audio>,
    pub battery: Reading<Option<Battery>>,
    pub system: Reading<Stats>,
    pub todo: Reading<Vec<Item>>,
    pub notes: Reading<Notes>,
    #[serde(skip)]
    pub demo: crate::quick::DemoState,
    #[serde(skip)]
    pub open: Option<Shown>,
    #[serde(skip)]
    pub asked: Option<Kind>,
    #[serde(skip)]
    pub lit: Option<Lit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lit {
    pub kind: Kind,
    pub serial: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub kind: Kind,
    pub output: String,
    pub serial: u64,
}

fn told<T>(reading: &Reading<T>, ready: impl FnOnce(&T) -> String) -> Option<String> {
    match reading {
        Reading::Waiting => None,
        Reading::Ready(value) => Some(ready(value)),
        Reading::Failed(why) => Some(format!("failed: {why}")),
    }
}

impl State {
    pub fn log_lines(&self) -> [(&'static str, Option<String>); 11] {
        [
            (
                "bluetooth",
                told(&self.bluetooth, |b| {
                    format!(
                        "{} adapters, {} devices, {} connected",
                        b.adapters.len(),
                        b.devices.len(),
                        b.devices.iter().filter(|d| d.connected).count()
                    )
                }),
            ),
            (
                "screens",
                told(&self.devices.screens, |s| {
                    format!("{} found, {} skipped", s.found.len(), s.skipped.len())
                }),
            ),
            (
                "power profiles",
                told(&self.devices.profiles, |p| match p {
                    Some(p) => format!("{} of {}", p.active, p.offered.join(", ")),
                    None => "none".into(),
                }),
            ),
            (
                "media players",
                told(&self.devices.players, |p| format!("{} players", p.len())),
            ),
            (
                "power actions",
                told(&self.devices.actions, |a| format!("{a:?}")),
            ),
            (
                "wifi",
                told(&self.wifi, |w| match (w.device, w.enabled) {
                    (false, _) => "no adapter".into(),
                    (true, false) => "off".into(),
                    (true, true) => format!(
                        "{} networks, connected {}",
                        w.networks.len(),
                        w.active().is_some()
                    ),
                }),
            ),
            (
                "desktop",
                told(&self.desktop, |d| {
                    format!(
                        "{} monitors, {} workspaces",
                        d.monitors.len(),
                        d.workspaces.len()
                    )
                }),
            ),
            ("tray", told(&self.tray, |t| format!("{} items", t.len()))),
            (
                "network",
                told(&self.network, |n| {
                    format!(
                        "{} interfaces, default route {:?}",
                        n.interfaces.len(),
                        n.default
                    )
                }),
            ),
            (
                "audio",
                told(&self.audio, |a| {
                    format!("{}, default sink {}", a.server, a.default_sink)
                }),
            ),
            (
                "battery",
                told(&self.battery, |b| match b {
                    Some(b) => format!("{}% {}", b.percent, b.flow.words()),
                    None => "none".into(),
                }),
            ),
        ]
    }
}

pub type Wake = Arc<dyn Fn() + Send + Sync + 'static>;

#[derive(Default)]
pub struct Hub {
    state: Mutex<State>,
    generation: AtomicU64,
    wakes: Mutex<Vec<(u64, Wake)>>,
    next: AtomicU64,
    pub wifi: Mailbox<wifi::Ask>,
    pub bluetooth: Mailbox<bluetooth::Ask>,
    pub devices: Mailbox<crate::devices::Ask>,
}

pub struct Mailbox<T>(Mutex<Option<Sender<T>>>);

impl<T> Default for Mailbox<T> {
    fn default() -> Self {
        Mailbox(Mutex::new(None))
    }
}

impl<T> Mailbox<T> {
    pub fn listen(&self) -> Receiver<T> {
        let (send, receive) = channel();
        *lock(&self.0) = Some(send);
        receive
    }

    pub fn send(&self, ask: T) {
        let sent = lock(&self.0).as_ref().map(|to| to.send(ask));
        if !matches!(sent, Some(Ok(()))) {
            log::warn!("nothing is listening for {}", std::any::type_name::<T>());
        }
    }
}

pub fn attempt(
    topic: &str,
    doing: &str,
    run: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let started = Instant::now();
    log::info!("{topic}: {doing}");
    let done = run();
    match &done {
        Ok(()) => log::info!("{topic}: {doing} done after {:?}", started.elapsed()),
        Err(why) => log::error!(
            "{topic}: {doing} failed after {:?}: {why}",
            started.elapsed()
        ),
    }
    done
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Hub {
    pub fn new(state: State) -> Arc<Hub> {
        Arc::new(Hub {
            state: Mutex::new(state),
            ..Hub::default()
        })
    }

    pub fn store<T>(
        &self,
        topic: &str,
        read: Reading<T>,
        put: impl FnOnce(&mut State, Reading<T>),
    ) {
        let failed = match &read {
            Reading::Failed(why) => Some(why.clone()),
            _ => None,
        };
        if self.update(|s| put(s, read))
            && let Some(why) = failed
        {
            log::warn!("{topic}: {why}");
        }
    }

    pub fn snapshot(&self) -> State {
        lock(&self.state).clone()
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn watch(&self, wake: Wake) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.wakes).push((id, wake));
        id
    }

    pub fn unwatch(&self, id: u64) {
        lock(&self.wakes).retain(|(seen, _)| *seen != id);
    }

    pub fn update(&self, change: impl FnOnce(&mut State)) -> bool {
        {
            let mut state = lock(&self.state);
            let before = state.clone();
            change(&mut state);
            if *state == before {
                return false;
            }
        }
        self.generation.fetch_add(1, Ordering::Release);
        for (_, wake) in lock(&self.wakes).iter() {
            wake();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn window_titles_stay_out_of_the_log_lines() {
        let state = State {
            desktop: Reading::Ready(Desktop {
                title: "canary-title".into(),
                ..Desktop::default()
            }),
            ..State::default()
        };
        let lines = format!("{:?}", state.log_lines());
        assert!(
            lines.contains("0 monitors") && !lines.contains("canary"),
            "{lines}"
        );
    }

    #[test]
    fn surfaces_wake_only_when_a_reading_changes() {
        let hub = Hub::new(State::default());
        let woken = Arc::new(AtomicU32::new(0));
        let seen = woken.clone();
        hub.watch(Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        let failed = |s: &mut State| s.battery = Reading::Failed("no bus".into());
        assert!(hub.update(failed));
        assert!(!hub.update(failed));
        assert_eq!((hub.generation(), woken.load(Ordering::SeqCst)), (1, 1));
    }
}
