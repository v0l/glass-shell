use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::center::{Center, Entry, Expiry, Note, Reason, Rules, Signal};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Status {
    pub paused: bool,
    pub open: usize,
    pub held: usize,
    pub history: usize,
}

struct Inner {
    center: Center,
    generation: u64,
    wake: Option<Wake>,
}

pub struct Hub {
    inner: Mutex<Inner>,
    changed: Condvar,
    signals: Sender<Signal>,
}

impl Hub {
    pub fn new(rules: Rules, signals: Sender<Signal>) -> Hub {
        Hub {
            inner: Mutex::new(Inner {
                center: Center::new(rules),
                generation: 0,
                wake: None,
            }),
            changed: Condvar::new(),
            signals,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change<T>(&self, apply: impl FnOnce(&mut Center, Instant) -> (T, Vec<Signal>)) -> T {
        let (value, wake) = {
            let mut inner = self.lock();
            let (value, signals) = apply(&mut inner.center, Instant::now());
            for signal in signals {
                match &signal {
                    Signal::Closed { id, reason } => log::info!("closed {id}: {reason:?}"),
                    Signal::Invoked { id, .. } => log::info!("action taken on {id}"),
                }
                if self.signals.send(signal).is_err() {
                    log::warn!("nothing is left to send the signal on the bus");
                }
            }
            inner.generation += 1;
            (value, inner.wake.clone())
        };
        self.changed.notify_all();
        if let Some(wake) = wake {
            wake();
        }
        value
    }

    pub fn notify(&self, note: Note, replaces: u32, expiry: Expiry) -> u32 {
        let received = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.change(|c, now| (c.notify(note, replaces, expiry, received, now), Vec::new()))
    }

    pub fn close(&self, id: u32, reason: Reason) -> bool {
        self.change(|c, _| {
            let signals: Vec<_> = c.close(id, reason).into_iter().collect();
            (!signals.is_empty(), signals)
        })
    }

    pub fn close_all(&self) -> usize {
        self.change(|c, _| {
            let signals = c.close_all(Reason::Dismissed);
            (signals.len(), signals)
        })
    }

    pub fn activate(&self, id: u32) -> bool {
        self.change(|c, _| {
            let signals = c.activate(id);
            (!signals.is_empty(), signals)
        })
    }

    pub fn invoke(&self, id: u32, action: &str) -> bool {
        self.change(|c, _| {
            let signals = c.invoke(id, action);
            (!signals.is_empty(), signals)
        })
    }

    pub fn set_paused(&self, paused: bool) {
        log::info!("{}", if paused { "paused" } else { "resumed" });
        self.change(|c, now| (c.set_paused(paused, now), Vec::new()));
    }

    pub fn set_hovered(&self, hovered: bool) {
        self.change(|c, now| (c.set_hovered(hovered, now), Vec::new()));
    }

    pub fn forget(&self, id: u32) -> bool {
        self.change(|c, _| (c.forget(id), Vec::new()))
    }

    pub fn clear_history(&self) {
        self.change(|c, _| (c.clear_history(), Vec::new()));
    }

    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn visible(&self) -> Vec<Entry> {
        self.lock().center.visible()
    }

    pub fn live(&self) -> Vec<Entry> {
        self.lock().center.live()
    }

    pub fn history(&self) -> Vec<Entry> {
        self.lock().center.history()
    }

    pub fn status(&self) -> Status {
        let inner = self.lock();
        let open = inner.center.visible().len();
        Status {
            paused: inner.center.paused(),
            open,
            held: inner.center.live().len() - open,
            history: inner.center.history().len(),
        }
    }

    pub fn set_wake(&self, wake: Option<Wake>) {
        self.lock().wake = wake;
    }

    pub fn wait_visible(&self, after: Option<u64>) {
        let mut inner = self.lock();
        while after == Some(inner.generation) || inner.center.visible().is_empty() {
            inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn run_timers(&self) -> ! {
        let mut inner = self.lock();
        loop {
            let now = Instant::now();
            match inner.center.next_deadline() {
                Some(at) if at <= now => {
                    drop(inner);
                    self.change(|c, now| ((), c.expire(now)));
                    inner = self.lock();
                }
                Some(at) => {
                    inner = self
                        .changed
                        .wait_timeout(inner, at - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                None => {
                    inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
    }
}
