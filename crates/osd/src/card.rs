use std::sync::Arc;
use std::time::Instant;

use glass_bench::core::input::Event;
use glass_bench::layer_run::{Flow, FrameTimes, WindowApp};
use glass_bench::ui::icons::{Icon, icon_fit};
use glass_bench::{Painter, Rect, Renderer, TextAlign, TextStyle, Theme};
use glass_shell::theme::{Panel, RULE_ALPHA, hairline};

use crate::hub::Hub;
use crate::state::Card;

const PAD: f32 = 16.0;
const ICON: f32 = 32.0;
const GAP: f32 = 10.0;
const MUTED_ALPHA: f32 = 0.35;
const VALUE_SHARE: f32 = 0.4;
const FULL: u32 = 100;
const ICON_GRID: f32 = 24.0;

const MICROPHONE: &str = "M12 2C14 2 15.5 3.500 15.5 5.5V11.500C15.5 13.500 14 15 12 15C10 15 8.5 13.500 8.5 11.500V5.5C8.5 3.500 10 2 12 2Z M5 11H7C7 14 9 16.500 12 16.500C15 16.500 17 14 17 11H19C19 14.800 16.500 17.800 13 18.400V20H16V22H8V20H11V18.400C7.500 17.800 5 14.800 5 11Z";
const SLASH: &str = " M3.400 4.800L4.800 3.400L20.600 19.200L19.200 20.600Z";
const SUN: &str = "M12 7C14.760 7 17 9.240 17 12C17 14.760 14.760 17 12 17C9.240 17 7 14.760 7 12C7 9.240 9.240 7 12 7Z M11 1H13V5H11Z M11 19H13V23H11Z M1 11H5V13H1Z M19 11H23V13H19Z M3.500 4.900L4.900 3.500L7.700 6.300L6.300 7.700Z M16.300 17.700L17.700 16.300L20.500 19.100L19.100 20.500Z M19.100 3.500L20.500 4.900L17.700 7.700L16.300 6.300Z M6.300 16.300L7.700 17.700L4.900 20.500L3.500 19.100Z";

fn custom(name: &str, path: &str) -> Option<Icon> {
    match Icon::custom(name, path, ICON_GRID, ICON_GRID) {
        Ok(icon) => Some(icon),
        Err(e) => {
            log::error!("icon {name}: {e:?}");
            None
        }
    }
}

fn icon(card: &Card) -> Option<Icon> {
    match card {
        Card::Volume { muted: true, .. } => Some(Icon::Muted),
        Card::Volume { .. } => Some(Icon::Volume),
        Card::Microphone { muted: false, .. } => custom("glass-shell.microphone", MICROPHONE),
        Card::Microphone { muted: true, .. } => custom(
            "glass-shell.microphone-off",
            &format!("{MICROPHONE}{SLASH}"),
        ),
        Card::Brightness { .. } => custom("glass-shell.brightness", SUN),
    }
}

pub fn words(card: &Card) -> (&'static str, String) {
    match card {
        Card::Volume { muted: true, .. } => ("Volume", "Muted".into()),
        Card::Volume { percent, .. } => ("Volume", format!("{percent}%")),
        Card::Microphone { muted, .. } => {
            ("Microphone", if *muted { "Muted" } else { "On" }.into())
        }
        Card::Brightness { percent, .. } => ("Brightness", format!("{percent}%")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub fill: f32,
    pub full_mark: Option<f32>,
    pub muted: bool,
}

pub fn level(card: &Card) -> Option<Level> {
    let (percent, muted) = match card {
        Card::Volume { percent, muted, .. } => (*percent, *muted),
        Card::Brightness { percent, .. } => (*percent, false),
        Card::Microphone { .. } => return None,
    };
    let span = percent.max(FULL) as f32;
    Some(Level {
        fill: percent as f32 / span,
        full_mark: (percent > FULL).then(|| FULL as f32 / span),
        muted,
    })
}

fn line(theme: &Theme) -> f32 {
    (theme.type_scale.title * theme.type_scale.line_height).ceil()
}

pub fn surface_size(theme: &Theme, width: u32) -> (u32, u32) {
    let height = PAD * 2.0 + line(theme) + GAP + theme.slider.track_h;
    (width, height.ceil() as u32)
}

pub fn paint(
    card: &Card,
    theme: &Theme,
    factor: f32,
    translucent: bool,
    width: f32,
    height: f32,
) -> Painter {
    let mut p = Painter::new(width, height);
    let panel = Panel::fill(&mut p, theme, factor, translucent, width, height);
    p.push_scale_about(0.0, 0.0, factor);
    let (w, h) = (width / factor, height / factor);
    if let Some(which) = icon(card) {
        let area = Rect::new(PAD, (h - ICON) * 0.5, ICON, ICON);
        icon_fit(&mut p, area, which, theme.paper);
    }
    let left = PAD * 2.0 + ICON;
    let column = (w - left - PAD).max(0.0);
    let level = level(card);
    let row = line(theme);
    let top = match level {
        Some(_) => PAD,
        None => (h - row) * 0.5,
    };
    let (name, value) = words(card);
    let scale = theme.type_scale;
    let style = TextStyle::new(scale.title, scale.medium, theme.paper).lines(1);
    let value_w = column * VALUE_SHARE;
    let value_x = left + column - value_w;
    p.text(left, top, name, style.width(column - value_w));
    p.text(
        value_x,
        top,
        &value,
        style.width(value_w).align(TextAlign::Right).tabular(),
    );
    if let Some(level) = level {
        let track_h = theme.slider.track_h;
        let track = Rect::new(left, PAD + row + GAP, column, track_h);
        p.fill(track, track_h * 0.5, theme.paper.alpha(RULE_ALPHA));
        let color = if level.muted {
            theme.paper.alpha(MUTED_ALPHA)
        } else {
            theme.accent
        };
        if level.fill > 0.0 {
            let filled = (column * level.fill).max(track_h);
            p.fill(
                Rect::new(track.x, track.y, filled, track_h),
                track_h * 0.5,
                color,
            );
        }
        if let Some(mark) = level.full_mark {
            let gap = hairline(factor) * 2.0 / factor;
            p.fill(
                Rect::new(track.x + column * mark - gap * 0.5, track.y, gap, track_h),
                0.0,
                theme.ink,
            );
        }
    }
    p.pop_transform();
    panel.edge(&mut p, theme);
    p
}

pub struct Overlay {
    hub: Arc<Hub>,
    theme: Theme,
    factor: f32,
    drawn: Option<Instant>,
}

impl Overlay {
    pub fn new(hub: Arc<Hub>, theme: Theme) -> Overlay {
        Overlay {
            hub,
            theme,
            factor: 1.0,
            drawn: None,
        }
    }
}

impl WindowApp for Overlay {
    fn resized(&mut self, _: u32, _: u32, scale_factor: f64) {
        self.factor = scale_factor as f32;
    }

    fn input(&mut self, event: Event) {
        if matches!(event, Event::PointerButton { down: true, .. }) {
            log::info!("dismissed by a click");
            self.hub.dismiss();
        }
    }

    fn frame(&mut self, r: &mut Renderer, _: f32, width: f32, height: f32) -> Painter {
        match self.hub.shown() {
            Some(s) => paint(
                &s.card,
                &self.theme,
                self.factor,
                r.translucent(),
                width,
                height,
            ),
            None => Painter::new(width, height),
        }
    }

    fn after(&mut self, _: &mut Renderer, _: FrameTimes) {
        if let Some(s) = self.hub.shown()
            && self.drawn != Some(s.posted)
        {
            self.drawn = Some(s.posted);
            log::info!(
                "drew {:?} {:?} after the change",
                s.card,
                s.posted.elapsed()
            );
        }
    }

    fn wait_ms(&self) -> u64 {
        self.hub.shown().map_or(0, |s| {
            let left = s.until.saturating_duration_since(Instant::now());
            u64::try_from(left.as_millis())
                .unwrap_or(u64::MAX)
                .saturating_add(1)
        })
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync + 'static>) {
        self.hub.set_wake(Some(wake));
    }

    fn flow(&self) -> Flow {
        match self.hub.live(Instant::now()) {
            Some(_) => Flow::Continue,
            None => Flow::Exit,
        }
    }
}
