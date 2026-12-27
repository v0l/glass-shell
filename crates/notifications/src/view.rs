use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use glass_bench::core::input::{Button, Event, Point};
use glass_bench::core::nav::NavStack;
use glass_bench::layer_run::{Flow, WindowApp};
use glass_bench::render::{FontSet, TextEngine};
use glass_bench::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glass_bench::ui::look::Surface;
use glass_bench::widgets::{
    Align, Id, Look, Measurer, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glass_bench::{Painter, Rect, Renderer, Scale};
use glass_shell::app::scale;
use glass_shell::theme::{HOVER_ALPHA, Panel, RULE_ALPHA, hairline};

use crate::center::{DEFAULT_ACTION, Entry, Reason, Urgency};
use crate::hub::{Hub, Wake};

const STRIPE_DP: f32 = 3.0;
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

fn card_style() -> SurfaceStyle {
    let fill = Stack::new().with(Fx::Fill {
        tone: Tone::Paper,
        a: HOVER_ALPHA * 0.5,
    });
    SurfaceStyle::new(Stack::new())
        .hover(fill)
        .focus(Stack::new())
}

fn action_style() -> SurfaceStyle {
    let fill = |a| {
        Stack::new().with(Fx::Fill {
            tone: Tone::Paper,
            a,
        })
    };
    SurfaceStyle::new(fill(HOVER_ALPHA))
        .hover(fill(HOVER_ALPHA * 2.0))
        .focus(fill(HOVER_ALPHA))
}

fn build(t: &mut Tree, m: &Metrics, shown: &[Entry], more: usize) {
    t.col().align(Align::Stretch);
    for entry in shown {
        let note = &entry.note;
        t.col()
            .id(card_id(entry.id))
            .focusable()
            .surface(Surface::Row)
            .effects(card_style())
            .pad(Space::Md)
            .gap(Space::Xs)
            .align(Align::Stretch);
        t.row().gap(Space::Sm).align(Align::Center);
        t.label(&note.app)
            .role(Role::Caption)
            .dim()
            .flex(1.0)
            .wrap_lines(1);
        let side = m.space(Space::Lg);
        t.button(close_id(entry.id), "×").w(side).h(side);
        t.end();
        if !note.summary.is_empty() {
            t.label(&note.summary).role(Role::Title).wrap_lines(2);
        }
        if !note.body.is_empty() {
            let body = t.label(&note.body).role(Role::Hint).wrap_lines(BODY_LINES);
            if note.urgency == Urgency::Low {
                body.dim();
            }
        }
        if note.actions.iter().any(|a| a.key != DEFAULT_ACTION) {
            t.wrap().gap(Space::Sm);
            for (at, action) in note.actions.iter().enumerate() {
                if action.key != DEFAULT_ACTION {
                    t.button(action_id(entry.id, at), &action.label)
                        .effects(action_style());
                }
            }
            t.end();
        }
        t.end();
    }
    if more > 0 {
        t.row().id(more_id()).pad_xy(Space::Md, Space::Sm);
        t.label(&format!("{more} more waiting"))
            .role(Role::Caption)
            .dim();
        t.end();
    }
    t.end();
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
}

impl Sizer {
    pub fn new(look: Look, width: u32, max_shown: usize) -> Sizer {
        Sizer {
            look,
            engine: TextEngine::with_fonts(false, &FontSet::bundled()),
            width,
            max_shown,
        }
    }

    fn height(&mut self, shown: &[Entry], more: usize) -> u32 {
        let room = f32::from(u16::MAX);
        let mut ui = Ui::new(self.look, Scale::fit(1.0, 1.0, 1.0, 1.0));
        ui.scale = scale(self.width, u32::from(u16::MAX), 1.0);
        let m = Metrics::of(&self.look.theme);
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| build(t, &m, shown, more);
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
        self.stale |= fit.height != self.height;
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
        let m = Metrics::of(&self.ui.look.theme);
        let (shown, more) = (&self.shown, self.more);
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| build(t, &m, shown, more);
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
        let factor = self.ui.scale.factor;
        let theme = self.ui.look.theme;
        let hair = hairline(factor);
        let mut p = Painter::new(width, height);
        let panel = Panel::fill(&mut p, &theme, factor, translucent, width, height);
        for (at, entry) in self.shown.iter().enumerate() {
            let card = self.rect(card_id(entry.id));
            if entry.note.urgency == Urgency::Critical {
                let stripe = (STRIPE_DP * factor).round();
                panel.stripe(
                    &mut p,
                    Rect::new(card.x, card.y, stripe, card.h),
                    theme.accent,
                );
            }
            if at > 0 {
                p.fill(
                    Rect::new(card.x, card.y, card.w, hair),
                    0.0,
                    theme.paper.alpha(RULE_ALPHA),
                );
            }
        }
        p.snapshot_backdrop();
        self.ui.paint(&mut p);
        panel.edge(&mut p, &theme);
        p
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

    fn flow(&self) -> Flow {
        if self.stale {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}
