use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use glasswork_svg::{SvgColor, SvgImage};

#[derive(Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Bitmap {
    pub fn within(self, side: u32) -> Result<Bitmap> {
        if self.width <= side && self.height <= side {
            return Ok(self);
        }
        let image = image::RgbaImage::from_raw(self.width, self.height, self.rgba)
            .context("the picture is shorter than its size")?;
        let image = image::DynamicImage::from(image)
            .thumbnail(side, side)
            .into_rgba8();
        Ok(Bitmap {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    }
}

pub fn from_file(path: &Path, side: u32) -> Result<Bitmap> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    match path.extension().and_then(|e| e.to_str()) {
        Some("svg") => {
            let svg = SvgImage::parse(&bytes, SvgColor::Own)
                .map_err(|e| anyhow!("parse {}: {e}", path.display()))?;
            let rgba = svg
                .rasterise(side, side)
                .map_err(|e| anyhow!("draw {}: {e}", path.display()))?;
            Ok(Bitmap {
                width: side,
                height: side,
                rgba,
            })
        }
        Some("png" | "jpg" | "jpeg") => {
            let image = image::load_from_memory(&bytes)
                .with_context(|| format!("decode {}", path.display()))?
                .into_rgba8();
            Ok(Bitmap {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            })
        }
        _ => bail!("{} is not a png, jpeg or svg", path.display()),
    }
}

pub fn find_file(name: &str, theme_path: Option<&str>, side: u16) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.is_absolute() {
        return direct.exists().then(|| direct.to_path_buf());
    }
    if let Some(dir) = theme_path {
        let found = ["png", "svg"]
            .iter()
            .map(|ext| Path::new(dir).join(format!("{name}.{ext}")))
            .find(|p| p.exists());
        if found.is_some() {
            return found;
        }
    }
    let theme = freedesktop_icons::default_theme_gtk();
    let mut lookup = freedesktop_icons::lookup(name).with_size(side);
    if let Some(theme) = &theme {
        lookup = lookup.with_theme(theme);
    }
    lookup.find()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_and_png_files_load_and_other_kinds_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let svg = dir.path().join("a.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4" fill="#f00"/></svg>"##,
        )
        .unwrap();
        let drawn = from_file(&svg, 16).unwrap();
        assert_eq!((drawn.width, drawn.rgba.len()), (16, 1024));
        let png = dir.path().join("b.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 8, 7, 255]))
            .save(&png)
            .unwrap();
        assert_eq!(from_file(&png, 16).unwrap().width, 4);
        let xpm = dir.path().join("c.xpm");
        std::fs::write(&xpm, "x").unwrap();
        assert!(from_file(&xpm, 16).is_err());
        let theme = dir.path().to_str().unwrap();
        assert_eq!(find_file("b", Some(theme), 16), Some(png));
    }
}
