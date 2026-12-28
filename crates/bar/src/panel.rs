use glass_shell::audio::{Audio, Target};
use glass_shell::config::BarSettings;
use jiff::ToSpan;
use jiff::civil::Date;

use crate::command::Command;
use crate::net::{Interface, Kind as NetKind};
use crate::state::{Reading, State};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Apps,
    Calendar,
    Volume,
    Network,
    Menu(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Run(Command),
    Finish(Command),
    Month(i32),
    Today,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub detail: String,
    pub marked: bool,
    pub enabled: bool,
    pub submenu: bool,
    pub act: Option<Act>,
}

impl Entry {
    fn new(label: impl Into<String>, act: Act) -> Entry {
        Entry {
            label: label.into(),
            detail: String::new(),
            marked: false,
            enabled: true,
            submenu: false,
            act: Some(act),
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Entry {
        self.detail = detail.into();
        self
    }

    fn marked(mut self, marked: bool) -> Entry {
        self.marked = marked;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Heading(String),
    Note(String),
    Entry(Entry),
    Level {
        label: String,
        target: Target,
        percent: u32,
        max: u32,
        muted: bool,
    },
    Month(String),
    Weekdays,
    Today(String),
    Week {
        days: [String; 7],
        today: Option<usize>,
    },
    Rule,
}

pub fn bytes_per_second(n: u64) -> String {
    let units = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < units.len() {
        value /= 1000.0;
        unit += 1;
    }
    match unit {
        0 => format!("{n} {}", units[0]),
        _ => format!("{value:.1} {}", units[unit]),
    }
}

fn calendar(today: Date, shift: i32) -> Vec<Line> {
    let first = today.first_of_month();
    let shown = first.checked_add(shift.months()).unwrap_or(first);
    let mut lines = vec![
        Line::Month(shown.strftime("%B %Y").to_string()),
        Line::Weekdays,
    ];
    let lead = i64::from(shown.weekday().to_monday_zero_offset());
    let mut day = shown.checked_sub(lead.days()).unwrap_or(shown);
    for _ in 0..6 {
        let mut days: [String; 7] = Default::default();
        let mut mark = None;
        for (at, cell) in days.iter_mut().enumerate() {
            if day.month() == shown.month() {
                *cell = day.day().to_string();
                if day == today {
                    mark = Some(at);
                }
            }
            day = day.tomorrow().unwrap_or(day);
        }
        lines.push(Line::Week { days, today: mark });
    }
    lines.push(Line::Rule);
    lines.push(Line::Today(today.strftime("%A %-d %B").to_string()));
    lines
}

fn volume(audio: &Audio, settings: &BarSettings) -> Vec<Line> {
    let mut lines = Vec::new();
    let max = settings.volume_max;
    let output = audio.sink().map(|d| d.name.clone()).unwrap_or_default();
    let sections = [
        ("Output", &audio.sinks, &output, true),
        ("Input", &audio.sources, &audio.default_source, false),
    ];
    for (title, devices, default, out) in sections {
        if devices.is_empty() {
            continue;
        }
        let target = |name: &str| match out {
            true => Target::Sink(name.into()),
            false => Target::Source(name.into()),
        };
        lines.push(Line::Heading(title.into()));
        if let Some(d) = devices.iter().find(|d| &d.name == default) {
            lines.push(Line::Level {
                label: if out { "Volume" } else { "Level" }.into(),
                target: target(&d.name),
                percent: d.percent,
                max,
                muted: d.muted,
            });
        }
        for d in devices {
            let pick = Act::Run(Command::Default {
                target: target(&d.name),
            });
            lines.push(Line::Entry(
                Entry::new(&d.description, pick).marked(&d.name == default),
            ));
        }
        lines.push(Line::Rule);
    }
    if !audio.streams.is_empty() {
        lines.push(Line::Heading("Applications".into()));
        for s in &audio.streams {
            lines.push(Line::Level {
                label: s.name.clone(),
                target: Target::Stream(s.index),
                percent: s.percent,
                max,
                muted: s.muted,
            });
        }
        lines.push(Line::Rule);
    }
    if let Some(sink) = audio.sink() {
        let target = Target::Sink(sink.name.clone());
        let text = if sink.muted {
            "Unmute output"
        } else {
            "Mute output"
        };
        lines.push(Line::Entry(
            Entry::new(text, Act::Run(Command::Mute { target })).detail("XF86Mute"),
        ));
    }
    if !settings.mixer.is_empty() {
        lines.push(Line::Entry(Entry::new(
            "Open mixer",
            Act::Finish(Command::Mixer),
        )));
    }
    lines
}

fn interface(i: &Interface, default: bool) -> Line {
    let detail = match i.addresses.first() {
        Some(address) => address.clone(),
        None if i.up => "no address".into(),
        None => "down".into(),
    };
    let text = i.addresses.first().unwrap_or(&i.name).clone();
    Line::Entry(
        Entry::new(&i.name, Act::Run(Command::Copy { text }))
            .detail(detail)
            .marked(default),
    )
}

fn network(state: &State, settings: &BarSettings) -> Vec<Line> {
    let net = match &state.network {
        Reading::Ready(net) => net,
        Reading::Waiting => return vec![Line::Note("Reading the network".into())],
        Reading::Failed(why) => return vec![Line::Note(why.clone())],
    };
    let mut lines = Vec::new();
    match net.route() {
        Some(route) => {
            lines.push(Line::Heading(format!("Online through {}", route.name)));
            lines.push(Line::Note(format!(
                "Down {}, up {}",
                bytes_per_second(route.down_per_s),
                bytes_per_second(route.up_per_s)
            )));
        }
        None => lines.push(Line::Heading("No default route".into())),
    }
    lines.push(Line::Rule);
    for i in &net.interfaces {
        if !matches!(i.kind, NetKind::Loopback | NetKind::Virtual) {
            lines.push(interface(i, net.default.as_ref() == Some(&i.name)));
        }
    }
    lines.push(Line::Note("Click an interface to copy its address".into()));
    if !settings.network_editor.is_empty() {
        lines.push(Line::Entry(Entry::new(
            "Edit connections",
            Act::Finish(Command::EditNetwork),
        )));
    }
    lines
}

const INDENT: &str = "    ";
const KEEP_INDENT: &str = "\u{200b}";

fn menu(state: &State, address: &str) -> Vec<Line> {
    let item = state
        .tray
        .ready()
        .and_then(|all| all.iter().find(|i| i.address == address));
    let Some(item) = item else {
        return vec![Line::Note("This tray item has gone".into())];
    };
    let mut lines = vec![Line::Heading(item.title.clone())];
    for e in &item.menu {
        if e.separator {
            lines.push(Line::Rule);
            continue;
        }
        let act = (e.enabled && !e.parent).then(|| {
            Act::Finish(Command::TrayChoose {
                address: address.into(),
                id: e.id,
            })
        });
        let keep = if e.depth > 0 { KEEP_INDENT } else { "" };
        lines.push(Line::Entry(Entry {
            label: format!("{keep}{}{}", INDENT.repeat(usize::from(e.depth)), e.label),
            detail: String::new(),
            marked: e.checked,
            enabled: e.enabled,
            submenu: e.parent,
            act,
        }));
    }
    if item.menu.is_empty() {
        lines.push(Line::Note("This item has no menu entries".into()));
    }
    lines
}

pub fn lines(
    kind: &Kind,
    state: &State,
    settings: &BarSettings,
    today: Date,
    month: i32,
) -> Vec<Line> {
    match kind {
        Kind::Apps => Vec::new(),
        Kind::Calendar => calendar(today, month),
        Kind::Volume => match &state.audio {
            Reading::Ready(audio) => volume(audio, settings),
            Reading::Waiting => vec![Line::Note("Reading the sound server".into())],
            Reading::Failed(why) => vec![Line::Note(why.clone())],
        },
        Kind::Network => network(state, settings),
        Kind::Menu(address) => menu(state, address),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glass_shell::audio::{Device, Stream};

    fn days(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Week { days, .. } => Some(days.to_vec()),
                _ => None,
            })
            .flatten()
            .filter(|d| !d.is_empty())
            .collect()
    }

    #[test]
    fn the_calendar_shows_each_day_of_the_month_once_with_today_marked() {
        let today = jiff::civil::date(2028, 2, 15);
        let lines = calendar(today, 0);
        assert_eq!(days(&lines).len(), 29);
        let marked: Vec<_> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Week {
                    days,
                    today: Some(at),
                } => Some(days[*at].clone()),
                _ => None,
            })
            .collect();
        assert_eq!(marked, ["15"]);
        assert_eq!(days(&calendar(today, 1)).len(), 31);
        assert_eq!(calendar(today, -2)[0], Line::Month("December 2027".into()));
    }

    #[test]
    fn volume_lines_pick_defaults_and_level_the_default_device() {
        let device = |name: &str| Device {
            name: name.into(),
            description: name.to_uppercase(),
            percent: 40,
            muted: false,
        };
        let audio = Audio {
            sinks: vec![device("a"), device("b")],
            sources: vec![device("m")],
            streams: vec![Stream {
                index: 3,
                name: "mpv".into(),
                percent: 100,
                muted: true,
            }],
            default_sink: "b".into(),
            default_source: "m".into(),
            ..Audio::default()
        };
        let lines = volume(&audio, &BarSettings::default());
        let levels: Vec<_> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Level { target, .. } => Some(target.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            levels,
            [
                Target::Sink("b".into()),
                Target::Source("m".into()),
                Target::Stream(3)
            ]
        );
    }

    #[test]
    fn a_server_with_no_matching_default_still_has_an_output_slider() {
        let audio = Audio {
            sinks: vec![Device {
                name: "probe".into(),
                description: "Probe".into(),
                percent: 40,
                muted: false,
            }],
            default_sink: "@DEFAULT_SINK@".into(),
            ..Audio::default()
        };
        let lines = volume(&audio, &BarSettings::default());
        assert!(lines.iter().any(|l| matches!(l, Line::Level { .. })));
        assert!(
            lines
                .iter()
                .any(|l| matches!(l, Line::Entry(e) if e.marked && e.label == "Probe"))
        );
    }

    #[test]
    fn rates_read_in_the_nearest_unit() {
        assert_eq!(bytes_per_second(12), "12 B/s");
        assert_eq!(bytes_per_second(1500), "1.5 KB/s");
        assert_eq!(bytes_per_second(2_300_000), "2.3 MB/s");
    }
}
