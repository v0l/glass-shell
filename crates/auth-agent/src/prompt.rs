use std::sync::Arc;

use glass_bench::core::input::{Event, KeyName};
use glass_bench::core::keymap::{Dispatch, KeyMap, Mode};
use glass_bench::core::nav::NavStack;
use glass_bench::core::text_field::TextField;
use glass_bench::core::text_focus::KeyboardHint;
use glass_bench::layer_run::{Flow as Run, WindowApp};
use glass_bench::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glass_bench::ui::look::Surface;
use glass_bench::widgets::{
    Align, Id, Look, Measurer, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glass_bench::{Painter, Rect, Renderer};
use glass_shell::app::scale;
use glass_shell::theme::{EDGE_ALPHA, hairline};

use crate::flow::{Flow, Note, Secret};

const PAM_MAX_RESP_SIZE: usize = 512;
const FIELD_ALPHA: f32 = 0.08;
const MESSAGE_LINES: usize = 3;
const DETAIL_LINES: usize = 2;
const NOTE_LINES: usize = 2;
const USER_COLUMNS: u32 = 2;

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

pub fn accept_button() -> Id {
    Id::new("accept")
}

pub fn user_button(at: usize) -> Id {
    Id::new("user").index(at as u32)
}

fn lines(theme: &glass_bench::Theme, size: f32, count: usize) -> f32 {
    (size * theme.type_scale.line_height).ceil() * count as f32
}

pub fn surface_size(look: &Look, width: u32, users: usize, command: bool) -> (u32, u32) {
    let m = Metrics::of(&look.theme);
    let type_scale = look.theme.type_scale;
    let mut parts = vec![
        lines(&look.theme, type_scale.title, MESSAGE_LINES),
        lines(&look.theme, type_scale.caption, 1),
        m.field_h,
        lines(&look.theme, type_scale.hint, NOTE_LINES),
        look.theme.spacing.button_height,
    ];
    if command {
        parts.push(lines(&look.theme, type_scale.hint, DETAIL_LINES));
    }
    if users > 1 {
        let rows = users.div_ceil(USER_COLUMNS as usize);
        let gaps = m.space(Space::Sm) * (rows - 1) as f32;
        parts.push(look.theme.spacing.button_height * rows as f32 + gaps);
    } else {
        parts.push(lines(&look.theme, type_scale.hint, 1));
    }
    let gaps = m.space(Space::Sm) * (parts.len() - 1) as f32;
    let height = parts.iter().sum::<f32>() + gaps + m.space(Space::Lg) * 2.0;
    (width, height.ceil() as u32)
}

fn screen(flow: &Flow, t: &mut Tree) {
    let request = flow.request();
    t.col().pad(Space::Lg).gap(Space::Sm).align(Align::Stretch);
    t.label(&request.message)
        .role(Role::Title)
        .wrap_lines(MESSAGE_LINES);
    if let Some(command) = &request.command {
        t.label(command).role(Role::Hint).wrap_lines(DETAIL_LINES);
    }
    t.label(&request.action)
        .role(Role::Caption)
        .dim()
        .wrap_lines(1);
    if request.users.len() > 1 {
        t.grid(USER_COLUMNS).gap(Space::Sm);
        for (at, user) in request.users.iter().enumerate() {
            t.button(user_button(at), &user.name)
                .selected(at == flow.selected());
        }
        t.end();
    } else {
        t.label(&format!("as {}", request.users[flow.selected()].name))
            .role(Role::Hint)
            .dim()
            .wrap_lines(1);
    }
    let placeholder = match flow.asked() {
        Some(asked) => asked.text.as_str(),
        None if flow.checking() => "Checking",
        None if flow.stopped() => "",
        None => "Waiting for the system",
    };
    t.field(field(), placeholder).default_focus();
    match flow.note() {
        Some(Note::Error(text)) => t.label(text).role(Role::Hint).wrap_lines(NOTE_LINES),
        Some(Note::Info(text)) => t.label(text).role(Role::Hint).wrap_lines(NOTE_LINES),
        None => t.label("").role(Role::Hint),
    };
    t.spacer().flex(1.0);
    t.row().gap(Space::Sm);
    t.spacer().flex(1.0);
    t.button(cancel_button(), "Cancel");
    let accept = if flow.stopped() {
        "Try again"
    } else {
        "Authenticate"
    };
    t.button(accept_button(), accept)
        .selected(flow.asked().is_some() || flow.stopped());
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
    pub fn new(mut look: Look, flow: Flow) -> Prompt {
        look.set(
            Surface::Field,
            SurfaceStyle::new(Stack::new().with(Fx::Fill {
                tone: Tone::Paper,
                a: FIELD_ALPHA,
            })),
        );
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
        let mut build = |t: &mut Tree, _: &Responses, _: &Query| screen(flow, t);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        let clicked = |id| self.ui.responses.get(id).clicked;
        let user = (0..self.flow.request().users.len()).find(|&at| clicked(user_button(at)));
        let (cancel, accept) = (clicked(cancel_button()), clicked(accept_button()));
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

    pub fn paint(&mut self, width: f32, height: f32) -> Painter {
        let theme = self.ui.look.theme;
        let hair = hairline(self.ui.scale.factor);
        let mut p = Painter::new(width, height);
        p.fill(Rect::new(0.0, 0.0, width, height), 0.0, theme.ink);
        p.snapshot_backdrop();
        self.ui.paint(&mut p);
        p.ring(
            Rect::new(0.0, 0.0, width, height),
            0.0,
            hair,
            theme.paper.alpha(EDGE_ALPHA),
        );
        p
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
        self.paint(width, height)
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
