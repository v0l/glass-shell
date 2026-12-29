use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use glass_bench::Painter;
use glass_bench::core::input::{Event, KeyName, Mods, Point};
use glass_bench::layer_run::{Flow, WindowApp};
use glass_bench::render::TextEngine;
use glass_shell::config::LockSettings;
use glass_shell::pam::Secret;
use glass_shell::theme::{hairline, radii_of};
use lock::auth::{Check, Verdict};
use lock::finger::Finger;
use lock::screen::{Core, Inbox, Message, Screen, Shared, State, card};

struct Rig {
    screens: Vec<Screen>,
    core: Shared,
    inbox: Inbox,
    engine: TextEngine,
    asked: mpsc::Receiver<String>,
}

impl Rig {
    fn new(screens: usize, check: impl Fn(&str) -> Verdict + Send + Sync + 'static) -> Rig {
        let (ask, asked) = mpsc::channel();
        let ask = std::sync::Mutex::new(ask);
        let check: Check = Arc::new(move |secret: Secret| {
            ask.lock().unwrap().send(secret.to_string()).unwrap();
            check(&secret)
        });
        let inbox = Inbox::default();
        let core = Core::new(check, inbox.clone());
        let look = glass_shell::theme::look("").unwrap();
        let screens = (0..screens)
            .map(|at| {
                let mut screen = Screen::new(look, LockSettings::default(), core.clone());
                screen.resized(1280 + 640 * at as u32, 720, 1.0 + 0.25 * at as f64);
                screen
            })
            .collect();
        let mut rig = Rig {
            screens,
            core,
            inbox,
            engine: TextEngine::new(false),
            asked,
        };
        rig.step();
        rig
    }

    fn step(&mut self) {
        for screen in &mut self.screens {
            screen.step(&mut self.engine, 0.016);
        }
    }

    fn key(&mut self, at: usize, key: KeyName) {
        for down in [true, false] {
            self.screens[at].input(Event::Key {
                key,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
    }

    fn text(&mut self, at: usize, text: &str) {
        self.screens[at].input(Event::Text(text.into()));
        self.step();
    }

    fn enter(&mut self, at: usize, text: &str) {
        self.text(at, text);
        self.key(at, KeyName::Enter);
        self.step();
    }

    fn settle(&mut self) {
        let started = Instant::now();
        while *self.core.borrow().state() == State::Checking {
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            self.step();
        }
    }

    fn state(&self) -> State {
        self.core.borrow().state().clone()
    }

    fn unlocking(&self) -> bool {
        self.screens.iter().all(|s| s.flow() == Flow::Exit)
    }
}

fn right(typed: &str) -> Verdict {
    match typed {
        "open sesame" => Verdict::Accepted,
        _ => Verdict::Refused,
    }
}

#[test]
fn a_wrong_password_is_cleared_and_says_so() {
    let mut rig = Rig::new(1, right);
    rig.enter(0, "nope");
    rig.settle();
    assert_eq!(rig.state(), State::Failed("Wrong password".into()));
    assert_eq!(rig.core.borrow().typed(), 0);
    assert!(!rig.unlocking());
}

#[test]
fn the_right_password_unlocks_every_output() {
    let mut rig = Rig::new(2, right);
    rig.text(0, "open ");
    rig.text(1, "sesame");
    assert_eq!(rig.core.borrow().typed(), 11);
    rig.key(1, KeyName::Enter);
    rig.step();
    rig.settle();
    assert_eq!(rig.asked.try_recv().as_deref(), Ok("open sesame"));
    assert_eq!(rig.state(), State::Open);
    assert!(rig.unlocking());
}

#[test]
fn the_card_does_not_light_up_under_the_pointer() {
    let mut rig = Rig::new(1, right);
    rig.step();
    let inside = rig.screens[0].ui().responses.get(card()).rect;
    let mut painted = |x: f32, y: f32| {
        rig.screens[0].input(Event::PointerMoved(Point { x, y }));
        for _ in 0..60 {
            rig.step();
        }
        format!("{:?}", rig.screens[0].paint(1280.0, 720.0).items)
    };
    let away = painted(1.0, 1.0);
    assert_eq!(away, painted(inside.x + 3.0, inside.y + 3.0));
}

#[test]
fn keys_alone_never_unlock() {
    let mut rig = Rig::new(1, right);
    for key in [KeyName::Enter, KeyName::Escape, KeyName::Tab] {
        rig.key(0, key);
        rig.step();
    }
    rig.text(0, "open sesame");
    rig.key(0, KeyName::Escape);
    rig.step();
    assert_eq!(rig.core.borrow().typed(), 0);
    rig.key(0, KeyName::Enter);
    rig.step();
    assert!(rig.asked.try_recv().is_err());
    assert_eq!(rig.state(), State::Waiting);
    assert!(!rig.unlocking());
}

#[test]
fn a_broken_or_crashed_check_stays_locked() {
    let broken: fn(&str) -> Verdict = |_| Verdict::Broken("no service".into());
    let crash: fn(&str) -> Verdict = |_| panic!("boom");
    for check in [broken, crash] {
        let mut rig = Rig::new(1, check);
        rig.enter(0, "open sesame");
        rig.settle();
        let State::Failed(why) = rig.state() else {
            panic!("{:?}", rig.state());
        };
        assert!(why.starts_with("Could not check"), "{why}");
        assert!(!rig.unlocking());
    }
}

#[test]
fn only_a_matching_finger_unlocks() {
    let mut rig = Rig::new(1, right);
    let refusals = [
        Finger::Ready { swipe: false },
        Finger::NoMatch,
        Finger::Again("verify-retry-scan".into()),
        Finger::Off("no enrolled finger".into()),
        Finger::Off("too many fingerprint tries".into()),
    ];
    for finger in refusals {
        rig.inbox.post(Message::Finger(finger));
        rig.step();
        assert!(!rig.unlocking());
    }
    rig.enter(0, "nope");
    rig.inbox.post(Message::Finger(Finger::Matched));
    rig.step();
    assert!(rig.unlocking());
    std::thread::sleep(Duration::from_millis(50));
    rig.step();
    assert_eq!(rig.state(), State::Open);
}

fn surface_radii_of(painted: &Painter, rect: glass_bench::Rect) -> f32 {
    radii_of(painted, rect)[0]
}

#[test]
fn a_failure_is_ringed_in_the_critical_colour() {
    let look = glass_shell::theme::look("").unwrap();
    let critical = look.theme.color("critical").unwrap();
    let mut rig = Rig::new(1, right);
    let ringed = |rig: &mut Rig| {
        let rect = rig.screens[0].ui().responses.get(card()).rect;
        let painted = rig.screens[0].paint(1280.0, 720.0);
        let radius = surface_radii_of(&painted, rect);
        let mut ring = Painter::new(1280.0, 720.0);
        ring.ring(rect, radius, hairline(1.0), critical);
        let ring = format!("{:?}", ring.items[0]);
        painted.items.iter().any(|item| format!("{item:?}") == ring)
    };
    assert!(!ringed(&mut rig));
    let theme = &look.theme;
    let painted = rig.screens[0].paint(1280.0, 720.0);
    assert!(glass_shell::theme::outlines(&painted, theme).is_empty());
    rig.enter(0, "nope");
    rig.settle();
    assert!(ringed(&mut rig));
}

#[test]
fn the_card_sits_in_the_middle_of_each_output() {
    let mut rig = Rig::new(2, right);
    for (screen, (width, height)) in rig
        .screens
        .iter_mut()
        .zip([(1280.0, 720.0), (1920.0 / 1.25, 720.0 / 1.25)])
    {
        let rect = screen.ui().responses.get(card()).rect;
        assert!(
            (rect.x + rect.w / 2.0 - width / 2.0).abs() <= 1.0,
            "{rect:?}"
        );
        assert!(
            (rect.y + rect.h / 2.0 - height / 2.0).abs() <= 1.0,
            "{rect:?}"
        );
    }
}
