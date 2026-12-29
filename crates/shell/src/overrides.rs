use anyhow::{Result, anyhow, bail};
use glass_bench::{Color, Theme};

const RETIRED_SECTIONS: [&str; 5] = ["name", "panel", "list_row", "text_input", "tokens"];
const RETIRED_COLORS: [&str; 8] = [
    "bar_edge",
    "window",
    "titlebar",
    "titlebar_edge",
    "rim",
    "edge",
    "line",
    "control_edge",
];

pub fn apply(theme: &mut Theme, text: &str) -> Result<()> {
    let table: toml::Table = toml::from_str(text)?;
    for (section, value) in &table {
        if RETIRED_SECTIONS.contains(&section.as_str()) {
            log::warn!("theme.{section} is no longer read, see the README");
            continue;
        }
        let entries = value
            .as_table()
            .ok_or_else(|| anyhow!("{section} is not a table"))?;
        for (key, value) in entries {
            let at = format!("{section}.{key}");
            match section.as_str() {
                "colors" => {
                    let slot = match key.as_str() {
                        "ink" => &mut theme.ink,
                        "paper" => &mut theme.paper,
                        "accent" => &mut theme.accent,
                        "on_accent" => &mut theme.on_accent,
                        _ => bail!("unknown key {at}"),
                    };
                    *slot = color(value, &at)?;
                }
                "palette" if RETIRED_COLORS.contains(&key.as_str()) => {
                    log::warn!("theme.{at} is no longer drawn");
                }
                "palette" => {
                    if theme.palette.swatch(key).is_none() {
                        bail!("unknown key {at}");
                    }
                    theme.palette.set(key, color(value, &at)?);
                }
                "radii" => {
                    let radius = number(value, &at)?;
                    match key.as_str() {
                        "panel" => {
                            theme.radii.panel = radius;
                            theme.frames.panel.radius = Some(radius);
                        }
                        "row" => theme.frames.list_row.radius = Some(radius),
                        "field" => {
                            theme.frames.text_input.radius = Some(radius);
                            theme.text_input.radius = radius;
                        }
                        _ => bail!("unknown key {at}"),
                    }
                }
                _ => bail!("unknown key {section}, known are colors, palette and radii"),
            }
        }
    }
    Ok(())
}

pub fn color(value: &toml::Value, at: &str) -> Result<Color> {
    let text = value.as_str().unwrap_or_default();
    let digits = text.strip_prefix('#').unwrap_or_default();
    let parsed = u32::from_str_radix(digits, 16).ok();
    match (digits.len(), parsed) {
        (6, Some(rgb)) => Ok(Color::hex(rgb)),
        (8, Some(rgba)) => Ok(Color::hex(rgba >> 8).alpha((rgba & 0xff) as f32 / 255.0)),
        _ => bail!("{at} wants \"#rrggbb\" or \"#rrggbbaa\", got {value}"),
    }
}

fn number(value: &toml::Value, at: &str) -> Result<f32> {
    let n = value
        .as_float()
        .or_else(|| value.as_integer().map(|n| n as f64));
    match n {
        Some(n) if n >= 0.0 => Ok(n as f32),
        _ => bail!("{at} wants a number of 0 or more, got {value}"),
    }
}
