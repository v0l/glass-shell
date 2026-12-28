use std::sync::Arc;
use std::time::Instant;

use glass_bench::core::input::Event;
use glass_bench::layer_run::{Flow, FrameTimes, WindowApp};
use glass_bench::ui::icons::{Icon, icon_fit};
use glass_bench::{Painter, Rect, Renderer, TextAlign, TextStyle, Theme};
use glass_shell::popup::Content;
use glass_shell::theme::size::{
    OSD_DIGIT_EM, OSD_FRAME_DP, OSD_GAP_DP, OSD_ICON_DP, OSD_MUTED_ALPHA, OSD_PAD_DP,
};
use glass_shell::theme::{self, Edge, Panel, hairline};

use crate::hub::Hub;
use crate::state::Card;

const VALUE_CHARS: usize = 4;
const FULL: u32 = 100;

const SUN: &str = "M12 7C14.760 7 17 9.240 17 12C17 14.760 14.760 17 12 17C9.240 17 7 14.760 7 12C7 9.240 9.240 7 12 7Z M11 1H13V5H11Z M11 19H13V23H11Z M1 11H5V13H1Z M19 11H23V13H19Z M3.500 4.900L4.900 3.500L7.700 6.300L6.300 7.700Z M16.300 17.700L17.700 16.300L20.500 19.100L19.100 20.500Z M19.100 3.500L20.500 4.900L17.700 7.700L16.300 6.300Z M6.300 16.300L7.700 17.700L4.900 20.500L3.500 19.100Z";

fn icon(card: &Card) -> Option<Icon> {
    match card {
        Card::Volume { muted: true, .. } => Some(Icon::Muted),
        Card::Volume { .. } => Some(Icon::Volume),
        Card::Microphone { muted, .. } => theme::microphone(*muted),
        Card::Brightness { .. } => theme::custom_icon("glass-shell.brightness", SUN),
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
    let height = line(theme) + OSD_FRAME_DP * 2.0 + theme.slider.track_h * 0.5;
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
    paint_into(&mut p, card, theme, factor, translucent, width, height);
    p
}

fn paint_into(
    p: &mut Painter,
    card: &Card,
    theme: &Theme,
    factor: f32,
    translucent: bool,
    width: f32,
    height: f32,
) {
    let rect = Rect::new(0.0, 0.0, width, height);
    let panel = Panel::fill(p, theme, factor, translucent, rect, Edge::Around, theme.ink);
    p.push_scale_about(0.0, 0.0, factor);
    let (w, h) = (width / factor, height / factor);
    if let Some(which) = icon(card) {
        let area = Rect::new(
            OSD_PAD_DP,
            (h - OSD_ICON_DP) * 0.5,
            OSD_ICON_DP,
            OSD_ICON_DP,
        );
        icon_fit(p, area, which, theme.paper);
    }
    let left = OSD_PAD_DP + OSD_ICON_DP + OSD_GAP_DP;
    let row = line(theme);
    let top = (h - row) * 0.5;
    let (name, value) = words(card);
    let scale = theme.type_scale;
    let style = TextStyle::new(scale.title, scale.bold, theme.paper)
        .lines(1)
        .tabular();
    let digits = value.chars().count().max(VALUE_CHARS) as f32;
    let value_w = digits * scale.title * OSD_DIGIT_EM;
    let value_x = (w - OSD_PAD_DP - value_w).max(left);
    p.text(
        value_x,
        top,
        &value,
        style.width(value_w).align(TextAlign::Right),
    );
    let room = (value_x - OSD_GAP_DP - left).max(0.0);
    match level(card) {
        None => {
            p.text(left, top, name, style.width(room));
        }
        Some(level) => {
            let track_h = theme.slider.track_h;
            let track = Rect::new(left, (h - track_h) * 0.5, room, track_h);
            let rest = theme.paper.alpha(theme.slider.track_alpha);
            p.fill(track, track_h * 0.5, rest);
            let color = if level.muted {
                theme.paper.alpha(OSD_MUTED_ALPHA)
            } else {
                theme.accent
            };
            if level.fill > 0.0 {
                let filled = (room * level.fill).max(track_h);
                p.fill(
                    Rect::new(track.x, track.y, filled, track_h),
                    track_h * 0.5,
                    color,
                );
            }
            if let Some(mark) = level.full_mark {
                let gap = hairline(factor) * 2.0 / factor;
                p.fill(
                    Rect::new(track.x + room * mark - gap * 0.5, track.y, gap, track_h),
                    0.0,
                    theme.ink,
                );
            }
        }
    }
    p.pop_transform();
    panel.edge(p, theme);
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

impl Content for Overlay {
    fn draw(&mut self, r: &mut Renderer, _: f32, p: &mut Painter, width: f32, height: f32) {
        if let Some(s) = self.hub.shown() {
            paint_into(
                p,
                &s.card,
                &self.theme,
                self.factor,
                r.translucent(),
                width,
                height,
            );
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
