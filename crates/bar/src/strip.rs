use std::collections::HashMap;
use std::sync::Arc;

use glass_shell::app::scale;
use glass_shell::audio::Target;
use glass_shell::clock::{clock_text, clock_wait_ms};
use glass_shell::config::{BarSettings, BarStat};
use glass_shell::theme::size::{
    BAR_ICON_DP, BAR_SCRIM_DP, BAR_SIDE_DP, BEAD_DP, BEAD_GAP_DP, BEAD_MIN_TOP_DP, BEAD_TOP_DP,
    WORKSPACE_DP,
};
use glass_shell::theme::{self, Shadow, hairline};
use glasswork::core::input::{Button, Event, LINE_PX, Point};
use glasswork::core::nav::NavStack;
use glasswork::layer_run::{Anchor, LayerOptions, Margins, WindowApp, Zone};
use glasswork::render::TextureId;
use glasswork::ui::icons::{Icon, icon_fit};
use glasswork::widgets::{Align, Id, Look, Measurer, Query, Responses, Role, Space, Tree, Ui};
use glasswork::{Color, Painter, Rect, Renderer, Scale};
use jiff::Zoned;

use crate::command::{Command, Runner};
use crate::gauge::{self, Gauge, Plan};
use crate::icons::{self, resolve};
use crate::net::Kind as NetKind;
use crate::panel::Kind;
use crate::popup::Request;
use crate::power::{Battery, Flow};
use crate::state::{Hub, Reading, State, Wake};
use crate::tray::Art;

const LOW_PERCENT: u32 = 20;
const APPS: &str = "Applications";
const TITLE_ROOM_DP: f32 = 80.0;
const TITLE_SHARE: f32 = 0.3;

fn title_id() -> Id {
    Id::new("title")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Chip {
    Apps,
    Workspace(i32),
    Tray(String),
    Network,
    Bluetooth,
    Volume,
    Battery,
    Gpu(u32),
    Cpu,
    Fans,
    Memory,
    Todo,
    Notifications,
    Clock,
    Quick,
    Power,
}

impl Chip {
    pub fn id(&self) -> Id {
        match self {
            Chip::Apps => Id::new("apps"),
            Chip::Workspace(n) => Id::new("workspace").index(*n as u32),
            Chip::Tray(address) => Id::new("tray").child(address),
            Chip::Network => Id::new("network"),
            Chip::Bluetooth => Id::new("bluetooth"),
            Chip::Volume => Id::new("volume"),
            Chip::Battery => Id::new("battery"),
            Chip::Clock => Id::new("clock"),
            Chip::Gpu(n) => Id::new("gpu").index(*n),
            Chip::Cpu => Id::new("cpu"),
            Chip::Fans => Id::new("fans"),
            Chip::Memory => Id::new("memory"),
            Chip::Todo => Id::new("todo"),
            Chip::Notifications => Id::new("notifications"),
            Chip::Power => Id::new("power"),
            Chip::Quick => Id::new("quick"),
        }
    }

    fn shows(&self, kind: &Kind) -> bool {
        match (self, kind) {
            (Chip::Apps, Kind::Apps)
            | (Chip::Network, Kind::Network)
            | (Chip::Bluetooth, Kind::Bluetooth)
            | (Chip::Volume, Kind::Volume)
            | (Chip::Battery, Kind::Battery)
            | (Chip::Clock, Kind::Calendar)
            | (Chip::Gpu(_) | Chip::Cpu | Chip::Fans | Chip::Memory, Kind::System)
            | (Chip::Todo, Kind::Todo)
            | (Chip::Notifications, Kind::Notifications)
            | (Chip::Power, Kind::Power)
            | (Chip::Quick, Kind::Quick) => true,
            (Chip::Tray(a), Kind::Menu(b)) => a == b,
            _ => false,
        }
    }

    fn slot(&self) -> Id {
        self.id().child("icon")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Run(Command),
    Open(Kind),
}

pub fn pressed(chip: &Chip, button: Button, state: &State) -> Option<Effect> {
    use Button::{Left, Middle, Right};
    match (chip, button) {
        (Chip::Apps, Left) => Some(Effect::Open(Kind::Apps)),
        (Chip::Workspace(id), Left) => Some(Effect::Run(Command::Workspace { id: *id })),
        (Chip::Tray(address), _) => {
            let item = state.tray.ready()?.iter().find(|i| &i.address == address)?;
            let address = address.clone();
            match button {
                Left if item.menu_only => Some(Effect::Open(Kind::Menu(address))),
                Left => Some(Effect::Run(Command::TrayActivate { address })),
                Right if item.menu_path.is_some() => Some(Effect::Open(Kind::Menu(address))),
                Middle => Some(Effect::Run(Command::TraySecondary { address })),
                _ => None,
            }
        }
        (Chip::Network, Left) => Some(Effect::Open(Kind::Network)),
        (Chip::Bluetooth, Left) => Some(Effect::Open(Kind::Bluetooth)),
        (Chip::Volume, Left | Right) => Some(Effect::Open(Kind::Volume)),
        (Chip::Volume, Middle) => {
            let sink = state.audio.ready()?.sink()?;
            Some(Effect::Run(Command::Mute {
                target: Target::Sink(sink.name.clone()),
            }))
        }
        (Chip::Battery, Left) => Some(Effect::Open(Kind::Battery)),
        (Chip::Clock, Left) => Some(Effect::Open(Kind::Calendar)),
        (Chip::Gpu(_) | Chip::Cpu | Chip::Fans | Chip::Memory, Left) => {
            Some(Effect::Open(Kind::System))
        }
        (Chip::Todo, Left) => Some(Effect::Open(Kind::Todo)),
        (Chip::Notifications, Left) => Some(Effect::Open(Kind::Notifications)),
        (Chip::Notifications, Middle) => {
            let paused = !state.notes.ready()?.paused;
            Some(Effect::Run(Command::NotesPause { paused }))
        }
        (Chip::Power, Left) => Some(Effect::Open(Kind::Power)),
        (Chip::Quick, Left) => Some(Effect::Open(Kind::Quick)),
        _ => None,
    }
}

pub fn scrolled(
    chip: &Chip,
    notches: i32,
    state: &State,
    settings: &BarSettings,
) -> Option<Effect> {
    match chip {
        Chip::Workspace(_) => Some(Effect::Run(Command::WorkspaceStep {
            by: -notches.signum(),
        })),
        Chip::Tray(address) => Some(Effect::Run(Command::TrayScroll {
            address: address.clone(),
            delta: notches,
        })),
        Chip::Fans => Some(Effect::Run(Command::FanStep {
            by: notches.signum(),
        })),
        Chip::Volume => {
            let sink = state.audio.ready()?.sink()?;
            let by = i64::from(notches) * i64::from(settings.volume_step);
            let to = (i64::from(sink.percent) + by).clamp(0, i64::from(settings.volume_max));
            Some(Effect::Run(Command::Volume {
                target: Target::Sink(sink.name.clone()),
                percent: to as u32,
            }))
        }
        _ => None,
    }
}

struct Picture {
    art: Art,
    texture: Option<TextureId>,
}

struct Seen {
    chip: Chip,
    text: String,
    current: bool,
    faded: bool,
    urgent: bool,
    icon: bool,
    gauge: Option<Gauge>,
    plan: Option<Plan>,
}

impl Seen {
    fn new(chip: Chip, text: impl Into<String>) -> Seen {
        Seen {
            chip,
            text: text.into(),
            current: false,
            faded: false,
            urgent: false,
            icon: false,
            gauge: None,
            plan: None,
        }
    }

    fn gauge(chip: Chip, gauge: Gauge) -> Seen {
        let mut seen = Seen::new(chip, "");
        seen.gauge = Some(gauge);
        seen
    }

    fn icon(mut self) -> Seen {
        self.icon = true;
        self
    }
}

struct Model {
    left: Vec<Seen>,
    title: String,
    right: Vec<Seen>,
}

impl Model {
    fn drop_a_reading(&mut self) -> bool {
        for shrink in [Gauge::shorten, Gauge::tighten] {
            let gauges = self.right.iter_mut().filter_map(|s| s.gauge.as_mut());
            if gauges.fold(false, |any, gauge| shrink(gauge) | any) {
                return true;
            }
        }
        if self.clear_text(&Chip::Bluetooth) {
            return true;
        }
        let rank = |chip: &Chip| match chip {
            Chip::Memory => Some(0),
            Chip::Fans => Some(1),
            Chip::Cpu => Some(2),
            Chip::Gpu(_) => Some(3),
            _ => None,
        };
        let next = self
            .right
            .iter()
            .enumerate()
            .filter_map(|(at, s)| rank(&s.chip).map(|r| (r, at)))
            .min();
        if let Some((_, at)) = next {
            self.right.remove(at);
            return true;
        }
        if self.clear_text(&Chip::Network) {
            return true;
        }
        if !self.title.is_empty() {
            self.title.clear();
            return true;
        }
        let before = self.right.len();
        self.right.retain(|s| s.chip != Chip::Bluetooth);
        self.right.len() < before
    }

    fn clear_text(&mut self, chip: &Chip) -> bool {
        let found = self
            .right
            .iter_mut()
            .find(|s| s.chip == *chip && !s.text.is_empty());
        let Some(seen) = found else {
            return false;
        };
        seen.text.clear();
        true
    }
}

fn system_chips(state: &State, settings: &BarSettings, right: &mut Vec<Seen>) {
    let system = match &state.system {
        Reading::Ready(system) => system,
        Reading::Failed(_) => {
            right.push(Seen::new(Chip::Cpu, "system ?"));
            return;
        }
        Reading::Waiting => return,
    };
    for (at, gpu) in gauge::gpus(system, settings) {
        right.push(Seen::gauge(Chip::Gpu(at), gpu));
    }
    right.extend(gauge::cpu(system, settings).map(|g| Seen::gauge(Chip::Cpu, g)));
    if let Some(fans) = &system.fans
        && settings.stats.contains(&BarStat::Fans)
    {
        let hottest = system
            .gpus
            .iter()
            .filter_map(|g| g.temp)
            .fold(fans.cpu_temp.round() as u32, u32::max);
        let text = format!("{} {hottest}\u{b0}", fans.profile);
        right.push(Seen::new(Chip::Fans, text));
    }
    right.extend(gauge::ram(system, settings).map(|g| Seen::gauge(Chip::Memory, g)));
}

fn model(state: &State, output: &str, settings: &BarSettings, clock: String) -> Model {
    let mut left = vec![Seen::new(Chip::Apps, APPS).icon()];
    let mut title = String::new();
    if let Some(desktop) = state.desktop.ready() {
        let focused = desktop.focused(output);
        for w in desktop.on(output) {
            let mut seen = Seen::new(Chip::Workspace(w.id), &w.name);
            seen.current = focused == Some(w.id);
            seen.faded = w.windows == 0 && !seen.current;
            seen.urgent = desktop.urgent.contains(&w.id);
            left.push(seen);
        }
        if focused.is_some() {
            title = desktop.title.clone();
        }
    }
    let mut right = Vec::new();
    system_chips(state, settings, &mut right);
    for item in state.tray.ready().into_iter().flatten() {
        right.push(Seen::new(Chip::Tray(item.address.clone()), &item.title).icon());
    }
    match &state.network {
        Reading::Ready(net) => {
            let text = match net.route() {
                Some(route) => {
                    let address = route.addresses.first().unwrap_or(&route.name);
                    let signal = state
                        .wifi
                        .ready()
                        .filter(|_| route.kind == NetKind::Wifi)
                        .and_then(|w| w.active());
                    match signal {
                        Some(spot) => format!("{}% {address}", spot.strength),
                        None => address.clone(),
                    }
                }
                None => "offline".into(),
            };
            right.push(Seen::new(Chip::Network, text).icon());
        }
        Reading::Failed(_) => right.push(Seen::new(Chip::Network, "network ?")),
        Reading::Waiting => {}
    }
    if let Some(radio) = state.bluetooth.ready()
        && !radio.adapters.is_empty()
    {
        let connected = radio.devices.iter().filter(|d| d.connected);
        let text = match (radio.powered(), connected.clone().count()) {
            (false, _) => "off".into(),
            (true, 0) => String::new(),
            (true, count) => match { connected }.find_map(|d| d.battery) {
                Some(battery) => format!("{battery}%"),
                None => count.to_string(),
            },
        };
        right.push(Seen::new(Chip::Bluetooth, text).icon());
    }
    match &state.audio {
        Reading::Ready(audio) => {
            if let Some(sink) = audio.sink() {
                let text = match sink.muted {
                    true => "muted".into(),
                    false => format!("{}%", sink.percent),
                };
                right.push(Seen::new(Chip::Volume, text).icon());
            }
        }
        Reading::Failed(_) => right.push(Seen::new(Chip::Volume, "no sound")),
        Reading::Waiting => {}
    }
    match &state.battery {
        Reading::Ready(Some(battery)) => {
            let text = format!("{}%", battery.percent);
            right.push(Seen::new(Chip::Battery, text).icon());
        }
        Reading::Failed(_) => right.push(Seen::new(Chip::Battery, "battery ?")),
        _ => {}
    }
    if let Some(items) = state.todo.ready() {
        let left = items.iter().filter(|i| !i.done).count();
        let text = match left {
            0 => String::new(),
            n => n.to_string(),
        };
        right.push(Seen::new(Chip::Todo, text).icon());
    }
    if let Some(notes) = state.notes.ready() {
        let text = match (notes.paused, notes.history.len()) {
            (true, _) => "paused".into(),
            (false, 0) => String::new(),
            (false, n) => n.to_string(),
        };
        right.push(Seen::new(Chip::Notifications, text).icon());
    }
    right.push(Seen::new(Chip::Quick, "").icon());
    right.push(Seen::new(Chip::Clock, clock));
    right.push(Seen::new(Chip::Power, "").icon());
    if let Some(open) = state.open.as_ref().filter(|o| o.output == output) {
        for seen in left.iter_mut().chain(right.iter_mut()) {
            if !matches!(seen.chip, Chip::Workspace(_)) {
                seen.current = seen.chip.shows(&open.kind);
            }
        }
    }
    if let Some(lit) = &state.lit {
        for seen in right.iter_mut() {
            seen.current |= seen.chip.shows(&lit.kind);
        }
    }
    Model { left, title, right }
}

fn chip_node(t: &mut Tree, seen: &Seen, height: f32, has_picture: bool) {
    if let Some(plan) = &seen.plan {
        t.list_row(seen.chip.id())
            .h(height)
            .w(plan.width)
            .selected(seen.current)
            .passive();
        t.end();
        return;
    }
    let square = matches!(seen.chip, Chip::Workspace(_));
    let node = t
        .list_row(seen.chip.id())
        .h(height)
        .min_w(WORKSPACE_DP)
        .pad_xy(if square { Space::None } else { Space::Sm }, Space::None)
        .gap(if square { Space::None } else { Space::Xs })
        .selected(seen.current)
        .passive();
    if square {
        node.w(if seen.urgent {
            WORKSPACE_DP * 1.5
        } else {
            WORKSPACE_DP
        });
        t.spacer().flex(1.0);
    }
    let is_tray = matches!(seen.chip, Chip::Tray(_));
    if seen.icon && (!is_tray || has_picture) {
        t.custom(seen.chip.slot(), BAR_ICON_DP, BAR_ICON_DP);
    }
    if is_tray {
        if !has_picture {
            let initial: String = seen.text.chars().take(1).collect();
            t.label(&initial.to_uppercase()).wrap_lines(1);
        }
    } else if !seen.text.is_empty() {
        let role = if seen.chip == Chip::Apps {
            Role::Button
        } else {
            Role::Body
        };
        let label = t.label(&seen.text).role(role).wrap_lines(1);
        if seen.faded {
            label.dim();
        }
    }
    if seen.urgent {
        t.dot();
    }
    if square {
        t.spacer().flex(1.0);
    }
    t.end();
}

fn battery_icon(p: &mut Painter, area: Rect, battery: Battery, ink: Color, warm: Color, line: f32) {
    let body = Rect::new(area.x, area.y + area.h * 0.22, area.w * 0.86, area.h * 0.56);
    p.ring(body, body.h * 0.2, line, ink);
    p.fill(
        Rect::new(
            body.right(),
            area.y + area.h * 0.39,
            area.w * 0.1,
            area.h * 0.22,
        ),
        0.0,
        ink,
    );
    let inner = Rect::new(
        body.x + line * 2.0,
        body.y + line * 2.0,
        (body.w - line * 4.0).max(0.0),
        (body.h - line * 4.0).max(0.0),
    );
    let level = battery.percent.min(100) as f32 / 100.0;
    let hot = battery.flow == Flow::Charging
        || battery.flow == Flow::Discharging && battery.percent <= LOW_PERCENT;
    p.fill(
        Rect::new(inner.x, inner.y, inner.w * level, inner.h),
        0.0,
        if hot { warm } else { ink },
    );
}

pub fn layer(height: u32) -> LayerOptions {
    LayerOptions {
        anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
        size: (0, height),
        zone: Zone::Own,
        target: glasswork::layer_run::Target::Each,
        ..LayerOptions::default()
    }
    .with_bleed(Margins {
        bottom: i32::try_from(BAR_SCRIM_DP.saturating_sub(height)).unwrap_or_default(),
        ..Margins::default()
    })
}

pub struct Strip {
    ui: Ui,
    nav: NavStack<u32>,
    queue: Vec<Event>,
    output: String,
    hub: Arc<Hub>,
    runner: Runner,
    settings: BarSettings,
    open: Box<dyn FnMut(Option<Request>)>,
    chips: Vec<Chip>,
    pictures: HashMap<String, Picture>,
    side: u32,
    pointer: Option<Point>,
    held: Option<(Chip, Button)>,
    travel: f32,
    watch: Option<u64>,
    current: Vec<Chip>,
    room: u32,
    plans: Vec<(Chip, Plan)>,
}

impl Strip {
    pub fn new(
        look: Look,
        output: String,
        hub: Arc<Hub>,
        runner: Runner,
        settings: BarSettings,
        open: Box<dyn FnMut(Option<Request>)>,
    ) -> Strip {
        Strip {
            ui: Ui::new(look, Scale::fit(1.0, 1.0, 1.0, 1.0)),
            nav: NavStack::new(0),
            queue: Vec::new(),
            output,
            hub,
            runner,
            settings,
            open,
            chips: Vec::new(),
            pictures: HashMap::new(),
            side: 0,
            pointer: None,
            held: None,
            travel: 0.0,
            watch: None,
            current: Vec::new(),
            room: u32::MAX,
            plans: Vec::new(),
        }
    }

    pub fn room_below(&mut self, height: u32) {
        self.room = height;
    }

    pub fn chips(&self) -> &[Chip] {
        &self.chips
    }

    pub fn current(&self) -> &[Chip] {
        &self.current
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn rect(&self, chip: &Chip) -> Rect {
        self.ui.responses.get(chip.id()).rect
    }

    fn height(&self) -> f32 {
        BEAD_DP.min(self.bar_height() - BEAD_MIN_TOP_DP).max(1.0)
    }

    fn top(&self) -> f32 {
        BEAD_TOP_DP.min(self.bar_height() - self.height())
    }

    fn bar_height(&self) -> f32 {
        self.settings.height as f32
    }

    fn under(&self, at: Option<Point>) -> Option<Chip> {
        let at = at?;
        let k = self.ui.scale.factor;
        let (x, y) = (at.x / k, at.y / k);
        self.chips
            .iter()
            .find(|c| {
                let r = self.rect(c);
                x >= r.x && x < r.right() && y >= 0.0 && y < self.bar_height()
            })
            .cloned()
    }

    fn effect(&mut self, chip: &Chip, effect: Option<Effect>) {
        match effect {
            Some(Effect::Run(command)) => self.runner.send(command),
            Some(Effect::Open(kind)) => {
                let rect = self.rect(chip);
                (self.open)(Some(Request {
                    kind,
                    output: self.output.clone(),
                    center: rect.x + rect.w / 2.0,
                    room: self.room,
                    bar_width: self.ui.scale.width_dp,
                }));
            }
            None => {}
        }
    }

    fn answer(&mut self, state: &State) {
        let Some(kind) = state.asked.clone() else {
            return;
        };
        let elsewhere = state
            .desktop
            .ready()
            .is_some_and(|d| d.focused(&self.output).is_none());
        if elsewhere {
            return;
        }
        let chip = self.chips.iter().find(|c| c.shows(&kind)).cloned();
        if chip.is_none() && self.chips.is_empty() {
            return;
        }
        self.hub.update(|s| s.asked = None);
        match chip {
            Some(chip) => self.effect(&chip, Some(Effect::Open(kind))),
            None => log::warn!("nothing on this bar opens the {kind:?} panel"),
        }
    }

    fn pointer_event(&mut self, event: &Event, state: &State) {
        match *event {
            Event::PointerMoved(at) => self.pointer = Some(at),
            Event::PointerLeft => {
                self.pointer = None;
                self.held = None;
            }
            Event::PointerButton { button, down } => {
                let chip = self.under(self.pointer);
                if down {
                    if chip.is_none() {
                        (self.open)(None);
                    }
                    self.held = chip.map(|c| (c, button));
                } else if let Some((held, with)) = self.held.take()
                    && with == button
                    && chip.as_ref() == Some(&held)
                {
                    log::info!("{button:?} click on {}", name(&held));
                    let effect = pressed(&held, button, state);
                    if !matches!(effect, Some(Effect::Open(_))) {
                        (self.open)(None);
                    }
                    self.effect(&held, effect);
                }
            }
            Event::Wheel { dy, lines, .. } => {
                let notches = if lines {
                    self.travel = 0.0;
                    dy.signum() * dy.abs().ceil()
                } else {
                    self.travel += dy;
                    let whole = (self.travel / LINE_PX).trunc();
                    self.travel -= whole * LINE_PX;
                    whole
                } as i32;
                if notches != 0
                    && let Some(chip) = self.under(self.pointer)
                {
                    let effect = scrolled(&chip, notches, state, &self.settings);
                    self.effect(&chip, effect);
                }
            }
            _ => {}
        }
    }

    pub fn step(&mut self, meas: &mut dyn Measurer, dt: f32, now: &Zoned) {
        let state = self.hub.snapshot();
        let events = std::mem::take(&mut self.queue);
        for event in &events {
            self.pointer_event(event, &state);
        }
        self.answer(&state);
        let clock = clock_text(&self.settings.clock, now);
        let mut model = model(&state, &self.output, &self.settings, clock);
        let events: Vec<Event> = events
            .into_iter()
            .filter(|e| matches!(e, Event::PointerMoved(_) | Event::PointerLeft))
            .collect();
        let height = self.height();
        loop {
            for seen in &mut model.right {
                seen.plan = seen.gauge.as_ref().map(|g| gauge::plan(g, height, meas));
            }
            self.build(meas, &model, &[], height, 0.0);
            if self.title_fits(&model) || !model.drop_a_reading() {
                break;
            }
        }
        self.build(meas, &model, &events, height, dt);
        self.plans = model
            .right
            .iter_mut()
            .filter_map(|s| Some((s.chip.clone(), s.plan.take()?)))
            .collect();
        self.current = model
            .left
            .iter()
            .chain(&model.right)
            .filter(|s| s.current)
            .map(|s| s.chip.clone())
            .collect();
        self.chips = model
            .left
            .into_iter()
            .chain(model.right)
            .map(|s| s.chip)
            .collect();
    }

    fn title_fits(&self, model: &Model) -> bool {
        let (Some(left), Some(right)) = (model.left.last(), model.right.first()) else {
            return true;
        };
        let end = model
            .right
            .last()
            .map_or(0.0, |s| self.rect(&s.chip).right());
        self.rect(&right.chip).x - self.rect(&left.chip).right() >= TITLE_ROOM_DP
            && end <= self.ui.scale.width_dp + 0.5
    }

    fn build(
        &mut self,
        meas: &mut dyn Measurer,
        model: &Model,
        events: &[Event],
        height: f32,
        dt: f32,
    ) {
        let top = self.top();
        let room = self.ui.scale.width_dp * TITLE_SHARE;
        let pictures = &self.pictures;
        let mut tree = |t: &mut Tree, _: &Responses, _: &Query| {
            t.col().align(Align::Stretch);
            t.col().h(top);
            t.end();
            t.row().align(Align::Start);
            t.col().w(BAR_SIDE_DP);
            t.end();
            for seen in &model.left {
                chip_node(t, seen, height, false);
                t.col().w(BEAD_GAP_DP);
                t.end();
            }
            t.row().flex(1.0).h(height).align(Align::Center);
            if !model.title.is_empty() {
                t.col().w(BEAD_GAP_DP);
                t.end();
                t.list_row(title_id())
                    .h(height)
                    .pad_xy(Space::Md, Space::None)
                    .passive();
                t.label(&model.title).dim().wrap_lines(1).max_w(room);
                t.end();
            }
            t.spacer().flex(1.0);
            t.end();
            for seen in &model.right {
                let has_picture = match &seen.chip {
                    Chip::Tray(address) => {
                        pictures.get(address).is_some_and(|p| p.texture.is_some())
                    }
                    _ => false,
                };
                t.col().w(BEAD_GAP_DP);
                t.end();
                chip_node(t, seen, height, has_picture);
            }
            t.col().w(BAR_SIDE_DP);
            t.end();
            t.end();
            t.end();
        };
        self.ui.frame(&mut self.nav, events, dt, meas, &mut tree);
    }

    fn pictures(&mut self, r: &mut Renderer) {
        let side = (BAR_ICON_DP * self.ui.scale.factor).round() as u32;
        let resized = std::mem::replace(&mut self.side, side) != side;
        let state = self.hub.snapshot();
        let items = state.tray.ready().map(Vec::as_slice).unwrap_or_default();
        self.pictures.retain(|address, picture| {
            let keep = !resized
                && items
                    .iter()
                    .any(|i| &i.address == address && i.art == picture.art);
            if !keep && let Some(texture) = picture.texture {
                r.remove_texture(texture);
            }
            keep
        });
        for item in items {
            if self.pictures.contains_key(&item.address) {
                continue;
            }
            let texture = match resolve(&item.art, side) {
                Ok(b) => Some(r.create_texture(b.width, b.height, &b.rgba)),
                Err(e) => {
                    log::warn!("tray item {}: {e:#}", item.address);
                    None
                }
            };
            self.pictures.insert(
                item.address.clone(),
                Picture {
                    art: item.art.clone(),
                    texture,
                },
            );
        }
    }

    pub fn paint(&mut self, width: f32, height: f32) -> Painter {
        let factor = self.ui.scale.factor;
        let theme = self.ui.look.theme;
        let line = hairline(factor);
        let mut p = Painter::new(width, height);
        let top = theme::named(&theme, "bar");
        theme::fade_down(&mut p, Rect::new(0.0, 0.0, width, height), 0.0, top);
        let title = (self.ui.responses.get(title_id()).rect, false);
        let chips = self
            .chips
            .iter()
            .map(|c| (self.ui.responses.get(c.id()).rect, self.current.contains(c)));
        for (slot, current) in chips.chain([title]) {
            if slot.w <= 0.0 {
                continue;
            }
            let area = slot.scaled(factor);
            let body = match current {
                true => theme.accent,
                false => theme::named(&theme, "tint"),
            };
            let shadow = Some(Shadow::bead());
            theme::lens(&mut p, &theme, factor, area, area.h * 0.5, body, shadow);
        }
        p.snapshot_backdrop();
        self.ui.paint(&mut p);
        for (chip, plan) in &self.plans {
            let current = self.current.contains(chip);
            plan.paint(&mut p, &theme, self.rect(chip), factor, current);
        }
        let state = self.hub.snapshot();
        for chip in &self.chips {
            let slot = self.ui.responses.get(chip.slot()).rect;
            if slot.w <= 0.0 {
                continue;
            }
            let area = Rect::new(
                (slot.x * factor).round(),
                (slot.y * factor).round(),
                (slot.w * factor).round(),
                (slot.h * factor).round(),
            );
            let ink = if self.current.contains(chip) {
                theme.on_accent
            } else {
                theme.paper
            };
            match chip {
                Chip::Apps => icon_fit(&mut p, area, Icon::Grid, ink),
                Chip::Tray(address) => {
                    if let Some(texture) = self.pictures.get(address).and_then(|p| p.texture) {
                        p.image(
                            texture,
                            area,
                            0.0,
                            Rect::new(0.0, 0.0, 1.0, 1.0),
                            Color::WHITE,
                        );
                    }
                }
                Chip::Network => {
                    let wifi = state
                        .network
                        .ready()
                        .and_then(|n| n.route())
                        .is_some_and(|i| i.kind == NetKind::Wifi);
                    let icon = if wifi { icons::wifi() } else { icons::wired() };
                    if let Some(icon) = icon {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Bluetooth => {
                    if let Some(icon) = icons::bluetooth() {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Volume => {
                    let muted = state
                        .audio
                        .ready()
                        .and_then(|a| a.sink())
                        .is_some_and(|s| s.muted);
                    let icon = if muted { Icon::Muted } else { Icon::Volume };
                    icon_fit(&mut p, area, icon, ink);
                }
                Chip::Battery => {
                    if let Reading::Ready(Some(battery)) = state.battery {
                        let low = theme::named(&theme, "critical");
                        battery_icon(&mut p, area, battery, ink, low, line);
                    }
                }
                Chip::Todo => {
                    if let Some(icon) = icons::list() {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Notifications => {
                    if let Some(icon) = icons::bell() {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Quick => {
                    if let Some(icon) = icons::sliders() {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Power => {
                    if let Some(icon) = icons::power() {
                        icon_fit(&mut p, area, icon, ink);
                    }
                }
                Chip::Workspace(_)
                | Chip::Clock
                | Chip::Gpu(_)
                | Chip::Cpu
                | Chip::Fans
                | Chip::Memory => {}
            }
        }
        p
    }
}

fn name(chip: &Chip) -> String {
    match chip {
        Chip::Tray(address) => format!("tray item {address}"),
        other => format!("{other:?}"),
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        if let Some(id) = self.watch.take() {
            self.hub.unwatch(id);
        }
    }
}

impl WindowApp for Strip {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.ui.scale = scale(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.queue.push(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.pictures(r);
        self.step(r, dt, &Zoned::now());
        self.paint(width, height)
    }

    fn needs_redraw(&self) -> bool {
        !self.queue.is_empty() || self.ui.needs_redraw()
    }

    fn wait_ms(&self) -> u64 {
        clock_wait_ms(&self.settings.clock, &Zoned::now())
    }

    fn set_wake(&mut self, wake: Wake) {
        self.watch = Some(self.hub.watch(wake));
    }
}
