use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use glass_shell::app::scale;
use glass_shell::config::Position;
use glass_shell::popup::Content;
use glass_shell::theme::size::{CARD_CLOSE_DP, CARD_STRIPE_DP};
use glass_shell::theme::{self, HOVER_ALPHA, Panel};
use glasswork::core::input::{Button, Event, Point};
use glasswork::core::nav::NavStack;
use glasswork::layer_run::{Flow, WindowApp};
use glasswork::render::{FontSet, TextEngine};
use glasswork::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glasswork::ui::look::Surface;
use glasswork::widgets::{Align, Id, Look, Measurer, Query, Responses, Role, Space, Tree, Ui};
use glasswork::{Painter, Rect, Renderer, Scale};

use crate::center::{DEFAULT_ACTION, Entry, Reason, Urgency};
use crate::hub::{Hub, Wake};

const BODY_LINES: usize = 6;

pub fn card_id(id: u32) -> Id {
    Id::new("card").index(id)
}

pub fn close_id(id: u32) -> Id {
    Id::new("close").index(id)
}

pub fn action_id(id: u32, at: usize) -> Id {
    Id::new("action").index(id).index(at as u32)
}

fn more_id() -> Id {
    Id::new("more")
}

pub fn age(received: i64, now: i64) -> String {
    let seconds = now.saturating_sub(received).max(0);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{} min", seconds / 60),
        3600..86400 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86400),
    }
}

fn card_style() -> SurfaceStyle {
    let fill = Stack::new().with(Fx::Fill {
        tone: Tone::Paper,
        a: HOVER_ALPHA * 0.5,
    });
    SurfaceStyle::new(Stack::new())
        .hover(fill)
        .focus(Stack::new())
}

fn build(t: &mut Tree, shown: &[Entry], more: usize, now: i64, from_bottom: bool) {
    t.col().gap(Space::Xs).align(Align::Stretch);
    if from_bottom {
        waiting(t, more);
    }
    for at in 0..shown.len() {
        let entry = &shown[if from_bottom {
            shown.len() - 1 - at
        } else {
            at
        }];
        let note = &entry.note;
        t.col()
            .id(card_id(entry.id))
            .focusable()
            .surface(Surface::Row)
            .effects(card_style())
            .pad_xy(Space::Sm, Space::Xs)
            .gap(Space::None)
            .align(Align::Stretch);
        t.row().gap(Space::Sm).align(Align::Center);
        let when = age(entry.received, now);
        let (title, source) = match note.summary.is_empty() {
            true => (&note.app, when),
            false if note.app.is_empty() => (&note.summary, when),
            false => (&note.summary, format!("{}, {when}", note.app)),
        };
        t.label(title).role(Role::Title).flex(1.0).wrap_lines(2);
        t.label(&source).role(Role::Caption).dim().wrap_lines(1);
        t.button(close_id(entry.id), "\u{d7}")
            .w(CARD_CLOSE_DP)
            .h(CARD_CLOSE_DP);
        t.end();
        if !note.body.is_empty() {
            let body = t.label(&note.body).wrap_lines(BODY_LINES);
            if note.urgency == Urgency::Low {
                body.dim();
            }
        }
        if note.actions.iter().any(|a| a.key != DEFAULT_ACTION) {
            t.col().pad_xy(Space::None, Space::Xs).align(Align::End);
            t.wrap().gap(Space::Sm);
            for (at, action) in note.actions.iter().enumerate() {
                if action.key != DEFAULT_ACTION {
                    t.button(action_id(entry.id, at), &action.label)
                        .effects(theme::button_style());
                }
            }
            t.end();
            t.end();
        }
        t.end();
    }
    if !from_bottom {
        waiting(t, more);
    }
    t.end();
}

fn waiting(t: &mut Tree, more: usize) {
    if more > 0 {
        t.row().id(more_id()).pad_xy(Space::Sm, Space::Xs);
        t.label(&format!("{more} more waiting"))
            .role(Role::Caption)
            .dim();
        t.end();
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub count: usize,
    pub height: u32,
}

pub struct Sizer {
    look: Look,
    engine: TextEngine,
    pub width: u32,
    pub max_shown: usize,
    pub position: Position,
}

impl Sizer {
    pub fn new(look: Look, width: u32, max_shown: usize, position: Position) -> Sizer {
        Sizer {
            look,
            engine: TextEngine::with_fonts(false, &FontSet::bundled()),
            width,
            max_shown,
            position,
        }
    }

    fn height(&mut self, shown: &[Entry], more: usize) -> u32 {
        let room = f32::from(u16::MAX);
        let mut ui = Ui::new(self.look, Scale::fit(1.0, 1.0, 1.0, 1.0));
        ui.scale = scale(self.width, u32::from(u16::MAX), 1.0);
        let at = now();
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| build(t, shown, more, at, false);
        let meas: &mut dyn Measurer = &mut self.engine;
        ui.frame(&mut NavStack::new(0u32), &[], 0.0, meas, &mut tree);
        let last = match (more, shown.last()) {
            (0, Some(e)) => card_id(e.id),
            _ => more_id(),
        };
        ui.responses.get(last).rect.bottom().clamp(1.0, room).ceil() as u32
    }

    pub fn fit(&mut self, visible: &[Entry], limit: Option<u32>) -> Fit {
        let mut count = visible.len().min(self.max_shown);
        loop {
            let height = self.height(&visible[..count], visible.len() - count);
            if count <= 1 || limit.is_none_or(|l| height <= l) {
                return Fit { count, height };
            }
            count -= 1;
        }
    }
}

pub struct View {
    ui: Ui,
    nav: NavStack<u32>,
    queue: Vec<Event>,
    hub: Arc<Hub>,
    sizer: Rc<RefCell<Sizer>>,
    limit: Option<u32>,
    height: u32,
    shown: Vec<Entry>,
    more: usize,
    seen: Option<u64>,
    pointer: Option<Point>,
    stale: bool,
}

impl View {
    pub fn new(hub: Arc<Hub>, sizer: Rc<RefCell<Sizer>>, limit: Option<u32>, height: u32) -> View {
        let look = sizer.borrow().look;
        View {
            ui: Ui::new(look, Scale::fit(1.0, 1.0, 1.0, 1.0)),
            nav: NavStack::new(0),
            queue: Vec::new(),
            hub,
            sizer,
            limit,
            height,
            shown: Vec::new(),
            more: 0,
            seen: None,
            pointer: None,
            stale: false,
        }
    }

    pub fn shown(&self) -> &[Entry] {
        &self.shown
    }

    pub fn more(&self) -> usize {
        self.more
    }

    pub fn stale(&self) -> bool {
        self.stale
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn rect(&self, id: Id) -> Rect {
        self.ui.responses.get(id).rect.scaled(self.ui.scale.factor)
    }

    fn refresh(&mut self) {
        let generation = self.hub.generation();
        if self.seen == Some(generation) {
            return;
        }
        self.seen = Some(generation);
        let visible = self.hub.visible();
        if visible.is_empty() {
            self.stale = true;
            return;
        }
        let fit = self.sizer.borrow_mut().fit(&visible, self.limit);
        self.height = fit.height;
        self.shown = visible[..fit.count].to_vec();
        self.more = visible.len() - fit.count;
    }

    fn card_at(&self, at: Point) -> Option<u32> {
        self.shown
            .iter()
            .map(|e| e.id)
            .find(|id| self.rect(card_id(*id)).contains(at.x, at.y))
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        let mut events = Vec::new();
        let mut dismissed = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            match event {
                Event::PointerMoved(at) => {
                    if self.pointer.replace(at).is_none() {
                        self.hub.set_hovered(true);
                    }
                }
                Event::PointerLeft => {
                    self.pointer = None;
                    self.hub.set_hovered(false);
                }
                Event::PointerButton { button, down } if button != Button::Left => {
                    if down {
                        dismissed.extend(self.pointer.and_then(|p| self.card_at(p)));
                    }
                    continue;
                }
                _ => {}
            }
            events.push(event);
        }
        self.refresh();
        let (shown, more, at) = (&self.shown, self.more, now());
        let from_bottom = self.sizer.borrow().position.at_bottom();
        let mut tree =
            |t: &mut Tree, _: &Responses, _: &Query| build(t, shown, more, at, from_bottom);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut tree);
        let answers = &self.ui.responses;
        for entry in &self.shown {
            let id = entry.id;
            if answers.get(close_id(id)).clicked {
                dismissed.push(id);
            } else if let Some(action) = entry
                .note
                .actions
                .iter()
                .enumerate()
                .find(|(at, _)| answers.get(action_id(id, *at)).clicked)
                .map(|(_, a)| a)
            {
                self.hub.invoke(id, &action.key);
            } else if answers.get(card_id(id)).clicked {
                self.hub.activate(id);
            }
        }
        for id in dismissed {
            self.hub.close(id, Reason::Dismissed);
        }
    }

    pub fn paint(&mut self, width: f32, height: f32, translucent: bool) -> Painter {
        let mut p = Painter::new(width, height);
        self.paint_into(&mut p, translucent);
        p
    }

    fn paint_into(&mut self, p: &mut Painter, translucent: bool) {
        let factor = self.ui.scale.factor;
        let theme = self.ui.look.theme;
        let card = |p: &mut Painter, rect: Rect| Panel::fill(p, &theme, factor, translucent, rect);
        let cards: Vec<(Panel, Rect, bool)> = self
            .shown
            .iter()
            .map(|entry| {
                let rect = self.rect(card_id(entry.id));
                (card(p, rect), rect, entry.note.urgency == Urgency::Critical)
            })
            .collect();
        if self.more > 0 {
            card(p, self.rect(more_id()));
        }
        let critical = theme::named(&theme, "critical");
        for (panel, rect, hot) in &cards {
            if *hot {
                let stripe = (CARD_STRIPE_DP * factor).round();
                panel.stripe(p, Rect::new(rect.x, rect.y, stripe, rect.h), critical);
            }
        }
        p.snapshot_backdrop();
        self.ui.paint(p);
    }
}

impl Content for View {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, _: f32, _: f32) {
        self.step(r, dt);
        self.paint_into(p, r.translucent());
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.hub.set_wake(None);
        if self.pointer.is_some() {
            self.hub.set_hovered(false);
        }
    }
}

impl WindowApp for View {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.paint(width, height, r.translucent())
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || self.seen != Some(self.hub.generation()) || self.ui.needs_redraw()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.hub.set_wake(Some(wake));
    }

    fn wanted_size(&mut self) -> Option<(u32, u32)> {
        self.refresh();
        let width = self.sizer.borrow().width;
        (!self.stale).then_some((width, self.height))
    }

    fn flow(&self) -> Flow {
        if self.stale {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}
