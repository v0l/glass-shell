use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use glass_shell::config::Position;
use glass_shell::theme::{self, EDGE_GAP, outlines, radii_of};
use glasswork::check::{FindingKind, Screen, audit};
use glasswork::core::input::{Button, Event, Point};
use glasswork::layer_run::{Anchor, Flow, Margins, WindowApp};
use glasswork::render::{Item, TextEngine};
use glasswork::{Painter, Rect};
use notifications::center::{Action, Expiry, Note, Reason, Rules, Signal, Urgency};
use notifications::hub::Hub;
use notifications::place::{self, layer};
use notifications::view::{Sizer, View, action_id, card_id, close_id};

fn hub() -> (Arc<Hub>, Receiver<Signal>) {
    let (send, signals) = channel();
    let rules = Rules {
        low: None,
        normal: Some(Duration::from_secs(8)),
        critical: None,
        history: 10,
    };
    (Arc::new(Hub::new(rules, send)), signals)
}

fn note(summary: &str, body: &str, urgency: Urgency, actions: &[(&str, &str)]) -> Note {
    Note {
        app: "Messages".into(),
        summary: summary.into(),
        body: body.into(),
        urgency,
        actions: actions
            .iter()
            .map(|(key, label)| Action {
                key: (*key).into(),
                label: (*label).into(),
            })
            .collect(),
        ..Note::default()
    }
}

struct Rig {
    view: View,
    meas: TextEngine,
    px: (f32, f32),
}

fn rig(hub: &Arc<Hub>, width: u32, scale: f32, limit: Option<u32>) -> Rig {
    rig_at(Position::default(), hub, width, scale, limit)
}

fn rig_at(position: Position, hub: &Arc<Hub>, width: u32, scale: f32, limit: Option<u32>) -> Rig {
    let look = glass_shell::theme::look("").unwrap();
    let sizer = Rc::new(RefCell::new(Sizer::new(look, width, 5, position)));
    let fit = sizer.borrow_mut().fit(&hub.visible(), limit);
    let mut view = View::new(hub.clone(), sizer, limit, fit.height);
    let px = (
        (width as f32 * scale).round(),
        (fit.height as f32 * scale).round(),
    );
    view.resized(px.0 as u32, px.1 as u32, f64::from(scale));
    let mut rig = Rig {
        view,
        meas: TextEngine::new(false),
        px,
    };
    rig.settle();
    rig
}

impl Rig {
    fn settle(&mut self) {
        for _ in 0..30 {
            self.view.step(&mut self.meas, 1.0 / 60.0);
        }
    }

    fn click(&mut self, rect: Rect, button: Button) {
        let at = Point {
            x: rect.x + rect.w / 2.0,
            y: rect.y + rect.h / 2.0,
        };
        self.view.input(Event::PointerMoved(at));
        self.settle();
        for down in [true, false] {
            self.view.input(Event::PointerButton { button, down });
            self.view.step(&mut self.meas, 1.0 / 60.0);
        }
        self.settle();
    }

    fn paint(&mut self) -> Painter {
        self.view.paint(self.px.0, self.px.1, false)
    }
}

#[path = "../../shell/tests/common/probe.rs"]
mod probe;

#[test]
fn a_card_and_its_buttons_are_hovered_over_their_text_and_empty_space() {
    for scale in [1.0, 1.25] {
        let (hub, _signals) = hub();
        hub.notify(
            note(
                "Call",
                "Ringing",
                Urgency::Normal,
                &[("yes", "Answer"), ("no", "Decline")],
            ),
            0,
            Expiry::Default,
        );
        let mut r = rig(&hub, 360, scale, None);
        let probes = probe::probes(&r.view.ui().tree.nodes);
        assert!(probes.len() > 6);
        for (row, at) in probes {
            r.view.input(Event::PointerMoved(Point {
                x: at.x * scale,
                y: at.y * scale,
            }));
            r.settle();
            assert_eq!(r.view.ui().hovered(), row, "{at:?} {scale}");
        }
    }
}

fn closed(id: u32) -> Signal {
    Signal::Closed {
        id,
        reason: Reason::Dismissed,
    }
}

fn drained(signals: &Receiver<Signal>) -> Vec<Signal> {
    signals.try_iter().collect()
}

#[test]
fn a_button_takes_its_action_the_cross_closes_and_a_click_activates() {
    let (hub, signals) = hub();
    let actions = [("default", "Open"), ("reply", "Reply")];
    let ids: Vec<u32> = ["one", "two", "three"]
        .iter()
        .map(|s| {
            hub.notify(
                note(s, "body", Urgency::Normal, &actions),
                0,
                Expiry::Default,
            )
        })
        .collect();

    let mut r = rig(&hub, 380, 1.0, None);
    r.click(r.view.rect(action_id(ids[2], 1)), Button::Left);
    assert_eq!(
        drained(&signals),
        [
            Signal::Invoked {
                id: ids[2],
                action: "reply".into()
            },
            closed(ids[2])
        ]
    );
    assert!(!r.view.stale() && r.view.flow() == Flow::Continue);

    let mut r = rig(&hub, 380, 1.0, None);
    r.click(r.view.rect(close_id(ids[1])), Button::Left);
    assert_eq!(drained(&signals), [closed(ids[1])]);

    let mut r = rig(&hub, 380, 1.0, None);
    r.click(r.view.rect(card_id(ids[0])), Button::Left);
    assert_eq!(
        drained(&signals),
        [
            Signal::Invoked {
                id: ids[0],
                action: "default".into()
            },
            closed(ids[0])
        ]
    );
    assert!(hub.visible().is_empty());
}

#[test]
fn a_height_change_resizes_the_popup_and_an_empty_stack_closes_it() {
    let (hub, _signals) = hub();
    let first = hub.notify(
        note("one", "body", Urgency::Normal, &[]),
        0,
        Expiry::Default,
    );
    let mut r = rig(&hub, 380, 1.0, None);
    let (width, short) = r.view.wanted_size().unwrap();
    assert_eq!((width, short), (380, r.px.1 as u32));

    let second = hub.notify(
        note("two", "body", Urgency::Normal, &[]),
        0,
        Expiry::Default,
    );
    let (_, tall) = r.view.wanted_size().unwrap();
    assert!(tall > short);
    r.settle();
    assert_eq!(r.view.shown().len(), 2);
    assert_eq!(r.view.flow(), Flow::Continue);

    hub.close(second, Reason::Dismissed);
    assert_eq!(r.view.wanted_size(), Some((380, short)));
    assert_eq!(r.view.flow(), Flow::Continue);

    hub.close(first, Reason::Dismissed);
    assert_eq!(r.view.wanted_size(), None);
    assert!(r.view.stale() && r.view.flow() == Flow::Exit);
}

#[test]
fn a_right_click_dismisses_without_taking_the_default_action() {
    let (hub, signals) = hub();
    let n = note("s", "b", Urgency::Normal, &[("default", "Open")]);
    let id = hub.notify(n, 0, Expiry::Default);
    let mut r = rig(&hub, 380, 1.0, None);
    r.click(r.view.rect(card_id(id)), Button::Right);
    assert_eq!(drained(&signals), [closed(id)]);
}

#[test]
fn hovering_holds_the_timers_until_the_pointer_leaves() {
    let (hub, _signals) = hub();
    let id = hub.notify(
        note("s", "b", Urgency::Normal, &[]),
        0,
        Expiry::After(Duration::from_millis(40)),
    );
    let mut r = rig(&hub, 380, 1.0, None);
    r.view
        .input(Event::PointerMoved(Point { x: 10.0, y: 10.0 }));
    r.settle();
    let timers = hub.clone();
    std::thread::spawn(move || timers.run_timers());
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(hub.visible().len(), 1);
    r.view.input(Event::PointerLeft);
    r.settle();
    std::thread::sleep(Duration::from_millis(400));
    assert!(hub.visible().is_empty());
    assert_eq!(hub.history()[0].id, id);
}

fn card_height(body: &str, scale: f32) -> f32 {
    let (hub, _signals) = hub();
    let id = hub.notify(note("s", body, Urgency::Normal, &[]), 0, Expiry::Default);
    let r = rig(&hub, 380, scale, None);
    r.view.rect(card_id(id)).h
}

#[test]
fn a_card_grows_by_a_line_for_each_body_line_it_shows() {
    for scale in [1.0, 1.25] {
        let one = card_height("first line", scale);
        let two = card_height("first line\nsecond line", scale);
        let three = card_height("first line\nsecond line\nthird line", scale);
        assert!(two > one, "{one} {two} at {scale}");
        assert!(
            (three - two - (two - one)).abs() < 0.01,
            "{one} {two} {three} at {scale}"
        );
    }
}

fn long() -> Note {
    note(
        &"A very long summary that cannot possibly fit on one line of a popup ".repeat(3),
        &"and a body that keeps going with more words to say, well past six lines. ".repeat(20),
        Urgency::Critical,
        &[
            ("a", "Mark as read"),
            ("b", "Reply to everyone"),
            ("c", "Remind me tomorrow"),
            ("d", "Open the conversation"),
        ],
    )
}

#[test]
fn the_stack_is_rounded_only_on_a_translucent_surface() {
    for translucent in [false, true] {
        let (hub, _signals) = hub();
        hub.notify(
            note("Disk full", "", Urgency::Critical, &[]),
            0,
            Expiry::Default,
        );
        let mut r = rig(&hub, 380, 1.25, None);
        let p = r.view.paint(r.px.0, r.px.1, translucent);
        let theme = glass_shell::theme::theme("").unwrap();
        assert!(outlines(&p, &theme).is_empty());
        assert!(p.ring_rects().is_empty(), "{:?}", p.ring_rects());
        let card = r.view.rect(card_id(r.view.shown()[0].id));
        let radii = radii_of(&p, card);
        assert!(!radii.is_empty(), "{radii:?}");
        assert!(radii.iter().all(|r| (*r > 0.0) == translucent), "{radii:?}");
    }
}

#[test]
fn every_text_and_control_stays_inside_the_surface() {
    for (width, scale) in [(380, 1.0), (380, 1.25), (380, 2.0), (280, 1.0)] {
        let (hub, _signals) = hub();
        hub.notify(note("Short", "", Urgency::Low, &[]), 0, Expiry::Default);
        hub.notify(long(), 0, Expiry::Default);
        hub.notify(
            note(
                "https://example.org/a/very/long/link/without/any/space/in/it/at/all/to/wrap",
                "ok",
                Urgency::Normal,
                &[],
            ),
            0,
            Expiry::Default,
        );
        let mut r = rig(&hub, width, scale, None);
        assert_eq!(r.view.shown().len(), 3);
        let p = r.paint();
        assert!(p.text_runs().len() >= 10, "{:?}", p.text_runs());
        for e in r.view.shown() {
            let card = r.view.rect(card_id(e.id));
            assert!(card.x >= 0.0 && card.right() <= r.px.0 + 0.5);
            assert!(card.bottom() <= r.px.1 + 0.5);
            for at in 0..e.note.actions.len() {
                let b = r.view.rect(action_id(e.id, at));
                assert!(
                    b.w > 0.0 && b.x >= card.x && b.right() <= card.right() + 0.5,
                    "{width} action {at} {b:?} in {card:?}"
                );
                assert!(b.bottom() <= card.bottom() + 0.5);
            }
        }
        let screen = Screen::new(&p, r.view.ui().scale)
            .base(r.view.ui().look.theme.ink)
            .controls(r.view.ui().controls());
        let report = audit(&mut r.meas, &p, &screen);
        let left: Vec<_> = report
            .remaining()
            .into_iter()
            .filter(|f| {
                let focus = matches!(f.kind(), FindingKind::HiddenState | FindingKind::SameLook);
                let card = f.labels().iter().all(|l| l.starts_with("Col "));
                !(focus && card)
            })
            .collect();
        let too_long = ["A very long", "and a body", "https://"];
        assert!(
            left.iter().all(|f| f.kind() == FindingKind::Truncated
                && f.labels()
                    .iter()
                    .all(|l| too_long.iter().any(|start| l.starts_with(start)))),
            "{width} at {scale}: {left:#?}"
        );
    }
}

#[test]
fn a_short_screen_shows_fewer_cards_and_counts_the_rest() {
    let (hub, _signals) = hub();
    for i in 0..9 {
        hub.notify(
            note(&format!("n{i}"), "body", Urgency::Normal, &[]),
            0,
            Expiry::Default,
        );
    }
    let mut all = rig(&hub, 380, 1.0, None);
    assert_eq!((all.view.shown().len(), all.view.more()), (5, 4));
    assert!(
        all.paint()
            .text_runs()
            .iter()
            .any(|t| t == "4 more waiting")
    );
    let limit = 140;
    let short = rig(&hub, 380, 1.0, Some(limit));
    assert!(short.px.1 <= limit as f32);
    assert!(short.view.shown().len() < 5);
    assert_eq!(short.view.shown().len() + short.view.more(), 9);
}

#[test]
fn at_every_scale_a_right_click_hits_the_card_under_it_and_the_marks_sit_on_the_cards() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let (hub, signals) = hub();
        let low = hub.notify(note("low", "b", Urgency::Low, &[]), 0, Expiry::Default);
        hub.notify(note("mid", "b", Urgency::Normal, &[]), 0, Expiry::Default);
        hub.notify(note("top", "b", Urgency::Critical, &[]), 0, Expiry::Default);
        let mut r = rig(&hub, 380, scale, None);
        let third = r.px.1 / 3.0;
        let one = r.view.rect(card_id(low)).h;
        let p = r.paint();
        let marks: Vec<[f32; 4]> = p
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Quad(q, _) => {
                    let [x, y, w, h] = q.rect;
                    let [cx, cy, cw, ch] = q.clip;
                    let seen = Rect::new(x, y, w, h).intersect(&Rect::new(cx, cy, cw, ch))?;
                    (seen.w < r.px.0 / 2.0 && seen.h > third / 2.0)
                        .then_some([seen.x, seen.y, seen.w, seen.h])
                }
                _ => None,
            })
            .collect();
        assert!(
            marks.iter().any(|m| (m[3] - one).abs() <= 2.0),
            "{scale}: {marks:?} of {third}"
        );
        let last = Rect::new(0.0, third * 2.0, r.px.0 / 2.0, third);
        r.click(last, Button::Right);
        assert_eq!(drained(&signals), [closed(low)], "{scale}");
    }
}

#[test]
fn the_newest_card_sits_nearest_the_anchored_edge_at_every_position() {
    let (hub, _signals) = hub();
    let ids: Vec<u32> = (0..7)
        .map(|i| {
            hub.notify(
                note(&format!("n{i}"), "body", Urgency::Normal, &[]),
                0,
                Expiry::Default,
            )
        })
        .collect();
    for position in Position::ALL {
        let r = rig_at(position, &hub, 380, 1.0, None);
        let tops: Vec<f32> = ids[2..]
            .iter()
            .rev()
            .map(|id| r.view.rect(card_id(*id)).y)
            .collect();
        let first = r.view.rect(card_id(ids[6]));
        let last = r.view.rect(card_id(ids[2]));
        if position.at_bottom() {
            assert!(
                tops.windows(2).all(|w| w[0] > w[1]),
                "{position:?} {tops:?}"
            );
            assert!((first.bottom() - r.px.1).abs() <= 1.0, "{position:?}");
            assert!(last.y > 1.0, "{position:?} {last:?}");
        } else {
            assert!(
                tops.windows(2).all(|w| w[0] < w[1]),
                "{position:?} {tops:?}"
            );
            assert!(first.y <= 1.0, "{position:?} {first:?}");
            assert!(last.bottom() < r.px.1 - 1.0, "{position:?} {last:?}");
        }
    }
}

#[test]
fn the_panel_keeps_the_gap_from_its_edges_with_the_shadow_outside_at_every_position() {
    let bleed = theme::bleed(&theme::theme("").unwrap());
    let (width, height) = (300, 120);
    for position in Position::ALL {
        let name = position.name();
        let (vertical, horizontal) = name.split_once('-').unwrap();
        let top = vertical == "top";
        let mut anchor = if top { Anchor::TOP } else { Anchor::BOTTOM };
        anchor |= match horizontal {
            "left" => Anchor::LEFT,
            "right" => Anchor::RIGHT,
            _ => Anchor::empty(),
        };
        let plain = layer(position, width, height);
        assert_eq!(plain.anchor, anchor, "{name}");
        let gap = |on: bool| if on { EDGE_GAP } else { 0 };
        assert_eq!(
            plain.margins,
            Margins {
                top: gap(top),
                bottom: gap(!top),
                left: gap(horizontal == "left"),
                right: gap(horizontal == "right"),
            },
            "{name}"
        );
        let shadowed = plain.with_bleed(bleed);
        assert_eq!(shadowed.bleed, bleed, "{name}");
        assert_eq!(
            shadowed.size,
            (
                width + (bleed.left + bleed.right) as u32,
                height + (bleed.top + bleed.bottom) as u32
            ),
            "{name}"
        );
        let panel = |edge, margin: i32, inset: i32| {
            if anchor.contains(edge) {
                assert_eq!(margin + inset, EDGE_GAP, "{name}");
            } else {
                assert_eq!(margin, 0, "{name}");
            }
        };
        panel(Anchor::TOP, shadowed.margins.top, bleed.top);
        panel(Anchor::BOTTOM, shadowed.margins.bottom, bleed.bottom);
        panel(Anchor::LEFT, shadowed.margins.left, bleed.left);
        panel(Anchor::RIGHT, shadowed.margins.right, bleed.right);
        let far = if top { bleed.bottom } else { bleed.top };
        assert_eq!(
            place::height_limit(position, 1000, bleed),
            1000 - (2 * EDGE_GAP + far) as u32,
            "{name}"
        );
    }
}

#[test]
fn a_replacement_of_the_same_size_redraws_in_place() {
    let (hub, _signals) = hub();
    let id = hub.notify(note("40%", "b", Urgency::Normal, &[]), 0, Expiry::Default);
    let mut r = rig(&hub, 380, 1.0, None);
    hub.notify(note("50%", "b", Urgency::Normal, &[]), id, Expiry::Default);
    assert!(r.view.needs_redraw());
    r.settle();
    assert_eq!(r.view.flow(), Flow::Continue);
    assert!(r.paint().text_runs().iter().any(|t| t == "50%"));
}
