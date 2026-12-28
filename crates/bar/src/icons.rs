use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use glass_bench::ui::icons::Icon;
use glass_bench_svg::{SvgColor, SvgImage};

use crate::tray::{Art, Pixmap};

const WIRED: &str = "M4 4h16v11h-4v5H8v-5H4z M7 7v4h2V7z M11 7v4h2V7z M15 7v4h2V7z";

const WIFI: &str = "M1 8C7 2.5 17 2.5 23 8L21 10.4C16 6 8 6 3 10.4z M5 12.6C9 9 15 9 19 12.6L17 15C14 12.4 10 12.4 7 15z M9 17.2C11 15.4 13 15.4 15 17.2L12 21z";

const BELL: &str = "M12 2C13 2 14 3 14 4C17 5 18 8 18 11V15L20 18H4L6 15V11C6 8 7 5 10 4C10 3 11 2 12 2z M9.5 20H14.5C14 23 10 23 9.5 20z";

const LIST: &str =
    "M3 4h4v4H3z M10 5h11v2H10z M3 10h4v4H3z M10 11h11v2H10z M3 16h4v4H3z M10 17h11v2H10z";

const POWER: &str = "M11 2H13V12H11z M7 4.5L8 6.2C6 7.5 5 9.6 5 12C5 16 8 19 12 19C16 19 19 16 19 12C19 9.6 18 7.5 16 6.2L17 4.5C19.5 6 21 8.8 21 12C21 17 17 21 12 21C7 21 3 17 3 12C3 8.8 4.5 6 7 4.5z";

pub const DRAWN: [fn() -> Option<Icon>; 5] = [wired, wifi, bell, list, power];

pub fn bell() -> Option<Icon> {
    Icon::custom("glass-shell.bell", BELL, 24.0, 24.0).ok()
}

pub fn list() -> Option<Icon> {
    Icon::custom("glass-shell.list", LIST, 24.0, 24.0).ok()
}

pub fn power() -> Option<Icon> {
    Icon::custom("glass-shell.power", POWER, 24.0, 24.0).ok()
}

pub fn wired() -> Option<Icon> {
    Icon::custom("glass-shell.wired", WIRED, 24.0, 24.0).ok()
}

pub fn wifi() -> Option<Icon> {
    Icon::custom("glass-shell.wifi", WIFI, 24.0, 24.0).ok()
}

#[derive(Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn from_pixmaps(pixmaps: &[Pixmap], side: u32) -> Option<Bitmap> {
    let sized = |p: &Pixmap| {
        let (w, h) = (u32::try_from(p.width).ok()?, u32::try_from(p.height).ok()?);
        let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        (w > 0 && h > 0 && p.argb.len() == bytes).then_some((w, h))
    };
    let usable = pixmaps.iter().filter_map(|p| Some((sized(p)?, p)));
    let best = usable.min_by_key(|((w, _), _)| (*w < side, w.abs_diff(side)))?;
    let ((width, height), pixmap) = best;
    let rgba = pixmap
        .argb
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[1], p[2], p[3], p[0]])
        .collect();
    Some(Bitmap {
        width,
        height,
        rgba,
    })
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
        Some("png") => {
            let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .with_context(|| format!("decode {}", path.display()))?
                .into_rgba8();
            Ok(Bitmap {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            })
        }
        _ => bail!("{} is neither png nor svg", path.display()),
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

pub fn resolve(art: &Art, side: u32) -> Result<Bitmap> {
    if let Some(name) = &art.name
        && let Some(path) = find_file(
            name,
            art.theme_path.as_deref(),
            u16::try_from(side).unwrap_or(u16::MAX),
        )
    {
        return from_file(&path, side);
    }
    from_pixmaps(&art.pixmaps, side).with_context(|| {
        format!(
            "no icon: name {:?} is in no theme and {} pixmaps are unusable",
            art.name,
            art.pixmaps.len()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_drawn_icon_has_a_path_the_painter_can_read() {
        for (at, icon) in DRAWN.iter().enumerate() {
            assert!(icon().is_some(), "icon {at} is blank");
        }
    }

    fn pixmap(side: i32, bytes: usize) -> Pixmap {
        Pixmap {
            width: side,
            height: side,
            argb: [1u8, 2, 3, 4].iter().copied().cycle().take(bytes).collect(),
        }
    }

    #[test]
    fn the_smallest_pixmap_that_covers_the_slot_wins() {
        let all = [pixmap(8, 256), pixmap(64, 16384), pixmap(22, 1936)];
        assert_eq!(from_pixmaps(&all, 20).unwrap().width, 22);
        assert_eq!(from_pixmaps(&all, 100).unwrap().width, 64);
        assert_eq!(from_pixmaps(&all, 20).unwrap().rgba[..4], [2, 3, 4, 1]);
    }

    #[test]
    fn broken_pixmaps_are_skipped() {
        for bad in [pixmap(0, 0), pixmap(-1, 4), pixmap(4, 3)] {
            assert_eq!(from_pixmaps(&[bad], 16), None);
        }
    }

    #[test]
    fn png_and_svg_files_load_and_other_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let svg = dir.path().join("a.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#f00"/></svg>"##,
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
