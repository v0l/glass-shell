use glass_shell::config::{BarSettings, BarStat};
use glass_shell::theme;
use glasswork::ui::Theme;
use glasswork::widgets::Measurer;
use glasswork::{Color, Painter, Rect, TextStyle};

use crate::system::{Stats, percent};

const NAME_TEXT: f32 = 12.0;
const VALUE_TEXT: f32 = 16.0;
const UNIT_TEXT: f32 = 11.0;
const REGULAR: u16 = 500;
const BOLD: u16 = 700;
const LEADING: f32 = 1.25;
const UNIT_DROP: f32 = 0.36;
const SIDE_DP: f32 = 9.0;
const NAME_GAP_DP: f32 = 7.0;
const CELL_PAD_DP: f32 = 6.0;
const CELL_GAP_DP: f32 = 4.0;
const CELL_INSET_DP: f32 = 2.0;
const CELL_RADIUS_DP: f32 = 5.0;
const FILL_ALPHA: f32 = 0.42;
const HEAT_ALPHA: f32 = 0.6;
const TROUGH_ALPHA: f32 = 0.16;
const QUIET_ALPHA: f32 = 0.72;
const TIGHT: f32 = 0.5;
const GIB: f64 = (1u64 << 30) as f64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Load,
    Heat,
    Memory,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub what: What,
    pub value: String,
    pub widest: String,
    pub unit: String,
    pub level: f32,
    pub high: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gauge {
    pub name: String,
    pub meters: Vec<Meter>,
    pub tight: bool,
}

impl Gauge {
    fn of(name: String, meters: impl IntoIterator<Item = Option<Meter>>) -> Option<Gauge> {
        let meters: Vec<_> = meters.into_iter().flatten().collect();
        (!meters.is_empty()).then_some(Gauge {
            name,
            meters,
            tight: false,
        })
    }

    pub fn shorten(&mut self) -> bool {
        let mut changed = false;
        for m in self.meters.iter_mut().filter(|m| m.what == What::Memory) {
            changed |= m.unit != "G";
            m.unit = "G".into();
        }
        changed
    }

    pub fn tighten(&mut self) -> bool {
        !std::mem::replace(&mut self.tight, true)
    }

    pub fn words(&self) -> String {
        let mut words = self.name.clone();
        for m in &self.meters {
            let high = if m.high { " high" } else { "" };
            words += &format!(" {}{}{high}", m.value, m.unit);
        }
        words
    }
}

fn load(busy: u32, settings: &BarSettings) -> Meter {
    Meter {
        what: What::Load,
        value: busy.to_string(),
        widest: "100".into(),
        unit: "%".into(),
        level: busy as f32 / 100.0,
        high: busy >= settings.warn_load,
    }
}

fn heat(temp: u32, limit: Option<u32>, settings: &BarSettings) -> Meter {
    let margin = settings.warn_temp_margin;
    let warn = limit.map_or(settings.warn_temp, |l| l.saturating_sub(margin));
    let full = limit.unwrap_or(settings.warn_temp.saturating_add(margin));
    Meter {
        what: What::Heat,
        value: temp.to_string(),
        widest: full.to_string(),
        unit: "\u{b0}".into(),
        level: temp as f32 / full.max(1) as f32,
        high: temp >= warn,
    }
}

fn memory(used: u64, total: u64, settings: &BarSettings) -> Option<Meter> {
    let places = usize::from((total as f64 / GIB) < 10.0);
    let size = |bytes: u64| format!("{:.places$}", bytes as f64 / GIB);
    (total > 0).then(|| Meter {
        what: What::Memory,
        value: size(used),
        widest: size(total),
        unit: format!("/{}G", size(total)),
        level: (used as f64 / total as f64) as f32,
        high: percent(used, total) >= settings.warn_memory,
    })
}

pub fn gpus(system: &Stats, settings: &BarSettings) -> Vec<(u32, Gauge)> {
    let on = |stat| settings.stats.contains(&stat);
    let many = system.gpus.len() > 1;
    (0u32..)
        .zip(&system.gpus)
        .filter_map(|(at, gpu)| {
            let name = if many {
                format!("GPU {at}")
            } else {
                "GPU".into()
            };
            let meters = [
                on(BarStat::GpuLoad).then(|| load(gpu.busy, settings)),
                gpu.temp
                    .filter(|_| on(BarStat::GpuTemp))
                    .map(|t| heat(t, gpu.temp_limit, settings)),
                on(BarStat::GpuMemory)
                    .then(|| memory(gpu.memory_used, gpu.memory_total, settings))
                    .flatten(),
            ];
            Some((at, Gauge::of(name, meters)?))
        })
        .collect()
}

pub fn cpu(system: &Stats, settings: &BarSettings) -> Option<Gauge> {
    let on = |stat| settings.stats.contains(&stat);
    let meters = [
        on(BarStat::CpuLoad).then(|| load(system.cpu, settings)),
        system
            .cpu_temp
            .filter(|_| on(BarStat::CpuTemp))
            .map(|t| heat(t, system.cpu_temp_limit, settings)),
    ];
    Gauge::of("CPU".into(), meters)
}

pub fn ram(system: &Stats, settings: &BarSettings) -> Option<Gauge> {
    let meter = settings
        .stats
        .contains(&BarStat::Memory)
        .then(|| memory(system.memory_used, system.memory_total, settings))
        .flatten();
    Gauge::of("RAM".into(), [meter])
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Loud,
    Quiet,
    OnHigh,
}

#[derive(Clone, Debug, PartialEq)]
struct Word {
    x: f32,
    middle: f32,
    text: String,
    size: f32,
    weight: u16,
    ink: Ink,
}

#[derive(Clone, Debug, PartialEq)]
struct Cell {
    area: Rect,
    level: f32,
    what: What,
    high: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub width: f32,
    zoom: f32,
    words: Vec<Word>,
    cells: Vec<Cell>,
}

fn wide(meas: &mut dyn Measurer, text: &str, size: f32, weight: u16) -> f32 {
    let even: String = text
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    meas.measure(&even, size, weight, f32::INFINITY).0
}

pub fn plan(gauge: &Gauge, height: f32, meas: &mut dyn Measurer) -> Plan {
    let zoom = ((height - 2.0 * CELL_INSET_DP).max(1.0) / VALUE_TEXT).min(1.0);
    let middle = height / 2.0;
    let (name_text, value_text, unit_text) =
        (NAME_TEXT * zoom, VALUE_TEXT * zoom, UNIT_TEXT * zoom);
    let air = if gauge.tight { TIGHT } else { 1.0 };
    let (side, name_gap) = (SIDE_DP * air, NAME_GAP_DP * air);
    let (pad, gap) = (CELL_PAD_DP * air, CELL_GAP_DP * air);
    let mut words = vec![Word {
        x: side,
        middle,
        text: gauge.name.clone(),
        size: name_text,
        weight: REGULAR,
        ink: Ink::Quiet,
    }];
    let mut cells = Vec::new();
    let mut x = side + wide(meas, &gauge.name, name_text, REGULAR) + name_gap;
    for m in &gauge.meters {
        let (unit_size, drop) = match m.what {
            What::Heat => (value_text, 0.0),
            _ => (unit_text, (value_text - unit_text) * UNIT_DROP),
        };
        let used = wide(meas, &m.value, value_text, BOLD);
        let room = wide(meas, &m.widest, value_text, BOLD).max(used);
        let unit_x = x + pad + room + 1.0;
        let end = unit_x + wide(meas, &m.unit, unit_size, REGULAR) + pad;
        let ink = |calm| if m.high { Ink::OnHigh } else { calm };
        words.push(Word {
            x: x + pad + room - used,
            middle,
            text: m.value.clone(),
            size: value_text,
            weight: BOLD,
            ink: ink(Ink::Loud),
        });
        words.push(Word {
            x: unit_x,
            middle: middle + drop,
            text: m.unit.clone(),
            size: unit_size,
            weight: REGULAR,
            ink: ink(Ink::Quiet),
        });
        cells.push(Cell {
            area: Rect::new(
                x,
                CELL_INSET_DP,
                end - x,
                (height - 2.0 * CELL_INSET_DP).max(0.0),
            ),
            level: m.level.clamp(0.0, 1.0),
            what: m.what,
            high: m.high,
        });
        x = end + gap;
    }
    Plan {
        width: (x - gap + CELL_PAD_DP).ceil(),
        zoom,
        words,
        cells,
    }
}

impl Plan {
    pub fn paint(&self, p: &mut Painter, theme: &Theme, origin: Rect, k: f32, current: bool) {
        let base = if current {
            theme.on_accent
        } else {
            theme.paper
        };
        for cell in &self.cells {
            let area = Rect::new(
                (origin.x + cell.area.x) * k,
                (origin.y + cell.area.y) * k,
                cell.area.w * k,
                cell.area.h * k,
            );
            let radius = CELL_RADIUS_DP * self.zoom * k;
            if cell.high {
                p.fill(area, radius, theme::named(theme, "alarm"));
                continue;
            }
            p.fill(area, radius, base.alpha(TROUGH_ALPHA));
            let ink: Color = match cell.what {
                _ if current => base,
                What::Load => theme::named(theme, "data1"),
                What::Memory => theme::named(theme, "data3"),
                What::Heat => theme.paper.alpha(HEAT_ALPHA),
            };
            let lit = Rect {
                w: area.w * cell.level,
                ..area
            };
            if lit.w > 0.0 {
                p.fill(lit, radius.min(lit.w / 2.0), ink.fade(FILL_ALPHA));
            }
        }
        for word in &self.words {
            let ink = match word.ink {
                Ink::Loud => base,
                Ink::Quiet => base.alpha(QUIET_ALPHA),
                Ink::OnHigh => theme.on_accent,
            };
            let style = TextStyle::new(word.size * k, word.weight, ink)
                .leading(LEADING)
                .tabular();
            let top = word.middle - word.size * LEADING / 2.0;
            p.text(
                (origin.x + word.x) * k,
                (origin.y + top) * k,
                &word.text,
                style,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use glasswork::render::TextEngine;

    use super::*;
    use crate::system::Gpu;

    fn system() -> Stats {
        let gpu = |busy, temp, limit, used: u64| Gpu {
            busy,
            temp: Some(temp),
            temp_limit: limit,
            memory_used: used << 30,
            memory_total: 96 << 30,
            ..Gpu::default()
        };
        Stats {
            cpu: 41,
            cpu_temp: Some(76),
            memory_used: 37 << 30,
            memory_total: 62 << 30,
            gpus: vec![gpu(1, 71, Some(92), 90), gpu(95, 82, Some(92), 3)],
            ..Stats::default()
        }
    }

    fn all(system: &Stats, settings: &BarSettings) -> Vec<String> {
        gpus(system, settings)
            .into_iter()
            .map(|(_, g)| g)
            .chain(cpu(system, settings))
            .chain(ram(system, settings))
            .map(|g| g.words())
            .collect()
    }

    #[test]
    fn every_gpu_shows_its_memory_and_high_readings_are_marked() {
        assert_eq!(
            all(&system(), &BarSettings::default()),
            [
                "GPU 0 1% 71\u{b0} 90/96G high",
                "GPU 1 95% high 82\u{b0} high 3/96G",
                "CPU 41% 76\u{b0}",
                "RAM 37/62G"
            ]
        );
    }

    #[test]
    fn each_stat_can_be_the_only_one_or_the_missing_one() {
        let shown = |stats: Vec<BarStat>| {
            let settings = BarSettings {
                stats,
                ..BarSettings::default()
            };
            all(&system(), &settings)
        };
        let every = BarSettings::default().stats;
        for stat in every.clone() {
            let count = match stat {
                BarStat::GpuLoad | BarStat::GpuTemp | BarStat::GpuMemory => 2,
                BarStat::CpuLoad | BarStat::CpuTemp | BarStat::Memory => 1,
                BarStat::Fans => 0,
            };
            let only = shown(vec![stat]);
            assert_eq!(only.len(), count, "{stat:?}: {only:?}");
            let rest = every.iter().copied().filter(|s| *s != stat).collect();
            let changed = shown(rest) != shown(every.clone());
            assert_eq!(changed, count > 0, "{stat:?}");
        }
        assert!(shown(Vec::new()).is_empty());
    }

    #[test]
    fn a_warning_starts_at_the_device_limit_less_the_margin_or_at_the_set_temperature() {
        let settings = BarSettings {
            warn_temp: 70,
            warn_temp_margin: 5,
            ..BarSettings::default()
        };
        for limit in [None, Some(3), Some(60), Some(92), Some(110)] {
            let warn = limit.map_or(70, |l: u32| l.saturating_sub(5));
            assert!(heat(warn, limit, &settings).high, "{limit:?}");
            if warn > 0 {
                assert!(!heat(warn - 1, limit, &settings).high, "{limit:?}");
            }
        }
    }

    #[test]
    fn small_memory_keeps_a_decimal_and_unread_memory_is_left_out() {
        let settings = BarSettings::default();
        let small = memory(256 << 20, 512 << 20, &settings).unwrap();
        assert_eq!(small.value + &small.unit, "0.2/0.5G");
        assert_eq!(memory(0, 0, &settings), None);
    }

    #[test]
    fn a_changing_reading_never_moves_the_gauge() {
        let mut meas = TextEngine::new(false);
        let settings = BarSettings::default();
        let mut width = |busy, temp, used: u64| {
            let mut s = system();
            s.gpus[0].busy = busy;
            s.gpus[0].temp = Some(temp);
            s.gpus[0].memory_used = used << 30;
            plan(&gpus(&s, &settings)[0].1, 21.0, &mut meas).width
        };
        let still = width(1, 9, 1);
        for (busy, temp, used) in [(10, 44, 11), (77, 71, 95), (100, 91, 96)] {
            assert_eq!(width(busy, temp, used), still, "{busy} {temp} {used}");
        }
    }
}
