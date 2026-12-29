use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use glass_shell::app::scale;
use glass_shell::icons;
use glass_shell::popup::Content;
use glass_shell::theme::size::ROW_ICON_DP;
use glass_shell::theme::{self, Panel};
use glasswork::core::input::{Event, KeyName};
use glasswork::core::keymap::{Dispatch, KeyMap, Mode};
use glasswork::core::nav::NavStack;
use glasswork::core::text_focus::KeyboardHint;
use glasswork::layer_run::{Flow, WindowApp};
use glasswork::ui::icons::{Icon, icon_fit};
use glasswork::widgets::{
    Align, Id, Look, Measurer, MenuMark, MenuRow, Metrics, Query, Responses, Space, Tree, Ui,
};
use glasswork::{Color, Painter, Rect, Renderer, Scale, TextureId};

use crate::matching::{Searchable, rank};

const DETAIL_SHARE: f32 = 0.4;
const RUN_KEY: &str = "Shift+Enter";

fn whole_row_anchor(anchor: f32, row: f32, view: f32) -> (usize, f32) {
    let rows = (view / row).floor().max(1.0);
    let above = ((rows - 1.0) * anchor).floor();
    (rows as usize, ((above + 0.5) * row / view).min(1.0))
}

#[derive(Clone, Debug)]
pub struct Row {
    pub lead: String,
    pub title: String,
    pub detail: String,
    pub search: Searchable,
    pub pin: Option<usize>,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Item(usize),
    Typed(String),
    Command(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Chosen(Choice),
    Cancelled,
}

pub type Accept = Box<dyn FnMut(&Choice) -> Result<(), String>>;

#[derive(Clone, Debug)]
pub struct Words {
    pub heading: String,
    pub prompt: String,
    pub empty: String,
    pub run: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Up,
    Down,
    PageUp,
    PageDown,
    Accept,
    Cancel,
}

fn keys() -> KeyMap<Action> {
    KeyMap::new()
        .bind_repeating(KeyName::Up, Mode::Any, Action::Up)
        .bind_repeating(KeyName::Down, Mode::Any, Action::Down)
        .bind_repeating(KeyName::Tab, Mode::Any, Action::Down)
        .bind_repeating(KeyName::PageUp, Mode::Any, Action::PageUp)
        .bind_repeating(KeyName::PageDown, Mode::Any, Action::PageDown)
        .bind(KeyName::Enter, Mode::Any, Action::Accept)
        .bind(KeyName::Escape, Mode::Any, Action::Cancel)
}

fn field() -> Id {
    Id::new("query")
}

fn list() -> Id {
    Id::new("list")
}

fn row_id(item: usize) -> Id {
    Id::new("row").index(item as u32)
}

fn pin_id(item: usize) -> Id {
    Id::new("pin").index(item as u32)
}

fn run_id() -> Id {
    Id::new("run")
}

fn icon_id(item: usize) -> Id {
    Id::new("icon").index(item as u32)
}

fn well_id(column: u32) -> Id {
    Id::new("well").index(column)
}

fn chrome(m: &Metrics, words: &Words) -> f32 {
    let heading = match words.heading.is_empty() {
        true => 0.0,
        false => m.menu_row_h + m.space(Space::Xs),
    };
    let run = match words.run {
        Some(_) => m.menu_row_h + m.space(Space::Xs),
        None => 0.0,
    };
    m.space(Space::Xs) * 4.0 + m.field_h + heading + run
}

pub fn surface_size(look: &Look, width: u32, rows: u32, words: &Words) -> (u32, u32) {
    let m = Metrics::of(&look.theme);
    let height = chrome(&m, words) + m.row_h * rows as f32;
    (width, height.ceil() as u32)
}

struct Model {
    rows: Rc<[Row]>,
    search: Vec<Searchable>,
    words: Words,
    shown: Vec<usize>,
    query: String,
    selected: usize,
    error: Option<String>,
    pins: Vec<usize>,
    split: usize,
    room: usize,
    icons: bool,
}

impl Model {
    fn arrange(&mut self) {
        let found = rank(&self.search, &self.query);
        self.split = match self.query.is_empty() {
            true => self.pins.len().min(self.room),
            false => 0,
        };
        let pinned = &self.pins[..self.split];
        let rest = found.into_iter().filter(|i| !pinned.contains(i));
        self.shown = pinned.iter().copied().chain(rest).collect();
    }

    fn filter(&mut self, query: &str) -> bool {
        if query == self.query {
            return false;
        }
        self.query = query.to_string();
        self.arrange();
        self.selected = 0;
        self.error = None;
        true
    }

    fn screen(&self, t: &mut Tree, q: &Query, m: &Metrics, width: f32, page: usize) {
        t.col()
            .pad_xy(Space::None, Space::Xs)
            .gap(Space::Xs)
            .align(Align::Stretch);
        t.row().pad_xy(Space::Sm, Space::None).h(m.field_h);
        t.field(field(), &self.words.prompt)
            .default_focus()
            .flex(1.0)
            .h(m.field_h);
        t.end();
        if let Some(error) = &self.error {
            t.row().pad_xy(Space::Sm, Space::None);
            t.label(error).wrap_lines(2).flex(1.0);
            t.end();
        }
        let split = self.split;
        if split == 0 && !self.words.heading.is_empty() {
            t.menu_title(&self.words.heading);
        }
        if self.shown.is_empty() {
            t.row()
                .pad_xy(Space::Sm, Space::None)
                .gap(Space::Sm)
                .h(m.row_h)
                .align(Align::Center);
            t.menu_column(MenuMark::None);
            t.label(&self.words.empty).dim().flex(1.0).wrap_lines(1);
            t.end();
            t.spacer().flex(1.0);
        } else if split == 0 {
            self.all(t, q, m, width, 0);
        } else {
            let column = (width - m.space(Space::Sm) * 3.0) * 0.5;
            t.row()
                .pad_xy(Space::Sm, Space::None)
                .gap(Space::Sm)
                .flex(1.0)
                .align(Align::Stretch);
            for side in 0..2 {
                t.list_row(well_id(side))
                    .effects(glass_shell::theme::inert_style())
                    .w(column)
                    .pad(Space::None)
                    .gap(Space::None)
                    .passive();
                t.col()
                    .flex(1.0)
                    .h(m.menu_row_h + m.row_h * page as f32)
                    .gap(Space::None)
                    .align(Align::Stretch);
                if side == 0 {
                    t.menu_title("Pinned");
                    for at in 0..split {
                        let item = self.shown[at];
                        self.item(t, m, column, pin_id(item), at);
                    }
                } else {
                    t.menu_title(&format!("All {}", self.words.heading.to_lowercase()));
                    self.all(t, q, m, column, split);
                }
                t.end();
                t.end();
            }
            t.end();
        }
        if let Some(run) = &self.words.run {
            let row = MenuRow {
                accel: RUN_KEY,
                ..MenuRow::new(run)
            };
            t.menu_row(run_id(), row);
        }
        t.col().h(0.0);
        t.end();
        t.end();
    }

    fn all(&self, t: &mut Tree, q: &Query, m: &Metrics, width: f32, split: usize) {
        let count = self.shown.len() - split;
        let (lo, hi) = q.window(list(), count, m.row_h);
        t.vlist(list(), count, m.row_h, (lo, hi)).flex(1.0);
        for at in split + lo..split + hi {
            self.item(t, m, width, row_id(self.shown[at]), at);
        }
        t.end();
    }

    fn item(&self, t: &mut Tree, m: &Metrics, width: f32, id: Id, at: usize) {
        let row = &self.rows[self.shown[at]];
        t.list_row(id)
            .h(m.row_h)
            .pad_xy(Space::Sm, Space::None)
            .gap(Space::Sm)
            .selected(at == self.selected);
        if self.icons {
            t.custom(icon_id(self.shown[at]), ROW_ICON_DP, ROW_ICON_DP);
        } else {
            t.menu_column(MenuMark::None);
        }
        if !row.lead.is_empty() {
            t.label(&row.lead).dim().wrap_lines(1);
        }
        t.label(&row.title).flex(1.0).wrap_lines(1);
        if !row.detail.is_empty() {
            t.label(&row.detail)
                .dim()
                .wrap_lines(1)
                .max_w(width * DETAIL_SHARE);
        }
        t.end();
    }
}

fn load_icon(name: &str, side: u32) -> Option<icons::Bitmap> {
    let started = Instant::now();
    let size = u16::try_from(side).unwrap_or(u16::MAX);
    let Some(path) = icons::find_file(name, None, size) else {
        log::warn!("no icon {name} in any theme");
        return None;
    };
    match icons::from_file(&path, side) {
        Ok(bitmap) => {
            log::debug!("icon {name} read in {:?}", started.elapsed());
            Some(bitmap)
        }
        Err(e) => {
            log::warn!("icon {name}: {e:#}");
            None
        }
    }
}

pub struct Menu {
    ui: Ui,
    nav: NavStack<u32>,
    keys: KeyMap<Action>,
    queue: Vec<Event>,
    model: Model,
    page: usize,
    anchor: f32,
    accept: Accept,
    outcome: Option<Outcome>,
    textures: HashMap<usize, Option<TextureId>>,
}

impl Menu {
    pub fn new(look: Look, rows: Rc<[Row]>, words: Words, accept: Accept) -> Menu {
        let anchor = look.theme.spacing.scroll_anchor;
        let search: Vec<_> = rows.iter().map(|r| r.search.clone()).collect();
        let mut ui = Ui::new(look, Scale::fit(1.0, 1.0, 1.0, 1.0));
        ui.text.focus(u64::from(field().0), KeyboardHint::Text);
        let mut pins: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].pin.is_some()).collect();
        pins.sort_by_key(|i| rows[*i].pin);
        let icons = rows.iter().any(|r| r.icon.is_some());
        let mut model = Model {
            icons,
            shown: Vec::new(),
            rows,
            search,
            words,
            query: String::new(),
            selected: 0,
            error: None,
            pins,
            split: 0,
            room: usize::MAX,
        };
        model.arrange();
        Menu {
            ui,
            nav: NavStack::new(0),
            keys: keys(),
            queue: Vec::new(),
            model,
            page: 1,
            anchor,
            accept,
            outcome: None,
            textures: HashMap::new(),
        }
    }

    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    pub fn query(&self) -> &str {
        &self.model.query
    }

    pub fn selected(&self) -> Option<usize> {
        self.model.shown.get(self.model.selected).copied()
    }

    pub fn shown(&self) -> &[usize] {
        &self.model.shown
    }

    pub fn error(&self) -> Option<&str> {
        self.model.error.as_deref()
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn pin_rect(&self, item: usize) -> Rect {
        self.ui.responses.get(pin_id(item)).rect
    }

    pub fn row_rect(&self, item: usize) -> Rect {
        self.ui.responses.get(row_id(item)).rect
    }

    pub fn list_rect(&self) -> Rect {
        self.ui.responses.get(list()).rect
    }

    pub fn run_rect(&self) -> Rect {
        self.ui.responses.get(run_id()).rect
    }

    pub fn icon_rect(&self, item: usize) -> Rect {
        self.ui.responses.get(icon_id(item)).rect
    }

    fn load_icons(&mut self, r: &mut Renderer) {
        if !self.model.icons {
            return;
        }
        let side = (ROW_ICON_DP * self.ui.scale.factor).round() as u32;
        for item in self.model.shown.clone() {
            if self.textures.contains_key(&item) || self.icon_rect(item).h <= 0.0 {
                continue;
            }
            let texture = self.model.rows[item]
                .icon
                .as_deref()
                .and_then(|name| load_icon(name, side))
                .map(|b| r.create_texture(b.width, b.height, &b.rgba));
            self.textures.insert(item, texture);
        }
    }

    fn paint_icons(&self, p: &mut Painter, factor: f32) {
        if !self.model.icons {
            return;
        }
        let (pinned, listed) = self.model.shown.split_at(self.model.split);
        self.paint_slots(p, factor, pinned);
        p.push_clip(self.list_rect().scaled(factor));
        self.paint_slots(p, factor, listed);
        p.pop_clip();
    }

    fn paint_slots(&self, p: &mut Painter, factor: f32, items: &[usize]) {
        for &item in items {
            let slot = self.icon_rect(item);
            if slot.h <= 0.0 {
                continue;
            }
            let area = slot.scaled(factor);
            match self.textures.get(&item).copied().flatten() {
                Some(texture) => {
                    let whole = Rect::new(0.0, 0.0, 1.0, 1.0);
                    p.image(texture, area, 0.0, whole, Color::WHITE);
                }
                None => {
                    let theme = &self.ui.look.theme;
                    let ink = match self.selected() == Some(item) {
                        true => theme.on_accent,
                        false => theme.paper,
                    };
                    icon_fit(p, area, Icon::Grid, ink.alpha(0.5));
                }
            }
        }
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32) {
        let mut batch = Vec::new();
        for event in std::mem::take(&mut self.queue) {
            if self.outcome.is_some() {
                return;
            }
            let Event::Key {
                key,
                down,
                mods,
                repeat,
            } = event
            else {
                batch.push(event);
                continue;
            };
            match self.keys.dispatch(key, Mode::Any, repeat) {
                Dispatch::Action(action) if down => {
                    self.pass(meas, &mut batch, 0.0);
                    let typed = mods.shift || mods.ctrl;
                    match action {
                        Action::Down if key == KeyName::Tab && mods.shift => self.act(Action::Up),
                        Action::Accept if typed => {
                            let text = self.model.query.clone();
                            self.choose(match self.model.words.run {
                                Some(_) => Choice::Command(text),
                                None => Choice::Typed(text),
                            })
                        }
                        other => self.act(other),
                    }
                }
                Dispatch::Action(_) => {}
                _ if matches!(key, KeyName::Enter | KeyName::Tab) => {}
                _ => batch.push(event),
            }
        }
        if self.outcome.is_none() {
            self.pass(meas, &mut batch, dt);
        }
    }

    fn pass(&mut self, meas: &mut dyn Measurer, batch: &mut Vec<Event>, dt: f32) {
        let events = std::mem::take(batch);
        let m = Metrics::of(&self.ui.look.theme);
        let width = self.ui.scale.width_dp;
        let page = self.page;
        let model = &mut self.model;
        let mut refiltered = false;
        let mut build = |t: &mut Tree, _: &Responses, q: &Query| {
            refiltered |= model.filter(q.field_text(field()));
            model.screen(t, q, &m, width, page);
        };
        self.ui.frame(&mut self.nav, &events, dt, meas, &mut build);
        let text = self.ui.field_text(field()).to_string();
        refiltered |= self.model.filter(&text);
        if refiltered {
            self.ui.scroll_to_row(list(), 0, m.row_h);
        }
        let clicked = self.model.shown.iter().copied().find(|i| {
            self.ui.responses.get(row_id(*i)).clicked || self.ui.responses.get(pin_id(*i)).clicked
        });
        if let Some(item) = clicked {
            self.ui.set_focus(field());
            self.choose(Choice::Item(item));
        } else if self.ui.responses.get(run_id()).clicked {
            self.ui.set_focus(field());
            self.choose(Choice::Command(self.model.query.clone()));
        }
    }

    fn act(&mut self, action: Action) {
        let last = self.model.shown.len().saturating_sub(1);
        let at = self.model.selected;
        let to = match action {
            Action::Up => at.saturating_sub(1),
            Action::Down => (at + 1).min(last),
            Action::PageUp => at.saturating_sub(self.page),
            Action::PageDown => (at + self.page).min(last),
            Action::Accept => {
                let choice = match self.selected() {
                    Some(item) => Choice::Item(item),
                    None => Choice::Typed(self.model.query.clone()),
                };
                return self.choose(choice);
            }
            Action::Cancel => {
                self.outcome = Some(Outcome::Cancelled);
                return;
            }
        };
        if to != at {
            self.model.selected = to;
            let row = Metrics::of(&self.ui.look.theme).row_h;
            if let Some(at) = to.checked_sub(self.model.split) {
                self.ui.scroll_to_row(list(), at, row);
            }
        }
    }

    fn choose(&mut self, choice: Choice) {
        match (self.accept)(&choice) {
            Ok(()) => self.outcome = Some(Outcome::Chosen(choice)),
            Err(why) => self.model.error = Some(why),
        }
    }

    pub fn paint(&mut self, width: f32, height: f32, translucent: bool) -> Painter {
        let mut p = Painter::new(width, height);
        self.paint_into(&mut p, width, height, translucent);
        p
    }

    fn paint_into(&mut self, p: &mut Painter, width: f32, height: f32, translucent: bool) {
        let factor = self.ui.scale.factor;
        let theme = self.ui.look.theme;
        let rect = Rect::new(0.0, 0.0, width, height);
        Panel::fill(p, &theme, factor, translucent, rect);
        if self.model.split > 0 {
            for side in 0..2 {
                let slot = self.ui.responses.get(well_id(side)).rect.scaled(factor);
                theme::well(p, &theme, factor, slot, theme.radii.pill * factor);
            }
        }
        p.snapshot_backdrop();
        self.ui.paint(p);
        self.paint_icons(p, factor);
    }
}

impl Content for Menu {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, width: f32, height: f32) {
        self.step(r, dt);
        self.load_icons(r);
        self.paint_into(p, width, height, r.translucent());
    }
}

impl WindowApp for Menu {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
        let m = Metrics::of(&self.ui.look.theme);
        let view = self.ui.scale.height_dp - chrome(&m, &self.model.words);
        let (page, anchor) = whole_row_anchor(self.anchor, m.row_h, view.max(m.row_h));
        self.page = page;
        self.model.room = page;
        self.model.arrange();
        self.ui.look.theme.spacing.scroll_anchor = anchor;
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.step(r, dt);
        self.load_icons(r);
        self.paint(width, height, r.translucent())
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || self.ui.needs_redraw()
    }

    fn flow(&self) -> Flow {
        if self.outcome.is_some() {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}
