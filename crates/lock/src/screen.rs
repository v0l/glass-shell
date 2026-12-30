use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use glass_shell::app::scale;
use glass_shell::clock::{clock_text, clock_wait_ms};
use glass_shell::config::LockSettings;
use glass_shell::pam::{Secret, secret_field};
use glass_shell::theme::{self, Panel, size::LOCK_CARD_DP};
use glasswork::core::input::{Event, KeyName};
use glasswork::core::keymap::{Dispatch, KeyMap, Mode};
use glasswork::core::nav::NavStack;
use glasswork::core::text_field::TextField;
use glasswork::core::text_focus::KeyboardHint;
use glasswork::layer_run::{Flow as Run, WindowApp};
use glasswork::widgets::{Align, Id, Look, Measurer, Query, Responses, Role, Space, Tree, Ui};
use glasswork::{Painter, Rect, Renderer};
use jiff::Zoned;

use crate::auth::{Check, Verdict};
use crate::finger::Finger;

pub enum Message {
    Password(Verdict),
    Finger(Finger),
}

pub type Inbox = glass_shell::inbox::Inbox<Message>;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Checking,
    Failed(String),
    Open,
}

struct Verdicts(Option<Inbox>);

impl Drop for Verdicts {
    fn drop(&mut self) {
        if let Some(inbox) = self.0.take() {
            let why = "the password check stopped".to_string();
            inbox.post(Message::Password(Verdict::Broken(why)));
        }
    }
}

pub struct Core {
    state: State,
    finger: Option<String>,
    entry: TextField,
    check: Check,
    inbox: Inbox,
    changes: u64,
    expected: usize,
    drawn: usize,
    ready: Option<Box<dyn FnOnce()>>,
}

pub type Shared = Rc<RefCell<Core>>;

impl Core {
    pub fn new(check: Check, inbox: Inbox) -> Shared {
        Rc::new(RefCell::new(Core {
            state: State::Waiting,
            finger: None,
            entry: secret_field(),
            check,
            inbox,
            changes: 0,
            expected: 0,
            drawn: 0,
            ready: None,
        }))
    }

    pub fn when_drawn(&mut self, outputs: usize, ready: impl FnOnce() + 'static) {
        self.expected = outputs;
        self.ready = Some(Box::new(ready));
        if outputs == 0 {
            log::warn!("no output to cover, reporting the lock without one");
            self.report_ready();
        }
    }

    fn report_ready(&mut self) {
        if let Some(ready) = self.ready.take() {
            ready();
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn finger(&self) -> Option<&str> {
        self.finger.as_deref()
    }

    pub fn typed(&self) -> usize {
        self.entry.text().chars().count()
    }

    pub fn open(&self) -> bool {
        self.state == State::Open
    }

    pub fn pump(&mut self) {
        while let Some(message) = self.inbox.try_take() {
            self.changes += 1;
            match message {
                Message::Password(verdict) => self.judged(verdict),
                Message::Finger(finger) => self.touched(finger),
            }
        }
    }

    fn judged(&mut self, verdict: Verdict) {
        if self.state != State::Checking {
            return;
        }
        self.state = match verdict {
            Verdict::Accepted => State::Open,
            Verdict::Refused => State::Failed("Wrong password".into()),
            Verdict::Broken(why) => State::Failed(format!("Could not check: {why}")),
        };
    }

    fn touched(&mut self, finger: Finger) {
        self.finger = match finger {
            Finger::Matched => {
                self.state = State::Open;
                None
            }
            Finger::Ready { swipe: true } => Some("Or swipe your finger".into()),
            Finger::Ready { swipe: false } => Some("Or touch the fingerprint sensor".into()),
            Finger::NoMatch => Some("Finger not recognised, try again".into()),
            Finger::Again(_) => Some("Try that finger again".into()),
            Finger::Off(why) => {
                log::info!("fingerprint off: {why}");
                why.starts_with("too many")
                    .then(|| "Too many fingerprint tries, use your password".into())
            }
        };
    }

    fn submit(&mut self) {
        if matches!(self.state, State::Checking | State::Open) || self.entry.is_empty() {
            return;
        }
        let secret = Secret::new(self.entry.text().to_string());
        self.entry = secret_field();
        self.state = State::Checking;
        self.changes += 1;
        let (check, inbox) = (self.check.clone(), self.inbox.clone());
        std::thread::spawn(move || {
            let mut verdicts = Verdicts(Some(inbox));
            let verdict = check(secret);
            if let Some(inbox) = verdicts.0.take() {
                inbox.post(Message::Password(verdict));
            }
        });
    }

    fn clear(&mut self) {
        self.entry = secret_field();
        self.changes += 1;
    }

    fn drew(&mut self) {
        self.drawn += 1;
        if self.drawn >= self.expected {
            self.report_ready();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Submit,
    Clear,
}

fn keys() -> KeyMap<Action> {
    KeyMap::new()
        .bind(KeyName::Enter, Mode::Any, Action::Submit)
        .bind(KeyName::Escape, Mode::Any, Action::Clear)
}

pub fn field() -> Id {
    Id::new("password")
}

pub fn card() -> Id {
    Id::new("card")
}

struct Shown<'a> {
    settings: &'a LockSettings,
    now: &'a Zoned,
    state: &'a State,
    finger: Option<&'a str>,
}

fn screen(shown: &Shown, height: f32, t: &mut Tree) {
    t.col().align(Align::Center);
    t.spacer().flex(1.0);
    t.list_row(card())
        .effects(glass_shell::theme::inert_style())
        .w(shown.settings.width as f32)
        .h(height)
        .pad(Space::Lg)
        .passive();
    t.col().flex(1.0).gap(Space::Md).align(Align::Center);
    t.label(&clock_text(&shown.settings.clock, shown.now))
        .role(Role::Display);
    t.label(&clock_text(&shown.settings.date, shown.now)).dim();
    let placeholder = match shown.state {
        State::Checking => "Checking",
        State::Open => "Unlocking",
        _ => "Password",
    };
    t.col()
        .align(Align::Stretch)
        .w(shown.settings.width as f32 * 0.75);
    t.field(field(), placeholder).default_focus();
    t.end();
    let note = match shown.state {
        State::Failed(why) => why.as_str(),
        _ => " ",
    };
    t.label(note).role(Role::Caption);
    t.label(shown.finger.unwrap_or(" "))
        .role(Role::Caption)
        .dim();
    t.end();
    t.end();
    t.spacer().flex(1.0);
    t.end();
}

pub struct Screen {
    ui: Ui,
    nav: NavStack<u32>,
    keys: KeyMap<Action>,
    queue: Vec<Event>,
    settings: LockSettings,
    core: Shared,
    seen: u64,
    drawn: bool,
}

impl Screen {
    pub fn new(look: Look, settings: LockSettings, core: Shared) -> Screen {
        let mut ui = Ui::new(look, scale(1, 1, 1.0));
        ui.text.focus(u64::from(field().0), KeyboardHint::Password);
        Screen {
            ui,
            nav: NavStack::new(0),
            keys: keys(),
            queue: Vec::new(),
            settings,
            core,
            seen: 0,
            drawn: false,
        }
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    fn pass(&mut self, meas: &mut dyn Measurer, batch: &mut Vec<Event>, dt: f32) {
        let events = std::mem::take(batch);
        let mut core = self.core.borrow_mut();
        std::mem::swap(self.ui.field_mut(field()), &mut core.entry);
        let now = Zoned::now();
        let shown = Shown {
            settings: &self.settings,
            now: &now,
            state: &core.state,
            finger: core.finger.as_deref(),
        };
        let mut build = |t: &mut Tree, _: &Responses, _: &Query| screen(&shown, LOCK_CARD_DP, t);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        std::mem::swap(self.ui.field_mut(field()), &mut core.entry);
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        self.core.borrow_mut().pump();
        let mut batch = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            let Event::Key {
                key, down, repeat, ..
            } = event
            else {
                batch.push(event);
                continue;
            };
            match self.keys.dispatch(key, Mode::Any, repeat) {
                Dispatch::Action(action) if down => {
                    self.pass(meas, &mut batch, 0.0);
                    match action {
                        Action::Submit => self.core.borrow_mut().submit(),
                        Action::Clear => self.core.borrow_mut().clear(),
                    }
                }
                Dispatch::Action(_) => {}
                _ if matches!(key, KeyName::Enter | KeyName::Tab) => {}
                _ => batch.push(event),
            }
        }
        if !batch.is_empty() {
            self.pass(meas, &mut batch, 0.0);
            self.core.borrow_mut().changes += 1;
        }
        self.pass(meas, &mut batch, dt);
        self.seen = self.core.borrow().changes;
    }

    pub fn paint(&mut self, width: f32, height: f32) -> Painter {
        let mut p = Painter::new(width, height);
        let theme = self.ui.look.theme;
        let factor = self.ui.scale.factor;
        p.fill(Rect::new(0.0, 0.0, width, height), 0.0, theme.ink);
        let rect = self.ui.responses.get(card()).rect.scaled(factor);
        let panel = Panel::fill(&mut p, &theme, factor, true, rect);
        p.snapshot_backdrop();
        let mut core = self.core.borrow_mut();
        std::mem::swap(self.ui.field_mut(field()), &mut core.entry);
        self.ui.paint(&mut p);
        std::mem::swap(self.ui.field_mut(field()), &mut core.entry);
        if matches!(core.state, State::Failed(_)) {
            panel.ring(&mut p, theme::named(&theme, "critical"));
        }
        p
    }
}

impl WindowApp for Screen {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync + 'static>) {
        self.core.borrow().inbox.set_wake(wake);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.paint(width, height)
    }

    fn after(&mut self, _: &mut Renderer, _: glasswork::window::FrameTimes) {
        if !self.drawn {
            self.drawn = true;
            self.core.borrow_mut().drew();
        }
    }

    fn needs_redraw(&self) -> bool {
        let mut core = self.core.borrow_mut();
        core.pump();
        !self.queue.is_empty() || core.changes != self.seen || self.ui.needs_redraw()
    }

    fn wait_ms(&self) -> u64 {
        let now = Zoned::now();
        clock_wait_ms(&self.settings.clock, &now).min(clock_wait_ms(&self.settings.date, &now))
    }

    fn flow(&self) -> Run {
        let mut core = self.core.borrow_mut();
        core.pump();
        match core.open() {
            true => Run::Exit,
            false => Run::Continue,
        }
    }
}
