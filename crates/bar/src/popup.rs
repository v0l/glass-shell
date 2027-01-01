use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use glass_shell::app::{self, scale};
use glass_shell::audio::Target as Sound;
use glass_shell::config::{BarSettings, QuickPosition};
use glass_shell::pam::{Secret, secret_field};
use glass_shell::popup::{self, Closer, Content, Place};
use glass_shell::theme::size::{
    DAY_DP, DAY_ROW_DP, LABEL_DP, MONTH_ROW_DP, PANE_GAP_DP, SEGMENTS_DP, SYSTEM_PANEL_DP, TILE_DP,
    VALUE_DP, WELL_GAP_DP,
};
use glass_shell::theme::{self, Panel};
use glasswork::core::input::{Event, KeyName};
use glasswork::core::nav::NavStack;
use glasswork::core::text_focus::KeyboardHint;
use glasswork::layer_run::Warm;
use glasswork::layer_run::{
    Anchor, Flow, KeyboardInteractivity, Layer, LayerOptions, Margins, Options, Target, WindowApp,
};
use glasswork::ui::effects::Tone;
use glasswork::ui::icons::Icon;
use glasswork::widgets::{
    Align, Id, Look, Measurer, MenuMark, MenuRow, Metrics, Query, Responses, Role, Space, Tree, Ui,
};
use glasswork::{Painter, Rect, Renderer, Scale};
use jiff::civil::Date;

use crate::command::{Command, Runner, spawn_program};
use crate::panel::{Act, Kind, Line, Tile, View, lines};
use crate::quick::{self, Input, Password};
use crate::state::{Hub, Shown, State, Wake};

const DAYS: usize = 7;
const NAMES: [&str; DAYS] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
const POLL: std::time::Duration = std::time::Duration::from_millis(50);

const GRAPH_DP: f32 = 34.0;
const SPARK_DP: f32 = 30.0;
const SECOND_DP: f32 = 10.0;
const METER_DP: f32 = 5.0;
const QUICK_ROWS: f32 = 11.0;
const PICKED_ROWS: f32 = 3.0;
const TODO_ROWS: f32 = 14.0;

pub fn field_id() -> Id {
    Id::new("panel-field")
}

fn scroller() -> Id {
    Id::new("panel")
}

pub fn line_id(at: usize) -> Id {
    Id::new("line").index(at as u32)
}

pub fn mute_id(at: usize) -> Id {
    Id::new("mute").index(at as u32)
}

pub fn secret_id() -> Id {
    Id::new("panel-secret")
}

fn password_key(shown: &[Line]) -> Option<String> {
    shown.iter().find_map(|line| match line {
        Line::Password { key, .. } => Some(key.clone()),
        _ => None,
    })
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

pub fn height_of(look: &Look, shown: &[Line]) -> u32 {
    let m = Metrics::of(&look.theme);
    let rows: f32 = shown
        .iter()
        .map(|line| match line {
            Line::Rule => m.separator_h,
            Line::Month(_) => MONTH_ROW_DP,
            Line::Weekdays | Line::Week { .. } => DAY_ROW_DP,
            Line::Graph { .. } => GRAPH_DP,
            Line::Tiles(_) => TILE_DP + WELL_GAP_DP,
            Line::Segments { .. } => SEGMENTS_DP + WELL_GAP_DP,
            _ => m.menu_row_h,
        })
        .sum();
    (rows.max(m.menu_row_h) + m.space(Space::Xs) * 2.0).ceil() as u32
}

pub fn tile_id(at: usize, i: usize) -> Id {
    line_id(at).index(i as u32 + 1)
}

fn day_cell(t: &mut Tree, id: Id, width: f32, text: &str, today: bool) {
    t.list_row(id)
        .w(width)
        .h(DAY_ROW_DP)
        .pad(Space::None)
        .selected(today)
        .passive();
    t.spacer().flex(1.0);
    t.label(text).wrap_lines(1);
    t.spacer().flex(1.0);
    t.end();
}

fn sound_icon(target: &Sound, muted: bool) -> Option<Icon> {
    match target {
        Sound::Source(_) => theme::microphone(muted),
        _ if muted => Some(Icon::Muted),
        _ => Some(Icon::Volume),
    }
}

fn build(t: &mut Tree, m: &Metrics, kind: &Kind, shown: &[Line], width: f32) {
    let cell = (width - m.space(Space::Sm) * 2.0) / DAYS as f32;
    t.col().align(Align::Stretch);
    t.scroll(scroller()).flex(1.0).align(Align::Stretch);
    t.col().pad_xy(Space::None, Space::Xs).align(Align::Stretch);
    for (at, line) in shown.iter().enumerate() {
        match line {
            Line::Heading(text) => t.menu_title(text),
            Line::Tiles(tiles) => {
                t.row()
                    .h(TILE_DP + WELL_GAP_DP)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm);
                let cell = (width - m.space(Space::Sm) * 3.0) * 0.5;
                for (i, tile) in tiles.iter().enumerate() {
                    tile_node(t, tile_id(at, i), cell, tile);
                }
                t.end();
            }
            Line::Segments { options, selected } => {
                t.row()
                    .h(SEGMENTS_DP + WELL_GAP_DP)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::None);
                t.list_row(line_id(at))
                    .effects(theme::inert_style())
                    .flex(1.0)
                    .h(SEGMENTS_DP)
                    .pad(Space::None)
                    .gap(Space::None)
                    .passive();
                for (i, (label, _)) in options.iter().enumerate() {
                    t.list_row(tile_id(at, i))
                        .flex(1.0)
                        .h(SEGMENTS_DP)
                        .pad(Space::None)
                        .selected(*selected == Some(i));
                    t.spacer().flex(1.0);
                    t.label(label).wrap_lines(1);
                    t.spacer().flex(1.0);
                    t.end();
                }
                t.end();
                t.end();
            }
            Line::Graph { values, max } => {
                t.row().h(GRAPH_DP).pad_xy(Space::Sm, Space::None);
                t.sparkline(values, max.map(|m| (0.0, m)))
                    .flex(1.0)
                    .h(GRAPH_DP);
                t.end();
            }
            Line::Field(hint) => {
                t.row().h(m.menu_row_h).pad_xy(Space::Sm, Space::None);
                t.field(field_id(), hint).flex(1.0).default_focus();
                t.end();
            }
            Line::Task { text, done, .. } => {
                t.row().h(m.menu_row_h).align(Align::Center);
                let mark = match done {
                    true => MenuMark::Icon(Icon::Check),
                    false => MenuMark::None,
                };
                let row = t
                    .menu_row(line_id(at), MenuRow::new(text).mark(mark))
                    .flex(1.0);
                if *done {
                    row.alpha(m.menu_dim);
                }
                t.list_row(mute_id(at))
                    .w(m.menu_row_h)
                    .h(m.menu_row_h)
                    .pad(Space::None);
                t.spacer().flex(1.0);
                t.label("x").dim();
                t.spacer().flex(1.0);
                t.end();
                t.end();
            }
            Line::Toggle { label, on, .. } => {
                t.row()
                    .h(m.menu_row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.menu_column(MenuMark::None);
                t.label(label).flex(1.0).wrap_lines(1);
                t.toggle(line_id(at), *on);
                t.end();
            }
            Line::Slider {
                label, value, max, ..
            } => {
                t.row()
                    .h(m.menu_row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.menu_column(MenuMark::None);
                t.label(label).wrap_lines(1);
                t.slider(line_id(at), *value as f32, 0.0, *max as f32, 1.0)
                    .flex(1.0);
                t.label(&format!("{value}%")).dim();
                t.end();
            }
            Line::Password { hint, .. } => {
                t.row().h(m.menu_row_h).pad_xy(Space::Sm, Space::None);
                t.field(secret_id(), hint).flex(1.0);
                t.end();
            }
            Line::Note(text) => {
                t.row()
                    .h(m.menu_row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.menu_column(MenuMark::None);
                t.label(text).dim().flex(1.0).wrap_lines(1);
                t.end();
            }
            Line::Entry(e) => {
                let mark = match kind {
                    Kind::Menu(_) if e.marked => MenuMark::Icon(Icon::Check),
                    _ if e.marked => MenuMark::Radio(true),
                    _ => MenuMark::None,
                };
                let mut row = MenuRow::new(&e.label)
                    .mark(mark)
                    .accel(&e.detail)
                    .disabled(!e.enabled);
                if e.submenu {
                    row = row.submenu();
                }
                t.menu_row(line_id(at), row);
            }
            Line::Level {
                label,
                target,
                percent,
                max,
                muted,
            } => {
                t.row()
                    .h(m.menu_row_h)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.list_row(mute_id(at))
                    .w(m.menu_column_w)
                    .h(m.menu_row_h)
                    .pad(Space::None)
                    .gap(Space::None);
                match sound_icon(target, *muted) {
                    Some(icon) => t.menu_column(MenuMark::Icon(icon)),
                    None => t.menu_column(MenuMark::None),
                }
                t.end();
                t.label(label).w(LABEL_DP).wrap_lines(1);
                t.slider(line_id(at), *percent as f32, 0.0, *max as f32, 1.0)
                    .flex(1.0);
                t.label(&format!("{percent}%"))
                    .dim()
                    .w(VALUE_DP)
                    .wrap_lines(1);
                t.end();
            }
            Line::Month(name) => {
                t.row()
                    .h(MONTH_ROW_DP)
                    .pad_xy(Space::Sm, Space::None)
                    .gap(Space::Sm)
                    .align(Align::Center);
                t.button(previous_id(), "\u{2039}")
                    .effects(theme::button_style());
                t.spacer().flex(1.0);
                t.label(name).role(Role::Title).wrap_lines(1);
                t.spacer().flex(1.0);
                t.button(next_id(), "\u{203a}")
                    .effects(theme::button_style());
                t.end();
            }
            Line::Weekdays => {
                t.row()
                    .h(DAY_ROW_DP)
                    .pad_xy(Space::Sm, Space::None)
                    .align(Align::Center);
                for name in NAMES {
                    t.row().w(cell).align(Align::Center);
                    t.spacer().flex(1.0);
                    t.label(name).role(Role::Caption).dim().wrap_lines(1);
                    t.spacer().flex(1.0);
                    t.end();
                }
                t.end();
            }
            Line::Week { days, today } => {
                t.row()
                    .h(DAY_ROW_DP)
                    .pad_xy(Space::Sm, Space::None)
                    .align(Align::Center);
                for (day, text) in days.iter().enumerate() {
                    let id = line_id(at).index(day as u32);
                    day_cell(t, id, cell, text, *today == Some(day));
                }
                t.end();
            }
            Line::Today(text) => {
                t.menu_row(today_id(), MenuRow::new(text).accel("Today"));
            }
            Line::Rule => {
                t.separator().h(m.separator_h);
            }
        }
    }
    t.end();
    t.end();
    t.end();
}

fn tile_node(t: &mut Tree, id: Id, width: f32, tile: &Tile) {
    t.list_row(id).w(width).h(TILE_DP).pad(Space::Sm).passive();
    t.col().flex(1.0).gap(Space::None).align(Align::Stretch);
    t.row().align(Align::Center);
    t.label(&tile.name).wrap_lines(1);
    t.spacer().flex(1.0);
    t.label(&tile.value).role(Role::Title).wrap_lines(1);
    t.end();
    let range = tile.max.map(|m| (0.0, m));
    let height = match tile.second.is_empty() {
        true => SPARK_DP,
        false => SPARK_DP - SECOND_DP,
    };
    if tile.history.is_empty() {
        t.col().h(SPARK_DP);
        t.end();
    } else {
        t.sparkline(&tile.history, range)
            .h(height)
            .tone(Tone::Named("data1"));
    }
    if !tile.second.is_empty() {
        t.sparkline(&tile.second, range)
            .h(SECOND_DP)
            .tone(Tone::Named("data2"));
    }
    if let Some(level) = tile.level {
        t.progress(level).h(METER_DP);
    }
    t.label(&tile.sub).role(Role::Caption).dim().wrap_lines(2);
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
    view: View,
    seen: Option<u64>,
    watch: Option<u64>,
    closed: bool,
    zoom: f32,
}

impl Popup {
    pub fn new(
        look: Look,
        kind: Kind,
        hub: Arc<Hub>,
        runner: Runner,
        settings: BarSettings,
        today: Date,
    ) -> Popup {
        let view = View::default();
        let shown = lines(&kind, &hub.snapshot(), &settings, today, view);
        let mut ui = Ui::new(look, Scale::fit(1.0, 1.0, 1.0, 1.0));
        *ui.field_mut(secret_id()) = secret_field();
        if kind == Kind::Todo {
            ui.text.focus(u64::from(field_id().0), KeyboardHint::Text);
        }
        Popup {
            ui,
            nav: NavStack::new(0),
            queue: Vec::new(),
            kind,
            hub,
            runner,
            settings,
            shown,
            today,
            view,
            seen: None,
            watch: None,
            closed: false,
            zoom: 1.0,
        }
    }

    pub fn page(mut self, page: usize) -> Popup {
        self.view.page = page;
        self.refresh();
        self
    }

    pub fn zoomed(mut self, percent: u32) -> Popup {
        if self.kind == Kind::Quick {
            self.zoom = percent as f32 / 100.0;
        }
        self
    }

    pub fn pointer_first(mut self) -> Popup {
        self.ui.set_pointer_override(Some(true));
        self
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
        let asked = password_key(&self.shown);
        let paired = state.bt_prompt.as_ref().map(|p| p.address.clone());
        self.shown = lines(&self.kind, &state, &self.settings, self.today, self.view);
        let asks = password_key(&self.shown);
        if asks != asked {
            *self.ui.field_mut(secret_id()) = secret_field();
            if asks.is_some() && (asks == state.wifi_pick || asks == paired) {
                self.ui.set_focus(secret_id());
            }
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Run(command) => self.runner.send(command),
            Act::Finish(command) => {
                self.runner.send(command);
                self.closed = true;
            }
            Act::Month(by) => {
                self.view.month += by;
                self.refresh();
            }
            Act::Today => {
                self.view.month = 0;
                self.refresh();
            }
            Act::Bridges => {
                self.view.bridges = !self.view.bridges;
                self.refresh();
            }
            Act::Ask(action) => {
                self.view.asked = action;
                self.refresh();
            }
            Act::Page(page) => {
                self.view.page = page;
                self.view.asked = None;
                *self.ui.field_mut(secret_id()) = secret_field();
                log::info!("quick settings page {page}");
                self.refresh();
            }
            Act::Input(input) => {
                let page = match self.kind {
                    Kind::Network => Some(&quick::NetworkPage as &dyn quick::Page),
                    Kind::Bluetooth => Some(&quick::BluetoothPage as &dyn quick::Page),
                    _ => quick::PAGES.get(self.view.page).copied(),
                };
                if let Some(page) = page {
                    log::info!("{} page: {input:?}", page.name());
                    page.input(input, &self.hub, &self.runner);
                }
                self.refresh();
            }
        }
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        let mut batch = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            match event {
                Event::Key {
                    key: KeyName::Escape,
                    down,
                    ..
                } => self.closed |= down,
                Event::Key {
                    key: KeyName::Enter,
                    down,
                    ..
                } if self.ui.focus() == Some(field_id()) => {
                    if down {
                        self.pass(meas, &mut batch, 0.0);
                        self.submit();
                    }
                }
                Event::Key {
                    key: KeyName::Enter,
                    down,
                    ..
                } if self.ui.focus() == Some(secret_id()) => {
                    if down {
                        self.pass(meas, &mut batch, 0.0);
                        self.unlock();
                    }
                }
                other => {
                    if matches!(other, Event::Key { down: true, .. }) {
                        self.ui.set_pointer_override(None);
                    }
                    batch.push(other);
                }
            }
        }
        self.pass(meas, &mut batch, dt);
    }

    fn submit(&mut self) {
        let text = self.ui.field_text(field_id()).trim().to_string();
        if !text.is_empty() {
            self.runner.send(Command::TodoAdd { text });
        }
        self.ui.field_mut(field_id()).clear();
    }

    fn unlock(&mut self) {
        let key = password_key(&self.shown);
        let text = Secret::new(self.ui.field_text(secret_id()).to_string());
        *self.ui.field_mut(secret_id()) = secret_field();
        if let Some(key) = key.filter(|_| !text.is_empty()) {
            self.act(Act::Input(Input::Submitted(key, Password(text))));
        }
    }

    fn pass(&mut self, meas: &mut dyn Measurer, batch: &mut Vec<Event>, dt: f32) {
        let events = std::mem::take(batch);
        if self.seen != Some(self.hub.generation()) {
            self.refresh();
        }
        let m = Metrics::of(&self.ui.look.theme);
        let width = self.ui.scale.width_dp;
        let (kind, shown) = (&self.kind, &self.shown);
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| build(t, &m, kind, shown, width);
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
                Line::Segments { options, .. } => {
                    for (i, (_, act)) in options.iter().enumerate() {
                        if answers.get(tile_id(at, i)).clicked {
                            acts.push(act.clone());
                        }
                    }
                }
                Line::Toggle { key, on, .. } => {
                    let flipped = answers.get(line_id(at));
                    let now = flipped.value > 0.5;
                    if flipped.changed && now != *on {
                        acts.push(Act::Input(Input::Toggled(key.clone(), now)));
                    }
                }
                Line::Slider { key, value, .. } => {
                    let slid = answers.get(line_id(at));
                    let now = slid.value.round().max(0.0) as u32;
                    if slid.changed && now != *value {
                        acts.push(Act::Input(Input::Slid(key.clone(), now)));
                    }
                }
                Line::Month(_) => {
                    for (id, act) in [(previous_id(), Act::Month(-1)), (next_id(), Act::Month(1))] {
                        if answers.get(id).clicked {
                            acts.push(act);
                        }
                    }
                }
                Line::Today(_) if answers.get(today_id()).clicked => acts.push(Act::Today),
                Line::Task { at: task, .. } => {
                    if answers.get(mute_id(at)).clicked {
                        acts.push(Act::Run(Command::TodoRemove { at: *task }));
                    } else if answers.get(line_id(at)).clicked {
                        acts.push(Act::Run(Command::TodoToggle { at: *task }));
                    }
                }
                _ => {}
            }
        }
        let task = |a: &Act| {
            matches!(
                a,
                Act::Run(Command::TodoToggle { .. } | Command::TodoRemove { .. })
            )
        };
        if acts.iter().any(task) {
            self.ui.set_focus(field_id());
        }
        for act in acts {
            self.act(act);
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
        Panel::fill(p, &theme, factor, translucent, rect);
        for (at, line) in self.shown.iter().enumerate() {
            let wells: Vec<Id> = match line {
                Line::Tiles(tiles) => (0..tiles.len()).map(|i| tile_id(at, i)).collect(),
                Line::Segments { .. } => vec![line_id(at)],
                _ => continue,
            };
            for id in wells {
                let slot = self.ui.responses.get(id).rect;
                let area = Rect::new(slot.x, slot.y, slot.w, slot.h).scaled(factor);
                theme::well(p, &theme, factor, area, theme.radii.pill * factor);
            }
        }
        p.snapshot_backdrop();
        self.ui.paint(p);
    }
}

impl Content for Popup {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, width: f32, height: f32) {
        self.step(r, dt);
        self.paint_into(p, width, height, r.translucent());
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
        self.ui.scale = scale(width, height, scale_factor * f64::from(self.zoom));
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.paint(width, height, r.translucent())
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || self.ui.needs_redraw()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.watch = Some(self.hub.watch(wake));
    }

    fn flow(&self) -> Flow {
        if self.closed {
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
    pub room: u32,
    pub bar_width: f32,
}

pub fn placement(center: f32, width: u32, bar_width: f32) -> i32 {
    let room = (bar_width - width as f32).max(0.0);
    (center - width as f32 / 2.0).clamp(0.0, room).round() as i32
}

pub fn quick_left(at: QuickPosition, center: f32, width: u32, bar_width: f32) -> i32 {
    let center = match at {
        QuickPosition::Item => center,
        QuickPosition::Left => 0.0,
        QuickPosition::Center => bar_width / 2.0,
        QuickPosition::Right => bar_width,
    };
    placement(center, width, bar_width)
}

pub fn size_of(look: &Look, kind: &Kind, shown: &[Line], settings: &BarSettings) -> (u32, u32) {
    let width = match kind {
        Kind::Calendar => {
            let m = Metrics::of(&look.theme);
            (DAY_DP * DAYS as f32 + m.space(Space::Sm) * 2.0).ceil() as u32 + 2
        }
        Kind::Menu(_) | Kind::Power => settings.menu_width,
        Kind::System => settings.panel_width.max(SYSTEM_PANEL_DP as u32),
        Kind::Quick => settings.quick_width,
        _ => settings.panel_width,
    };
    let mut height = height_of(look, shown);
    if *kind == Kind::Todo {
        let m = Metrics::of(&look.theme);
        height = height.max((m.menu_row_h * TODO_ROWS).ceil() as u32);
    }
    if matches!(kind, Kind::Network | Kind::Bluetooth)
        && shown.iter().any(|l| matches!(l, Line::Toggle { .. }))
    {
        let m = Metrics::of(&look.theme);
        height += (m.menu_row_h * PICKED_ROWS).ceil() as u32;
    }
    if *kind != Kind::Quick {
        return (width, height);
    }
    let m = Metrics::of(&look.theme);
    let height = height.max((m.menu_row_h * QUICK_ROWS).ceil() as u32);
    let zoomed = |dp: u32| (dp * settings.quick_zoom).div_ceil(100);
    (zoomed(width), zoomed(height))
}

struct Open {
    kind: Kind,
    output: String,
    closer: Closer,
    done: Arc<AtomicBool>,
}

pub struct Popups {
    pub look: Look,
    pub hub: Arc<Hub>,
    pub runner: Runner,
    pub settings: BarSettings,
    pub software: bool,
    pub warm: Warm,
    open: Option<Open>,
    drawing: Option<JoinHandle<()>>,
    serial: u64,
}

impl Popups {
    pub fn new(
        look: Look,
        hub: Arc<Hub>,
        runner: Runner,
        settings: BarSettings,
        software: bool,
        warm: Warm,
    ) -> Popups {
        Popups {
            look,
            hub,
            runner,
            settings,
            software,
            warm,
            open: None,
            drawing: None,
            serial: 0,
        }
    }

    pub fn toggle(&mut self, request: Option<Request>) {
        let open = self.open.take().filter(|o| !o.done.load(Ordering::Acquire));
        if let Some(open) = &open {
            open.closer.ask();
            self.hub.update(|s| s.open = None);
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
        self.serial += 1;
        let shown = Shown {
            kind: request.kind.clone(),
            output: request.output.clone(),
            serial: self.serial,
        };
        self.hub.update(|s| s.open = Some(shown.clone()));
        self.open = Some(match request.kind {
            Kind::Apps => self.apps(request, shown),
            _ => self.spawn(request, shown),
        });
    }

    fn apps(&self, request: Request, shown: Shown) -> Open {
        let open = Open {
            kind: request.kind.clone(),
            output: request.output.clone(),
            closer: Closer::default(),
            done: Arc::default(),
        };
        let (closer, done) = (open.closer.clone(), open.done.clone());
        let (argv, hub) = (self.settings.launcher.clone(), self.hub.clone());
        std::thread::spawn(move || {
            match spawn_program(&argv) {
                Ok(mut child) => {
                    log::info!("started bar.launcher, pid {}", child.id());
                    loop {
                        match child.try_wait() {
                            Ok(None) if !closer.asked() => std::thread::sleep(POLL),
                            Ok(None) => {
                                if let Err(e) = child.kill().and_then(|_| child.wait().map(drop)) {
                                    log::warn!("stop bar.launcher: {e}");
                                }
                                break;
                            }
                            Ok(Some(status)) => {
                                log::info!("bar.launcher ended, {status}");
                                break;
                            }
                            Err(e) => {
                                log::error!("wait for bar.launcher: {e}");
                                break;
                            }
                        }
                    }
                }
                Err(e) => log::error!("bar.launcher: {e:#}"),
            }
            done.store(true, Ordering::Release);
            closed(&hub, &shown);
        });
        open
    }

    fn spawn(&mut self, request: Request, shown: Shown) -> Open {
        let today = jiff::Zoned::now().date();
        let content = lines(
            &request.kind,
            &self.hub.snapshot(),
            &self.settings,
            today,
            View::default(),
        );
        let (width, height) = size_of(&self.look, &request.kind, &content, &self.settings);
        let left = match request.kind {
            Kind::Quick => quick_left(
                self.settings.quick_position,
                request.center,
                width,
                request.bar_width,
            ),
            _ => placement(request.center, width, request.bar_width),
        };
        let layer = LayerOptions {
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::LEFT,
            size: (width, height.min(request.room.max(1))),
            margins: Margins {
                left,
                top: PANE_GAP_DP as i32,
                ..Margins::default()
            },
            keyboard: KeyboardInteractivity::Exclusive,
            target: Target::Named(request.output.clone()),
            ..LayerOptions::default()
        };
        let open = Open {
            kind: request.kind.clone(),
            output: request.output.clone(),
            closer: Closer::default(),
            done: Arc::default(),
        };
        let (closer, done) = (open.closer.clone(), open.done.clone());
        let (look, hub, runner) = (self.look, self.hub.clone(), self.runner.clone());
        let (settings, software) = (self.settings.clone(), self.software);
        let warm = self.warm.clone();
        let place = Place::Inset(theme::bleed(&self.look.theme));
        let kind = request.kind;
        log::info!("open the {kind:?} panel on {}", request.output);
        let previous = self.drawing.take();
        self.drawing = Some(after(previous, move || {
            let run = app::or_software(software, |software| {
                let made = Arc::new(AtomicBool::new(false));
                let seen = made.clone();
                let (kind, hub, runner) = (kind.clone(), hub.clone(), runner.clone());
                let settings = settings.clone();
                let options = Options {
                    title: "bar-panel".into(),
                    software,
                    ..Options::default()
                };
                let run = popup::run(
                    layer.clone(),
                    options,
                    (place, look.theme),
                    &warm,
                    closer.clone(),
                    move |_| {
                        seen.store(true, Ordering::Release);
                        Popup::new(
                            look,
                            kind.clone(),
                            hub.clone(),
                            runner.clone(),
                            settings.clone(),
                            today,
                        )
                        .pointer_first()
                        .zoomed(settings.quick_zoom)
                    },
                );
                (run, made.load(Ordering::Acquire))
            });
            if let Err(e) = run {
                log::error!("panel: {e:#}");
            }
            done.store(true, Ordering::Release);
            closed(&hub, &shown);
            log::info!("panel closed");
        }));
        open
    }
}

fn after(previous: Option<JoinHandle<()>>, job: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::spawn(move || {
        if previous.is_some_and(|p| p.join().is_err()) {
            log::error!("the panel before this one crashed");
        }
        job();
    })
}

fn closed(hub: &Hub, shown: &Shown) {
    hub.update(|s| {
        if s.open.as_ref() == Some(shown) {
            s.open = None;
            s.wifi_pick = None;
            s.wifi_note = None;
            s.bt_pick = None;
            s.bt_note = None;
        }
    });
    if matches!(shown.kind, Kind::Bluetooth | Kind::Quick) {
        hub.bluetooth.send(crate::bluetooth::Ask::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_draws_only_after_the_one_before_it_has_finished() {
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (first, second) = (order.clone(), order.clone());
        let slow = after(None, move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            first.lock().unwrap().push(1);
        });
        after(Some(slow), move || second.lock().unwrap().push(2))
            .join()
            .unwrap();
        assert_eq!(*order.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn a_panel_stays_inside_the_bar() {
        assert_eq!(placement(500.0, 200, 1000.0), 400);
        assert_eq!(placement(990.0, 200, 1000.0), 800);
        assert_eq!(placement(10.0, 200, 1000.0), 0);
        assert_eq!(placement(100.0, 400, 300.0), 0);
    }
}
