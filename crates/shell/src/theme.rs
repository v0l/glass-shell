use anyhow::{Context, Result};
use glasswork::layer_run::Margins;
use glasswork::render::Item;
use glasswork::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glasswork::ui::icons::Icon;
use glasswork::ui::look::{Look, Surface};
use glasswork::ui::theme::{Framed, Insets, corner};

use crate::overrides;
use glasswork::{Color, Painter, Rect, Theme};

pub mod size {
    pub const BEAD_DP: f32 = 24.0;
    pub const BEAD_TOP_DP: f32 = 4.0;
    pub const BEAD_MIN_TOP_DP: f32 = 3.0;
    pub const BEAD_GAP_DP: f32 = 3.0;
    pub const BAR_SIDE_DP: f32 = 4.0;
    pub const BAR_SCRIM_DP: u32 = 30;
    pub const PANE_GAP_DP: f32 = 6.0;
    pub const WELL_GAP_DP: f32 = 6.0;
    pub const SEAL_DP: f32 = 132.0;
    pub const BAR_ICON_DP: f32 = 12.0;
    pub const ROW_ICON_DP: f32 = 16.0;
    pub const WORKSPACE_DP: f32 = 21.0;
    pub const DAY_DP: f32 = 30.0;
    pub const TILE_DP: f32 = 86.0;
    pub const SEGMENTS_DP: f32 = 24.0;
    pub const SYSTEM_PANEL_DP: f32 = 452.0;
    pub const PALETTE_DP: f32 = 580.0;
    pub const DAY_ROW_DP: f32 = 21.0;
    pub const MONTH_ROW_DP: f32 = 26.0;
    pub const LABEL_DP: f32 = 66.0;
    pub const VALUE_DP: f32 = 34.0;
    pub const LOCK_CARD_DP: f32 = 210.0;
    pub const GREETER_CARD_DP: f32 = 270.0;
    pub const WINDOW_CLOSE_DP: f32 = 18.0;
    pub const WINDOW_ICON_DP: f32 = 40.0;
    pub const WINDOW_BUTTON_DP: f32 = 88.0;
    pub const WINDOW_GAP_DP: f32 = 4.0;
    pub const WINDOW_NOTE_DP: f32 = 30.0;
    pub const WINDOW_SCRIM: f32 = 0.45;
    pub const CARD_STRIPE_DP: f32 = 3.0;
    pub const CARD_CLOSE_DP: f32 = 14.0;
    pub const OSD_PAD_DP: f32 = 12.0;
    pub const OSD_ICON_DP: f32 = 14.0;
    pub const OSD_GAP_DP: f32 = 9.0;
    pub const OSD_CAPSULE_DP: f32 = 40.0;
    pub const OSD_TRACK_DP: f32 = 8.0;
    pub const OSD_MUTED_ALPHA: f32 = 0.35;
}
pub const HOVER_ALPHA: f32 = 0.08;
pub const EDGE_GAP: i32 = 4;
const HAIRLINE_DP: f32 = 1.0;
const SHEEN_DP: f32 = 46.0;
const FOCUS_DP: f32 = 2.0;
const TRACK_ALPHA: f32 = 0.22;
const WELL_SHADOW_DP: f32 = 4.0;
const WELL_SHADOW_DY_DP: f32 = 1.0;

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

pub fn panel_radius(theme: &Theme, factor: f32, translucent: bool, height: f32) -> f32 {
    if !translucent {
        return 0.0;
    }
    corner(theme.frame_for(Framed::Panel).radius * factor, height * 0.5)
}

#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    pub blur: f32,
    pub dy: f32,
    pub alpha: f32,
}

impl Shadow {
    pub fn pane(theme: &Theme) -> Shadow {
        Shadow {
            blur: theme.card.rest_shadow_blur,
            dy: theme.card.rest_shadow_dy,
            alpha: theme.card.rest_shadow_alpha,
        }
    }

    pub fn bead() -> Shadow {
        Shadow {
            blur: 7.0,
            dy: 2.0,
            alpha: 0.35,
        }
    }
}

pub fn lens(
    p: &mut Painter,
    theme: &Theme,
    factor: f32,
    rect: Rect,
    radius: f32,
    body: Color,
    shadow: Option<Shadow>,
) {
    if let Some(s) = shadow {
        let color = Color::BLACK.alpha(s.alpha);
        p.outer_shadow(rect, radius, s.blur * factor, color, (0.0, s.dy * factor));
    }
    p.fill(rect, radius, body);
    let sheen = named(theme, "sheen");
    let lit = Rect {
        h: rect.h.min(SHEEN_DP * factor),
        ..rect
    };
    fade_down(p, lit, radius, sheen);
}

pub fn fade_down(p: &mut Painter, rect: Rect, radius: f32, from: Color) {
    p.gradient(rect, radius, from, from.alpha(0.0), 180.0);
}

pub fn well(p: &mut Painter, theme: &Theme, factor: f32, rect: Rect, radius: f32) {
    p.fill(rect, radius, named(theme, "well"));
    p.inner_shadow(
        rect,
        radius,
        WELL_SHADOW_DP * factor,
        named(theme, "shade"),
        (0.0, WELL_SHADOW_DY_DP * factor),
        0.0,
    );
}

pub struct Panel {
    rect: Rect,
    radius: f32,
    factor: f32,
}

impl Panel {
    pub fn fill(
        p: &mut Painter,
        theme: &Theme,
        factor: f32,
        translucent: bool,
        rect: Rect,
    ) -> Panel {
        let panel = Panel {
            rect,
            radius: panel_radius(theme, factor, translucent, rect.h),
            factor,
        };
        let (body, shadow) = match translucent {
            true => (named(theme, "tint"), Some(Shadow::pane(theme))),
            false => (theme.ink, None),
        };
        lens(p, theme, factor, rect, panel.radius, body, shadow);
        panel
    }

    pub fn stripe(&self, p: &mut Painter, stripe: Rect, color: Color) {
        p.push_clip(stripe);
        p.fill(self.rect, self.radius, color);
        p.pop_clip();
    }

    pub fn ring(&self, p: &mut Painter, color: Color) {
        p.ring(self.rect, self.radius, hairline(self.factor), color);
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

pub fn outlines(p: &Painter, theme: &Theme) -> Vec<Rect> {
    let mut probe = Painter::new(p.width, p.height);
    for color in [theme.accent, theme.paper, named(theme, "critical")] {
        probe.ring(Rect::new(0.0, 0.0, 1.0, 1.0), 0.0, 1.0, color);
    }
    let allowed: Vec<(f32, [f32; 4])> = probe
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Quad(q, _) => Some((q.misc[2], q.c0)),
            _ => None,
        })
        .collect();
    let ring = allowed.first().map(|(kind, _)| *kind);
    let surface = |rect: [f32; 4]| {
        p.items.iter().any(
            |item| matches!(item, Item::Quad(q, _) if q.rect == rect && Some(q.misc[2]) != ring),
        )
    };
    p.items
        .iter()
        .filter_map(|item| match item {
            Item::Quad(q, _)
                if Some(q.misc[2]) == ring
                    && surface(q.rect)
                    && q.c0[3].max(q.c1[3]) > 0.0
                    && !(q.c0 == q.c1 && allowed.iter().any(|(_, c)| *c == q.c0)) =>
            {
                let [x, y, w, h] = q.rect;
                Some(Rect::new(x, y, w, h))
            }
            _ => None,
        })
        .collect()
}

pub fn theme(overrides: &str) -> Result<Theme> {
    let mut theme = lenses();
    overrides::apply(&mut theme, overrides).context("theme setting")?;
    Ok(theme)
}

fn lenses() -> Theme {
    let mut t = Theme::cinema();
    t.name = "lenses";
    t.ink = Color::hex(0x0a1c22);
    t.paper = Color::WHITE;
    t.accent = Color::hex(0xffd68c);
    t.on_accent = Color::hex(0x211503);
    for (name, rgb, alpha) in SWATCHES {
        t.palette.set(name, Color::hex(rgb).alpha(alpha));
    }

    t.radii.panel = 18.0;
    t.radii.card = 16.0;
    t.radii.pill = 12.0;
    t.radii.track = 4.0;
    t.radii.thumb = 6.0;
    t.frames.panel.radius = Some(18.0);
    t.frames.list_row.radius = Some(11.0);
    t.frames.text_input.radius = Some(12.0);
    t.frames.text_input.pad = Some(Insets::all(7.0));
    t.frames.text_input.min_height = Some(24.0);

    t.type_scale.tab = 12.0;
    t.type_scale.button = 12.0;
    t.type_scale.title = 12.0;
    t.type_scale.hint = 12.0;
    t.type_scale.caption = 11.0;
    t.type_scale.display = 30.0;
    t.type_scale.line_height = 1.3333;
    t.type_scale.tabular = true;

    t.spacing.tab_height = 22.0;
    t.spacing.tab_pad = 14.0;
    t.spacing.tab_gap = 8.0;
    t.spacing.button_height = 22.0;
    t.spacing.button_pad = 10.0;
    t.spacing.pill_gap = 8.0;
    t.spacing.small_radius = 10.0;
    t.spacing.min_target = 16.0;

    t.menu.row_h = 22.0;
    t.menu.column_w = 11.0;
    t.menu.mark_size = 11.0;
    t.menu.mark_stroke = 1.5;
    t.menu.separator_h = 7.0;
    t.menu.separator_w = 1.0;
    t.menu.separator_alpha = 0.18;

    t.text.dim = 0.85;

    t.glass.ring_alpha = 0.0;
    t.glass.rim_top_alpha = 0.0;
    t.glass.rim_bottom_alpha = 0.0;

    t.slider.min_height = 16.0;
    t.slider.thumb_d = 12.0;
    t.slider.track_h = 4.0;
    t.slider.track_alpha = 0.18;
    t.slider.fill_alpha = 1.0;
    t.slider.glow_alpha = 0.0;
    t.slider.thumb_shadow_alpha = 0.45;

    t.card.rest_shadow_blur = 20.0;
    t.card.rest_shadow_alpha = 0.42;
    t.card.rest_shadow_dy = 8.0;
    t.card.progress_height = 6.0;

    t.text_input.min_height = 24.0;
    t.text_input.pad = 7.0;
    t.text_input.radius = 12.0;
    t.text_input.text_size = 12.0;

    t.list.row_radius = 11.0;
    t
}

const SWATCHES: [(&str, u32, f32); 13] = [
    ("tint", 0x0a1c22, 0.82),
    ("sheen", 0xffffff, 0.05),
    ("well", 0x000000, 0.26),
    ("shade", 0x000000, 0.35),
    ("bar", 0x000000, 0.28),
    ("control", 0x000000, 0.26),
    ("control_hover", 0xffffff, 0.12),
    ("muted", 0xd9ebe9, 1.0),
    ("critical", 0xffc0ad, 1.0),
    ("alarm", 0xff8a5c, 1.0),
    ("data1", 0x8fe6ff, 1.0),
    ("data2", 0xffd08a, 1.0),
    ("data3", 0xa5f0a0, 1.0),
];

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

fn ringed(stack: Stack) -> Stack {
    lined(stack, Tone::Accent, FOCUS_DP)
}

fn swatch_fill(name: &'static str) -> Stack {
    let alpha = SWATCHES.iter().find(|s| s.0 == name).map_or(1.0, |s| s.2);
    fill(Tone::Named(name), alpha)
}

pub fn inert_style() -> SurfaceStyle {
    SurfaceStyle::new(Stack::new())
}

pub fn button_style() -> SurfaceStyle {
    let rest = swatch_fill("control");
    SurfaceStyle::new(rest)
        .hover(swatch_fill("control_hover"))
        .focus(lined(swatch_fill("control"), Tone::Accent, FOCUS_DP))
        .pointer_focus(rest)
        .pressed(swatch_fill("control_hover"))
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
    let field = swatch_fill("control");
    look.set(
        Surface::Pill,
        SurfaceStyle::new(Stack::new())
            .hover(fill(Tone::Paper, HOVER_ALPHA))
            .focus(ringed(Stack::new())),
    );
    look.set(
        Surface::Field,
        SurfaceStyle::new(field).focus(ringed(swatch_fill("control"))),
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
        SurfaceStyle::new(fill(Tone::Paper, TRACK_ALPHA)).active(fill(Tone::Named("data1"), 1.0)),
    );
    look.set(Surface::Thumb, SurfaceStyle::new(fill(Tone::Paper, 1.0)));
    Ok(look)
}
