use anyhow::{Result, anyhow};
use glass_bench::render::Item;
use glass_bench::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glass_bench::ui::look::{Look, Surface};
use glass_bench::ui::theme::{Framed, corner};
use glass_bench::{Color, Painter, Rect, Theme};

const DESKTOP: &str = include_str!("../theme.toml");
pub const HOVER_ALPHA: f32 = 0.1;
pub const EDGE_GAP: i32 = 8;
const HAIRLINE_DP: f32 = 1.0;
pub const EDGE_ALPHA: f32 = 0.28;
pub const RULE_ALPHA: f32 = 0.14;

pub fn hairline(factor: f32) -> f32 {
    (HAIRLINE_DP * factor).round().max(1.0)
}

pub fn panel_radius(theme: &Theme, factor: f32, translucent: bool, height: f32) -> f32 {
    if !translucent {
        return 0.0;
    }
    corner(theme.frame_for(Framed::Panel).radius * factor, height * 0.5)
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
        width: f32,
        height: f32,
    ) -> Panel {
        let panel = Panel {
            rect: Rect::new(0.0, 0.0, width, height),
            radius: panel_radius(theme, factor, translucent, height),
            factor,
        };
        p.fill(panel.rect, panel.radius, theme.ink);
        panel
    }

    pub fn stripe(&self, p: &mut Painter, stripe: Rect, color: Color) {
        p.push_clip(stripe);
        p.fill(self.rect, self.radius, color);
        p.pop_clip();
    }

    pub fn edge(&self, p: &mut Painter, theme: &Theme) {
        p.ring(
            self.rect,
            self.radius,
            hairline(self.factor),
            theme.paper.alpha(EDGE_ALPHA),
        );
    }
}

pub fn surface_radii(p: &Painter) -> Vec<f32> {
    let whole = [0.0, 0.0, p.width, p.height];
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

fn ringed(stack: Stack) -> Stack {
    stack.with(Fx::Border {
        tone: Tone::Paper,
        w: HAIRLINE_DP * 2.0,
        a: 1.0,
        grow: 0.0,
    })
}

pub fn marked_row() -> SurfaceStyle {
    let picked = fill(Tone::Accent, 1.0);
    SurfaceStyle::new(Stack::new())
        .active(picked)
        .focus(ringed(picked))
}

pub fn pointer_look(overrides: &str) -> Result<Look> {
    let mut look = look(overrides)?;
    let faint = fill(Tone::Paper, HOVER_ALPHA);
    look.set(
        Surface::Row,
        SurfaceStyle::new(Stack::new())
            .hover(faint)
            .active(fill(Tone::Accent, 1.0))
            .focus(ringed(Stack::new())),
    );
    look.set(
        Surface::Pill,
        SurfaceStyle::new(faint)
            .hover(fill(Tone::Paper, HOVER_ALPHA * 2.0))
            .focus(ringed(faint)),
    );
    Ok(look)
}

pub fn look(overrides: &str) -> Result<Look> {
    let mut look = Look::from_theme(theme(overrides)?);
    let picked = fill(Tone::Accent, 1.0);
    look.set(Surface::Field, SurfaceStyle::new(Stack::new()));
    look.set(
        Surface::Row,
        SurfaceStyle::new(Stack::new())
            .hover(fill(Tone::Paper, HOVER_ALPHA))
            .active(picked)
            .focus(picked),
    );
    Ok(look)
}
