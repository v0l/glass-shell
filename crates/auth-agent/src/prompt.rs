use std::sync::Arc;

use glass_bench::core::input::{Event, KeyName};
use glass_bench::core::keymap::{Dispatch, KeyMap, Mode};
use glass_bench::core::nav::NavStack;
use glass_bench::core::text_field::TextField;
use glass_bench::core::text_focus::KeyboardHint;
use glass_bench::layer_run::{Flow as Run, WindowApp};
use glass_bench::render::{FontSet, TextEngine};
use glass_bench::ui::icons::{Icon, icon_fit};
use glass_bench::widgets::{
    Align, Id, Look, Measurer, MenuMark, MenuRow, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glass_bench::{Painter, Rect, Renderer};
use glass_shell::app::scale;
use glass_shell::popup::Content;
use glass_shell::theme::size::{
    LABEL_DP, SEAL_DP, WINDOW_BUTTON_DP, WINDOW_CLOSE_DP, WINDOW_GAP_DP, WINDOW_ICON_DP,
    WINDOW_NOTE_DP,
};
use glass_shell::theme::{self, Panel};

use crate::flow::{Flow, Note, Request, Secret};

const PAM_MAX_RESP_SIZE: usize = 512;
const MESSAGE_LINES: usize = 3;
const DETAIL_LINES: usize = 2;
const NOTE_LINES: usize = 2;
const VALUE_LINES: usize = 6;
const CLOSED: &str = "M8 5L18 12L8 19Z";
const OPEN: &str = "M5 8H19L12 18Z";
const ARROW_DP: f32 = 10.0;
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

fn seal_id() -> Id {
    Id::new("seal")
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

pub fn user_field() -> Id {
    Id::new("user-field")
}

fn user_menu() -> Id {
    Id::new("user-menu")
}

fn user_list() -> Id {
    Id::new("user-list")
}

pub fn details_button() -> Id {
    Id::new("details")
}

fn arrow_slot() -> Id {
    Id::new("arrow")
}

fn arrow(open: bool) -> Option<Icon> {
    match open {
        true => theme::custom_icon("glass-shell.open", OPEN),
        false => theme::custom_icon("glass-shell.closed", CLOSED),
    }
}

fn detail_id(at: usize) -> Id {
    Id::new("detail").index(at as u32)
}

#[derive(Clone, Copy, Default)]
struct View {
    users: bool,
    details: bool,
    height: f32,
}

struct Shown<'a> {
    request: &'a Request,
    selected: usize,
    placeholder: &'a str,
    note: Option<&'a str>,
    stopped: bool,
    ready: bool,
    view: View,
}

fn shown(flow: &Flow, view: View) -> Shown<'_> {
    Shown {
        view,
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
    sized(look, width, request, false)
}

fn sized(look: &Look, width: u32, request: &Request, details: bool) -> (u32, u32) {
    let mut ui = Ui::new(*look, scale(1, 1, 1.0));
    ui.scale = scale(width, u32::from(u16::MAX), 1.0);
    let sample = Shown {
        request,
        selected: request.preferred,
        placeholder: "",
        note: None,
        stopped: false,
        ready: false,
        view: View {
            users: false,
            details,
            height: 0.0,
        },
    };
    let mut build = |t: &mut Tree, seen: &Responses, q: &Query| screen(&sample, t, seen, q);
    let mut engine = TextEngine::with_fonts(false, &FontSet::bundled());
    let meas: &mut dyn Measurer = &mut engine;
    ui.frame(&mut NavStack::new(0u32), &[], 0.0, meas, &mut build);
    let bottom = ui.responses.get(accept_button()).rect.bottom();
    let height = bottom + Metrics::of(&look.theme).space(Space::Lg);
    (width, height.ceil() as u32)
}

fn screen(shown: &Shown, t: &mut Tree, seen: &Responses, q: &Query) {
    let request = shown.request;
    t.row().pad(Space::Sm).gap(Space::Sm).align(Align::Stretch);
    t.list_row(seal_id()).w(SEAL_DP).pad(Space::Sm).passive();
    t.col().flex(1.0).gap(Space::Md).align(Align::Center);
    t.spacer().flex(1.0);
    t.custom(lock_slot(), WINDOW_ICON_DP, WINDOW_ICON_DP);
    for word in TITLE.split(' ') {
        t.label(word).role(Role::Caption).dim().wrap_lines(1);
    }
    t.spacer().flex(1.0);
    t.end();
    t.end();
    t.col()
        .flex(1.0)
        .pad(Space::Sm)
        .gap(Space::Xs)
        .align(Align::Stretch);
    t.row().align(Align::Start).gap(Space::Sm);
    t.label(&request.message)
        .role(Role::Title)
        .flex(1.0)
        .wrap_lines(MESSAGE_LINES);
    t.button(close_button(), "\u{d7}")
        .w(WINDOW_CLOSE_DP)
        .h(WINDOW_CLOSE_DP);
    t.end();
    if let Some(command) = &request.command {
        t.label(command).dim().wrap_lines(DETAIL_LINES);
    }
    t.col().h(WINDOW_GAP_DP);
    t.end();
    t.row().gap(Space::Sm).align(Align::Center);
    t.label("User").w(LABEL_DP).wrap_lines(1);
    if request.users.len() > 1 {
        let name = &request.users[shown.selected].name;
        t.button(user_field(), name)
            .flex(1.0)
            .effects(theme::button_style());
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
    if let Some(text) = shown.note {
        t.label(text).role(Role::Caption).wrap_lines(NOTE_LINES);
    }
    t.end();
    disclosure(shown, t);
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
    if shown.view.users {
        users(shown, t, seen, q);
    }
}

fn disclosure(shown: &Shown, t: &mut Tree) {
    let request = shown.request;
    let open = shown.view.details;
    let title = match open {
        true => "Details".into(),
        false => format!("Details: {}", request.action),
    };
    t.list_row(details_button())
        .gap(Space::Xs)
        .align(Align::Center);
    t.custom(arrow_slot(), ARROW_DP, ARROW_DP);
    t.label(&title)
        .role(Role::Caption)
        .dim()
        .flex(1.0)
        .wrap_lines(1);
    t.end();
    if !open {
        return;
    }
    let action = ("action", request.action.as_str());
    let pairs = request
        .details
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()));
    for (at, (key, value)) in std::iter::once(action).chain(pairs).enumerate() {
        t.row().id(detail_id(at)).gap(Space::Sm).align(Align::Start);
        let label = key.replace('_', " ");
        t.label(&label)
            .role(Role::Caption)
            .dim()
            .w(LABEL_DP)
            .wrap_lines(2);
        t.label(value)
            .role(Role::Caption)
            .flex(1.0)
            .wrap_lines(VALUE_LINES);
        t.end();
    }
}

fn users(shown: &Shown, t: &mut Tree, seen: &Responses, q: &Query) {
    let users = &shown.request.users;
    let m = t.metrics;
    let anchor = seen.get(user_field()).rect;
    let fit = ((shown.view.height - anchor.bottom() - m.space(Space::Sm)) / m.menu_row_h).floor();
    let rows = (fit.max(1.0) as usize).min(users.len());
    let (lo, hi) = q.window(user_list(), users.len(), m.menu_row_h);
    t.menu(user_menu(), user_field());
    t.panel().pad(Space::Xs).w(anchor.w);
    t.vlist(user_list(), users.len(), m.menu_row_h, (lo, hi))
        .h(m.menu_row_h * rows as f32);
    for (at, user) in users.iter().enumerate().take(hi).skip(lo) {
        let mark = match at == shown.selected {
            true => MenuMark::Check(true),
            false => MenuMark::None,
        };
        let row = MenuRow {
            mark,
            ..MenuRow::new(&user.name)
        };
        t.menu_row(user_button(at), row);
    }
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
    view: View,
    size: Option<(u32, u32)>,
    resize: bool,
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
            view: View::default(),
            size: None,
            resize: false,
        }
    }

    pub fn users_open(&self) -> bool {
        self.view.users
    }

    pub fn details_open(&self) -> bool {
        self.view.details
    }

    fn toggle_details(&mut self) {
        self.view.details = !self.view.details;
        let width = self.ui.scale.width_dp.round() as u32;
        let look = self.ui.look;
        self.size = Some(sized(&look, width, self.flow.request(), self.view.details));
        self.resize = true;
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
                        Action::Cancel if self.view.users => self.view.users = false,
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
        let view = View {
            height: self.ui.scale.height_dp,
            ..self.view
        };
        let mut build =
            |t: &mut Tree, seen: &Responses, q: &Query| screen(&shown(flow, view), t, seen, q);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        let clicked = |id| self.ui.responses.get(id).clicked;
        let user = (0..self.flow.request().users.len()).find(|&at| clicked(user_button(at)));
        let (cancel, accept) = (
            clicked(cancel_button()) || clicked(close_button()),
            clicked(accept_button()),
        );
        let opened = clicked(user_field());
        let outside = self.ui.responses.get(user_menu()).cancelled;
        let details = clicked(details_button());
        if cancel {
            self.flow.dismiss();
        } else if accept {
            self.ui.set_focus(field());
            self.accept();
        } else if let Some(user) = user {
            self.ui.set_focus(field());
            self.select(user);
            self.view.users = false;
        } else if opened {
            self.view.users = !self.view.users;
        } else if details {
            self.ui.set_focus(field());
            self.toggle_details();
        } else if outside {
            self.view.users = false;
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
        let panel = Panel::fill(p, &theme, factor, translucent, rect);
        let seal = self.ui.responses.get(seal_id()).rect.scaled(factor);
        theme::well(p, &theme, factor, seal, theme.radii.card * factor);
        p.snapshot_backdrop();
        self.ui.paint(p);
        let drawn = |id| self.ui.responses.get(id).rect;
        if let Some(icon) = arrow(self.view.details) {
            let ink = match self.ui.responses.get(details_button()).hovered {
                true => theme.on_accent,
                false => theme.paper,
            };
            icon_fit(p, drawn(arrow_slot()).scaled(factor), icon, ink);
        }
        let field = drawn(user_field());
        if field.w > 0.0
            && let Some(icon) = arrow(true)
        {
            let inset = (field.h - ARROW_DP) * 0.5;
            let at = Rect::new(
                field.right() - inset - ARROW_DP,
                field.y + inset,
                ARROW_DP,
                ARROW_DP,
            );
            icon_fit(p, at.scaled(factor), icon, theme.paper);
        }
        let slot = self.ui.responses.get(lock_slot()).rect.scaled(factor);
        if let Some(lock) = theme::custom_icon("glass-shell.lock", LOCK) {
            icon_fit(p, slot, lock, theme.paper);
        }
        panel.rim(p, &theme);
    }
}

impl Content for Prompt {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, width: f32, height: f32) {
        self.step(r, dt);
        self.paint_into(p, width, height, r.translucent());
    }

    fn wanted_size(&self) -> Option<(u32, u32)> {
        self.size
    }
}

impl WindowApp for Prompt {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
        self.resize = false;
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
        self.resize
            || !self.queue.is_empty()
            || !self.flow.inbox().is_empty()
            || self.ui.needs_redraw()
    }

    fn flow(&self) -> Run {
        if self.flow.outcome().is_some() {
            Run::Exit
        } else {
            Run::Continue
        }
    }
}
