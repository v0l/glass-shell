use std::sync::Arc;

use glass_bench::core::input::{Event, KeyName};
use glass_bench::core::keymap::{Dispatch, KeyMap, Mode};
use glass_bench::core::nav::NavStack;
use glass_bench::core::text_field::TextField;
use glass_bench::core::text_focus::KeyboardHint;
use glass_bench::layer_run::{Flow as Run, WindowApp};
use glass_bench::render::{FontSet, TextEngine};
use glass_bench::ui::icons::icon_fit;
use glass_bench::widgets::{
    Align, Id, Look, Measurer, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glass_bench::{Painter, Rect, Renderer};
use glass_shell::app::scale;
use glass_shell::popup::Content;
use glass_shell::theme::size::{
    LABEL_DP, TITLEBAR_DP, WINDOW_BUTTON_DP, WINDOW_CLOSE_DP, WINDOW_GAP_DP, WINDOW_ICON_DP,
    WINDOW_NOTE_DP,
};
use glass_shell::theme::{self, Edge, Panel, hairline};

use crate::flow::{Flow, Note, Request, Secret};

const PAM_MAX_RESP_SIZE: usize = 512;
const MESSAGE_LINES: usize = 3;
const DETAIL_LINES: usize = 2;
const NOTE_LINES: usize = 2;
const USER_COLUMNS: u32 = 2;
const TITLE: &str = "Authentication required";
const LOCK: &str = "M12 1C15.500 1 18 3.500 18 7V10H21V23H3V10H6V7C6 3.500 8.500 1 12 1Z M12 4C10.300 4 9 5.300 9 7V10H15V7C15 5.300 13.700 4 12 4Z";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Accept,
    Cancel,
    NextUser,
}

fn keys() -> KeyMap<Action> {
    KeyMap::new()
        .bind(KeyName::Enter, Mode::Any, Action::Accept)
        .bind(KeyName::Escape, Mode::Any, Action::Cancel)
        .bind(KeyName::Tab, Mode::Any, Action::NextUser)
}

pub fn field() -> Id {
    Id::new("secret")
}

pub fn cancel_button() -> Id {
    Id::new("cancel")
}

pub fn close_button() -> Id {
    Id::new("close")
}

fn lock_slot() -> Id {
    Id::new("lock")
}

pub fn accept_button() -> Id {
    Id::new("accept")
}

pub fn user_button(at: usize) -> Id {
    Id::new("user").index(at as u32)
}

struct Shown<'a> {
    request: &'a Request,
    selected: usize,
    placeholder: &'a str,
    note: Option<&'a str>,
    stopped: bool,
    ready: bool,
}

fn shown(flow: &Flow) -> Shown<'_> {
    Shown {
        request: flow.request(),
        selected: flow.selected(),
        placeholder: match flow.asked() {
            Some(asked) => asked.text.trim_end_matches([':', ' ']),
            None if flow.checking() => "Checking",
            None if flow.stopped() => "",
            None => "Waiting for the system",
        },
        note: flow.note().map(|note| match note {
            Note::Error(text) | Note::Info(text) => text.as_str(),
        }),
        stopped: flow.stopped(),
        ready: flow.asked().is_some() || flow.stopped(),
    }
}

pub fn surface_size(look: &Look, width: u32, request: &Request) -> (u32, u32) {
    let mut ui = Ui::new(*look, scale(1, 1, 1.0));
    ui.scale = scale(width, u32::from(u16::MAX), 1.0);
    let sample = Shown {
        request,
        selected: request.preferred,
        placeholder: "",
        note: None,
        stopped: false,
        ready: false,
    };
    let mut build = |t: &mut Tree, _: &Responses, _: &Query| screen(&sample, t);
    let mut engine = TextEngine::with_fonts(false, &FontSet::bundled());
    let meas: &mut dyn Measurer = &mut engine;
    ui.frame(&mut NavStack::new(0u32), &[], 0.0, meas, &mut build);
    let bottom = ui.responses.get(accept_button()).rect.bottom();
    let height = bottom + Metrics::of(&look.theme).space(Space::Lg);
    (width, height.ceil() as u32)
}

fn screen(shown: &Shown, t: &mut Tree) {
    let request = shown.request;
    t.col().align(Align::Stretch);
    t.row()
        .h(TITLEBAR_DP)
        .pad_xy(Space::Sm, Space::None)
        .align(Align::Center);
    t.col().w(WINDOW_CLOSE_DP);
    t.end();
    t.spacer().flex(1.0);
    t.label(TITLE).role(Role::Title).wrap_lines(1);
    t.spacer().flex(1.0);
    t.button(close_button(), "\u{d7}")
        .w(WINDOW_CLOSE_DP)
        .h(WINDOW_CLOSE_DP);
    t.end();
    t.row().pad(Space::Lg).gap(Space::Lg).align(Align::Start);
    t.col().w(WINDOW_ICON_DP).align(Align::Center);
    t.custom(lock_slot(), WINDOW_ICON_DP, WINDOW_ICON_DP);
    t.end();
    t.col().flex(1.0).gap(Space::Xs).align(Align::Stretch);
    t.label(&request.message)
        .role(Role::Title)
        .wrap_lines(MESSAGE_LINES);
    if let Some(command) = &request.command {
        t.label(command).dim().wrap_lines(DETAIL_LINES);
    }
    t.col().h(WINDOW_GAP_DP);
    t.end();
    t.row().gap(Space::Sm).align(Align::Center);
    t.label("User").w(LABEL_DP).wrap_lines(1);
    if request.users.len() > 1 {
        t.grid(USER_COLUMNS).gap(Space::Xs).flex(1.0);
        for (at, user) in request.users.iter().enumerate() {
            let chosen = at == shown.selected;
            t.button(user_button(at), &user.name)
                .selected(chosen)
                .effects(match chosen {
                    true => theme::primary_style(),
                    false => theme::button_style(),
                });
        }
        t.end();
    } else {
        t.label(&request.users[shown.selected].name)
            .flex(1.0)
            .wrap_lines(1);
    }
    t.end();
    t.row().gap(Space::Sm).align(Align::Center);
    t.label("Password").w(LABEL_DP).wrap_lines(1);
    t.field(field(), shown.placeholder)
        .default_focus()
        .flex(1.0);
    t.end();
    t.col().h(WINDOW_NOTE_DP).align(Align::Stretch);
    match shown.note {
        Some(text) => {
            t.label(text).role(Role::Caption).wrap_lines(NOTE_LINES);
        }
        None => {
            t.label(&format!("Details: {}", request.action))
                .role(Role::Caption)
                .dim()
                .wrap_lines(NOTE_LINES);
        }
    }
    t.end();
    t.row().gap(Space::Sm);
    t.spacer().flex(1.0);
    t.button(cancel_button(), "Cancel")
        .min_w(WINDOW_BUTTON_DP)
        .effects(theme::button_style());
    let accept = if shown.stopped {
        "Try again"
    } else {
        "Authenticate"
    };
    t.button(accept_button(), accept)
        .min_w(WINDOW_BUTTON_DP)
        .selected(shown.ready)
        .effects(match shown.ready {
            true => theme::primary_style(),
            false => theme::button_style(),
        });
    t.end();
    t.end();
    t.end();
    t.end();
}

pub struct Prompt {
    ui: Ui,
    nav: NavStack<u32>,
    keys: KeyMap<Action>,
    queue: Vec<Event>,
    flow: Flow,
}

impl Prompt {
    pub fn new(look: Look, flow: Flow) -> Prompt {
        let mut ui = Ui::new(look, scale(1, 1, 1.0));
        *ui.field_mut(field()) = TextField::new(PAM_MAX_RESP_SIZE - 1).secret();
        ui.text.focus(u64::from(field().0), KeyboardHint::Password);
        Prompt {
            ui,
            nav: NavStack::new(0),
            keys: keys(),
            queue: Vec::new(),
            flow,
        }
    }

    pub fn flow_state(&self) -> &Flow {
        &self.flow
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn typed(&self) -> usize {
        self.ui.field_text(field()).chars().count()
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        while let Some(message) = self.flow.inbox().try_take() {
            self.flow.handle(message);
            if let Some(echo) = self.flow.asked().map(|a| a.echo) {
                self.mask(!echo);
            }
        }
        let mut batch = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            if self.flow.outcome().is_some() {
                return;
            }
            let Event::Key {
                key,
                down,
                mods: _,
                repeat,
            } = event
            else {
                batch.push(event);
                continue;
            };
            match self.keys.dispatch(key, Mode::Any, repeat) {
                Dispatch::Action(action) if down => {
                    self.pass(meas, &mut batch, 0.0);
                    match action {
                        Action::Accept => self.accept(),
                        Action::Cancel => self.flow.dismiss(),
                        Action::NextUser => {
                            let count = self.flow.request().users.len();
                            self.select((self.flow.selected() + 1) % count);
                        }
                    }
                }
                Dispatch::Action(_) => {}
                _ if matches!(key, KeyName::Enter | KeyName::Tab) => {}
                _ => batch.push(event),
            }
        }
        if self.flow.outcome().is_none() {
            self.pass(meas, &mut batch, dt);
        }
    }

    fn mask(&mut self, secret: bool) {
        let entry = self.ui.field_mut(field());
        if entry.is_secret() != secret {
            let text = Secret::new(entry.text().to_string());
            let mut fresh = TextField::new(PAM_MAX_RESP_SIZE - 1);
            if secret {
                fresh = fresh.secret();
            }
            fresh.set_text(&text);
            *entry = fresh;
        }
    }

    fn accept(&mut self) {
        if self.flow.stopped() {
            self.flow.retry();
        } else if self.flow.asked().is_some() {
            let secret = Secret::new(self.ui.field_text(field()).to_string());
            self.ui.field_mut(field()).clear();
            self.flow.submit(secret);
        }
    }

    fn select(&mut self, user: usize) {
        if user != self.flow.selected() {
            self.ui.field_mut(field()).clear();
            self.flow.select(user);
        }
    }

    fn pass(&mut self, meas: &mut dyn Measurer, batch: &mut Vec<Event>, dt: f32) {
        let events = std::mem::take(batch);
        let flow = &self.flow;
        let mut build = |t: &mut Tree, _: &Responses, _: &Query| screen(&shown(flow), t);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        let clicked = |id| self.ui.responses.get(id).clicked;
        let user = (0..self.flow.request().users.len()).find(|&at| clicked(user_button(at)));
        let (cancel, accept) = (
            clicked(cancel_button()) || clicked(close_button()),
            clicked(accept_button()),
        );
        if cancel {
            self.flow.dismiss();
        } else if accept {
            self.ui.set_focus(field());
            self.accept();
        } else if let Some(user) = user {
            self.ui.set_focus(field());
            self.select(user);
        }
    }

    pub fn paint(&mut self, width: f32, height: f32, translucent: bool) -> Painter {
        let mut p = Painter::new(width, height);
        self.paint_into(&mut p, width, height, translucent);
        p
    }

    fn paint_into(&mut self, p: &mut Painter, width: f32, height: f32, translucent: bool) {
        let theme = self.ui.look.theme;
        let factor = self.ui.scale.factor;
        let rect = Rect::new(0.0, 0.0, width, height);
        let window = theme::named(&theme, "window");
        let panel = Panel::fill(p, &theme, factor, translucent, rect, Edge::Around, window);
        let bar = (TITLEBAR_DP * factor).round();
        let title = Rect::new(0.0, 0.0, width, bar);
        panel.stripe(p, title, theme::named(&theme, "titlebar"));
        let rule = hairline(factor);
        p.fill(
            Rect::new(0.0, bar - rule, width, rule),
            0.0,
            theme::named(&theme, "titlebar_edge"),
        );
        p.snapshot_backdrop();
        self.ui.paint(p);
        let slot = self.ui.responses.get(lock_slot()).rect.scaled(factor);
        if let Some(lock) = theme::custom_icon("glass-shell.lock", LOCK) {
            icon_fit(p, slot, lock, theme.accent);
        }
        panel.edge(p, &theme);
    }
}

impl Content for Prompt {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, width: f32, height: f32) {
        self.step(r, dt);
        self.paint_into(p, width, height, r.translucent());
    }
}

impl WindowApp for Prompt {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync + 'static>) {
        self.flow.inbox().set_wake(wake);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.paint(width, height, r.translucent())
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || !self.flow.inbox().is_empty() || self.ui.needs_redraw()
    }

    fn flow(&self) -> Run {
        if self.flow.outcome().is_some() {
            Run::Exit
        } else {
            Run::Continue
        }
    }
}
