use std::cell::RefCell;
use std::rc::Rc;

use glass_shell::theme::{outlines, surface_radii};
use glasswork::check::{FindingKind, Screen, audit};
use glasswork::core::input::{Event, KeyName, Mods};
use glasswork::layer_run::{Flow, WindowApp};
use glasswork::render::{Item, TextEngine, TextMeasurer};
use glasswork::ui::icons::{Icon, icon_fit};
use glasswork::{Painter, Rect};
use launcher::matching::Searchable;
use launcher::menu::{Choice, Menu, Outcome, Row, Words, surface_size};

struct Rig {
    menu: Menu,
    meas: TextEngine,
    taken: Rc<RefCell<Vec<Choice>>>,
    px: (f32, f32),
}

const NAMES: [&str; 12] = [
    "Alacritty",
    "Audacity",
    "Calculator",
    "Chromium",
    "Files",
    "Firefox",
    "GIMP",
    "Image Viewer",
    "KiCad",
    "Steam",
    "Thunderbird",
    "Zed",
];

#[path = "../../shell/tests/common/probe.rs"]
mod probe;

fn words() -> Words {
    Words {
        heading: "Applications".into(),
        prompt: "Search apps".into(),
        empty: "No apps match".into(),
        run: None,
    }
}

fn rig(names: &[&str], rows: u32, width: u32, scale: f32, fail: Option<&'static str>) -> Rig {
    let look = glass_shell::theme::look("").unwrap();
    let (w, h) = surface_size(&look, width, rows, &words());
    let items: Rc<[Row]> = names
        .iter()
        .map(|n| Row {
            lead: n.split_once('\t').map_or("", |p| p.0).into(),
            title: n.split_once('\t').map_or(*n, |p| p.1).into(),
            detail: "Application".into(),
            search: Searchable::line(n),
            pin: None,
            icon: None,
        })
        .collect();
    let taken = Rc::new(RefCell::new(Vec::new()));
    let seen = taken.clone();
    let mut menu = Menu::new(
        look,
        items,
        words(),
        Box::new(move |c| {
            seen.borrow_mut().push(c.clone());
            fail.map_or(Ok(()), |f| Err(f.to_string()))
        }),
    );
    let px = ((w as f32 * scale).round(), (h as f32 * scale).round());
    menu.resized(px.0 as u32, px.1 as u32, f64::from(scale));
    let mut rig = Rig {
        menu,
        meas: TextEngine::new(false),
        taken,
        px,
    };
    rig.settle();
    rig
}

impl Rig {
    fn settle(&mut self) {
        for _ in 0..60 {
            self.menu.step(&mut self.meas, 1.0 / 60.0);
        }
    }

    fn point(&mut self, x: f32, y: f32) {
        self.menu
            .input(Event::PointerMoved(glasswork::core::input::Point { x, y }));
        self.settle();
    }

    fn key_with(&mut self, key: KeyName, mods: Mods) {
        for down in [true, false] {
            self.menu.input(Event::Key {
                key,
                down,
                mods,
                repeat: false,
            });
        }
    }

    fn key(&mut self, key: KeyName) {
        self.key_with(key, Mods::default());
    }

    fn typed(&mut self, text: &str) {
        self.menu.input(Event::Text(text.into()));
    }

    fn taken(&self) -> Vec<Choice> {
        self.taken.borrow().clone()
    }
}

#[test]
fn typing_filters_and_enter_in_the_same_batch_takes_the_new_match() {
    let mut r = rig(&NAMES, 8, 560, 1.0, None);
    r.typed("f");
    r.typed("ire");
    r.key(KeyName::Enter);
    r.settle();
    assert_eq!(r.menu.query(), "fire");
    assert_eq!(r.taken(), [Choice::Item(5)]);
    assert_eq!(r.menu.flow(), Flow::Exit);
}

#[test]
fn arrows_move_the_pick_while_the_field_keeps_the_typing() {
    let mut r = rig(&NAMES, 8, 560, 1.0, None);
    for _ in 0..3 {
        r.key(KeyName::Down);
    }
    r.key(KeyName::Up);
    r.settle();
    assert_eq!(r.menu.selected(), Some(2));
    r.typed("z");
    r.settle();
    assert_eq!(r.menu.query(), "z");
    assert_eq!(r.menu.selected(), Some(11));
}

#[test]
fn the_pick_stays_on_screen_down_a_long_list_and_stops_at_the_end() {
    let mut r = rig(&NAMES, 4, 560, 1.0, None);
    let view = r.px.1;
    for at in 1..20 {
        r.key(KeyName::Down);
        r.settle();
        let item = r.menu.selected().unwrap();
        assert_eq!(item, at.min(11));
        let row = r.menu.row_rect(item);
        assert!(row.y >= 0.0 && row.bottom() <= view + 0.5, "{at}: {row:?}");
    }
}

#[test]
fn pinned_apps_sit_in_their_own_column_and_are_not_listed_twice() {
    let mut r = pinned_rig(1.0);
    assert_eq!(r.menu.shown(), [2, 0, 1, 3]);
    assert!(r.menu.pin_rect(2).right() < r.menu.row_rect(0).x);
    assert_eq!(r.menu.row_rect(2).w, 0.0);
    let theme = r.menu.ui().look.theme;
    let p = r.menu.paint(r.px.0, r.px.1, true);
    assert!(outlines(&p, &theme).is_empty());
}

fn pinned_rig(scale: f32) -> Rig {
    let look = glass_shell::theme::look("").unwrap();
    let (w, h) = surface_size(&look, 580, 4, &words());
    let items: Rc<[Row]> = ["alpha", "beta", "gamma", "delta"]
        .iter()
        .map(|n| Row {
            lead: String::new(),
            title: n.to_string(),
            detail: String::new(),
            search: Searchable::line(n),
            pin: (*n == "gamma").then_some(0),
            icon: None,
        })
        .collect();
    let mut menu = Menu::new(look, items, words(), Box::new(|_| Ok(())));
    let px = ((w as f32 * scale).round(), (h as f32 * scale).round());
    menu.resized(px.0 as u32, px.1 as u32, f64::from(scale));
    let mut rig = Rig {
        menu,
        meas: TextEngine::new(false),
        taken: Rc::new(RefCell::new(Vec::new())),
        px,
    };
    rig.settle();
    rig
}

#[test]
fn the_menu_closes_on_a_click_outside() {
    use glass_shell::popup::{Place, Placed};
    use glasswork::core::input::{Button, Event, Point};
    let r = rig(&["one"], 4, 400, 1.0, None);
    let (w, h) = r.px;
    let theme = glass_shell::theme::theme("").unwrap();
    let bleed = glass_shell::theme::bleed(&theme);
    let placed = Placed::new(r.menu, Place::Inset(bleed), &theme);
    let mut wrapped = glass_shell::popup::Dismissable::new(placed, Default::default());
    let (left, right) = (bleed.left as u32, bleed.right as u32);
    wrapped.resized(w as u32 + left + right, h as u32 + bleed.bottom as u32, 1.0);
    wrapped.input(Event::PointerMoved(Point {
        x: left as f32 + w + 2.0,
        y: h - 2.0,
    }));
    wrapped.input(Event::PointerButton {
        button: Button::Left,
        down: true,
    });
    let mut r = Rig {
        menu: wrapped.placed.app,
        ..r
    };
    r.settle();
    assert_eq!(r.menu.flow(), glasswork::layer_run::Flow::Exit);
}

#[test]
fn escape_cancels_without_taking_anything() {
    let mut r = rig(&NAMES, 8, 560, 1.0, None);
    r.typed("fi");
    r.key(KeyName::Escape);
    r.settle();
    assert_eq!(r.menu.outcome(), Some(&Outcome::Cancelled));
    assert!(r.taken().is_empty());
}

#[test]
fn text_with_no_match_or_a_held_shift_is_taken_as_typed() {
    let mut r = rig(&NAMES, 8, 560, 1.0, None);
    r.typed("qqq");
    r.key(KeyName::Enter);
    r.settle();
    assert_eq!(r.taken(), [Choice::Typed("qqq".into())]);
    let mut r = rig(&NAMES, 8, 560, 1.0, None);
    r.typed("fi");
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    r.key_with(KeyName::Enter, shift);
    r.settle();
    assert_eq!(r.taken(), [Choice::Typed("fi".into())]);
}

#[test]
fn a_click_takes_the_row_under_it() {
    let mut r = rig(&NAMES, 8, 560, 1.25, None);
    let row = r.menu.row_rect(3);
    let at = glasswork::core::input::Point {
        x: (row.x + row.w * 0.5) * 1.25,
        y: (row.y + row.h * 0.5) * 1.25,
    };
    r.menu.input(Event::PointerMoved(at));
    for down in [true, false] {
        r.menu.input(Event::PointerButton {
            button: glasswork::core::input::Button::Left,
            down,
        });
    }
    r.settle();
    assert_eq!(r.taken(), [Choice::Item(3)]);
}

#[test]
fn a_row_is_hovered_over_its_text_its_icon_and_its_empty_space() {
    for (scale, pinned) in [(1.0, false), (1.25, false), (1.0, true), (1.25, true)] {
        let mut r = match pinned {
            true => pinned_rig(scale),
            false => rig(&NAMES, 8, 560, scale, None),
        };
        for (row, at) in probe::probes(&r.menu.ui().tree.nodes) {
            r.point(at.x * scale, at.y * scale);
            assert_eq!(r.menu.ui().hovered(), row, "{at:?} {scale} {pinned}");
        }
    }
}

#[test]
fn a_column_does_not_light_up_behind_its_heading() {
    for scale in [1.0, 1.25] {
        let mut r = pinned_rig(scale);
        let well = r
            .menu
            .ui()
            .tree
            .nodes
            .iter()
            .find(|n| n.surface.is_some() && !n.focusable() && n.rect.h > 100.0)
            .expect("a column")
            .rect;
        r.point(-5.0, -5.0);
        let away = format!("{:?}", r.menu.paint(r.px.0, r.px.1, false).items);
        r.point((well.x + 4.0) * scale, (well.y + 4.0) * scale);
        let over = format!("{:?}", r.menu.paint(r.px.0, r.px.1, false).items);
        assert_eq!(away, over);
    }
}

#[test]
fn a_failed_start_stays_open_and_says_why() {
    let mut r = rig(&NAMES, 8, 560, 1.0, Some("could not start x"));
    r.key(KeyName::Enter);
    r.settle();
    assert_eq!(r.menu.outcome(), None);
    assert_eq!(r.menu.error(), Some("could not start x"));
    let p = r.menu.paint(r.px.0, r.px.1, false);
    assert!(p.text_runs().iter().any(|t| t == "could not start x"));
    r.typed("a");
    r.settle();
    assert_eq!(r.menu.error(), None);
}

const LONG: &str = "102\thttps://example.org/a/very/long/link/that/keeps/going/and/going/until/it/has/to/be/cut/off/at/the/edge";

#[test]
fn a_long_line_stays_on_one_row_and_is_cut_with_an_ellipsis() {
    for scale in [1.0, 1.25] {
        let mut r = rig(&[LONG, "next"], 8, 560, scale, None);
        let p = r.menu.paint(r.px.0, r.px.1, false);
        let row = r.menu.row_rect(0);
        let item = p
            .items
            .iter()
            .find_map(|i| match i {
                Item::Text(t) if t.text.starts_with("https") => Some(t),
                _ => None,
            })
            .unwrap();
        let ink = item.measured_rect(&r.meas.measure_text(&item.text, &item.style));
        assert!(
            ink.y >= row.y * scale - 0.5 && ink.bottom() <= row.bottom() * scale + 0.5,
            "{ink:?} leaves {row:?} at {scale}"
        );
    }
}

#[test]
fn a_scrolled_list_rests_on_whole_rows() {
    let names: Vec<String> = (0..40).map(|i| format!("row {i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for rows in 1..=12 {
        let mut r = rig(&names, rows, 560, 1.0, None);
        let top = r.menu.row_rect(0).y;
        let pitch = r.menu.row_rect(0).h;
        for _ in 0..25 {
            r.key(KeyName::Down);
            r.settle();
            let row = r.menu.row_rect(r.menu.selected().unwrap());
            let steps = (row.y - top) / pitch;
            assert!((steps - steps.round()).abs() < 0.02, "{rows} rows: {steps}");
        }
    }
}

#[test]
fn a_surface_cut_short_by_the_screen_still_rests_on_whole_rows() {
    let names: Vec<String> = (0..60).map(|i| format!("row {i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for height in [200, 431, 704] {
        let mut r = rig(&names, 40, 560, 1.0, None);
        r.menu.resized(560, height, 1.0);
        r.settle();
        let first = r.menu.row_rect(0);
        for at in 1..30 {
            r.key(KeyName::Down);
            r.settle();
            let row = r.menu.row_rect(at);
            let steps = (row.y - first.y) / first.h;
            assert!((steps - steps.round()).abs() < 0.02, "{height}: {steps}");
            assert!(row.bottom() <= height as f32 + 0.5, "{height}: {row:?}");
        }
    }
}

#[test]
fn the_menu_is_rounded_only_on_a_translucent_surface() {
    for scale in [1.0, 1.25] {
        for translucent in [false, true] {
            let mut r = rig(&NAMES, 8, 560, scale, None);
            let p = r.menu.paint(r.px.0, r.px.1, translucent);
            assert!(outlines(&p, &r.menu.ui().look.theme).is_empty());
            let radii = surface_radii(&p);
            assert!(!radii.is_empty(), "{radii:?}");
            assert!(radii.iter().all(|r| (*r > 0.0) == translucent), "{radii:?}");
        }
    }
}

#[test]
fn the_screen_audits_clean_at_desktop_scales_and_narrow() {
    for (width, scale) in [(560, 1.0), (560, 1.25), (374, 1.0), (374, 1.25), (560, 2.0)] {
        for query in ["", "fi", "qqq"] {
            let mut names = NAMES.to_vec();
            names.insert(1, LONG);
            let mut r = rig(&names, 8, width, scale, None);
            if !query.is_empty() {
                r.typed(query);
                r.settle();
            }
            let p = r.menu.paint(r.px.0, r.px.1, false);
            let screen = Screen::new(&p, r.menu.ui().scale)
                .base(r.menu.ui().look.theme.ink)
                .controls(r.menu.ui().controls());
            let report = audit(&mut r.meas, &p, &screen).allow(
                FindingKind::Truncated,
                LONG.split_once('\t').unwrap().1,
                "a line longer than the menu is cut with an ellipsis",
            );
            let left = report.remaining();
            assert!(left.is_empty(), "{width} at {scale} {query:?}: {left:#?}");
        }
    }
}

fn runner() -> Rig {
    let mut r = rig(&NAMES, 8, 320, 1.0, None);
    let look = glass_shell::theme::look("").unwrap();
    let words = Words {
        run: Some("Run a command".into()),
        ..words()
    };
    let (w, h) = surface_size(&look, 320, 8, &words);
    let rows: Rc<[Row]> = NAMES
        .iter()
        .map(|n| Row {
            lead: String::new(),
            title: n.to_string(),
            detail: String::new(),
            search: Searchable::line(n),
            pin: None,
            icon: Some("canary-icon".into()),
        })
        .collect();
    let seen = r.taken.clone();
    r.menu = Menu::new(
        look,
        rows,
        words,
        Box::new(move |c| {
            seen.borrow_mut().push(c.clone());
            Ok(())
        }),
    );
    r.px = (w as f32, h as f32);
    r.menu.resized(w, h, 1.0);
    r.settle();
    r
}

#[test]
fn shift_enter_runs_the_typed_command_and_enter_picks_the_app() {
    let mut r = runner();
    r.typed("fire");
    r.key_with(
        KeyName::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    r.settle();
    assert_eq!(r.taken(), vec![Choice::Command("fire".into())]);
    let mut r = runner();
    r.typed("fire");
    r.key(KeyName::Enter);
    r.settle();
    assert_eq!(r.taken(), vec![Choice::Item(5)]);
}

#[test]
fn the_run_row_and_the_app_icons_are_laid_out_inside_the_surface() {
    let r = runner();
    let run = r.menu.run_rect();
    assert!(run.h > 0.0 && run.bottom() <= r.px.1, "{run:?}");
    let icon = r.menu.icon_rect(0);
    assert!(
        icon.w > 0.0 && icon.right() < r.menu.row_rect(0).right(),
        "{icon:?}"
    );
    assert!(r.menu.row_rect(7).bottom() <= run.y);
}

#[test]
fn icons_of_rows_scrolled_out_of_the_list_are_not_painted() {
    let mut r = runner();
    for steps in [0, NAMES.len() - 1] {
        for _ in 0..steps {
            r.key(KeyName::Down);
            r.settle();
        }
        let list = r.menu.list_rect();
        let theme = r.menu.ui().look.theme;
        let inks: Vec<[f32; 4]> = [theme.paper, theme.on_accent]
            .into_iter()
            .flat_map(|ink| {
                let mut one = Painter::new(16.0, 16.0);
                let area = Rect::new(0.0, 0.0, 16.0, 16.0);
                icon_fit(&mut one, area, Icon::Grid, ink.alpha(0.5));
                one.items.into_iter().filter_map(|i| match i {
                    Item::Quad(q, _) => Some(q.c0),
                    _ => None,
                })
            })
            .collect();
        let p = r.menu.paint(r.px.0, r.px.1, false);
        let mut drawn = 0;
        for item in &p.items {
            let Item::Quad(q, _) = item else { continue };
            if !inks.contains(&q.c0) {
                continue;
            }
            let [_, y, _, h] = q.rect;
            let top = y.max(q.clip[1]);
            let bottom = (y + h).min(q.clip[1] + q.clip[3]);
            if bottom <= top {
                continue;
            }
            drawn += 1;
            assert!(
                top >= list.y - 0.5 && bottom <= list.bottom() + 0.5,
                "{steps}: {top}..{bottom} outside {list:?}"
            );
        }
        assert!(drawn > 0);
    }
}

#[test]
fn the_pinned_column_the_run_row_and_the_icon_rows_have_no_outline() {
    let mut r = runner();
    for translucent in [false, true] {
        let p = r.menu.paint(r.px.0, r.px.1, translucent);
        assert!(outlines(&p, &r.menu.ui().look.theme).is_empty());
    }
}

#[test]
fn clicking_the_run_row_runs_the_typed_command() {
    let mut r = runner();
    r.typed("htop");
    r.settle();
    let at = r.menu.run_rect();
    let at = glasswork::core::input::Point {
        x: at.x + at.w * 0.5,
        y: at.y + at.h * 0.5,
    };
    r.menu.input(Event::PointerMoved(at));
    for down in [true, false] {
        r.menu.input(Event::PointerButton {
            button: glasswork::core::input::Button::Left,
            down,
        });
        r.settle();
    }
    assert_eq!(r.taken(), vec![Choice::Command("htop".into())]);
}
