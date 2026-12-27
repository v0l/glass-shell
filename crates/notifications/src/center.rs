use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const DEFAULT_ACTION: &str = "default";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub app: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<Action>,
    pub urgency: Urgency,
    pub resident: bool,
    pub transient: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    pub received: i64,
    #[serde(flatten)]
    pub note: Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expiry {
    Default,
    Never,
    After(Duration),
}

impl Expiry {
    pub fn from_millis(ms: i32) -> Expiry {
        match u64::try_from(ms) {
            Ok(0) => Expiry::Never,
            Ok(ms) => Expiry::After(Duration::from_millis(ms)),
            Err(_) => Expiry::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Closed { id: u32, reason: Reason },
    Invoked { id: u32, action: String },
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub low: Option<Duration>,
    pub normal: Option<Duration>,
    pub critical: Option<Duration>,
    pub history: usize,
}

impl Rules {
    fn timeout(&self, urgency: Urgency, expiry: Expiry) -> Option<Duration> {
        match expiry {
            Expiry::Never => None,
            Expiry::After(d) => Some(d),
            Expiry::Default => match urgency {
                Urgency::Low => self.low,
                Urgency::Normal => self.normal,
                Urgency::Critical => self.critical,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Timer {
    Never,
    Running(Instant),
    Stopped(Duration),
}

struct Live {
    entry: Entry,
    timer: Timer,
}

pub struct Center {
    rules: Rules,
    live: Vec<Live>,
    history: VecDeque<Entry>,
    last_id: u32,
    paused: bool,
    hovered: bool,
}

impl Center {
    pub fn new(rules: Rules) -> Center {
        Center {
            rules,
            live: Vec::new(),
            history: VecDeque::new(),
            last_id: 0,
            paused: false,
            hovered: false,
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    fn on_screen(&self, entry: &Entry) -> bool {
        !self.paused || entry.note.urgency == Urgency::Critical
    }

    pub fn visible(&self) -> Vec<Entry> {
        let mut shown: Vec<Entry> = self
            .live
            .iter()
            .rev()
            .filter(|l| self.on_screen(&l.entry))
            .map(|l| l.entry.clone())
            .collect();
        shown.sort_by_key(|e| e.note.urgency != Urgency::Critical);
        shown
    }

    pub fn live(&self) -> Vec<Entry> {
        self.live.iter().rev().map(|l| l.entry.clone()).collect()
    }

    pub fn history(&self) -> Vec<Entry> {
        self.history.iter().cloned().collect()
    }

    fn position(&self, id: u32) -> Option<usize> {
        self.live.iter().position(|l| l.entry.id == id)
    }

    fn next_id(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if self.last_id != 0 && self.position(self.last_id).is_none() {
                return self.last_id;
            }
        }
    }

    pub fn notify(
        &mut self,
        note: Note,
        replaces: u32,
        expiry: Expiry,
        received: i64,
        now: Instant,
    ) -> u32 {
        let id = match replaces {
            0 => self.next_id(),
            id => {
                self.last_id = self.last_id.max(id);
                id
            }
        };
        let timer = match self.rules.timeout(note.urgency, expiry) {
            Some(d) => Timer::Stopped(d),
            None => Timer::Never,
        };
        let live = Live {
            entry: Entry { id, received, note },
            timer,
        };
        match self.position(id) {
            Some(at) => self.live[at] = live,
            None => {
                self.history.retain(|e| e.id != id);
                self.live.push(live);
            }
        }
        self.retime(now);
        id
    }

    fn retime(&mut self, now: Instant) {
        let (paused, hovered) = (self.paused, self.hovered);
        for l in &mut self.live {
            let run = !hovered && (!paused || l.entry.note.urgency == Urgency::Critical);
            l.timer = match l.timer {
                Timer::Stopped(left) if run => Timer::Running(now + left),
                Timer::Running(at) if !run => Timer::Stopped(at.saturating_duration_since(now)),
                other => other,
            };
        }
    }

    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        self.paused = paused;
        self.retime(now);
    }

    pub fn set_hovered(&mut self, hovered: bool, now: Instant) {
        self.hovered = hovered;
        self.retime(now);
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.live
            .iter()
            .filter_map(|l| match l.timer {
                Timer::Running(at) => Some(at),
                _ => None,
            })
            .min()
    }

    fn remove(&mut self, at: usize, reason: Reason) -> Signal {
        let entry = self.live.remove(at).entry;
        let id = entry.id;
        if !entry.note.transient {
            self.history.push_front(entry);
            self.history.truncate(self.rules.history);
        }
        Signal::Closed { id, reason }
    }

    pub fn close(&mut self, id: u32, reason: Reason) -> Option<Signal> {
        self.position(id).map(|at| self.remove(at, reason))
    }

    pub fn close_all(&mut self, reason: Reason) -> Vec<Signal> {
        (0..self.live.len())
            .map(|_| self.remove(0, reason))
            .collect()
    }

    pub fn expire(&mut self, now: Instant) -> Vec<Signal> {
        let due: Vec<u32> = self
            .live
            .iter()
            .filter(|l| matches!(l.timer, Timer::Running(at) if at <= now))
            .map(|l| l.entry.id)
            .collect();
        due.into_iter()
            .filter_map(|id| self.close(id, Reason::Expired))
            .collect()
    }

    pub fn invoke(&mut self, id: u32, action: &str) -> Vec<Signal> {
        let Some(at) = self.position(id) else {
            return Vec::new();
        };
        let note = &self.live[at].entry.note;
        if !note.actions.iter().any(|a| a.key == action) {
            return Vec::new();
        }
        let resident = note.resident;
        let mut signals = vec![Signal::Invoked {
            id,
            action: action.into(),
        }];
        if !resident {
            signals.push(self.remove(at, Reason::Dismissed));
        }
        signals
    }

    pub fn activate(&mut self, id: u32) -> Vec<Signal> {
        let invoked = self.invoke(id, DEFAULT_ACTION);
        if !invoked.is_empty() {
            return invoked;
        }
        self.close(id, Reason::Dismissed).into_iter().collect()
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    pub fn forget(&mut self, id: u32) -> bool {
        let before = self.history.len();
        self.history.retain(|e| e.id != id);
        self.history.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn rules() -> Rules {
        Rules {
            low: Some(2 * S),
            normal: Some(5 * S),
            critical: None,
            history: 3,
        }
    }

    fn note(urgency: Urgency) -> Note {
        Note {
            urgency,
            actions: vec![
                Action {
                    key: DEFAULT_ACTION.into(),
                    label: "Open".into(),
                },
                Action {
                    key: "reply".into(),
                    label: "Reply".into(),
                },
            ],
            ..Note::default()
        }
    }

    fn add(c: &mut Center, urgency: Urgency, now: Instant) -> u32 {
        c.notify(note(urgency), 0, Expiry::Default, 0, now)
    }

    fn expired(id: u32) -> Signal {
        Signal::Closed {
            id,
            reason: Reason::Expired,
        }
    }

    fn ids(entries: &[Entry]) -> Vec<u32> {
        entries.iter().map(|e| e.id).collect()
    }

    #[test]
    fn each_urgency_and_expiry_times_out_as_asked() {
        let t = Instant::now();
        for (urgency, ms, after) in [
            (Urgency::Low, -1, Some(2 * S)),
            (Urgency::Normal, -1, Some(5 * S)),
            (Urgency::Critical, -1, None),
            (Urgency::Normal, 0, None),
            (Urgency::Critical, 1000, Some(S)),
        ] {
            let mut c = Center::new(rules());
            let id = c.notify(note(urgency), 0, Expiry::from_millis(ms), 0, t);
            assert_eq!(c.next_deadline(), after.map(|d| t + d), "{urgency:?} {ms}");
            assert!(c.expire(t + S / 2).is_empty());
            let gone = c.expire(t + 60 * S);
            assert_eq!(
                gone,
                after.map(|_| expired(id)).into_iter().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn a_replacement_keeps_its_id_and_place_and_restarts_its_timer() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        let first = add(&mut c, Urgency::Normal, t);
        let second = add(&mut c, Urgency::Normal, t);
        let again = c.notify(note(Urgency::Normal), first, Expiry::Default, 0, t + 3 * S);
        assert_eq!(again, first);
        assert_eq!(ids(&c.live()), [second, first]);
        assert_eq!(c.expire(t + 5 * S), [expired(second)]);
        assert_eq!(c.expire(t + 8 * S), [expired(first)]);
    }

    #[test]
    fn ids_handed_back_by_a_replacement_are_not_reused() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        assert_eq!(
            c.notify(note(Urgency::Normal), 40, Expiry::Default, 0, t),
            40
        );
        assert_eq!(add(&mut c, Urgency::Normal, t), 41);
    }

    #[test]
    fn hovering_stops_the_clock_and_leaving_resumes_what_was_left() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        let id = add(&mut c, Urgency::Normal, t);
        c.set_hovered(true, t + 4 * S);
        assert_eq!(c.next_deadline(), None);
        c.set_hovered(false, t + 60 * S);
        assert!(c.expire(t + 60 * S).is_empty());
        assert_eq!(c.expire(t + 61 * S), [expired(id)]);
    }

    #[test]
    fn pause_holds_all_but_critical_until_resume() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        c.set_paused(true, t);
        let held = add(&mut c, Urgency::Normal, t);
        let urgent = add(&mut c, Urgency::Critical, t);
        assert_eq!(ids(&c.visible()), [urgent]);
        assert_eq!(ids(&c.live()), [urgent, held]);
        assert!(c.expire(t + 60 * S).is_empty());
        c.set_paused(false, t + 60 * S);
        assert_eq!(ids(&c.visible()), [urgent, held]);
        assert_eq!(c.expire(t + 65 * S), [expired(held)]);
    }

    #[test]
    fn critical_ones_come_first_then_the_newest() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        let urgent = add(&mut c, Urgency::Critical, t);
        let old = add(&mut c, Urgency::Normal, t);
        let new = add(&mut c, Urgency::Low, t);
        assert_eq!(ids(&c.visible()), [urgent, new, old]);
    }

    #[test]
    fn history_is_newest_first_bounded_and_skips_transient_ones() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        for _ in 0..5 {
            let id = add(&mut c, Urgency::Normal, t);
            c.close(id, Reason::Dismissed);
        }
        let passing = Note {
            transient: true,
            ..Note::default()
        };
        let id = c.notify(passing, 0, Expiry::Default, 0, t);
        c.close(id, Reason::Closed);
        assert_eq!(ids(&c.history()), [5, 4, 3]);
        assert!(c.forget(4) && !c.forget(4));
        c.clear_history();
        assert!(c.history().is_empty());
    }

    #[test]
    fn an_action_closes_the_notification_unless_it_is_resident() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        let id = add(&mut c, Urgency::Normal, t);
        assert!(c.invoke(id, "nothing").is_empty());
        assert_eq!(
            c.invoke(id, "reply"),
            [
                Signal::Invoked {
                    id,
                    action: "reply".into()
                },
                Signal::Closed {
                    id,
                    reason: Reason::Dismissed
                }
            ]
        );
        let stays = Note {
            resident: true,
            ..note(Urgency::Normal)
        };
        let id = c.notify(stays, 0, Expiry::Default, 0, t);
        assert_eq!(c.activate(id).len(), 1);
        assert_eq!(ids(&c.live()), [id]);
    }

    #[test]
    fn a_click_without_a_default_action_dismisses() {
        let t = Instant::now();
        let mut c = Center::new(rules());
        let id = c.notify(Note::default(), 0, Expiry::Default, 0, t);
        assert_eq!(
            c.activate(id),
            [Signal::Closed {
                id,
                reason: Reason::Dismissed
            }]
        );
        assert_eq!(c.close_all(Reason::Dismissed), []);
    }
}
