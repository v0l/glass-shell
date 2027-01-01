use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use bar::command::{Command, Runner};
use bar::desktop::{Desktop, Monitor, Workspace};
use bar::net::{Interface, Kind as NetKind, Network};
use bar::notes::Notes;
use bar::panel::{Kind, Line, View};
use bar::popup::{
    Popup, Request, height_of, line_id, mute_id, next_id, quick_left, secret_id, size_of, tile_id,
    today_id,
};
use bar::power::{Battery, Flow};
use bar::remote::PanelName;
use bar::session::Power;
use bar::state::{Hub, Lit, Reading, State};
use bar::strip::layer;
use bar::strip::{Chip, Effect, Strip, pressed, scrolled};
use bar::system::{Fans, Gpu, Stats};
use bar::todo::Item as Task;
use bar::tray::{Art, Entry, Pixmap, TrayItem};
use clap::ValueEnum;
use glass_shell::audio::{Audio, Backend, Card, Device, Fake, Profile, Stream, Target};
use glass_shell::clock::clock_wait_ms;
use glass_shell::config::{BarSettings, BarStat, QuickPosition};
use glass_shell::popup::{Closer, Dismissable, Place, Placed};
use glass_shell::theme::size::BEAD_MIN_TOP_DP;
use glass_shell::theme::{outlines, surface_radii};
use glasswork::check::{FindingKind, Screen, audit};
use glasswork::core::input::{Button, Event, KeyName, LINE_PX, Mods, Point};
use glasswork::layer_run::{Flow as Run, WindowApp};
use glasswork::render::{Item, TextEngine, TextMeasurer};
use glasswork::widgets::{Measurer, Metrics, Role};
use jiff::Zoned;
use notifications::center::{Entry as Past, Note, Urgency};

#[path = "../../shell/tests/common/probe.rs"]
mod probe;

const TITLE: &str = "A window title that is far too long to fit on a narrow bar, so it is cut";

fn now() -> Zoned {
    "2027-12-27T18:55:39+00:00[UTC]".parse().unwrap()
}

fn tray_item(address: &str, menu_only: bool) -> TrayItem {
    TrayItem {
        address: address.into(),
        title: "Signal".into(),
        art: Art {
            name: None,
            theme_path: None,
            pixmaps: vec![Pixmap {
                width: 1,
                height: 1,
                argb: vec![255; 4],
            }],
        },
        menu_path: Some("/menu".into()),
        menu_only,
        menu: vec![
            Entry {
                id: 7,
                label: "Open".into(),
                depth: 0,
                enabled: true,
                separator: false,
                checked: false,
                parent: false,
            },
            Entry {
                id: 8,
                label: "Greyed".into(),
                depth: 0,
                enabled: false,
                separator: false,
                checked: false,
                parent: false,
            },
        ],
    }
}

fn state() -> State {
    let workspace = |id: i32, windows| Workspace {
        id,
        name: id.to_string(),
        monitor: "A".into(),
        windows,
    };
    State {
        bluetooth: Reading::Ready(bar::bluetooth::Radio {
            adapters: vec![bar::bluetooth::Adapter {
                name: "hci0".into(),
                powered: true,
                ..Default::default()
            }],
            devices: vec![bar::bluetooth::Device {
                adapter: "hci0".into(),
                address: "AA:BB:CC:DD:EE:FF".into(),
                name: Some("Headphones".into()),
                paired: true,
                connected: true,
                battery: Some(70),
                ..Default::default()
            }],
        }),
        bt_pick: None,
        bt_note: None,
        bt_prompt: None,
        devices: Default::default(),
        demo: Default::default(),
        wifi: Default::default(),
        wifi_pick: None,
        wifi_note: None,
        desktop: Reading::Ready(Desktop {
            monitors: vec![Monitor {
                name: "A".into(),
                focused: true,
                active: 1,
            }],
            workspaces: vec![workspace(1, 2), workspace(2, 0), workspace(3, 1)],
            title: TITLE.into(),
            urgent: [3].into(),
        }),
        tray: Reading::Ready(vec![tray_item(":1.9", false)]),
        network: Reading::Ready(Network {
            default: Some("wlan0".into()),
            interfaces: vec![Interface {
                name: "wlan0".into(),
                kind: NetKind::Wifi,
                up: true,
                addresses: vec!["10.100.2.139".into()],
                down_per_s: 1500,
                up_per_s: 20,
            }],
            down_history: vec![10, 1500, 900],
            up_history: vec![0, 20, 5],
        }),
        audio: Reading::Ready(Audio {
            sinks: vec![Device {
                name: "speaker".into(),
                description: "Speaker".into(),
                percent: 74,
                muted: false,
            }],
            default_sink: "speaker".into(),
            ..Audio::default()
        }),
        battery: Reading::Ready(Some(Battery {
            percent: 21,
            flow: Flow::Discharging,
            seconds_left: Some(3700),
        })),
        system: Reading::Ready(stats()),
        todo: Reading::Ready(vec![
            Task {
                text: "milk".into(),
                done: true,
            },
            Task {
                text: "bread".into(),
                done: false,
            },
        ]),
        notes: Reading::Ready(Notes {
            paused: false,
            history: vec![past(4)],
        }),
        open: None,
        asked: None,
        lit: None,
    }
}

fn stats() -> Stats {
    Stats {
        cpu: 12,
        cpu_temp: Some(51),
        cpu_temp_limit: Some(95),
        cpu_sensor: Some("k10temp Tctl".into()),
        memory_used: 8 << 30,
        memory_total: 64 << 30,
        gpus: vec![Gpu {
            name: "card".into(),
            busy: 3,
            temp: Some(40),
            temp_limit: Some(90),
            watts: Some(20),
            memory_used: 1 << 30,
            memory_total: 24 << 30,
            busy_history: vec![1, 3],
        }],
        fans: Some(Fans {
            profile: "balanced".into(),
            cpu_temp: 51.0,
            case_pct: 30,
            fan_rpm: [("a".to_string(), 700)].into(),
            time: 0.0,
        }),
        cpu_history: vec![5, 12],
        temp_history: vec![50, 51],
        memory_history: vec![12, 13],
        case_history: vec![30, 35],
    }
}

fn past(id: u32) -> Past {
    Past {
        id,
        received: 0,
        note: Note {
            app: "mail".into(),
            summary: "Hello".into(),
            body: "one\ntwo".into(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            resident: false,
            transient: false,
        },
    }
}

struct Bar {
    strip: Strip,
    hub: Arc<Hub>,
    meas: TextEngine,
    ran: Receiver<Command>,
    opened: Rc<RefCell<Vec<Option<Request>>>>,
    px: (f32, f32),
    scale: f32,
}

fn bar(width: u32, scale: f32, output: &str) -> Bar {
    bar_with(BarSettings::default(), state(), width, scale, output)
}

fn bar_with(settings: BarSettings, state: State, width: u32, scale: f32, output: &str) -> Bar {
    let hub = Hub::new(state);
    let (send, ran) = channel();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    let mut strip = Strip::new(
        glass_shell::theme::pointer_look("").unwrap(),
        output.into(),
        hub.clone(),
        Runner::to(send),
        settings.clone(),
        Box::new(move |r| seen.borrow_mut().push(r)),
    );
    let px = (
        (width as f32 * scale).round(),
        (settings.height as f32 * scale).round(),
    );
    strip.resized(px.0 as u32, px.1 as u32, f64::from(scale));
    let mut bar = Bar {
        strip,
        hub,
        meas: TextEngine::new(false),
        ran,
        opened,
        px,
        scale,
    };
    bar.settle();
    bar
}

impl Bar {
    fn settle(&mut self) {
        for _ in 0..30 {
            self.strip.step(&mut self.meas, 1.0 / 60.0, &now());
        }
    }

    fn point(&mut self, chip: &Chip) {
        let rect = self.strip.rect(chip);
        assert!(rect.w > 0.0, "{chip:?} is not on the bar");
        self.strip.input(Event::PointerMoved(Point {
            x: (rect.x + rect.w / 2.0) * self.scale,
            y: (rect.y + rect.h / 2.0) * self.scale,
        }));
        self.settle();
    }

    fn click(&mut self, chip: &Chip, button: Button) {
        self.point(chip);
        for down in [true, false] {
            self.strip.input(Event::PointerButton { button, down });
        }
        self.settle();
    }

    fn wheel(&mut self, chip: &Chip, dy: f32, lines: bool) {
        self.point(chip);
        self.strip.input(Event::Wheel {
            dx: 0.0,
            dy,
            lines,
            mods: Mods::default(),
        });
        self.settle();
    }

    fn ran(&self) -> Vec<Command> {
        self.ran.try_iter().collect()
    }

    fn asked(&self) -> Vec<Request> {
        self.opened.borrow().iter().flatten().cloned().collect()
    }

    fn texts(&mut self) -> Vec<String> {
        let (w, h) = self.px;
        self.strip
            .paint(w, h)
            .items
            .into_iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.text.to_string()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn every_chip_shows_its_reading_in_order_at_both_scales() {
    for scale in [1.0, 1.25] {
        let mut b = bar(1440, scale, "A");
        assert_eq!(
            b.strip.chips(),
            [
                Chip::Apps,
                Chip::Workspace(1),
                Chip::Workspace(2),
                Chip::Workspace(3),
                Chip::Gpu(0),
                Chip::Cpu,
                Chip::Fans,
                Chip::Memory,
                Chip::Tray(":1.9".into()),
                Chip::Network,
                Chip::Bluetooth,
                Chip::Volume,
                Chip::Battery,
                Chip::Todo,
                Chip::Notifications,
                Chip::Quick,
                Chip::Clock,
                Chip::Power
            ]
        );
        let texts = b.texts();
        for want in [
            "1",
            "2",
            "3",
            "10.100.2.139",
            "74%",
            "21%",
            "Mon 27 Dec  18:55",
        ] {
            assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
        }
        let mut right = 0.0;
        for chip in b.strip.chips() {
            let r = b.strip.rect(chip);
            assert!(r.w <= 220.0, "{chip:?} stretched at {scale}: {r:?}");
            assert!(r.x >= right - 0.5, "{chip:?} overlaps at {scale}: {r:?}");
            assert!(r.y >= 0.0 && r.bottom() <= BarSettings::default().height as f32);
            right = r.right();
        }
        assert!(right <= 1440.0);
    }
}

#[test]
fn beads_stay_off_the_top_edge_and_draw_no_outline() {
    for scale in [1.0, 1.25] {
        let mut b = bar(1280, scale, "A");
        let (w, h) = b.px;
        let painter = b.strip.paint(w, h);
        assert!(outlines(&painter, &b.strip.ui().look.theme).is_empty());
        for chip in b.strip.chips() {
            let r = b.strip.rect(chip);
            assert!(r.y >= BEAD_MIN_TOP_DP, "{chip:?} at {scale}: {r:?}");
        }
    }
}

#[test]
fn the_scrim_fades_downward_past_the_bar_without_taking_room_or_clicks() {
    let settings = BarSettings::default();
    let options = layer(settings.height);
    assert_eq!(options.size, (0, 30));
    assert_eq!(options.exclusive_zone(options.size), 24);
    assert_eq!(options.input_rect((1280, 30)), Some((0, 0, 1280, 24)));
    let tall = layer(40);
    assert_eq!(tall.size, (0, 40));
    assert_eq!(tall.input_rect((1280, 40)), None);

    for scale in [1.0, 1.25] {
        let mut b = bar(1280, scale, "A");
        let beads: Vec<_> = b.strip.chips().iter().map(|c| b.strip.rect(c)).collect();
        let (w, h) = (b.px.0, (30.0 * scale).round());
        b.strip.resized(w as u32, h as u32, f64::from(scale));
        b.settle();
        let after: Vec<_> = b.strip.chips().iter().map(|c| b.strip.rect(c)).collect();
        assert_eq!(beads, after, "the beads stay inside the bar at {scale}");
        let painter = b.strip.paint(w, h);
        let Some(Item::Quad(scrim, _)) = painter.items.first() else {
            panic!("no scrim");
        };
        assert_eq!(scrim.rect, [0.0, 0.0, w, h]);
        assert!((scrim.c0[3] - 0.28).abs() < 0.01 && scrim.c1[3] == 0.0);
        assert!(
            scrim.grad[0].abs() < 1e-5 && scrim.grad[1] > 0.99,
            "{:?}",
            scrim.grad
        );
    }
}

#[test]
fn two_gpus_at_1280_drop_whole_readings_in_order_and_cut_nothing_off() {
    let mut system = stats();
    system.gpus.push(system.gpus[0].clone());
    let dropped_first = [
        Chip::Memory,
        Chip::Fans,
        Chip::Cpu,
        Chip::Gpu(0),
        Chip::Gpu(1),
    ];
    for (items, scale) in [(1, 1.0), (2, 1.25), (6, 1.0)] {
        let mut crowded = state();
        crowded.system = Reading::Ready(system.clone());
        crowded.tray = Reading::Ready(
            (0..items)
                .map(|i| tray_item(&format!(":1.{i}"), false))
                .collect(),
        );
        let mut b = bar_with(BarSettings::default(), crowded, 1280, scale, "A");
        let kept: Vec<bool> = dropped_first
            .iter()
            .map(|c| b.strip.chips().contains(c))
            .collect();
        assert!(kept.is_sorted(), "{items}: {kept:?}");
        assert!(!kept[0] && kept[4], "{items}: {kept:?}");
        assert!(kept[3] || items > 2, "{items}: {kept:?}");
        let mut end = 0.0;
        for chip in b.strip.chips() {
            let r = b.strip.rect(chip);
            assert!(r.w > 0.0 && r.x >= end, "{items} {chip:?}: {r:?}");
            end = r.right();
        }
        assert!(end <= 1280.0, "{items}: {end}");
        let (w, h) = b.px;
        let painter = b.strip.paint(w, h);
        let screen = Screen::new(&painter, b.strip.ui().scale)
            .base(b.strip.ui().look.theme.ink)
            .controls(b.strip.ui().controls());
        let report = audit(&mut b.meas, &painter, &screen).allow(
            FindingKind::Truncated,
            TITLE,
            "the title gives way first",
        );
        let left = report.remaining();
        assert!(left.is_empty(), "{items}: {left:?}");
    }
}

#[test]
fn a_narrow_bar_cuts_the_title_and_nothing_else() {
    for (width, scale) in [(1280, 1.0), (640, 1.25), (1536, 1.25)] {
        let mut b = bar(width, scale, "A");
        let (w, h) = b.px;
        let painter = b.strip.paint(w, h);
        let screen = Screen::new(&painter, b.strip.ui().scale)
            .base(b.strip.ui().look.theme.ink)
            .controls(b.strip.ui().controls());
        let report = audit(&mut b.meas, &painter, &screen);
        let report = report.allow(FindingKind::Truncated, TITLE, "the title gives way first");
        let left = report.remaining();
        assert!(left.is_empty(), "{width} at {scale}: {left:#?}");
    }
}

#[test]
fn hot_and_full_gauges_stay_legible_inside_their_beads_and_turn_orange() {
    let mut probe = glasswork::Painter::new(1.0, 1.0);
    let theme = glass_shell::theme::theme("").unwrap();
    let whole = glasswork::Rect::new(0.0, 0.0, 1.0, 1.0);
    probe.fill(whole, 0.0, glass_shell::theme::named(&theme, "alarm"));
    let Item::Quad(alarm, _) = &probe.items[0] else {
        panic!("a fill is a quad");
    };
    let mut hot = stats();
    let mut card = hot.gpus[0].clone();
    (card.busy, card.temp, card.memory_used) = (100, Some(88), 23 << 30);
    hot.gpus.push(card);
    let mut busy = state();
    busy.system = Reading::Ready(hot);
    for (width, scale) in [(5120, 1.0), (1920, 1.0), (1536, 1.25)] {
        let mut b = bar_with(BarSettings::default(), busy.clone(), width, scale, "A");
        let (w, h) = b.px;
        let painter = b.strip.paint(w, h);
        let fills = |chip: &Chip| {
            let bead = b.strip.rect(chip).scaled(scale);
            painter
                .items
                .iter()
                .filter(|i| match i {
                    Item::Quad(q, _) => {
                        let [x, y, w, h] = q.rect;
                        q.c0 == alarm.c0
                            && x >= bead.x
                            && x + w <= bead.right()
                            && y >= bead.y
                            && y + h <= bead.bottom()
                    }
                    _ => false,
                })
                .count()
        };
        assert_eq!(fills(&Chip::Gpu(0)), 0, "{width} at {scale}");
        assert_eq!(fills(&Chip::Gpu(1)), 3, "{width} at {scale}");
        let screen = Screen::new(&painter, b.strip.ui().scale)
            .base(b.strip.ui().look.theme.ink)
            .controls(b.strip.ui().controls());
        let report = audit(&mut b.meas, &painter, &screen);
        let report = report.allow(FindingKind::Truncated, TITLE, "the title gives way first");
        let left = report.remaining();
        assert!(left.is_empty(), "{width} at {scale}: {left:#?}");
        let texts = b.texts();
        assert!(b.strip.chips().contains(&Chip::Memory), "{width}");
        let total = if width < 1920 { "G" } else { "/24G" };
        for want in ["GPU 0", "GPU 1", total, "23", "88"] {
            assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
        }
    }
}

#[test]
fn only_the_stats_that_are_set_take_room_on_the_bar() {
    let settings = BarSettings {
        stats: vec![BarStat::GpuMemory],
        ..BarSettings::default()
    };
    let b = bar_with(settings, state(), 1920, 1.0, "B");
    assert_eq!(
        &b.strip.chips()[..3],
        [Chip::Apps, Chip::Gpu(0), Chip::Tray(":1.9".into())]
    );
}

#[test]
fn another_output_has_no_workspaces_or_title() {
    let mut b = bar(1280, 1.0, "B");
    assert_eq!(&b.strip.chips()[..2], [Chip::Apps, Chip::Gpu(0)]);
    assert!(!b.texts().iter().any(|t| t == TITLE));
}

#[test]
fn clicks_do_what_the_old_bar_did() {
    let mut b = bar(1280, 1.25, "A");
    let tray = Chip::Tray(":1.9".into());
    let address = || ":1.9".to_string();
    b.click(&Chip::Workspace(2), Button::Left);
    assert_eq!(b.ran(), [Command::Workspace { id: 2 }]);
    b.click(&tray, Button::Left);
    b.click(&tray, Button::Middle);
    assert_eq!(
        b.ran(),
        [
            Command::TrayActivate { address: address() },
            Command::TraySecondary { address: address() }
        ]
    );
    b.click(&Chip::Volume, Button::Middle);
    assert_eq!(
        b.ran(),
        [Command::Mute {
            target: Target::Sink("speaker".into())
        }]
    );
    for (chip, button) in [
        (&tray, Button::Right),
        (&Chip::Network, Button::Left),
        (&Chip::Volume, Button::Left),
        (&Chip::Clock, Button::Left),
    ] {
        b.click(chip, button);
    }
    let kinds: Vec<Kind> = b.asked().into_iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Menu(address()),
            Kind::Network,
            Kind::Volume,
            Kind::Calendar
        ]
    );
    let clock = b.strip.rect(&Chip::Clock);
    let asked = b.asked()[3].clone();
    assert_eq!((asked.output.as_str(), asked.bar_width), ("A", 1280.0));
    assert!(asked.center > clock.x && asked.center < clock.right());
    assert!(b.ran().is_empty());
}

#[test]
fn a_click_elsewhere_on_the_bar_closes_the_open_panel() {
    let mut b = bar(1280, 1.0, "A");
    b.click(&Chip::Clock, Button::Left);
    b.click(&Chip::Workspace(2), Button::Left);
    assert_eq!(b.opened.borrow().last(), Some(&None));
    b.click(&Chip::Clock, Button::Left);
    let title = b.strip.rect(&Chip::Workspace(3)).right() + 40.0;
    b.strip
        .input(Event::PointerMoved(Point { x: title, y: 17.0 }));
    b.strip.input(Event::PointerButton {
        button: Button::Left,
        down: true,
    });
    b.settle();
    assert_eq!(b.opened.borrow().last(), Some(&None));
}

#[test]
fn a_menu_only_tray_item_opens_its_menu_on_left_click() {
    let mut s = state();
    s.tray = Reading::Ready(vec![tray_item(":1.9", true)]);
    assert_eq!(
        pressed(&Chip::Tray(":1.9".into()), Button::Left, &s),
        Some(Effect::Open(Kind::Menu(":1.9".into())))
    );
}

#[test]
fn a_press_that_leaves_the_chip_does_nothing() {
    let mut b = bar(1280, 1.0, "A");
    b.point(&Chip::Workspace(2));
    b.strip.input(Event::PointerButton {
        button: Button::Left,
        down: true,
    });
    b.settle();
    b.point(&Chip::Workspace(3));
    b.strip.input(Event::PointerButton {
        button: Button::Left,
        down: false,
    });
    b.settle();
    assert!(b.ran().is_empty());
}

#[test]
fn the_wheel_steps_workspaces_and_volume() {
    let mut b = bar(1280, 1.0, "A");
    let volume = |percent| Command::Volume {
        target: Target::Sink("speaker".into()),
        percent,
    };
    b.wheel(&Chip::Volume, 1.0, true);
    b.wheel(&Chip::Volume, -1.0, true);
    b.wheel(&Chip::Workspace(1), 1.0, true);
    b.wheel(&Chip::Tray(":1.9".into()), -1.0, true);
    assert_eq!(
        b.ran(),
        [
            volume(76),
            volume(72),
            Command::WorkspaceStep { by: -1 },
            Command::TrayScroll {
                address: ":1.9".into(),
                delta: -1
            }
        ]
    );
    b.wheel(&Chip::Volume, LINE_PX * 0.6, false);
    assert!(b.ran().is_empty());
    b.wheel(&Chip::Volume, LINE_PX * 0.6, false);
    assert_eq!(b.ran(), [volume(76)]);
    let mut loud = state();
    if let Reading::Ready(a) = &mut loud.audio {
        a.sinks[0].percent = 149;
    }
    assert_eq!(
        scrolled(&Chip::Volume, 3, &loud, &BarSettings::default()),
        Some(Effect::Run(volume(150)))
    );
}

fn chip_kinds() -> BTreeSet<String> {
    let source = include_str!("../src/strip.rs");
    let (_, body) = source.split_once("pub enum Chip {\n").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    body.lines()
        .map(|l| l.trim().split(['(', ',']).next().unwrap().to_string())
        .collect()
}

#[test]
fn hovering_no_bead_changes_the_size_place_or_words_of_any_bead() {
    for scale in [1.0, 1.25] {
        let mut b = bar(1440, scale, "A");
        let chips = b.strip.chips().to_vec();
        let on_the_bar: BTreeSet<String> = chips
            .iter()
            .map(|c| format!("{c:?}").split('(').next().unwrap().to_string())
            .collect();
        assert_eq!(on_the_bar, chip_kinds());
        let look = |b: &mut Bar| {
            let rects: Vec<_> = chips.iter().map(|c| b.strip.rect(c)).collect();
            (rects, b.texts())
        };
        let still = look(&mut b);
        for chip in &chips {
            b.point(chip);
            assert_eq!(look(&mut b), still, "hovering {chip:?} at {scale}");
        }
    }
}

#[test]
fn clicking_the_battery_opens_a_panel_with_its_state_and_time_left() {
    let mut b = bar(1280, 1.0, "A");
    b.click(&Chip::Battery, Button::Left);
    let asked = b.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, Kind::Battery);
    let mut p = panel(Kind::Battery, 1.0);
    let (w, h) = p.size;
    let texts: Vec<String> = p
        .popup
        .paint(w as f32, h as f32, false)
        .items
        .into_iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t.text.to_string()),
            _ => None,
        })
        .collect();
    for want in ["Battery 21%", "On battery", "1h 1m left"] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
}

#[test]
fn readings_that_fail_say_so_and_missing_hardware_is_left_out() {
    let mut b = bar(1280, 1.0, "A");
    b.hub.update(|s| {
        s.battery = Reading::Ready(None);
        s.audio = Reading::Failed("no socket".into());
        s.tray = Reading::Ready(Vec::new());
    });
    b.settle();
    assert!(!b.strip.chips().contains(&Chip::Battery));
    assert!(b.texts().iter().any(|t| t == "no sound"));
}

#[test]
fn the_bar_wakes_once_a_second_only_when_seconds_are_shown() {
    assert!(clock_wait_ms("%H:%M:%S", &now()) <= 1000);
    assert_eq!(clock_wait_ms("%H:%M", &now()), 21_000);
}

struct Panel {
    hub: std::sync::Arc<Hub>,
    popup: Popup,
    meas: TextEngine,
    ran: Receiver<Command>,
    size: (u32, u32),
    scale: f32,
}

fn panel(kind: Kind, scale: f32) -> Panel {
    let settings = BarSettings::default();
    let hub = Hub::new(state());
    let look = glass_shell::theme::pointer_look("").unwrap();
    let (send, ran) = channel();
    let shown = bar::panel::lines(
        &kind,
        &hub.snapshot(),
        &settings,
        now().date(),
        View::default(),
    );
    let width = match kind {
        Kind::Power => settings.menu_width,
        _ => settings.panel_width,
    };
    let size = match kind {
        Kind::Quick => {
            let mut whole = settings.clone();
            whole.quick_zoom = 100;
            size_of(&look, &kind, &shown, &whole)
        }
        _ => (width, height_of(&look, &shown)),
    };
    let mut popup = Popup::new(
        look,
        kind,
        hub.clone(),
        Runner::to(send),
        settings,
        now().date(),
    );
    popup.resized(
        (size.0 as f32 * scale).round() as u32,
        (size.1 as f32 * scale).round() as u32,
        f64::from(scale),
    );
    let mut panel = Panel {
        hub,
        popup,
        meas: TextEngine::new(false),
        ran,
        size,
        scale,
    };
    panel.settle();
    panel
}

impl Panel {
    fn settle(&mut self) {
        for _ in 0..30 {
            self.popup.step(&mut self.meas, 1.0 / 60.0);
        }
    }

    fn click_at(&mut self, x: f32, y: f32) {
        self.popup.input(Event::PointerMoved(Point {
            x: x * self.scale,
            y: y * self.scale,
        }));
        self.settle();
        for down in [true, false] {
            self.popup.input(Event::PointerButton {
                button: Button::Left,
                down,
            });
            self.popup.step(&mut self.meas, 1.0 / 60.0);
        }
        self.settle();
    }

    fn click(&mut self, id: glasswork::widgets::Id) {
        let r = self.popup.rect(id);
        assert!(r.w > 0.0, "{id:?} is not in the panel");
        self.click_at(r.x + r.w / 2.0, r.y + r.h / 2.0);
    }

    fn line(&self, want: impl Fn(&Line) -> bool) -> usize {
        self.popup.shown().iter().position(want).unwrap()
    }

    fn entry(&self, label: &str) -> usize {
        self.line(|l| matches!(l, Line::Entry(e) if e.label == label))
    }

    fn ran(&self) -> Vec<Command> {
        self.ran.try_iter().collect()
    }
}

#[test]
fn the_volume_panel_mutes_and_slides_the_default_sink() {
    for scale in [1.0, 1.25] {
        let mut p = panel(Kind::Volume, scale);
        let level = p.line(|l| matches!(l, Line::Level { .. }));
        p.click(mute_id(level));
        let target = Target::Sink("speaker".into());
        assert_eq!(
            p.ran(),
            [Command::Mute {
                target: target.clone()
            }]
        );
        let slider = p.popup.rect(line_id(level));
        p.click_at(slider.x + slider.w * 0.2, slider.y + slider.h / 2.0);
        let ran = p.ran();
        let Some(Command::Volume { percent, .. }) = ran.last() else {
            panic!("no volume command in {ran:?}");
        };
        assert!(*percent < 74, "{percent}");
    }
}

fn follow(p: &mut Panel, fake: &Fake) {
    for command in p.ran() {
        bar::command::sound(fake, &command, &BarSettings::default()).unwrap();
    }
    let audio = fake.read().unwrap();
    p.hub.update(|s| s.audio = Reading::Ready(audio));
    p.settle();
}

#[test]
fn the_sound_page_picks_devices_and_profiles_and_sets_app_volumes() {
    let device = |name: &str| Device {
        name: name.into(),
        description: name.into(),
        percent: 50,
        muted: false,
    };
    let profile = |name: &str, available| Profile {
        name: name.into(),
        description: name.into(),
        available,
    };
    let audio = Audio {
        sinks: vec![device("speaker"), device("headset")],
        default_sink: "speaker".into(),
        streams: vec![Stream {
            index: 7,
            name: "mpv".into(),
            percent: 100,
            muted: false,
        }],
        cards: vec![Card {
            name: "bt".into(),
            description: "Headphones".into(),
            profiles: vec![
                profile("a2dp", true),
                profile("headset-head-unit", true),
                profile("gone", false),
            ],
            active: "a2dp".into(),
        }],
        ..Audio::default()
    };
    for scale in [1.0, 1.25] {
        let fake = Fake::new(audio.clone());
        let mut p = panel(Kind::Quick, scale);
        p.popup = p.popup.page(2);
        follow(&mut p, &fake);
        let entry =
            |p: &mut Panel, name: &str| p.line(|l| matches!(l, Line::Entry(e) if e.label == name));
        assert!(
            !p.popup
                .shown()
                .iter()
                .any(|l| matches!(l, Line::Entry(e) if e.label == "gone"))
        );
        let headset = entry(&mut p, "headset");
        p.click(line_id(headset));
        follow(&mut p, &fake);
        assert_eq!(fake.read().unwrap().default_sink, "headset");
        let unit = entry(&mut p, "headset-head-unit");
        p.click(line_id(unit));
        follow(&mut p, &fake);
        assert_eq!(fake.read().unwrap().cards[0].active, "headset-head-unit");
        assert!(matches!(&p.popup.shown()[unit], Line::Entry(e) if e.marked));
        let app = p.line(|l| matches!(l, Line::Level { label, .. } if label == "mpv"));
        p.click(mute_id(app));
        follow(&mut p, &fake);
        assert!(fake.read().unwrap().streams[0].muted);
        let track = p.popup.rect(line_id(app));
        p.click_at(track.x + track.w * 0.2, track.y + track.h / 2.0);
        follow(&mut p, &fake);
        let level = fake.read().unwrap().streams[0].percent;
        assert!(level < 60, "{level}");
    }
}

#[test]
fn the_loudest_volume_fits_its_column() {
    let look = glass_shell::theme::pointer_look("").unwrap();
    let text = format!("{}%", BarSettings::default().volume_max);
    let m = Metrics::of(&look.theme);
    let (size, weight) = m.text(Role::Body);
    let (width, _) = Measurer::measure(
        &mut TextEngine::new(false),
        &text,
        size,
        weight,
        f32::INFINITY,
    );
    let column = glass_shell::theme::size::VALUE_DP;
    assert!(width <= column, "{text} is {width} wide, column {column}");
}

#[test]
fn the_network_page_joins_disconnects_and_forgets() {
    use bar::quick::{Input, Password};
    use bar::wifi::{Ask, Radio, Spot};
    let spot = |ssid: &str, secured, known, active| Spot {
        ssid: ssid.into(),
        strength: 60,
        secured,
        known,
        active,
        ..Spot::default()
    };
    let mut p = panel(Kind::Quick, 1.25);
    let asks = p.hub.wifi.listen();
    p.hub.update(|s| {
        s.wifi = Reading::Ready(Radio {
            device: true,
            enabled: true,
            hardware_enabled: true,
            networks: vec![
                spot("Home", true, true, true),
                spot("Cafe", false, false, false),
                spot("Flat", true, false, false),
            ],
        })
    });
    p.settle();

    let toggle = p.line(|l| matches!(l, Line::Toggle { .. }));
    p.click(line_id(toggle));
    assert_eq!(asks.try_recv(), Ok(Ask::Enable(false)));

    let cafe = p.entry("Cafe");
    p.click(line_id(cafe));
    assert_eq!(asks.try_recv(), Ok(Ask::Connect("Cafe".into(), None)));

    let flat = p.entry("Flat");
    p.click(line_id(flat));
    p.popup.input(Event::Text("canary-pw".into()));
    p.settle();
    key(&mut p, KeyName::Enter);
    let password = Password(glass_shell::pam::Secret::new("canary-pw".into()));
    let sent = Ask::Connect("Flat".into(), Some(password.clone()));
    assert_eq!(asks.try_recv(), Ok(sent));
    assert_eq!(p.popup.ui().field_text(secret_id()), "");
    assert!(!format!("{:?}", Input::Submitted("Flat".into(), password)).contains("canary"));

    let home = p.entry("Home");
    p.click(line_id(home));
    let disconnect = p.entry("Disconnect");
    p.click(line_id(disconnect));
    assert_eq!(asks.try_recv(), Ok(Ask::Disconnect));
    let forget = p.entry("Forget");
    p.click(line_id(forget));
    assert_eq!(asks.try_recv(), Ok(Ask::Forget("Home".into())));
}

#[test]
fn the_power_page_confirms_before_it_acts_and_slides_brightness() {
    use bar::devices::{Ask, Devices, Screen, Screens, Via};
    for scale in [1.0, 1.25] {
        let mut p = panel(Kind::Quick, scale);
        let asks = p.hub.devices.listen();
        p.hub.update(|s| {
            s.devices = Devices {
                screens: Reading::Ready(Screens {
                    found: vec![Screen {
                        id: "ddc:3".into(),
                        name: "DP-1".into(),
                        percent: 10,
                        via: Via::Ddc,
                    }],
                    skipped: Vec::new(),
                }),
                actions: Reading::Ready(vec![Power::Suspend]),
                ..Devices::default()
            }
        });
        let page = bar::quick::PAGES
            .iter()
            .position(|page| page.name() == "power")
            .unwrap();
        p.popup = p.popup.page(page);
        p.settle();
        let slider = p.line(|l| matches!(l, Line::Slider { .. }));
        let r = p.popup.rect(line_id(slider));
        p.click_at(r.x + r.w * 0.75, r.y + r.h / 2.0);
        assert!(
            matches!(asks.try_iter().last(), Some(Ask::Brightness(id, v)) if id == "ddc:3" && v > 50)
        );
        let suspend = p.entry("Suspend");
        p.click(line_id(suspend));
        assert_eq!(p.ran(), []);
        let confirm = p.entry("Suspend");
        p.click(line_id(confirm));
        assert_eq!(
            p.ran(),
            [Command::Power {
                action: Power::Suspend
            }]
        );
    }
}

#[test]
fn the_demo_page_toggles_slides_chooses_and_takes_a_password() {
    for scale in [1.0, 1.25] {
        let mut p = panel(Kind::Quick, scale);
        let demo = bar::quick::PAGES
            .iter()
            .position(|page| page.name() == "demo")
            .unwrap();
        p.popup = p.popup.page(demo);
        p.settle();
        let toggle = p.line(|l| matches!(l, Line::Toggle { .. }));
        p.click(line_id(toggle));
        assert!(p.hub.snapshot().demo.off);
        assert!(matches!(
            p.popup.shown()[toggle],
            Line::Toggle { on: false, .. }
        ));
        p.click(line_id(toggle));
        assert!(!p.hub.snapshot().demo.off);
        let slider = p.line(|l| matches!(l, Line::Slider { .. }));
        let track = p.popup.rect(line_id(slider));
        p.click_at(track.x + track.w * 0.8, track.y + track.h / 2.0);
        let level = p.hub.snapshot().demo.level.unwrap();
        assert!((70..=90).contains(&level), "{level}");
        let kitchen = p.entry("Kitchen");
        p.click(line_id(kitchen));
        assert_eq!(p.hub.snapshot().demo.chosen, 1);
        p.click(secret_id());
        p.popup.input(Event::Text("hunter2".into()));
        p.settle();
        key(&mut p, KeyName::Enter);
        assert!(p.hub.snapshot().demo.unlocked);
        assert_eq!(p.popup.ui().field_text(secret_id()), "");
        assert_eq!(p.popup.flow(), Run::Continue);
        key(&mut p, KeyName::Escape);
        assert_eq!(p.popup.flow(), Run::Exit);
    }
}

#[test]
fn quick_settings_opens_where_the_config_says() {
    for (at, left) in [
        (QuickPosition::Item, 800),
        (QuickPosition::Left, 0),
        (QuickPosition::Center, 760),
        (QuickPosition::Right, 1520),
    ] {
        assert_eq!(quick_left(at, 1000.0, 400, 1920.0), left, "{at:?}");
    }
    let look = glass_shell::theme::pointer_look("").unwrap();
    let size = |zoom| {
        let settings = BarSettings {
            quick_zoom: zoom,
            ..BarSettings::default()
        };
        size_of(&look, &Kind::Quick, &[], &settings)
    };
    assert_eq!(size(200).0, 2 * size(100).0);
}

#[test]
fn a_tray_menu_runs_enabled_entries_and_closes() {
    let mut p = panel(Kind::Menu(":1.9".into()), 1.0);
    let greyed = p.entry("Greyed");
    p.click(line_id(greyed));
    assert!(p.ran().is_empty());
    assert!(p.popup.flow() == Run::Continue);
    let open = p.entry("Open");
    p.click(line_id(open));
    assert_eq!(
        p.ran(),
        [Command::TrayChoose {
            address: ":1.9".into(),
            id: 7
        }]
    );
    assert!(p.popup.flow() == Run::Exit);
}

#[test]
fn the_network_panel_copies_an_address() {
    let mut p = panel(Kind::Network, 1.25);
    let row = p.entry("wlan0");
    p.click(line_id(row));
    assert_eq!(
        p.ran(),
        [Command::Copy {
            text: "10.100.2.139".into()
        }]
    );
}

fn key(p: &mut Panel, key: KeyName) {
    for down in [true, false] {
        p.popup.input(Event::Key {
            key,
            down,
            mods: Mods::default(),
            repeat: false,
        });
    }
    p.settle();
}

#[test]
fn the_todo_panel_adds_ticks_removes_and_clears() {
    let mut p = panel(Kind::Todo, 1.0);
    for c in "eggs".chars() {
        p.popup.input(Event::Text(c.to_string()));
    }
    p.settle();
    key(&mut p, KeyName::Enter);
    key(&mut p, KeyName::Enter);
    assert_eq!(
        p.ran(),
        [Command::TodoAdd {
            text: "eggs".into()
        }]
    );
    let bread = p.line(|l| matches!(l, Line::Task { at: 1, .. }));
    p.click(line_id(bread));
    p.click(mute_id(bread));
    let clear = p.entry("Clear done");
    p.click(line_id(clear));
    assert_eq!(
        p.ran(),
        [
            Command::TodoToggle { at: 1 },
            Command::TodoRemove { at: 1 },
            Command::TodoClear
        ]
    );
    assert_eq!(p.popup.flow(), Run::Continue);
    let secret = Command::TodoAdd {
        text: "canary".into(),
    };
    assert!(!secret.summary().contains("canary"));
}

#[test]
fn a_power_action_runs_only_after_it_is_confirmed() {
    for action in Power::ALL {
        let mut p = panel(Kind::Power, 1.0);
        let row = p.entry(action.label());
        p.click(line_id(row));
        assert_eq!(p.ran(), [], "{action:?}");
        let cancel = p.entry("Cancel");
        p.click(line_id(cancel));
        assert_eq!(p.ran(), [], "{action:?}");
        let row = p.entry(action.label());
        p.click(line_id(row));
        let confirm = p.entry(action.label());
        p.click(line_id(confirm));
        assert_eq!(p.ran(), [Command::Power { action }]);
        assert_eq!(p.popup.flow(), Run::Exit);
    }
}

#[test]
fn the_network_panel_graphs_traffic_and_shows_bridges_on_request() {
    let mut p = panel(Kind::Network, 1.0);
    p.hub.update(|s| {
        let Reading::Ready(net) = &mut s.network else {
            return;
        };
        let mut bridge = net.interfaces[0].clone();
        bridge.name = "docker0".into();
        bridge.kind = NetKind::Virtual;
        net.interfaces.push(bridge);
    });
    p.popup.resized(340, 600, 1.0);
    p.settle();
    let graphs = p
        .popup
        .shown()
        .iter()
        .filter(|l| matches!(l, Line::Graph { .. }))
        .count();
    assert_eq!(graphs, 2);
    let bridges = |p: &Panel| {
        p.popup
            .shown()
            .iter()
            .any(|l| matches!(l, Line::Entry(e) if e.label == "docker0"))
    };
    assert!(!bridges(&p));
    let show = p.entry("Show 1 bridges and containers");
    p.click(line_id(show));
    assert!(bridges(&p));
    assert_eq!(p.ran(), []);
}

#[test]
fn the_system_notification_and_fan_controls_run_their_commands() {
    let mut p = panel(Kind::System, 1.0);
    let segments = p.line(|l| matches!(l, Line::Segments { .. }));
    let Line::Segments { options, .. } = &p.popup.shown()[segments] else {
        unreachable!()
    };
    let cool = options
        .iter()
        .position(|(label, _)| label == "cool")
        .unwrap();
    p.click(tile_id(segments, cool));
    assert_eq!(
        p.ran(),
        [Command::FanProfile {
            profile: "cool".into()
        }]
    );
    let mut p = panel(Kind::Notifications, 1.0);
    for label in ["Pause", "mail: Hello", "Clear"] {
        let row = p.entry(label);
        p.click(line_id(row));
    }
    assert_eq!(
        p.ran(),
        [
            Command::NotesPause { paused: true },
            Command::NotesForget { id: 4 },
            Command::NotesClear
        ]
    );
    let mut b = bar(1280, 1.0, "A");
    b.wheel(&Chip::Fans, 1.0, true);
    b.click(&Chip::Notifications, Button::Middle);
    assert_eq!(b.ran.try_iter().count(), 2);
}

#[test]
fn every_panel_opens_from_the_bar_when_asked_from_outside() {
    let mut b = bar(1280, 1.0, "A");
    for name in PanelName::value_variants() {
        if matches!(name, PanelName::Menu) {
            continue;
        }
        let kind = name.kind(None).unwrap();
        b.hub.update(|s| s.asked = Some(kind.clone()));
        b.settle();
        let opened = b.opened.borrow().last().cloned().flatten();
        assert_eq!(opened.map(|r| r.kind), Some(kind));
        assert_eq!(b.hub.snapshot().asked, None);
    }
}

#[test]
fn a_lit_item_is_highlighted_on_every_output_until_it_goes_dark() {
    for output in ["A", "B"] {
        let mut b = bar(1280, 1.0, output);
        assert!(!b.strip.current().contains(&Chip::Volume));
        b.hub.update(|s| {
            s.lit = Some(Lit {
                kind: Kind::Volume,
                serial: 1,
            })
        });
        b.settle();
        assert!(b.strip.current().contains(&Chip::Volume), "{output}");
        b.hub.update(|s| s.lit = None);
        b.settle();
        assert!(!b.strip.current().contains(&Chip::Volume), "{output}");
    }
}

fn click_outside(app: &mut dyn WindowApp, x: f32, y: f32) {
    app.input(Event::PointerMoved(Point { x, y }));
    for down in [true, false] {
        app.input(Event::PointerButton {
            button: Button::Left,
            down,
        });
    }
}

fn kinds() -> Vec<Kind> {
    PanelName::value_variants()
        .iter()
        .map(|name| name.kind(Some(":1.9".into())).unwrap())
        .collect()
}

#[test]
fn a_row_is_hovered_over_its_text_its_icons_and_its_empty_space() {
    let mut wrong = Vec::new();
    for (kind, scale) in kinds()
        .into_iter()
        .flat_map(|k| [(k.clone(), 1.0), (k, 1.25)])
    {
        let mut p = panel(kind.clone(), scale);
        for (row, at) in probe::probes(&p.popup.ui().tree.nodes) {
            p.popup.input(Event::PointerMoved(Point {
                x: at.x * scale,
                y: at.y * scale,
            }));
            p.settle();
            let got = p.popup.ui().hovered();
            if got != row {
                wrong.push(format!("{kind:?} {scale} {at:?}: {got:?} not {row:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_chip_is_hovered_over_its_text_its_icon_and_its_empty_space() {
    for scale in [1.0, 1.25] {
        let mut b = bar(1280, scale, "A");
        let mut wrong = Vec::new();
        for chip in b.strip.chips().to_vec() {
            let nodes = b.strip.ui().tree.nodes.clone();
            let row = nodes.iter().position(|n| n.id == chip.id()).unwrap();
            let r = nodes[row].rect;
            let mut points = vec![(r.x + 1.0, r.y + r.h / 2.0)];
            points.extend(
                nodes
                    .iter()
                    .filter(|n| n.parent as usize == row && n.rect.w > 0.0 && n.rect.h > 0.0)
                    .map(|n| (n.rect.x + n.rect.w / 2.0, n.rect.y + n.rect.h / 2.0)),
            );
            for (x, y) in points {
                b.strip.input(Event::PointerMoved(Point {
                    x: x * scale,
                    y: y * scale,
                }));
                b.settle();
                if b.strip.ui().hovered() != chip.id() {
                    wrong.push(format!("{chip:?} {scale} at {x},{y}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[test]
fn every_panel_and_tray_menu_closes_on_a_click_outside() {
    for kind in kinds() {
        let mut p = panel(kind.clone(), 1.0);
        assert_eq!(p.popup.flow(), Run::Continue, "{kind:?}");
        let (w, h) = p.size;
        let theme = glass_shell::theme::theme("").unwrap();
        let bleed = glass_shell::theme::bleed(&theme);
        let placed = Placed::new(p.popup, Place::Inset(bleed), &theme);
        let mut wrapped = Dismissable::new(placed, Closer::default());
        let (left, right) = (bleed.left as u32, bleed.right as u32);
        wrapped.resized(w + left + right, h + (bleed.top + bleed.bottom) as u32, 1.0);
        click_outside(&mut wrapped, 2.0, 5.0);
        wrapped.placed.app.step(&mut p.meas, 1.0 / 60.0);
        assert_eq!(wrapped.flow(), Run::Exit, "{kind:?}");
    }
}

#[test]
fn a_panel_shows_no_focus_ring_until_a_key_is_pressed() {
    let ringed = |p: &mut Panel| {
        p.settle();
        let (w, h) = (p.size.0 as f32, p.size.1 as f32);
        p.popup
            .paint(w, h, false)
            .items
            .iter()
            .filter(|i| matches!(i, Item::Quad(q, _) if q.misc[1] >= 2.0 && q.misc[2] > 0.0))
            .count()
    };
    let mut p = panel(Kind::Menu(":1.9".into()), 1.0);
    let keyboard = ringed(&mut p);
    let mut p = panel(Kind::Menu(":1.9".into()), 1.0);
    p.popup = p.popup.pointer_first();
    let opened = ringed(&mut p);
    assert!(opened < keyboard, "{opened} {keyboard}");
    for down in [true, false] {
        p.popup.input(Event::Key {
            key: KeyName::Down,
            down,
            mods: Mods::default(),
            repeat: false,
        });
    }
    assert!(ringed(&mut p) > opened);
}

#[test]
fn a_submenu_entry_is_drawn_to_the_right_of_its_parent() {
    let mut p = panel(Kind::Menu(":1.9".into()), 1.0);
    let hub = p.hub.clone();
    let mut tray = hub.snapshot().tray.ready().unwrap().clone();
    let mut child = tray[0].menu[0].clone();
    child.id = 99;
    child.label = "Nested".into();
    child.depth = 1;
    tray[0].menu.insert(1, child);
    hub.update(|s| s.tray = Reading::Ready(tray));
    p.settle();
    let (w, h) = (p.size.0 as f32, p.size.1 as f32);
    let painter = p.popup.paint(w, h, false);
    let ink_left = |want: &str, meas: &mut TextEngine| {
        painter
            .items
            .iter()
            .find_map(|i| match i {
                Item::Text(t) if t.text.ends_with(want) => {
                    let whole = meas.measure_text(&t.text, &t.style).width;
                    Some(t.x + whole - meas.measure_text(want, &t.style).width)
                }
                _ => None,
            })
            .unwrap()
    };
    let parent = ink_left("Open", &mut p.meas);
    let nested = ink_left("Nested", &mut p.meas);
    assert!(nested >= parent + 8.0, "{nested} {parent}");
}

#[test]
fn the_calendar_turns_months_and_escape_closes_it() {
    let mut p = panel(Kind::Calendar, 1.0);
    let month = |p: &Panel| p.popup.shown()[0].clone();
    p.click(next_id());
    assert_eq!(month(&p), Line::Month("January 2028".into()));
    p.click(today_id());
    assert_eq!(month(&p), Line::Month("December 2027".into()));
    for down in [true, false] {
        p.popup.input(Event::Key {
            key: KeyName::Escape,
            down,
            mods: Mods::default(),
            repeat: false,
        });
    }
    p.settle();
    assert!(p.popup.flow() == Run::Exit);
}

#[test]
fn every_panel_is_rounded_only_on_a_translucent_surface() {
    for kind in kinds() {
        for translucent in [false, true] {
            let mut p = panel(kind.clone(), 1.25);
            let (w, h) = (p.size.0 as f32 * 1.25, p.size.1 as f32 * 1.25);
            let painter = p.popup.paint(w.round(), h.round(), translucent);
            let drawn = outlines(&painter, &p.popup.ui().look.theme);
            assert!(drawn.is_empty(), "{kind:?} {drawn:?}");
            let radii = surface_radii(&painter);
            assert!(!radii.is_empty(), "{kind:?} {radii:?}");
            assert!(
                radii.iter().all(|r| (*r > 0.0) == translucent),
                "{kind:?} {radii:?}"
            );
        }
    }
}

#[test]
fn every_panel_fits_its_surface_without_cut_text() {
    for kind in kinds() {
        for scale in [1.0, 1.25] {
            let mut p = panel(kind.clone(), scale);
            let (w, h) = (
                (p.size.0 as f32 * scale).round(),
                (p.size.1 as f32 * scale).round(),
            );
            let painter = p.popup.paint(w, h, false);
            let screen = Screen::new(&painter, p.popup.ui().scale)
                .base(p.popup.ui().look.theme.ink)
                .controls(p.popup.ui().controls());
            let report = audit(&mut p.meas, &painter, &screen);
            let left = report.remaining();
            assert!(left.is_empty(), "{kind:?} at {scale}: {left:#?}");
        }
    }
}
