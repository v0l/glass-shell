use glass_shell::audio::{Audio, Card, Target};
use glass_shell::config::BarSettings;
use jiff::ToSpan;
use jiff::civil::Date;

use crate::command::Command;
use crate::net::{Interface, Kind as NetKind};
use crate::session::Power;
use crate::state::{Reading, State};
use crate::system::PROFILES;

const BODY_LINES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Apps,
    Calendar,
    Volume,
    Battery,
    Network,
    Bluetooth,
    Menu(String),
    System,
    Todo,
    Notifications,
    Power,
    Quick,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub page: usize,
    pub month: i32,
    pub bridges: bool,
    pub asked: Option<Power>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Run(Command),
    Finish(Command),
    Month(i32),
    Today,
    Bridges,
    Ask(Option<Power>),
    Page(usize),
    Input(crate::quick::Input),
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
    pub(crate) fn new(label: impl Into<String>, act: Act) -> Entry {
        Entry {
            label: label.into(),
            detail: String::new(),
            marked: false,
            enabled: true,
            submenu: false,
            act: Some(act),
        }
    }

    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Entry {
        self.detail = detail.into();
        self
    }

    pub(crate) fn marked(mut self, marked: bool) -> Entry {
        self.marked = marked;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Tiles(Vec<Tile>),
    Segments {
        options: Vec<(String, Act)>,
        selected: Option<usize>,
    },
    Graph {
        values: Vec<f32>,
        max: Option<f32>,
    },
    Field(String),
    Toggle {
        key: String,
        label: String,
        on: bool,
    },
    Slider {
        key: String,
        label: String,
        value: u32,
        max: u32,
    },
    Password {
        key: String,
        hint: String,
    },
    Task {
        at: usize,
        text: String,
        done: bool,
    },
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

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub name: String,
    pub value: String,
    pub sub: String,
    pub history: Vec<f32>,
    pub second: Vec<f32>,
    pub max: Option<f32>,
    pub level: Option<f32>,
}

fn tile(name: &str, value: String, sub: String, history: &[u32]) -> Tile {
    Tile {
        name: name.into(),
        value,
        sub,
        history: history.iter().map(|v| *v as f32).collect(),
        second: Vec::new(),
        max: Some(100.0),
        level: None,
    }
}

fn share(used: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| used as f32 / total as f32)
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

pub(crate) fn sound(state: &State, settings: &BarSettings) -> Vec<Line> {
    match &state.audio {
        Reading::Ready(audio) => volume(audio, settings),
        Reading::Waiting => vec![Line::Note("Reading the sound server".into())],
        Reading::Failed(why) => vec![Line::Note(why.clone())],
    }
}

fn profiles(card: &Card) -> Vec<Line> {
    let choices: Vec<_> = card
        .profiles
        .iter()
        .filter(|p| p.available || p.name == card.active)
        .collect();
    if choices.len() < 2 {
        return Vec::new();
    }
    let mut lines = vec![Line::Heading(format!("{} profile", card.description))];
    lines.extend(choices.iter().map(|p| {
        let pick = Command::Profile {
            card: card.name.clone(),
            profile: p.name.clone(),
        };
        Line::Entry(Entry::new(&p.description, Act::Run(pick)).marked(p.name == card.active))
    }));
    lines.push(Line::Rule);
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
    lines.extend(audio.cards.iter().flat_map(profiles));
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

pub(crate) fn interface(i: &Interface, default: bool) -> Line {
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

fn graph(values: &[u32], max: Option<f32>) -> Line {
    Line::Graph {
        values: values.iter().map(|v| *v as f32).collect(),
        max,
    }
}

fn entry(label: impl Into<String>, command: Command) -> Line {
    Line::Entry(Entry::new(label, Act::Run(command)))
}

fn gibibytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64)
}

fn told<'a, T>(reading: &'a Reading<T>, waiting: &str) -> Result<&'a T, Vec<Line>> {
    match reading {
        Reading::Ready(v) => Ok(v),
        Reading::Waiting => Err(vec![Line::Note(waiting.into())]),
        Reading::Failed(why) => Err(vec![Line::Note(why.clone())]),
    }
}

fn stats(state: &State, settings: &BarSettings) -> Vec<Line> {
    let s = match told(&state.system, "Reading the system") {
        Ok(s) => s,
        Err(lines) => return lines,
    };
    let temp = s.cpu_temp.map_or(String::new(), |t| format!("{t} °C"));
    let mut cpu = tile("CPU", format!("{}%", s.cpu), temp, &s.cpu_history);
    if s.cpu_temp.is_some() {
        cpu.second = s.temp_history.iter().map(|v| *v as f32).collect();
    }
    let mut memory = tile(
        "Memory",
        format!("{} GiB", gibibytes(s.memory_used)),
        format!("of {} GiB", gibibytes(s.memory_total)),
        &s.memory_history,
    );
    memory.level = share(s.memory_used, s.memory_total);
    let mut tiles = vec![cpu, memory];
    for (at, gpu) in s.gpus.iter().enumerate() {
        let mut sub: Vec<String> = Vec::new();
        sub.extend(gpu.temp.map(|t| format!("{t} °C")));
        sub.extend(gpu.watts.map(|w| format!("{w} W")));
        sub.push(format!(
            "VRAM {} / {} GiB",
            gibibytes(gpu.memory_used),
            gibibytes(gpu.memory_total)
        ));
        let mut t = tile(
            &format!("GPU {at}"),
            format!("{}%", gpu.busy),
            sub.join(", "),
            &gpu.busy_history,
        );
        t.level = share(gpu.memory_used, gpu.memory_total);
        tiles.push(t);
    }
    if let Some(fans) = &s.fans {
        let rpm: Vec<_> = fans.fan_rpm.values().map(u32::to_string).collect();
        let sub = match rpm.is_empty() {
            true => String::new(),
            false => format!("{} rpm", rpm.join(" / ")),
        };
        tiles.push(tile(
            "Fans",
            format!("case {}%", fans.case_pct),
            sub,
            &s.case_history,
        ));
    }
    if let Reading::Ready(net) = &state.network
        && let Some(route) = net.route()
    {
        let down = bytes_per_second(route.down_per_s);
        let sub = format!("down {down}, up {}", bytes_per_second(route.up_per_s));
        let mut t = tile("Network", down, sub, &net.down_history);
        t.second = net.up_history.iter().map(|v| *v as f32).collect();
        t.max = None;
        tiles.push(t);
    }
    let mut lines: Vec<Line> = tiles.chunks(2).map(|c| Line::Tiles(c.to_vec())).collect();
    if let Some(fans) = &s.fans {
        lines.push(Line::Segments {
            options: PROFILES
                .iter()
                .map(|p| {
                    let command = Command::FanProfile {
                        profile: (*p).into(),
                    };
                    (p.to_string(), Act::Run(command))
                })
                .collect(),
            selected: PROFILES.iter().position(|p| *p == fans.profile),
        });
    }
    if !settings.system_monitor.is_empty() {
        lines.push(Line::Rule);
        lines.push(Line::Entry(Entry::new(
            "Open system monitor",
            Act::Finish(Command::SystemMonitor),
        )));
    }
    lines
}

fn todo(state: &State) -> Vec<Line> {
    let items = match told(&state.todo, "Reading the list") {
        Ok(items) => items,
        Err(lines) => return lines,
    };
    let left = items.iter().filter(|i| !i.done).count();
    let mut lines = vec![
        Line::Heading(format!("Todo, {left} left")),
        Line::Field("Add a task and press Enter".into()),
    ];
    if items.is_empty() {
        lines.push(Line::Note("Nothing to do".into()));
    }
    lines.extend(items.iter().enumerate().map(|(at, item)| Line::Task {
        at,
        text: item.text.clone(),
        done: item.done,
    }));
    if items.len() > left {
        lines.push(Line::Rule);
        lines.push(entry("Clear done", Command::TodoClear));
    }
    lines
}

fn notices(state: &State) -> Vec<Line> {
    let notes = match told(&state.notes, "Looking for the notification daemon") {
        Ok(notes) => notes,
        Err(lines) => return lines,
    };
    let title = match notes.paused {
        true => "Notifications, paused",
        false => "Notifications",
    };
    let pause = match notes.paused {
        true => "Resume",
        false => "Pause",
    };
    let mut lines = vec![
        Line::Heading(title.into()),
        entry(
            pause,
            Command::NotesPause {
                paused: !notes.paused,
            },
        ),
    ];
    if notes.history.is_empty() {
        lines.push(Line::Note("No notifications".into()));
        return lines;
    }
    lines.push(entry("Clear", Command::NotesClear));
    for past in &notes.history {
        lines.push(Line::Rule);
        lines.push(entry(
            format!("{}: {}", past.note.app, past.note.summary),
            Command::NotesForget { id: past.id },
        ));
        let body = past.note.body.lines().filter(|l| !l.trim().is_empty());
        lines.extend(body.take(BODY_LINES).map(|l| Line::Note(l.into())));
    }
    lines
}

pub(crate) fn power(state: &State, asked: Option<Power>) -> Vec<Line> {
    let offered = state
        .devices
        .actions
        .ready()
        .map_or(Power::ALL.to_vec(), Vec::clone);
    match asked {
        None => offered
            .into_iter()
            .map(|p| Line::Entry(Entry::new(p.label(), Act::Ask(Some(p)))))
            .collect(),
        Some(action) => vec![
            Line::Heading(format!("{} now?", action.label())),
            Line::Entry(Entry::new(
                action.label(),
                Act::Finish(Command::Power { action }),
            )),
            Line::Entry(Entry::new("Cancel", Act::Ask(None))),
        ],
    }
}

fn network(state: &State, settings: &BarSettings, bridges: bool) -> Vec<Line> {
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
    if net.route().is_some() {
        lines.push(graph(&net.down_history, None));
        lines.push(graph(&net.up_history, None));
    }
    lines.push(Line::Rule);
    let hidden = |i: &&Interface| i.kind == NetKind::Virtual;
    for i in &net.interfaces {
        if i.kind != NetKind::Loopback && (bridges || !hidden(&i)) {
            lines.push(interface(i, net.default.as_ref() == Some(&i.name)));
        }
    }
    let count = net.interfaces.iter().filter(hidden).count();
    if count > 0 {
        let label = match bridges {
            true => "Hide bridges and containers".into(),
            false => format!("Show {count} bridges and containers"),
        };
        lines.push(Line::Entry(Entry::new(label, Act::Bridges)));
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

pub(crate) fn battery(state: &State) -> Vec<Line> {
    match &state.battery {
        Reading::Ready(Some(b)) => {
            let mut lines = vec![Line::Heading(format!("Battery {}%", b.percent))];
            lines.push(Line::Note(b.flow.words().into()));
            lines.extend(b.remaining().map(Line::Note));
            lines
        }
        Reading::Ready(None) => vec![Line::Note("No battery".into())],
        Reading::Waiting => vec![Line::Note("Reading the battery".into())],
        Reading::Failed(why) => vec![Line::Note(why.clone())],
    }
}

pub fn lines(
    kind: &Kind,
    state: &State,
    settings: &BarSettings,
    today: Date,
    view: View,
) -> Vec<Line> {
    match kind {
        Kind::Apps => Vec::new(),
        Kind::Calendar => calendar(today, view.month),
        Kind::System => stats(state, settings),
        Kind::Todo => todo(state),
        Kind::Notifications => notices(state),
        Kind::Power => power(state, view.asked),
        Kind::Volume => match &state.audio {
            Reading::Ready(audio) => volume(audio, settings),
            Reading::Waiting => vec![Line::Note("Reading the sound server".into())],
            Reading::Failed(why) => vec![Line::Note(why.clone())],
        },
        Kind::Network => {
            let mut out = crate::quick::wifi_lines(state);
            if !out.is_empty() {
                out.push(Line::Rule);
            }
            out.extend(network(state, settings, view.bridges));
            out
        }
        Kind::Battery => battery(state),
        Kind::Bluetooth => {
            crate::quick::Page::lines(&crate::quick::BluetoothPage, state, settings, view)
        }
        Kind::Menu(address) => menu(state, address),
        Kind::Quick => crate::quick::lines(crate::quick::PAGES, view, state, settings),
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
