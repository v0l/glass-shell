use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::Serialize;

use crate::panel::Kind;
use crate::session::Power;
use crate::state::{Hub, Reading};

const EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Backlight,
    Ddc,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Screen {
    pub id: String,
    pub name: String,
    pub percent: u32,
    pub via: Via,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Skipped {
    pub name: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Screens {
    pub found: Vec<Screen>,
    pub skipped: Vec<Skipped>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Profiles {
    pub active: String,
    pub offered: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_toggle: bool,
    pub can_next: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Devices {
    pub screens: Reading<Screens>,
    pub profiles: Reading<Option<Profiles>>,
    pub players: Reading<Vec<Player>>,
    pub actions: Reading<Vec<Power>>,
}

impl Devices {
    pub fn failed(&self) -> bool {
        matches!(self.screens, Reading::Failed(_))
            || matches!(self.profiles, Reading::Failed(_))
            || matches!(self.players, Reading::Failed(_))
            || matches!(self.actions, Reading::Failed(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Previous,
    Toggle,
    Next,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Brightness(String, u32),
    Profile(String),
    Media(String, Media),
}

impl Ask {
    fn doing(&self) -> String {
        match self {
            Ask::Brightness(id, percent) => format!("set {id} to {percent}%"),
            Ask::Profile(name) => format!("use the {name} profile"),
            Ask::Media(id, what) => format!("send {what:?} to {id}"),
        }
    }

    fn run(&self, backend: &mut dyn Backend) -> Result<()> {
        match self {
            Ask::Brightness(id, percent) => backend.set_brightness(id, *percent),
            Ask::Profile(name) => backend.set_profile(name),
            Ask::Media(id, what) => backend.media(id, *what),
        }
    }
}

pub trait Backend {
    fn screens(&mut self, look_again: bool) -> Result<Screens>;
    fn set_brightness(&mut self, id: &str, percent: u32) -> Result<()>;
    fn profiles(&mut self) -> Result<Option<Profiles>>;
    fn set_profile(&mut self, name: &str) -> Result<()>;
    fn players(&mut self) -> Result<Vec<Player>>;
    fn media(&mut self, id: &str, what: Media) -> Result<()>;
    fn actions(&mut self) -> Result<Vec<Power>>;
}

pub fn read(backend: &mut dyn Backend, look_again: bool) -> Devices {
    Devices {
        screens: Reading::of(backend.screens(look_again)),
        profiles: Reading::of(backend.profiles()),
        players: Reading::of(backend.players()),
        actions: Reading::of(backend.actions()),
    }
}

pub fn refresh(backend: &mut dyn Backend, hub: &Hub, look_again: bool) {
    let next = read(backend, look_again);
    hub.update(|s| s.devices = next);
}

fn latest(asks: Vec<Ask>) -> Vec<Ask> {
    let mut out: Vec<Ask> = Vec::new();
    for ask in asks {
        if let Ask::Brightness(id, _) = &ask {
            out.retain(|old| !matches!(old, Ask::Brightness(other, _) if other == id));
        }
        out.push(ask);
    }
    out
}

pub fn apply(backend: &mut dyn Backend, asks: Vec<Ask>) {
    for ask in latest(asks) {
        let (doing, started) = (ask.doing(), Instant::now());
        log::info!("devices: {doing}");
        match ask.run(backend) {
            Ok(()) => log::info!("devices: {doing} done in {:?}", started.elapsed()),
            Err(e) => log::error!(
                "devices: {doing} failed after {:?}: {e:#}",
                started.elapsed()
            ),
        }
    }
}

fn showing(hub: &Hub) -> Option<u64> {
    hub.snapshot()
        .open
        .filter(|shown| matches!(shown.kind, Kind::Quick | Kind::Power))
        .map(|shown| shown.serial)
}

pub fn serve(backend: &mut dyn Backend, hub: &Hub, asks: Receiver<Ask>) {
    refresh(backend, hub, true);
    let mut seen = None;
    loop {
        match asks.recv_timeout(EVERY) {
            Ok(first) => {
                let all = std::iter::once(first).chain(asks.try_iter()).collect();
                apply(backend, all);
                refresh(backend, hub, false);
            }
            Err(RecvTimeoutError::Timeout) => {
                let shown = showing(hub);
                if shown.is_some() {
                    refresh(backend, hub, shown != seen);
                }
                seen = shown;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub fn watch(mut backend: impl Backend, hub: Arc<Hub>, asks: Receiver<Ask>) {
    serve(&mut backend, &hub, asks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_slider_only_sends_where_it_ended() {
        let asks = vec![
            Ask::Brightness("a".into(), 10),
            Ask::Brightness("b".into(), 20),
            Ask::Profile("balanced".into()),
            Ask::Brightness("a".into(), 30),
        ];
        assert_eq!(
            latest(asks),
            [
                Ask::Brightness("b".into(), 20),
                Ask::Profile("balanced".into()),
                Ask::Brightness("a".into(), 30),
            ]
        );
    }
}
