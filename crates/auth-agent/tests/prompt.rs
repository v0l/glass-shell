use std::sync::{Arc, Mutex};

use auth_agent::flow::{
    Conversation, Flow, Inbox, Message, Outcome, Report, Request, Secret, Signal, Start, User,
};
use auth_agent::prompt::{
    Prompt, accept_button, cancel_button, details_button, surface_size, user_button, user_field,
};
use glass_bench::core::input::{Button, Event, KeyName, Mods, Point};
use glass_bench::layer_run::{Flow as Run, WindowApp};
use glass_bench::render::{Item, TextEngine, TextMeasurer};
use glass_shell::logging::Log;
use glass_shell::popup::{Content, Place, Placed};
use glass_shell::theme::{outlines, surface_radii};

#[derive(Default)]
struct Helper {
    started: Vec<u32>,
    answers: Vec<String>,
    reports: Vec<Arc<Mutex<Report>>>,
}

struct Talk(Arc<Mutex<Helper>>);

impl Conversation for Talk {
    fn respond(&self, secret: Secret) {
        self.0.lock().unwrap().answers.push(secret.to_string());
    }
}

fn fake(helper: Arc<Mutex<Helper>>) -> Start {
    Arc::new(move |uid, _, report| {
        let mut h = helper.lock().unwrap();
        h.started.push(uid);
        h.reports.push(Arc::new(Mutex::new(report)));
        Box::new(Talk(helper.clone()))
    })
}

struct Rig {
    prompt: Prompt,
    helper: Arc<Mutex<Helper>>,
    inbox: Inbox,
    engine: TextEngine,
    size: (u32, u32),
    drawn: Vec<String>,
}

fn request(users: usize) -> Request {
    Request {
        action: "org.example.canary-action".into(),
        message: "canary-message".into(),
        command: Some("/usr/bin/canary-command".into()),
        details: vec![(
            "command_line".into(),
            "/usr/bin/canary-command --all".into(),
        )],
        cookie: Secret::new("canary-cookie".into()),
        users: (0..users)
            .map(|i| User {
                uid: 1000 + i as u32,
                name: format!("user{i}"),
            })
            .collect(),
        preferred: 0,
    }
}

impl Rig {
    fn new(users: usize) -> Rig {
        Rig::wide(users, 460)
    }

    fn wide(users: usize, width: u32) -> Rig {
        let look = glass_shell::theme::look("").unwrap();
        let size = surface_size(&look, width, &request(users));
        let helper = Arc::new(Mutex::new(Helper::default()));
        let inbox = Inbox::default();
        let flow = Flow::new(request(users), fake(helper.clone()), inbox.clone());
        let mut prompt = Prompt::new(look, flow);
        prompt.resized(size.0, size.1, 1.0);
        let mut rig = Rig {
            prompt,
            helper,
            inbox,
            engine: TextEngine::new(false),
            size,
            drawn: Vec::new(),
        };
        rig.draw();
        rig
    }

    fn draw(&mut self) {
        for _ in 0..2 {
            self.prompt.step(&mut self.engine, 0.1);
        }
        self.drawn.clear();
        let (w, h) = self.size;
        for item in self.prompt.paint(w as f32, h as f32, false).items {
            if let Item::Text(t) = item {
                self.engine.measure_text(&t.text, &t.style);
                self.drawn.push(t.text.to_string());
            }
        }
    }

    fn say_as(&mut self, attempt: usize, signal: Signal) {
        let report = self.helper.lock().unwrap().reports[attempt].clone();
        (report.lock().unwrap())(signal);
        self.draw();
    }

    fn say(&mut self, signal: Signal) {
        let last = self.helper.lock().unwrap().reports.len() - 1;
        self.say_as(last, signal);
    }

    fn ask(&mut self, echo: bool) {
        self.say(Signal::Prompt {
            text: "Password: ".into(),
            echo,
        });
    }

    fn type_text(&mut self, text: &str) {
        self.prompt.input(Event::Text(text.into()));
        self.draw();
    }

    fn key(&mut self, key: KeyName) {
        for down in [true, false] {
            self.prompt.input(Event::Key {
                key,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
        self.draw();
    }

    fn click(&mut self, id: glass_bench::widgets::Id) {
        let (x, y) = self.prompt.ui().responses.get(id).rect.center();
        self.prompt.input(Event::PointerMoved(Point { x, y }));
        self.draw();
        for down in [true, false] {
            self.prompt.input(Event::PointerButton {
                button: Button::Left,
                down,
            });
            self.draw();
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.drawn.iter().any(|t| t.contains(text))
    }

    fn answers(&self) -> Vec<String> {
        self.helper.lock().unwrap().answers.clone()
    }

    fn outcome(&self) -> Option<Outcome> {
        self.prompt.flow_state().outcome()
    }
}

#[test]
fn a_typed_secret_is_masked_sent_once_and_cleared() {
    let mut rig = Rig::new(1);
    assert!(rig.shows("Waiting for the system"));
    rig.ask(false);
    assert!(rig.shows("Password") && rig.shows("canary-message"));
    rig.type_text("canary-secret");
    assert_eq!(rig.prompt.typed(), 13);
    assert!(!rig.shows("canary-secret"));
    rig.key(KeyName::Enter);
    assert_eq!(rig.answers(), ["canary-secret"]);
    assert_eq!(rig.prompt.typed(), 0);
    assert!(rig.shows("Checking"));
    rig.key(KeyName::Enter);
    assert_eq!(rig.answers().len(), 1);
    rig.say(Signal::Done(true));
    assert_eq!(rig.outcome(), Some(Outcome::Authenticated));
    assert_eq!(rig.prompt.flow(), Run::Exit);
}

#[test]
fn a_wrong_answer_starts_again_and_says_so() {
    let mut rig = Rig::new(1);
    rig.ask(false);
    rig.type_text("wrong");
    rig.key(KeyName::Enter);
    rig.say(Signal::Done(false));
    assert!(rig.shows(auth_agent::flow::WRONG));
    assert_eq!(rig.helper.lock().unwrap().started.len(), 2);
    rig.say_as(0, Signal::Done(true));
    assert_eq!(rig.outcome(), None);
    rig.ask(false);
    assert!(rig.shows(auth_agent::flow::WRONG));
}

#[test]
fn a_refusal_before_any_question_waits_for_the_user() {
    let mut rig = Rig::new(1);
    rig.say(Signal::Done(false));
    assert_eq!(rig.helper.lock().unwrap().started.len(), 1);
    assert!(rig.shows("Try again"));
    rig.key(KeyName::Enter);
    assert_eq!(rig.helper.lock().unwrap().started.len(), 2);
}

#[test]
fn fingerprint_messages_from_pam_are_shown() {
    let mut rig = Rig::new(1);
    rig.say(Signal::Info("Place your finger on the reader".into()));
    assert!(rig.shows("Place your finger on the reader"));
    rig.say(Signal::Error("Failed to match fingerprint".into()));
    assert!(rig.shows("Failed to match fingerprint"));
    rig.say(Signal::Done(true));
    assert_eq!(rig.outcome(), Some(Outcome::Authenticated));
}

#[test]
fn a_visible_question_shows_what_is_typed() {
    let mut rig = Rig::new(1);
    rig.ask(true);
    rig.type_text("123456");
    assert!(rig.shows("123456"));
}

#[test]
fn the_prompt_closes_on_a_click_outside() {
    let rig = Rig::new(1);
    let (w, h) = rig.size;
    let theme = glass_shell::theme::theme("").unwrap();
    let place = Place::Centred {
        size: (w, h),
        scrim: 0.45,
    };
    let placed = Placed::new(rig.prompt, place, &theme);
    let mut wrapped = glass_shell::popup::Dismissable::new(placed, Default::default());
    wrapped.resized(w + 200, h + 100, 1.0);
    wrapped.input(Event::PointerMoved(Point { x: 70.0, y: 60.0 }));
    wrapped.input(Event::PointerButton {
        button: Button::Left,
        down: true,
    });
    let mut rig = Rig {
        prompt: wrapped.placed.app,
        ..rig
    };
    rig.draw();
    assert_eq!(rig.outcome(), Some(Outcome::Dismissed));
}

#[test]
fn escape_and_cancel_dismiss() {
    let mut rig = Rig::new(1);
    rig.key(KeyName::Escape);
    assert_eq!(rig.outcome(), Some(Outcome::Dismissed));
    let mut rig = Rig::new(1);
    rig.ask(false);
    rig.click(cancel_button());
    assert_eq!(rig.outcome(), Some(Outcome::Dismissed));
    assert!(rig.answers().is_empty());
}

#[test]
fn the_button_sends_the_secret() {
    let mut rig = Rig::new(1);
    rig.ask(false);
    rig.type_text("abc");
    rig.click(accept_button());
    assert_eq!(rig.answers(), ["abc"]);
}

#[test]
fn another_identity_restarts_with_an_empty_field() {
    let mut rig = Rig::new(2);
    rig.ask(false);
    rig.type_text("abc");
    rig.click(user_field());
    assert!(rig.prompt.users_open());
    rig.click(user_button(1));
    assert!(!rig.prompt.users_open());
    assert_eq!(rig.helper.lock().unwrap().started, [1000, 1001]);
    assert_eq!(rig.prompt.typed(), 0);
    rig.key(KeyName::Tab);
    assert_eq!(rig.helper.lock().unwrap().started, [1000, 1001, 1000]);
}

#[test]
fn withdrawal_by_polkit_closes_the_prompt() {
    let mut rig = Rig::new(1);
    rig.inbox.post(Message::Withdrawn);
    assert!(rig.prompt.needs_redraw());
    rig.draw();
    assert_eq!(rig.outcome(), Some(Outcome::Withdrawn));
}

#[test]
fn the_prompt_is_rounded_only_on_a_translucent_surface() {
    for translucent in [false, true] {
        let mut rig = Rig::wide(1, 460);
        let (w, h) = rig.size;
        let p = rig.prompt.paint(w as f32, h as f32, translucent);
        let theme = glass_shell::theme::theme("").unwrap();
        assert!(outlines(&p, &theme).is_empty());
        let radii = surface_radii(&p);
        assert!(!radii.is_empty(), "{radii:?}");
        assert!(radii.iter().all(|r| (*r > 0.0) == translucent), "{radii:?}");
    }
}

#[test]
fn escape_closes_the_user_list_before_it_dismisses_the_prompt() {
    let mut rig = Rig::new(3);
    rig.ask(false);
    rig.click(user_field());
    let row = rig.prompt.ui().responses.get(user_button(2)).rect;
    assert!(row.h > 0.0 && row.bottom() <= rig.size.1 as f32, "{row:?}");
    assert_no_outline(&mut rig);
    rig.key(KeyName::Escape);
    assert!(!rig.prompt.users_open());
    assert_eq!(rig.prompt.flow_state().outcome(), None);
}

#[test]
fn details_open_grows_the_dialog_to_fit_what_polkit_sent() {
    let mut rig = Rig::new(1);
    rig.ask(false);
    let closed = rig.size;
    assert_eq!(rig.prompt.wanted_size(), None);
    rig.click(details_button());
    assert!(rig.prompt.details_open());
    let (width, height) = rig.prompt.wanted_size().unwrap();
    assert!(height > closed.1, "{height} from {closed:?}");
    rig.size = (width, height);
    rig.prompt.resized(width, height, 1.0);
    rig.draw();
    assert!(rig.drawn.iter().any(|t| t.contains("canary-command --all")));
    let accept = rig.prompt.ui().responses.get(accept_button()).rect;
    assert!(accept.bottom() <= height as f32, "{accept:?} in {height}");
    assert_no_outline(&mut rig);
}

fn assert_no_outline(rig: &mut Rig) {
    let (w, h) = rig.size;
    let theme = glass_shell::theme::theme("").unwrap();
    for translucent in [false, true] {
        let p = rig.prompt.paint(w as f32, h as f32, translucent);
        assert!(outlines(&p, &theme).is_empty());
    }
}

#[path = "../../shell/tests/common/probe.rs"]
mod probe;

#[test]
fn a_user_in_the_list_is_hovered_over_its_name_and_empty_space() {
    for scale in [1.0, 1.25] {
        let mut rig = Rig::new(2);
        let (w, h) = rig.size;
        rig.prompt.resized(
            (w as f32 * scale).round() as u32,
            (h as f32 * scale).round() as u32,
            f64::from(scale),
        );
        rig.ask(false);
        rig.draw();
        let field = rig.prompt.ui().responses.get(user_field()).rect;
        rig.prompt.input(Event::PointerMoved(Point {
            x: (field.x + field.w / 2.0) * scale,
            y: (field.y + field.h / 2.0) * scale,
        }));
        rig.draw();
        for down in [true, false] {
            rig.prompt.input(Event::PointerButton {
                button: Button::Left,
                down,
            });
            rig.draw();
        }
        let users = [user_button(0), user_button(1)];
        let probes: Vec<_> = probe::probes(&rig.prompt.ui().tree.nodes)
            .into_iter()
            .filter(|(row, _)| users.contains(row))
            .collect();
        assert!(probes.len() >= 6, "the list did not open");
        for (row, at) in probes {
            rig.prompt.input(Event::PointerMoved(Point {
                x: at.x * scale,
                y: at.y * scale,
            }));
            rig.draw();
            assert_eq!(rig.prompt.ui().hovered(), row, "{at:?} {scale}");
        }
    }
}

#[test]
fn the_seal_does_not_light_up_under_the_pointer() {
    let painted = |at: Point| {
        let mut rig = Rig::new(2);
        rig.ask(false);
        rig.prompt.input(Event::PointerMoved(at));
        for _ in 0..30 {
            rig.draw();
        }
        let (w, h) = rig.size;
        format!("{:?}", rig.prompt.paint(w as f32, h as f32, false).items)
    };
    let mut rig = Rig::new(2);
    rig.ask(false);
    rig.draw();
    let nodes = &rig.prompt.ui().tree.nodes;
    let seal = nodes
        .iter()
        .find(|n| n.surface.is_some() && !n.focusable() && n.rect.h > 80.0);
    let seal = seal.expect("the seal").rect;
    let inside = Point {
        x: seal.x + 3.0,
        y: seal.y + 3.0,
    };
    assert_eq!(painted(Point { x: -5.0, y: -5.0 }), painted(inside));
}

#[test]
fn a_hovered_button_stays_see_through_so_its_label_reads() {
    let mut rig = Rig::new(2);
    rig.ask(false);
    let at = rig.prompt.ui().responses.get(user_field()).rect;
    let (x, y) = at.center();
    rig.prompt.input(Event::PointerMoved(Point { x, y }));
    for _ in 0..30 {
        rig.draw();
    }
    let (w, h) = rig.size;
    let solid: Vec<_> = rig
        .prompt
        .paint(w as f32, h as f32, false)
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Quad(q, _) => Some(q),
            _ => None,
        })
        .filter(|q| {
            let [r, _, b, a] = q.c0;
            q.rect == [at.x, at.y, at.w, at.h] && a > 0.5 && r > 0.5 && b > 0.5
        })
        .map(|q| q.c0)
        .collect();
    assert!(solid.is_empty(), "{solid:?}");
}

#[test]
fn every_control_fits_inside_the_surface() {
    for (users, width) in [(1, 460), (3, 460), (7, 460), (1, 374), (3, 374), (7, 374)] {
        let mut rig = Rig::wide(users, width);
        rig.say(Signal::Error("a long message from a PAM module ".repeat(6)));
        rig.ask(false);
        let buttons = (users > 1).then(user_field).into_iter();
        let buttons = buttons.chain([details_button()]);
        for id in buttons.chain([cancel_button(), accept_button()]) {
            let r = rig.prompt.ui().responses.get(id).rect;
            assert!(
                r.h > 0.0 && r.bottom() <= rig.size.1 as f32 && r.right() <= rig.size.0 as f32,
                "{users} users: {r:?} in {:?}",
                rig.size
            );
        }
    }
}

#[test]
fn typed_secrets_and_cookies_never_reach_the_log_even_at_trace() {
    let dir = tempfile::tempdir().unwrap();
    let log = Log::start(dir.path(), "canary").unwrap();
    log.set_level("trace").unwrap();
    let mut rig = Rig::new(2);
    rig.say(Signal::Info("canary-info".into()));
    rig.ask(false);
    rig.type_text("canary-secret");
    rig.key(KeyName::Enter);
    rig.say(Signal::Done(false));
    rig.ask(true);
    rig.type_text("canary-visible-answer");
    rig.key(KeyName::Enter);
    rig.say(Signal::Done(true));
    log::trace!("the log is at trace");
    log::logger().flush();
    let written: String = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(written.contains("the log is at trace"));
    for canary in [
        "canary-secret",
        "canary-visible-answer",
        "canary-cookie",
        "canary-info",
        "canary-message",
        "canary-command",
    ] {
        assert!(!written.contains(canary), "{canary} is in the log");
    }
}
