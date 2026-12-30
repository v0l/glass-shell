use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use glass_shell::app::scale;
use glass_shell::apps::App;
use glass_shell::card::{self, Head};
use glass_shell::clock::clock_wait_ms;
use glass_shell::config::GreeterSettings;
use glass_shell::icons::Bitmap;
use glass_shell::inbox::Inbox;
use glass_shell::pam::{Secret, plain_field, secret_field};
use glass_shell::picker::{Picker, picker};
use glass_shell::power::Logind;
use glass_shell::theme::{self, size::GREETER_CARD_DP};
use glasswork::core::input::{Event, KeyName};
use glasswork::core::keymap::{Dispatch, KeyMap, Mode};
use glasswork::core::nav::NavStack;
use glasswork::core::text_field::TextState;
use glasswork::core::text_focus::KeyboardHint;
use glasswork::widgets::{Align, Id, Look, Measurer, Query, Responses, Role, Space, Tree, Ui};
use glasswork::window::{Flow as Run, WindowApp};
use glasswork::{Color, Painter, Rect, Renderer, TextureId};
use jiff::Zoned;

use crate::greetd::{self, Attempt, Front, Outcome};
use crate::sessions;

pub const REFUSED: &str = "Wrong user name or password";

pub type Power = Arc<dyn Fn(Logind) -> anyhow::Result<()> + Send + Sync>;

pub struct World {
    pub socket: Option<PathBuf>,
    pub power: Power,
}

pub enum Message {
    Note(String, bool),
    Ask(String, bool, mpsc::Sender<Option<Secret>>),
    Done(Outcome),
    PowerFailed(String),
}

#[derive(Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    Asking { prompt: String, secret: bool },
    Failed(String),
    Started,
}

struct Courier(Inbox<Message>);

impl Front for Courier {
    fn note(&mut self, text: &str, error: bool) {
        self.0.post(Message::Note(text.into(), error));
    }

    fn ask(&mut self, prompt: &str, secret: bool) -> Option<Secret> {
        let (reply, answer) = mpsc::channel();
        self.0.post(Message::Ask(prompt.into(), secret, reply));
        answer.recv().ok().flatten()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Submit,
    Back,
}

fn keys() -> KeyMap<Action> {
    KeyMap::new()
        .bind(KeyName::Enter, Mode::Any, Action::Submit)
        .bind(KeyName::Escape, Mode::Any, Action::Back)
}

pub fn user_field() -> Id {
    Id::new("user")
}

pub fn session_field() -> Id {
    Id::new("session")
}

pub fn session_row(at: usize) -> Id {
    Id::new("session-row").index(at as u32)
}

pub fn reboot_button() -> Id {
    Id::new("reboot")
}

pub fn power_button() -> Id {
    Id::new("power-off")
}

fn session_menu() -> Id {
    Id::new("session-menu")
}

fn session_list() -> Id {
    Id::new("session-list")
}

struct Shown<'a> {
    settings: &'a GreeterSettings,
    now: &'a Zoned,
    state: &'a State,
    note: Option<&'a str>,
    user: &'a str,
    sessions: &'a [App],
    selected: usize,
    picking: bool,
    height: f32,
}

fn screen(shown: &Shown, t: &mut Tree, seen: &Responses, q: &Query) {
    let settings = shown.settings;
    let head = Head {
        width: settings.width,
        clock: &settings.clock,
        date: &settings.date,
        now: shown.now,
    };
    let placeholder = match shown.state {
        State::Asking { prompt, .. } => prompt.as_str(),
        State::Checking => "Checking",
        State::Started => "Starting",
        _ => "Password",
    };
    let session = shown
        .sessions
        .get(shown.selected)
        .map_or("No session", |s| s.name.as_str());
    t.col().align(Align::Stretch);
    card::screen(t, &head, GREETER_CARD_DP, |t| {
        card::column(t, &head, |t| {
            if matches!(shown.state, State::Asking { .. }) {
                t.label(shown.user).wrap_lines(1);
                t.field(card::field(), placeholder).default_focus();
            } else {
                let named = !shown.user.is_empty();
                let user = t.field(user_field(), "User name");
                if !named {
                    user.default_focus();
                }
                let password = t.field(card::field(), placeholder);
                if named {
                    password.default_focus();
                }
            }
            t.button(session_field(), session)
                .effects(theme::button_style());
        });
        let note = match shown.state {
            State::Failed(why) => why.as_str(),
            _ => shown.note.unwrap_or(" "),
        };
        t.label(note).role(Role::Caption).wrap_lines(2);
        t.row().gap(Space::Sm);
        t.button(reboot_button(), "Reboot")
            .effects(theme::button_style());
        t.button(power_button(), "Power off")
            .effects(theme::button_style());
        t.end();
    });
    t.end();
    if shown.picking {
        let names: Vec<&str> = shown.sessions.iter().map(|s| s.name.as_str()).collect();
        let sessions = Picker {
            anchor: session_field(),
            menu: session_menu(),
            list: session_list(),
            row: session_row,
            selected: shown.selected,
            height: shown.height,
        };
        picker(t, seen, q, &sessions, &names);
    }
}

pub struct Screen {
    ui: Ui,
    nav: NavStack<u32>,
    keys: KeyMap<Action>,
    queue: Vec<Event>,
    settings: GreeterSettings,
    world: World,
    sessions: Vec<App>,
    selected: usize,
    picking: bool,
    refocus: Option<Id>,
    state: State,
    note: Option<String>,
    reply: Option<mpsc::Sender<Option<Secret>>>,
    inbox: Inbox<Message>,
    changed: bool,
    background: Option<Bitmap>,
    texture: Option<(TextureId, (u32, u32))>,
    drawn: Rc<Cell<bool>>,
}

impl Screen {
    pub fn new(
        look: Look,
        settings: GreeterSettings,
        sessions: Vec<App>,
        background: anyhow::Result<Option<Bitmap>>,
        world: World,
    ) -> Screen {
        let mut ui = Ui::new(look, scale(1, 1, 1.0));
        *ui.field_mut(user_field()) = plain_field().with_text(&settings.user);
        *ui.field_mut(card::field()) = secret_field();
        let first = match settings.user.is_empty() {
            true => (user_field(), KeyboardHint::Text),
            false => (card::field(), KeyboardHint::Password),
        };
        ui.text.focus(u64::from(first.0.0), first.1);
        let picked = sessions::pick(&sessions, &settings.session);
        let mut problems = Vec::new();
        if sessions.is_empty() {
            problems.push("No Wayland sessions are installed".to_string());
        } else if picked.is_none() && !settings.session.is_empty() {
            problems.push(format!("No session called {}", settings.session));
        }
        let background = background.unwrap_or_else(|e| {
            problems.push(format!("Background: {e:#}"));
            None
        });
        for problem in &problems {
            log::error!("{problem}");
        }
        Screen {
            ui,
            nav: NavStack::new(0),
            keys: keys(),
            queue: Vec::new(),
            selected: picked.unwrap_or(0),
            settings,
            world,
            sessions,
            picking: false,
            refocus: None,
            state: State::Idle,
            note: (!problems.is_empty()).then(|| problems.join(". ")),
            reply: None,
            inbox: Inbox::default(),
            changed: true,
            background,
            texture: None,
            drawn: Rc::default(),
        }
    }

    pub fn drawn(&self) -> Rc<Cell<bool>> {
        self.drawn.clone()
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn session(&self) -> Option<&App> {
        self.sessions.get(self.selected)
    }

    pub fn picking(&self) -> bool {
        self.picking
    }

    fn fail(&mut self, why: String) {
        log::error!("{why}");
        self.state = State::Failed(why);
    }

    fn focus(&mut self, id: Id) {
        let field = id == user_field() || id == card::field();
        self.ui.set_focus(id);
        if field {
            let hint = self.ui.field_mut(id).keyboard();
            self.ui.text.focus(u64::from(id.0), hint);
        }
    }

    fn pump(&mut self) {
        while let Some(message) = self.inbox.try_take() {
            self.changed = true;
            match message {
                Message::Note(text, _) => self.note = Some(text),
                Message::Ask(prompt, secret, reply) => {
                    self.reply = Some(reply);
                    self.reset_password(secret);
                    self.state = State::Asking { prompt, secret };
                    self.focus(card::field());
                }
                Message::Done(outcome) => self.done(outcome),
                Message::PowerFailed(why) => self.fail(why),
            }
        }
    }

    fn done(&mut self, outcome: Outcome) {
        self.reply = None;
        self.reset_password(true);
        match outcome {
            Outcome::Started => self.state = State::Started,
            Outcome::Accepted | Outcome::Cancelled => self.state = State::Idle,
            Outcome::Refused => self.fail(REFUSED.into()),
            Outcome::Failed(why) => self.fail(why),
        }
    }

    fn reset_password(&mut self, secret: bool) {
        *self.ui.field_mut(card::field()) = match secret {
            true => secret_field(),
            false => plain_field(),
        };
    }

    fn submit(&mut self) {
        let typed = || Secret::new(self.ui.field_text(card::field()).to_string());
        match &self.state {
            State::Checking | State::Started => return,
            State::Asking { .. } => {
                if let Some(reply) = self.reply.take() {
                    let answer = typed();
                    self.state = State::Checking;
                    self.reset_password(true);
                    if reply.send(Some(answer)).is_err() {
                        self.fail("the sign in stopped".into());
                    }
                }
                return;
            }
            State::Idle | State::Failed(_) => {}
        }
        let user = self.ui.field_text(user_field()).trim().to_string();
        if user.is_empty() {
            self.focus(user_field());
            return;
        }
        let password = typed();
        if self.ui.focus() == Some(user_field()) && password.is_empty() {
            self.focus(card::field());
            return;
        }
        let Some(session) = self.session() else {
            return self.fail("No Wayland sessions are installed".into());
        };
        let start = match sessions::start(session) {
            Ok(start) => Some(start),
            Err(e) => return self.fail(format!("{e:#}")),
        };
        let attempt = Attempt {
            user,
            password,
            start,
        };
        self.reset_password(true);
        self.note = None;
        self.state = State::Checking;
        let (socket, inbox) = (self.world.socket.clone(), self.inbox.clone());
        std::thread::spawn(move || {
            let mut courier = Courier(inbox);
            let outcome = greetd::login(socket.as_deref(), attempt, &mut courier);
            courier.0.post(Message::Done(outcome));
        });
    }

    fn back(&mut self) {
        if self.picking {
            self.picking = false;
            self.ui.set_focus(session_field());
            return;
        }
        if let Some(reply) = self.reply.take() {
            self.state = State::Checking;
            if reply.send(None).is_err() {
                self.state = State::Idle;
            }
        }
        if self.state != State::Checking {
            self.reset_password(true);
        }
    }

    fn power(&mut self, action: Logind) {
        log::info!("{} pressed", action.label());
        let (power, inbox) = (self.world.power.clone(), self.inbox.clone());
        std::thread::spawn(move || {
            if let Err(e) = power(action) {
                inbox.post(Message::PowerFailed(format!(
                    "{} failed: {e:#}",
                    action.label()
                )));
            }
        });
    }

    fn pass(&mut self, meas: &mut dyn Measurer, batch: &mut Vec<Event>, dt: f32) {
        let refocus = self.refocus.take();
        let events = std::mem::take(batch);
        let now = Zoned::now();
        let user = self.ui.field_text(user_field()).to_string();
        let shown = Shown {
            settings: &self.settings,
            now: &now,
            state: &self.state,
            note: self.note.as_deref(),
            user: &user,
            sessions: &self.sessions,
            selected: self.selected,
            picking: self.picking,
            height: self.ui.scale.height_dp,
        };
        let mut build = |t: &mut Tree, seen: &Responses, q: &Query| screen(&shown, t, seen, q);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        if let Some(id) = refocus {
            self.focus(id);
        }
        let responses = &self.ui.responses;
        let clicked = |id| responses.get(id).acted();
        let row = (0..self.sessions.len()).find(|&at| clicked(session_row(at)));
        let open = clicked(session_field());
        let outside = responses.get(session_menu()).cancelled;
        let reboot = clicked(reboot_button());
        let off = clicked(power_button());
        if let Some(at) = row {
            self.selected = at;
            self.picking = false;
            self.refocus = Some(match user.is_empty() {
                true => user_field(),
                false => card::field(),
            });
            self.changed = true;
        } else if open {
            self.picking = !self.picking && !self.sessions.is_empty();
            self.changed = true;
        } else if outside {
            self.picking = false;
            self.changed = true;
        }
        if reboot {
            self.power(Logind::Reboot);
        }
        if off {
            self.power(Logind::PowerOff);
        }
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        self.pump();
        self.changed = false;
        let mut batch = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            let Event::Key {
                key, down, repeat, ..
            } = event
            else {
                batch.push(event);
                continue;
            };
            let in_field = [Some(user_field()), Some(card::field())].contains(&self.ui.focus());
            match self.keys.dispatch(key, Mode::Any, repeat) {
                Dispatch::Action(Action::Submit) if !in_field => batch.push(event),
                Dispatch::Action(action) if down => {
                    self.pass(meas, &mut batch, 0.0);
                    match action {
                        Action::Submit => self.submit(),
                        Action::Back => self.back(),
                    }
                    self.changed = true;
                }
                Dispatch::Action(_) => {}
                _ => batch.push(event),
            }
        }
        if !batch.is_empty() {
            self.pass(meas, &mut batch, 0.0);
            self.changed = true;
        }
        self.pass(meas, &mut batch, dt);
    }

    pub fn paint(&mut self, width: f32, height: f32) -> Painter {
        let mut p = Painter::new(width, height);
        let whole = Rect::new(0.0, 0.0, width, height);
        p.fill(whole, 0.0, self.ui.look.theme.ink);
        if let Some((texture, size)) = self.texture {
            p.image_cover(texture, size, whole, 0.0, (0.5, 0.5), Color::WHITE);
        }
        let panel = card::panel(&self.ui, &mut p);
        self.ui.paint(&mut p);
        if matches!(self.state, State::Failed(_)) {
            card::failed(&self.ui, &mut p, &panel);
        }
        p
    }

    fn upload(&mut self, r: &mut Renderer) {
        use glasswork::render::TextureUpload;
        let Some(bitmap) = self.background.take() else {
            return;
        };
        match bitmap.within(r.max_texture_side()) {
            Ok(b) => {
                let texture = r.create_texture(b.width, b.height, &b.rgba);
                log::info!("background {}x{}", b.width, b.height);
                self.texture = Some((texture, (b.width, b.height)));
            }
            Err(e) => self.fail(format!("Background: {e:#}")),
        }
    }
}

impl WindowApp for Screen {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
        self.changed = true;
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync + 'static>) {
        self.inbox.set_wake(wake);
    }

    fn text_input(&self) -> Option<(KeyboardHint, TextState)> {
        self.ui.text_input()
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.upload(r);
        self.step(r, dt);
        self.paint(width, height)
    }

    fn after(&mut self, _: &mut Renderer, _: glasswork::window::FrameTimes) {
        self.drawn.set(true);
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || !self.inbox.is_empty() || self.changed || self.ui.needs_redraw()
    }

    fn wait_ms(&self) -> u64 {
        let now = Zoned::now();
        clock_wait_ms(&self.settings.clock, &now).min(clock_wait_ms(&self.settings.date, &now))
    }

    fn flow(&self) -> Run {
        match self.state {
            State::Started => Run::Exit,
            _ => Run::Continue,
        }
    }
}
