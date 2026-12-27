use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use glass_bench::core::input::{Event, KeyName};
use glass_bench::core::nav::NavStack;
use glass_bench::layer_run::{
    self, Anchor, Flow, KeyboardInteractivity, Layer, LayerOptions, Margins, Options, Target,
    WindowApp,
};
use glass_bench::widgets::{
    Align, Id, Look, Measurer, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glass_bench::{Painter, Rect, Renderer, Scale};
use glass_shell::app::{self, scale};
use glass_shell::config::BarSettings;
use glass_shell::theme::{EDGE_ALPHA, hairline, marked_row};
use jiff::civil::Date;

use crate::command::{Command, Runner};
use crate::panel::{Act, Kind, Line, lines};
use crate::state::{Hub, State, Wake};

pub const GAP: i32 = 4;
const DAYS: usize = 7;

fn scroller() -> Id {
    Id::new("panel")
}

pub fn line_id(at: usize) -> Id {
    Id::new("line").index(at as u32)
}

pub fn mute_id(at: usize) -> Id {
    Id::new("mute").index(at as u32)
}

pub fn previous_id() -> Id {
    Id::new("previous")
}

pub fn next_id() -> Id {
    Id::new("next")
}

pub fn today_id() -> Id {
    Id::new("today")
}

pub fn height_of(look: &Look, count: usize) -> u32 {
    let m = Metrics::of(&look.theme);
    let count = count.max(1) as f32;
    (count * m.row_h + m.space(Space::Sm) * 2.0).ceil() as u32
}

fn build(t: &mut Tree, m: &Metrics, shown: &[Line], width: f32) {
    let cell = (width - m.space(Space::Sm) * 2.0) / DAYS as f32;
    t.col().align(Align::Stretch);
    t.scroll(scroller()).flex(1.0).align(Align::Stretch);
    t.col().pad(Space::Sm).align(Align::Stretch);
    for (at, line) in shown.iter().enumerate() {
        match line {
            Line::Heading(text) => {
                t.row()
                    .h(m.row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .align(Align::Center);
                t.label(text).role(Role::Title).flex(1.0).wrap_lines(1);
                t.end();
            }
            Line::Note(text) => {
                t.row()
                    .h(m.row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .align(Align::Center);
                t.label(text).role(Role::Hint).dim().flex(1.0).wrap_lines(1);
                t.end();
            }
            Line::Entry(e) => {
                let row = t
                    .list_row(line_id(at))
                    .h(m.row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .selected(e.marked)
                    .disabled(!e.enabled);
                if e.marked {
                    row.effects(marked_row());
                }
                t.label(&e.label).role(Role::Hint).flex(1.0).wrap_lines(1);
                if !e.detail.is_empty() {
                    t.label(&e.detail).role(Role::Hint).dim().wrap_lines(1);
                }
                t.end();
            }
            Line::Level {
                percent,
                max,
                muted,
                ..
            } => {
                t.row()
                    .h(m.row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.slider(line_id(at), *percent as f32, 0.0, *max as f32, 1.0)
                    .flex(1.0);
                t.label(&format!("{percent}%"))
                    .role(Role::Hint)
                    .min_w(m.row_h * 1.2)
                    .wrap_lines(1);
                t.button(mute_id(at), if *muted { "Unmute" } else { "Mute" });
                t.end();
            }
            Line::Month(name) => {
                t.row().h(m.row_h).gap(Space::Sm).align(Align::Center);
                t.button(previous_id(), "<");
                t.list_row(today_id())
                    .h(m.row_h)
                    .flex(1.0)
                    .pad_xy(Space::Sm, Space::None);
                t.spacer().flex(1.0);
                t.label(name).role(Role::Title).wrap_lines(1);
                t.spacer().flex(1.0);
                t.end();
                t.button(next_id(), ">");
                t.end();
            }
            Line::Week { days, today } => {
                t.row().h(m.row_h).align(Align::Center);
                for (day, text) in days.iter().enumerate() {
                    let mark = *today == Some(day);
                    let cell_row = t
                        .list_row(line_id(at).index(day as u32))
                        .w(cell)
                        .h(m.row_h)
                        .pad(Space::None)
                        .selected(mark)
                        .disabled(!mark);
                    if mark {
                        cell_row.effects(marked_row());
                    }
                    t.spacer().flex(1.0);
                    t.label(text).role(Role::Hint).wrap_lines(1);
                    t.spacer().flex(1.0);
                    t.end();
                }
                t.end();
            }
            Line::Rule => {
                t.row()
                    .h(m.row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .align(Align::Center);
                t.progress(0.0).flex(1.0).h(1.0);
                t.end();
            }
        }
    }
    t.end();
    t.end();
    t.end();
}

pub struct Popup {
    ui: Ui,
    nav: NavStack<u32>,
    queue: Vec<Event>,
    kind: Kind,
    hub: Arc<Hub>,
    runner: Runner,
    settings: BarSettings,
    shown: Vec<Line>,
    today: Date,
    month: i32,
    seen: Option<u64>,
    watch: Option<u64>,
    close: Arc<AtomicBool>,
    closed: bool,
}

impl Popup {
    pub fn new(
        look: Look,
        kind: Kind,
        hub: Arc<Hub>,
        runner: Runner,
        settings: BarSettings,
        today: Date,
        close: Arc<AtomicBool>,
    ) -> Popup {
        let shown = lines(&kind, &hub.snapshot(), &settings, today, 0);
        Popup {
            ui: Ui::new(look, Scale::fit(1.0, 1.0, 1.0, 1.0)),
            nav: NavStack::new(0),
            queue: Vec::new(),
            kind,
            hub,
            runner,
            settings,
            shown,
            today,
            month: 0,
            seen: None,
            watch: None,
            close,
            closed: false,
        }
    }

    pub fn shown(&self) -> &[Line] {
        &self.shown
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn rect(&self, id: Id) -> Rect {
        self.ui.responses.get(id).rect
    }

    fn refresh(&mut self) {
        let state: State = self.hub.snapshot();
        self.seen = Some(self.hub.generation());
        self.shown = lines(&self.kind, &state, &self.settings, self.today, self.month);
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Run(command) => self.runner.send(command),
            Act::Finish(command) => {
                self.runner.send(command);
                self.closed = true;
            }
            Act::Month(by) => {
                self.month += by;
                self.refresh();
            }
            Act::Today => {
                self.month = 0;
                self.refresh();
            }
        }
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        let events: Vec<Event> = std::mem::take(&mut self.queue)
            .into_iter()
            .filter(|e| match e {
                Event::Key {
                    key: KeyName::Escape,
                    down,
                    ..
                } => {
                    self.closed |= *down;
                    false
                }
                _ => true,
            })
            .collect();
        if self.seen != Some(self.hub.generation()) {
            self.refresh();
        }
        let m = Metrics::of(&self.ui.look.theme);
        let width = self.ui.scale.width_dp;
        let shown = &self.shown;
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| build(t, &m, shown, width);
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut tree);
        let mut acts = Vec::new();
        let answers = &self.ui.responses;
        for (at, line) in self.shown.iter().enumerate() {
            match line {
                Line::Entry(e) if answers.get(line_id(at)).clicked => acts.extend(e.act.clone()),
                Line::Level {
                    target, percent, ..
                } => {
                    let slid = answers.get(line_id(at));
                    let value = slid.value.round().max(0.0) as u32;
                    if slid.changed && value != *percent {
                        acts.push(Act::Run(Command::Volume {
                            target: target.clone(),
                            percent: value,
                        }));
                    }
                    if answers.get(mute_id(at)).clicked {
                        acts.push(Act::Run(Command::Mute {
                            target: target.clone(),
                        }));
                    }
                }
                Line::Month(_) => {
                    for (id, act) in [
                        (previous_id(), Act::Month(-1)),
                        (next_id(), Act::Month(1)),
                        (today_id(), Act::Today),
                    ] {
                        if answers.get(id).clicked {
                            acts.push(act);
                        }
                    }
                }
                _ => {}
            }
        }
        for act in acts {
            self.act(act);
        }
    }

    pub fn paint(&mut self, width: f32, height: f32) -> Painter {
        let theme = self.ui.look.theme;
        let mut p = Painter::new(width, height);
        p.fill(Rect::new(0.0, 0.0, width, height), 0.0, theme.ink);
        p.snapshot_backdrop();
        self.ui.paint(&mut p);
        p.ring(
            Rect::new(0.0, 0.0, width, height),
            0.0,
            hairline(self.ui.scale.factor),
            theme.paper.alpha(EDGE_ALPHA),
        );
        p
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        if let Some(id) = self.watch.take() {
            self.hub.unwatch(id);
        }
    }
}

impl WindowApp for Popup {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.paint(width, height)
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || self.ui.needs_redraw()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.watch = Some(self.hub.watch(wake));
    }

    fn flow(&self) -> Flow {
        if self.closed || self.close.load(Ordering::Acquire) {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub kind: Kind,
    pub output: String,
    pub center: f32,
    pub bar_width: f32,
}

pub fn placement(center: f32, width: u32, bar_width: f32) -> i32 {
    let room = (bar_width - width as f32).max(0.0);
    (center - width as f32 / 2.0).clamp(0.0, room).round() as i32
}

struct Open {
    kind: Kind,
    output: String,
    close: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    wake: Arc<Mutex<Option<Wake>>>,
}

impl Open {
    fn shut(&self) {
        self.close.store(true, Ordering::Release);
        if let Some(wake) = self.wake.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            wake();
        }
    }
}

struct Waker {
    popup: Popup,
    slot: Arc<Mutex<Option<Wake>>>,
}

impl WindowApp for Waker {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.popup.resized(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.popup.input(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.popup.frame(r, dt, width, height)
    }

    fn needs_redraw(&self) -> bool {
        self.popup.needs_redraw()
    }

    fn set_wake(&mut self, wake: Wake) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake.clone());
        self.popup.set_wake(wake);
    }

    fn flow(&self) -> Flow {
        self.popup.flow()
    }
}

pub struct Popups {
    pub look: Look,
    pub hub: Arc<Hub>,
    pub runner: Runner,
    pub settings: BarSettings,
    pub software: bool,
    open: Option<Open>,
}

impl Popups {
    pub fn new(
        look: Look,
        hub: Arc<Hub>,
        runner: Runner,
        settings: BarSettings,
        software: bool,
    ) -> Popups {
        Popups {
            look,
            hub,
            runner,
            settings,
            software,
            open: None,
        }
    }

    pub fn toggle(&mut self, request: Option<Request>) {
        let open = self.open.take().filter(|o| !o.done.load(Ordering::Acquire));
        if let Some(open) = &open {
            open.shut();
        }
        let Some(request) = request else { return };
        if open.is_some_and(|o| o.kind == request.kind && o.output == request.output) {
            return;
        }
        if let Kind::Menu(address) = &request.kind {
            self.runner.send(Command::TrayOpen {
                address: address.clone(),
            });
        }
        self.open = Some(self.spawn(request));
    }

    fn spawn(&self, request: Request) -> Open {
        let today = jiff::Zoned::now().date();
        let count = lines(
            &request.kind,
            &self.hub.snapshot(),
            &self.settings,
            today,
            0,
        )
        .len();
        let width = self.settings.panel_width;
        let layer = LayerOptions {
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::LEFT,
            size: (width, height_of(&self.look, count)),
            margins: Margins {
                top: GAP,
                left: placement(request.center, width, request.bar_width),
                ..Margins::default()
            },
            keyboard: KeyboardInteractivity::Exclusive,
            target: Target::Named(request.output.clone()),
            ..LayerOptions::default()
        };
        let open = Open {
            kind: request.kind.clone(),
            output: request.output.clone(),
            close: Arc::default(),
            done: Arc::default(),
            wake: Arc::default(),
        };
        let (close, done, wake) = (open.close.clone(), open.done.clone(), open.wake.clone());
        let (look, hub, runner) = (self.look, self.hub.clone(), self.runner.clone());
        let (settings, software) = (self.settings.clone(), self.software);
        let kind = request.kind;
        log::info!("open the {kind:?} panel on {}", request.output);
        std::thread::spawn(move || {
            let run = app::or_software(software, |software| {
                let made = Arc::new(AtomicBool::new(false));
                let seen = made.clone();
                let (kind, hub, runner) = (kind.clone(), hub.clone(), runner.clone());
                let (settings, close, wake) = (settings.clone(), close.clone(), wake.clone());
                let options = Options {
                    title: "bar-panel".into(),
                    software,
                    ..Options::default()
                };
                let run = layer_run::run(layer.clone(), options, move |_| {
                    seen.store(true, Ordering::Release);
                    Waker {
                        popup: Popup::new(
                            look,
                            kind.clone(),
                            hub.clone(),
                            runner.clone(),
                            settings.clone(),
                            today,
                            close.clone(),
                        ),
                        slot: wake.clone(),
                    }
                });
                (run, made.load(Ordering::Acquire))
            });
            if let Err(e) = run {
                log::error!("panel: {e:#}");
            }
            done.store(true, Ordering::Release);
            log::info!("panel closed");
        });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_stays_inside_the_bar() {
        assert_eq!(placement(500.0, 200, 1000.0), 400);
        assert_eq!(placement(990.0, 200, 1000.0), 800);
        assert_eq!(placement(10.0, 200, 1000.0), 0);
        assert_eq!(placement(100.0, 400, 300.0), 0);
    }
}
