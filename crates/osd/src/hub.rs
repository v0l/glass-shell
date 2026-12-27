use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::state::Card;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub card: Card,
    pub posted: Instant,
    pub until: Instant,
}

#[derive(Default)]
struct Inner {
    shown: Option<Shown>,
    wake: Option<Wake>,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    posted: Condvar,
}

impl Hub {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn post(&self, card: Card, timeout: Duration) {
        let posted = Instant::now();
        let mut inner = self.lock();
        inner.shown = Some(Shown {
            card,
            posted,
            until: posted + timeout,
        });
        if let Some(wake) = &inner.wake {
            wake();
        }
        self.posted.notify_all();
    }

    pub fn shown(&self) -> Option<Shown> {
        self.lock().shown.clone()
    }

    pub fn live(&self, now: Instant) -> Option<Shown> {
        self.shown().filter(|s| s.until > now)
    }

    pub fn wait(&self) -> Shown {
        let mut inner = self.lock();
        loop {
            if let Some(s) = inner.shown.as_ref().filter(|s| s.until > Instant::now()) {
                return s.clone();
            }
            inner = self
                .posted
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn set_wake(&self, wake: Option<Wake>) {
        self.lock().wake = wake;
    }

    pub fn dismiss(&self) {
        self.lock().shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(percent: u32) -> Card {
        Card::Brightness {
            device: "gpu".into(),
            percent,
        }
    }

    #[test]
    fn a_new_card_replaces_the_old_one_and_wakes_the_surface() {
        let hub = Hub::default();
        let woken = Arc::new(Mutex::new(0));
        let seen = woken.clone();
        hub.set_wake(Some(Arc::new(move || *seen.lock().unwrap() += 1)));
        hub.post(card(1), Duration::from_secs(60));
        hub.post(card(2), Duration::from_secs(60));
        assert_eq!(hub.wait().card, card(2));
        assert_eq!(*woken.lock().unwrap(), 2);
        assert!(hub.live(Instant::now() + Duration::from_secs(61)).is_none());
        hub.dismiss();
        assert!(hub.live(Instant::now()).is_none());
    }
}
