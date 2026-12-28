use anyhow::{Result, anyhow};
use glass_bench::layer_run::Margins;
use glass_bench::render::Item;
use glass_bench::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glass_bench::ui::icons::Icon;
use glass_bench::ui::look::{Look, Surface};
use glass_bench::ui::theme::{Framed, corner};
use glass_bench::{Color, Painter, Rect, Theme};

const DESKTOP: &str = include_str!("../theme.toml");

pub mod size {
    pub const BAR_EDGE_DP: f32 = 1.0;
    pub const BAR_ICON_DP: f32 = 12.0;
    pub const WORKSPACE_DP: f32 = 21.0;
    pub const DAY_DP: f32 = 30.0;
    pub const DAY_ROW_DP: f32 = 21.0;
    pub const MONTH_ROW_DP: f32 = 26.0;
    pub const LABEL_DP: f32 = 66.0;
    pub const VALUE_DP: f32 = 34.0;
    pub const TITLEBAR_DP: f32 = 26.0;
    pub const WINDOW_CLOSE_DP: f32 = 18.0;
    pub const WINDOW_ICON_DP: f32 = 40.0;
    pub const WINDOW_BUTTON_DP: f32 = 88.0;
    pub const WINDOW_GAP_DP: f32 = 4.0;
    pub const WINDOW_NOTE_DP: f32 = 30.0;
    pub const WINDOW_SCRIM: f32 = 0.45;
    pub const CARD_STRIPE_DP: f32 = 3.0;
    pub const CARD_CLOSE_DP: f32 = 14.0;
    pub const OSD_PAD_DP: f32 = 8.0;
    pub const OSD_ICON_DP: f32 = 12.0;
    pub const OSD_GAP_DP: f32 = 8.0;
    pub const OSD_FRAME_DP: f32 = 4.0;
    pub const OSD_MUTED_ALPHA: f32 = 0.35;
    pub const OSD_DIGIT_EM: f32 = 0.8;
}
pub const HOVER_ALPHA: f32 = 0.08;
pub const EDGE_GAP: i32 = 4;
const HAIRLINE_DP: f32 = 1.0;
const FOCUS_DP: f32 = 2.0;
const TRACK_ALPHA: f32 = 0.22;

const MICROPHONE: &str = "M12 2C14 2 15.5 3.500 15.5 5.5V11.500C15.5 13.500 14 15 12 15C10 15 8.5 13.500 8.5 11.500V5.5C8.5 3.500 10 2 12 2Z M5 11H7C7 14 9 16.500 12 16.500C15 16.500 17 14 17 11H19C19 14.800 16.500 17.800 13 18.400V20H16V22H8V20H11V18.400C7.500 17.800 5 14.800 5 11Z";
const MICROPHONE_OFF: &str = " M3.400 4.800L4.800 3.400L20.600 19.200L19.200 20.600Z";
const ICON_GRID: f32 = 24.0;

pub fn custom_icon(name: &str, path: &str) -> Option<Icon> {
    match Icon::custom(name, path, ICON_GRID, ICON_GRID) {
        Ok(icon) => Some(icon),
        Err(e) => {
            log::error!("icon {name}: {e:?}");
            None
        }
    }
}

pub fn microphone(muted: bool) -> Option<Icon> {
    match muted {
        false => custom_icon("glass-shell.microphone", MICROPHONE),
        true => custom_icon(
            "glass-shell.microphone-off",
            &format!("{MICROPHONE}{MICROPHONE_OFF}"),
        ),
    }
}

pub fn hairline(factor: f32) -> f32 {
    (HAIRLINE_DP * factor).round().max(1.0)
}

pub fn named(theme: &Theme, name: &str) -> Color {
    theme.color(name).unwrap_or(theme.paper)
}

pub fn bleed(theme: &Theme) -> Margins {
    let side = theme.card.rest_shadow_blur.ceil() as i32;
    Margins {
        top: side,
        right: side,
        bottom: side + theme.card.rest_shadow_dy.ceil() as i32,
        left: side,
    }
}

pub fn hanging_bleed(theme: &Theme) -> Margins {
    Margins {
        top: 0,
        ..bleed(theme)
    }
}

pub fn panel_radius(theme: &Theme, factor: f32, translucent: bool, height: f32) -> f32 {
    if !translucent {
        return 0.0;
    }
    corner(theme.frame_for(Framed::Panel).radius * factor, height * 0.5)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Around,
    Hanging,
}

pub struct Panel {
    rect: Rect,
    radius: f32,
    factor: f32,
    edge: Edge,
}

impl Panel {
    pub fn fill(
        p: &mut Painter,
        theme: &Theme,
        factor: f32,
        translucent: bool,
        rect: Rect,
        edge: Edge,
        color: Color,
    ) -> Panel {
        let panel = Panel {
            rect,
            radius: panel_radius(theme, factor, translucent, rect.h),
            factor,
            edge,
        };
        if translucent {
            let dy = theme.card.rest_shadow_dy * factor;
            let shadow = Color::BLACK.alpha(theme.card.rest_shadow_alpha);
            let blur = theme.card.rest_shadow_blur * factor;
            p.outer_shadow(rect, panel.radius, blur, shadow, (0.0, dy));
        }
        p.fill(rect, panel.radius, color);
        if edge == Edge::Hanging && panel.radius > 0.0 {
            p.fill(Rect::new(rect.x, rect.y, rect.w, panel.radius), 0.0, color);
        }
        panel
    }

    pub fn stripe(&self, p: &mut Painter, stripe: Rect, color: Color) {
        p.push_clip(stripe);
        p.fill(self.rect, self.radius, color);
        p.pop_clip();
    }

    pub fn ring(&self, p: &mut Painter, color: Color) {
        let width = hairline(self.factor);
        let mut rect = self.rect;
        if self.edge == Edge::Hanging {
            rect.y -= self.radius + width;
            rect.h += self.radius + width;
        }
        p.push_clip(self.rect);
        p.ring(rect, self.radius, width, color);
        p.pop_clip();
    }

    pub fn edge(&self, p: &mut Painter, theme: &Theme) {
        self.ring(p, named(theme, "edge"));
    }
}

pub fn surface_radii(p: &Painter) -> Vec<f32> {
    radii_of(p, Rect::new(0.0, 0.0, p.width, p.height))
}

pub fn radii_of(p: &Painter, rect: Rect) -> Vec<f32> {
    let whole = [rect.x, rect.y, rect.w, rect.h];
    p.items
        .iter()
        .filter_map(|item| match item {
            Item::Quad(quad, _) if quad.rect == whole => Some(quad.misc[0]),
            _ => None,
        })
        .collect()
}

pub fn theme(overrides: &str) -> Result<Theme> {
    let base = Theme::from_toml(Theme::cinema(), DESKTOP).map_err(|e| anyhow!("theme: {e}"))?;
    Theme::from_toml(base, overrides).map_err(|e| anyhow!("theme setting: {e}"))
}

fn fill(tone: Tone, a: f32) -> Stack {
    Stack::new().with(Fx::Fill { tone, a })
}

fn lined(stack: Stack, tone: Tone, w: f32) -> Stack {
    stack.with(Fx::Border {
        tone,
        w,
        a: 1.0,
        grow: 0.0,
    })
}

fn bordered(stack: Stack, tone: Tone) -> Stack {
    lined(stack, tone, HAIRLINE_DP)
}

fn ringed(stack: Stack) -> Stack {
    lined(stack, Tone::Accent, FOCUS_DP)
}

fn control(fill_name: &'static str, edge: &'static str) -> Stack {
    bordered(fill(Tone::Named(fill_name), 1.0), Tone::Named(edge))
}

pub fn button_style() -> SurfaceStyle {
    let rest = control("control", "control_edge");
    SurfaceStyle::new(rest)
        .hover(control("control_hover", "control_edge"))
        .focus(lined(
            fill(Tone::Named("control"), 1.0),
            Tone::Paper,
            FOCUS_DP,
        ))
        .pointer_focus(rest)
        .pressed(control("control_hover", "control_edge"))
}

pub fn primary_style() -> SurfaceStyle {
    let rest = fill(Tone::Accent, 1.0);
    let ring = lined(rest, Tone::Paper, FOCUS_DP);
    SurfaceStyle::new(rest)
        .active(rest)
        .hover(ring)
        .focus(ring)
        .pressed(ring)
}

pub fn menu_look(overrides: &str) -> Result<Look> {
    let mut look = look(overrides)?;
    let picked = fill(Tone::Accent, 1.0);
    look.set(
        Surface::Row,
        SurfaceStyle::new(Stack::new())
            .hover(picked)
            .active(picked)
            .focus(ringed(Stack::new()))
            .pointer_focus(Stack::new()),
    );
    Ok(look)
}

pub fn pointer_look(overrides: &str) -> Result<Look> {
    let mut look = look(overrides)?;
    let faint = fill(Tone::Paper, HOVER_ALPHA);
    look.set(
        Surface::Row,
        SurfaceStyle::new(Stack::new())
            .hover(faint)
            .active(fill(Tone::Accent, 1.0))
            .focus(ringed(Stack::new()))
            .pointer_focus(Stack::new()),
    );
    Ok(look)
}

pub fn look(overrides: &str) -> Result<Look> {
    let mut look = Look::from_theme(theme(overrides)?);
    let picked = fill(Tone::Accent, 1.0);
    let field = control("control", "control_edge");
    look.set(
        Surface::Pill,
        SurfaceStyle::new(Stack::new())
            .hover(fill(Tone::Paper, HOVER_ALPHA))
            .focus(ringed(Stack::new())),
    );
    look.set(
        Surface::Field,
        SurfaceStyle::new(field).focus(ringed(fill(Tone::Named("control"), 1.0))),
    );
    look.set(
        Surface::Row,
        SurfaceStyle::new(Stack::new())
            .hover(picked)
            .active(picked)
            .focus(picked),
    );
    look.set(
        Surface::Track,
        SurfaceStyle::new(fill(Tone::Paper, TRACK_ALPHA)).active(fill(Tone::Accent, 1.0)),
    );
    look.set(
        Surface::Thumb,
        SurfaceStyle::new(control("control", "muted")),
    );
    Ok(look)
}
