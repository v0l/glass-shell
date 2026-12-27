use anyhow::{Result, anyhow};
use glass_bench::Theme;
use glass_bench::ui::effects::{Fx, Stack, SurfaceStyle, Tone};
use glass_bench::ui::look::{Look, Surface};

const DESKTOP: &str = include_str!("../theme.toml");
pub const HOVER_ALPHA: f32 = 0.1;
pub const EDGE_GAP: i32 = 8;
const HAIRLINE_DP: f32 = 1.0;
pub const EDGE_ALPHA: f32 = 0.28;
pub const RULE_ALPHA: f32 = 0.14;

pub fn hairline(factor: f32) -> f32 {
    (HAIRLINE_DP * factor).round().max(1.0)
}

pub fn theme(overrides: &str) -> Result<Theme> {
    let base = Theme::from_toml(Theme::cinema(), DESKTOP).map_err(|e| anyhow!("theme: {e}"))?;
    Theme::from_toml(base, overrides).map_err(|e| anyhow!("theme setting: {e}"))
}

pub fn look(overrides: &str) -> Result<Look> {
    let mut look = Look::from_theme(theme(overrides)?);
    let fill = |tone, a| Stack::new().with(Fx::Fill { tone, a });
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
