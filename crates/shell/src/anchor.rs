use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub fn path() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&runtime).join("glass-shell-volume-anchor"))
}

pub fn write(path: &Path, from_right: f32) -> Result<()> {
    std::fs::write(path, format!("{from_right}\n"))
        .with_context(|| format!("write {}", path.display()))
}

pub fn read(path: &Path) -> Option<f32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse().ok().filter(|v: &f32| v.is_finite())
}

pub fn right_margin(from_right: Option<f32>, width: u32, gap: u32) -> i32 {
    let gap = i32::try_from(gap).unwrap_or(i32::MAX);
    match from_right {
        Some(at) => ((at - width as f32 / 2.0).round() as i32).max(gap),
        None => gap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_is_centred_under_the_item_and_stays_on_screen() {
        assert_eq!(right_margin(Some(242.0), 200, 4), 142);
        assert_eq!(right_margin(Some(30.0), 200, 4), 4);
        assert_eq!(right_margin(None, 200, 4), 4);
    }

    #[test]
    fn the_anchor_round_trips_and_ignores_junk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("anchor");
        assert_eq!(read(&path), None);
        write(&path, 242.5).unwrap();
        assert_eq!(read(&path), Some(242.5));
        std::fs::write(&path, "NaN").unwrap();
        assert_eq!(read(&path), None);
    }
}
