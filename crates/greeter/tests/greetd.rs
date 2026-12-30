mod common;

use std::collections::VecDeque;

use common::{Fake, broken, refused, says, secret};
use glass_shell::pam::Secret;
use greetd_ipc::{AuthMessageType, Request, Response};
use greeter::greetd::{Attempt, Front, Outcome, login};
use greeter::sessions::Start;

#[derive(Default)]
struct Scripted {
    answers: VecDeque<String>,
    asked: Vec<(String, bool)>,
    notes: Vec<(String, bool)>,
}

impl Front for Scripted {
    fn note(&mut self, text: &str, error: bool) {
        self.notes.push((text.into(), error));
    }

    fn ask(&mut self, prompt: &str, secret: bool) -> Option<Secret> {
        self.asked.push((prompt.into(), secret));
        self.answers.pop_front().map(Secret::new)
    }
}

fn attempt(password: &str) -> Attempt {
    Attempt {
        user: "ana".into(),
        password: Secret::new(password.into()),
        start: Some(Start {
            cmd: vec!["sway".into()],
            env: vec!["XDG_SESSION_TYPE=wayland".into()],
        }),
    }
}

#[test]
fn a_right_password_starts_the_session() {
    let fake = Fake::password("open");
    let outcome = login(
        Some(&fake.socket),
        attempt("open"),
        &mut Scripted::default(),
    );
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(
        fake.requests(),
        [
            "create ana",
            "answer open",
            "start sway | XDG_SESSION_TYPE=wayland"
        ]
    );
}

#[test]
fn a_wrong_password_is_refused_and_the_session_cancelled() {
    let fake = Fake::password("open");
    let outcome = login(Some(&fake.socket), attempt("no"), &mut Scripted::default());
    assert_eq!(outcome, Outcome::Refused);
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(fake.requests(), ["create ana", "answer no", "cancel"]);
}

#[test]
fn further_questions_and_messages_reach_the_person() {
    let mut step = 0;
    let fake = Fake::new(move |request| {
        if matches!(request, Request::StartSession { .. }) {
            return Some(Response::Success);
        }
        step += 1;
        Some(match step {
            1 => says(AuthMessageType::Info, "Password expires soon"),
            2 => secret("Password:"),
            3 => says(AuthMessageType::Error, "Token clock is off"),
            4 => says(AuthMessageType::Visible, "Code: "),
            _ => Response::Success,
        })
    });
    let mut front = Scripted {
        answers: VecDeque::from(["123456".to_string()]),
        ..Scripted::default()
    };
    let outcome = login(Some(&fake.socket), attempt("open"), &mut front);
    assert_eq!(outcome, Outcome::Started);
    assert_eq!(front.asked, [("Code:".to_string(), false)]);
    assert_eq!(
        front.notes,
        [
            ("Password expires soon".to_string(), false),
            ("Token clock is off".to_string(), true)
        ]
    );
    assert_eq!(
        fake.requests()[..5],
        [
            "create ana",
            "answer -",
            "answer open",
            "answer -",
            "answer 123456"
        ]
    );
}

#[test]
fn every_failure_says_what_went_wrong() {
    let failed = |fake: &Fake| match login(
        Some(&fake.socket),
        attempt("open"),
        &mut Scripted::default(),
    ) {
        Outcome::Failed(why) => why,
        other => panic!("{other:?}"),
    };
    let busy = Fake::new(|_| Some(broken("a session is already being configured")));
    assert_eq!(
        failed(&busy),
        "greetd: a session is already being configured"
    );
    let no_start = Fake::new(|request| {
        Some(match request {
            Request::StartSession { .. } => broken("no such file"),
            _ => Response::Success,
        })
    });
    assert_eq!(failed(&no_start), "the session did not start: no such file");
    let gone = Fake::new(|_| None);
    assert!(failed(&gone).starts_with("read from greetd"));
    let Outcome::Failed(why) = login(None, attempt("open"), &mut Scripted::default()) else {
        panic!("no socket");
    };
    assert!(why.contains("GREETD_SOCK is not set"), "{why}");
    let missing = std::path::Path::new("/nonexistent/greetd.sock");
    let Outcome::Failed(why) = login(Some(missing), attempt("open"), &mut Scripted::default())
    else {
        panic!("no daemon");
    };
    assert!(why.contains("/nonexistent/greetd.sock"), "{why}");
    let late = Fake::new(|_| Some(refused()));
    assert_eq!(
        login(
            Some(&late.socket),
            attempt("open"),
            &mut Scripted::default()
        ),
        Outcome::Refused
    );
}
