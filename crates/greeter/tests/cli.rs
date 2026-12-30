mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::Fake;

const CANARY: &str = "canary-7f3a91";

fn greeter(home: &Path, fake: Option<&Fake>, args: &[&str], stdin: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_greeter"));
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_DATA_DIRS", home.join("share"))
        .env("GLASS_SHELL_LOG", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(fake) = fake {
        command.env("GREETD_SOCK", &fake.socket);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn sandbox() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("share/wayland-sessions");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("sway.desktop"),
        "[Desktop Entry]\nType=Application\nName=Sway\nExec=sway --note \"two words\"\nDesktopNames=sway;wlroots\n",
    )
    .unwrap();
    home
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn login_starts_a_session_and_never_writes_the_password_down() {
    let home = sandbox();
    let fake = Fake::password(CANARY);
    let done = greeter(
        home.path(),
        Some(&fake),
        &["login", "ana", "--start", "sway"],
        &format!("{CANARY}\n"),
    );
    assert_eq!(done.status.code(), Some(0), "{}", text(&done.stderr));
    assert_eq!(text(&done.stdout).trim(), "started");
    assert_eq!(
        fake.requests()[2],
        "start sway --note 'two words' | XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=sway XDG_CURRENT_DESKTOP=sway:wlroots"
    );
    let logs = home.path().join(".local/share/glass-shell/logs");
    let log: String = std::fs::read_dir(logs)
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(log.contains("sign in of ana: Started"), "{log}");
    for said in [log, text(&done.stdout), text(&done.stderr)] {
        assert!(!said.contains(CANARY), "{said}");
    }
}

#[test]
fn a_refusal_exits_1_and_check_reports_what_was_read() {
    let home = sandbox();
    let fake = Fake::password("open");
    let done = greeter(home.path(), Some(&fake), &["login", "ana"], "no\n");
    assert_eq!(done.status.code(), Some(1));
    assert_eq!(text(&done.stdout).trim(), "refused");

    let done = greeter(home.path(), Some(&fake), &["check", "--json"], "");
    assert_eq!(done.status.code(), Some(0), "{}", text(&done.stderr));
    let report: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(report["ready"], true);
    assert_eq!(report["session"], "sway");

    let done = greeter(home.path(), None, &["check"], "");
    assert_eq!(done.status.code(), Some(2));
    assert!(text(&done.stdout).contains("GREETD_SOCK is not set"));
}
