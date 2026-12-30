use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use glass_shell::theme::size::BAR_SCRIM_DP;
use glasswork::layer_run::WindowApp;
use glasswork::{Gpu, Renderer};

use crate::strip::Strip;

const SETTLE_FRAMES: usize = 30;
const BACKDROP: [f32; 3] = [58.0, 74.0, 84.0];

pub fn write(strip: &mut Strip, to: &Path, width: u32, height: u32, scale: f32) -> Result<()> {
    let mut r = Renderer::new(Arc::new(Gpu::software()?))?;
    r.set_translucent(true);
    let px = |dp: u32| (dp as f32 * scale).round();
    let (w, h) = (px(width), px(height.max(BAR_SCRIM_DP)));
    strip.resized(w as u32, px(height) as u32, f64::from(scale));
    for _ in 0..SETTLE_FRAMES {
        strip.frame(&mut r, 1.0 / 60.0, w, h);
    }
    let painter = strip.frame(&mut r, 1.0 / 60.0, w, h);
    r.render(&painter)?;
    let (w, h, mut rgba) = r.read_rgba()?;
    for px in rgba.as_chunks_mut::<4>().0 {
        let under = 1.0 - f32::from(px[3]) / 255.0;
        for (c, back) in px.iter_mut().zip(BACKDROP) {
            *c = (f32::from(*c) + back * under).round().min(255.0) as u8;
        }
        px[3] = 255;
    }
    image::save_buffer(to, &rgba, w, h, image::ColorType::Rgba8)
        .with_context(|| format!("write {}", to.display()))
}
