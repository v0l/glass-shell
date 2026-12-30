mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Fake, broken, secret};
use glass_shell::apps::App;
use glass_shell::config::GreeterSettings;
use glass_shell::power::Logind;
use glasswork::Rect;
use glasswork::core::input::{Button, Event, KeyName, Mods, Point};
use glasswork::render::TextEngine;
use glasswork::widgets::Id;
use glasswork::window::{Flow, WindowApp};
use greetd_ipc::{AuthMessageType, Request, Response};
use greeter::screen::{
    Power, REFUSED, Screen, State, World, power_button, reboot_button, session_field, session_row,
    user_field,
};

struct Rig {
    screen: Screen,
    engine: TextEngine,
    pressed: Arc<Mutex<Vec<Logind>>>,
}

fn session(id: &str, name: &str) -> App {
    App {
        id: id.into(),
        name: name.into(),
        generic: String::new(),
        keywords: Vec::new(),
        exec: vec![id.into()],
        terminal: false,
        icon: None,
        dir: None,
        file: format!("{id}.desktop").into(),
        desktop_names: vec![name.into()],
    }
}

fn sessions() -> Vec<App> {
    vec![session("hyprland", "Hyprland"), session("sway", "Sway")]
}

impl Rig {
    fn new(fake: Option<&Fake>, user: &str, wanted: &str) -> Rig {
        Rig::with(fake, user, wanted, sessions(), (1280, 800))
    }

    fn with(
        fake: Option<&Fake>,
        user: &str,
        wanted: &str,
        sessions: Vec<App>,
        size: (u32, u32),
    ) -> Rig {
        let pressed = Arc::new(Mutex::new(Vec::new()));
        let seen = pressed.clone();
        let power: Power = Arc::new(move |action| {
            seen.lock().unwrap().push(action);
            match action {
                Logind::Reboot => anyhow::bail!("not allowed"),
                _ => Ok(()),
            }
        });
        let settings = GreeterSettings {
            user: user.into(),
            session: wanted.into(),
            ..GreeterSettings::default()
        };
        let world = World {
            socket: fake.map(|f| f.socket.clone()),
            power,
        };
        let look = glass_shell::theme::look("").unwrap();
        let mut screen = Screen::new(look, settings, sessions, Ok(None), world);
        screen.resized(size.0, size.1, 1.0);
        let mut rig = Rig {
            screen,
            engine: TextEngine::new(false),
            pressed,
        };
        rig.step();
        rig.step();
        rig
    }

    fn step(&mut self) {
        self.screen.step(&mut self.engine, 0.016);
    }

    fn key(&mut self, key: KeyName) {
        for down in [true, false] {
            self.screen.input(Event::Key {
                key,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
        self.step();
    }

    fn text(&mut self, text: &str) {
        self.screen.input(Event::Text(text.into()));
        self.step();
    }

    fn enter(&mut self, text: &str) {
        self.text(text);
        self.key(KeyName::Enter);
    }

    fn rect(&self, id: Id) -> Rect {
        self.screen.ui().responses.get(id).rect
    }

    fn click(&mut self, id: Id) {
        let rect = self.rect(id);
        let at = Point {
            x: rect.x + rect.w / 2.0,
            y: rect.y + rect.h / 2.0,
        };
        self.screen.input(Event::PointerMoved(at));
        for down in [true, false] {
            self.screen.input(Event::PointerButton {
                button: Button::Left,
                down,
            });
        }
        self.step();
        self.step();
    }

    fn until(&mut self, done: impl Fn(&Screen) -> bool) {
        let started = Instant::now();
        while !done(&self.screen) {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "stuck in {:?}",
                self.screen.state()
            );
            std::thread::sleep(Duration::from_millis(5));
            self.step();
        }
        self.step();
    }

    fn settle(&mut self) {
        self.until(|s| *s.state() != State::Checking);
    }
}

#[test]
fn signing_in_starts_the_chosen_session_and_quits() {
    let fake = Fake::password("open");
    let mut rig = Rig::new(Some(&fake), "", "sway.desktop");
    rig.enter("ana");
    assert_eq!(*rig.screen.state(), State::Idle);
    rig.enter("open");
    rig.settle();
    assert_eq!(*rig.screen.state(), State::Started);
    assert_eq!(rig.screen.flow(), Flow::Exit);
    let seen = fake.requests();
    assert_eq!(seen[..2], ["create ana", "answer open"]);
    assert!(seen[2].starts_with("start sway | "), "{}", seen[2]);
}

#[test]
fn a_wrong_password_is_named_and_can_be_retried() {
    let fake = Fake::password("open");
    let mut rig = Rig::new(Some(&fake), "ana", "");
    rig.enter("no");
    rig.settle();
    assert_eq!(*rig.screen.state(), State::Failed(REFUSED.into()));
    assert_eq!(rig.screen.ui().field_text(glass_shell::card::field()), "");
    rig.enter("open");
    rig.settle();
    assert_eq!(*rig.screen.state(), State::Started);
}

#[test]
fn a_second_question_takes_a_second_answer_and_escape_gives_up() {
    let fake = Fake::new(|request| {
        Some(match request {
            Request::CreateSession { .. } => secret("Password:"),
            Request::PostAuthMessageResponse { response } => match response.as_deref() {
                Some("open") => Response::AuthMessage {
                    auth_message_type: AuthMessageType::Visible,
                    auth_message: "Code:".into(),
                },
                _ => Response::Success,
            },
            _ => Response::Success,
        })
    });
    let asking = |s: &Screen| matches!(s.state(), State::Asking { .. });
    let mut rig = Rig::new(Some(&fake), "ana", "");
    rig.enter("open");
    rig.until(asking);
    rig.enter("123456");
    rig.settle();
    assert_eq!(*rig.screen.state(), State::Started);
    assert!(fake.requests().contains(&"answer 123456".to_string()));
    let mut rig = Rig::new(Some(&fake), "ana", "");
    rig.enter("open");
    rig.until(asking);
    rig.key(KeyName::Escape);
    rig.settle();
    assert_eq!(*rig.screen.state(), State::Idle);
    assert_eq!(fake.requests().last().unwrap(), "cancel");
}

#[test]
fn greetd_errors_are_shown() {
    let fake = Fake::new(|_| Some(broken("no worker")));
    let mut rig = Rig::new(Some(&fake), "ana", "");
    rig.enter("open");
    rig.settle();
    assert_eq!(
        *rig.screen.state(),
        State::Failed("greetd: no worker".into())
    );
    let mut rig = Rig::new(None, "ana", "");
    rig.enter("open");
    rig.settle();
    let State::Failed(why) = rig.screen.state() else {
        panic!("{:?}", rig.screen.state());
    };
    assert!(why.contains("GREETD_SOCK"), "{why}");
}

#[test]
fn the_picker_changes_the_session() {
    let fake = Fake::password("open");
    let mut rig = Rig::new(Some(&fake), "ana", "");
    assert_eq!(rig.screen.session().unwrap().id, "hyprland");
    rig.click(session_field());
    assert!(rig.screen.picking());
    rig.click(session_row(1));
    assert!(!rig.screen.picking());
    assert_eq!(rig.screen.session().unwrap().id, "sway");
    rig.enter("open");
    rig.settle();
    assert!(fake.requests()[2].starts_with("start sway"));
}

#[test]
fn the_picker_works_from_the_keyboard() {
    let mut rig = Rig::new(None, "ana", "");
    rig.key(KeyName::Tab);
    rig.key(KeyName::Enter);
    rig.step();
    assert!(rig.screen.picking());
    rig.key(KeyName::Down);
    rig.key(KeyName::Enter);
    rig.step();
    assert!(!rig.screen.picking());
    assert_eq!(rig.screen.session().unwrap().id, "sway");
}

#[test]
fn missing_sessions_are_said_before_anything_is_typed() {
    let rig = Rig::new(None, "", "plasma");
    assert_eq!(rig.screen.note(), Some("No session called plasma"));
    let mut rig = Rig::with(None, "ana", "", Vec::new(), (1280, 800));
    assert_eq!(rig.screen.note(), Some("No Wayland sessions are installed"));
    rig.enter("open");
    assert!(matches!(rig.screen.state(), State::Failed(_)));
}

#[test]
fn power_buttons_ask_logind_and_report_a_refusal() {
    let mut rig = Rig::new(None, "ana", "");
    rig.click(power_button());
    rig.click(reboot_button());
    rig.until(|s| matches!(s.state(), State::Failed(_)));
    assert_eq!(
        *rig.screen.state(),
        State::Failed("Reboot failed: not allowed".into())
    );
    let mut pressed = rig.pressed.lock().unwrap().clone();
    pressed.sort_by_key(|p| p.label());
    assert_eq!(pressed, [Logind::Reboot, Logind::PowerOff]);
}

#[test]
fn every_control_fits_the_screen() {
    for size in [(1280, 800), (1920, 1080), (800, 600), (412, 900)] {
        let rig = Rig::with(None, "", "", sessions(), size);
        let card = rig.rect(glass_shell::card::card());
        for id in [
            user_field(),
            glass_shell::card::field(),
            session_field(),
            reboot_button(),
            power_button(),
        ] {
            let r = rig.rect(id);
            assert!(r.w > 0.0 && r.h > 0.0, "{size:?} {id:?}");
            assert!(
                r.x >= card.x.max(0.0)
                    && r.right() <= card.right().min(size.0 as f32)
                    && r.y >= card.y
                    && r.bottom() <= card.bottom(),
                "{size:?} {id:?} {r:?} leaves {card:?}"
            );
        }
    }
}
