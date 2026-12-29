use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;
use zbus::{fdo, interface};

const DEVICE: &str = "/net/reactivated/Fprint/Device/0";
const LOCK: &str = env!("CARGO_BIN_EXE_lock");
const CANARY: &str = "hunter2-canary-secret";

struct Bus {
    child: Child,
    address: String,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn bus() -> Bus {
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--print-address=1", "--nofork"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    Bus {
        child,
        address: address.trim().to_string(),
    }
}

struct Manager;

#[interface(name = "net.reactivated.Fprint.Manager")]
impl Manager {
    fn get_default_device(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(DEVICE).unwrap()
    }
}

type Calls = Arc<Mutex<Vec<&'static str>>>;

struct Device {
    fingers: Vec<String>,
    results: Mutex<Vec<&'static str>>,
    calls: Calls,
}

impl Device {
    fn called(&self, name: &'static str) {
        self.calls.lock().unwrap().push(name);
    }
}

#[interface(name = "net.reactivated.Fprint.Device")]
impl Device {
    fn list_enrolled_fingers(&self, _user: &str) -> fdo::Result<Vec<String>> {
        Ok(self.fingers.clone())
    }
    fn claim(&self, _user: &str) {
        self.called("claim");
    }
    fn release(&self) {
        self.called("release");
    }
    async fn verify_start(
        &self,
        _finger: &str,
        #[zbus(signal_emitter)] signals: SignalEmitter<'_>,
    ) {
        self.called("start");
        let result = {
            let mut results = self.results.lock().unwrap();
            (!results.is_empty()).then(|| results.remove(0))
        };
        if let Some(result) = result {
            Device::verify_status(&signals, result, true).await.unwrap();
        }
    }
    fn verify_stop(&self) {
        self.called("stop");
    }
    #[zbus(property, name = "name")]
    fn model(&self) -> String {
        "Fake reader".into()
    }
    #[zbus(property, name = "scan-type")]
    fn scan_type(&self) -> String {
        "press".into()
    }
    #[zbus(signal)]
    async fn verify_status(
        signals: &SignalEmitter<'_>,
        result: &str,
        done: bool,
    ) -> zbus::Result<()>;
}

fn fprintd(
    bus: &Bus,
    fingers: &[&str],
    results: &[&'static str],
) -> (zbus::blocking::Connection, Calls) {
    let calls = Calls::default();
    let device = Device {
        fingers: fingers.iter().map(|f| f.to_string()).collect(),
        results: Mutex::new(results.to_vec()),
        calls: calls.clone(),
    };
    let connection = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .serve_at("/net/reactivated/Fprint/Manager", Manager)
        .unwrap()
        .serve_at(DEVICE, device)
        .unwrap()
        .name("net.reactivated.Fprint")
        .unwrap()
        .build()
        .unwrap();
    (connection, calls)
}

fn environment(command: &mut Command, home: &Path, bus: &str) {
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home)
        .env("GLASS_SHELL_LOG", "trace")
        .env("DBUS_SYSTEM_BUS_ADDRESS", bus);
}

fn lock(home: &Path, bus: &Bus, verb: &str) -> (Option<i32>, String) {
    let mut command = Command::new(LOCK);
    command.arg(verb);
    environment(&mut command, home, &bus.address);
    let done = command.output().unwrap();
    (
        done.status.code(),
        String::from_utf8_lossy(&done.stdout).into_owned(),
    )
}

#[test]
fn an_enrolled_finger_that_matches_unlocks() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let (_fake, calls) = fprintd(&bus, &["right-index-finger"], &["verify-match"]);
    let (code, out) = lock(home.path(), &bus, "finger");
    assert_eq!(
        (code, out.as_str()),
        (Some(0), "Ready { swipe: false }\nMatched\n")
    );
    assert_eq!(
        *calls.lock().unwrap(),
        ["claim", "start", "stop", "release"]
    );
}

#[test]
fn a_wrong_finger_is_retried_and_then_given_up() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let wrong = ["verify-no-match"; 3];
    let (_fake, calls) = fprintd(&bus, &["right-index-finger"], &wrong);
    let (code, out) = lock(home.path(), &bus, "finger");
    assert_eq!(code, Some(2));
    assert_eq!(out.matches("NoMatch").count(), 2, "{out}");
    assert_eq!(
        out.matches("Ready").count(),
        1,
        "the refusal is replaced: {out}"
    );
    assert!(
        out.ends_with("Off(\"too many fingerprint tries\")\n"),
        "{out}"
    );
    assert!(!out.contains("Matched"), "{out}");
    let claims = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| **c == "claim")
        .count();
    assert_eq!(claims, 3);
}

fn until(calls: &Calls, expected: &[&str]) {
    let started = std::time::Instant::now();
    while *calls.lock().unwrap() != expected {
        let seen = calls.lock().unwrap().clone();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{seen:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn the_reader_is_released_for_sleep_and_claimed_again_on_wake() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let (fake, calls) = fprintd(&bus, &["right-index-finger"], &[]);
    fake.request_name("org.freedesktop.login1").unwrap();
    let mut command = Command::new(LOCK);
    command.arg("finger").stdout(Stdio::null());
    environment(&mut command, home.path(), &bus.address);
    let mut child = command.spawn().unwrap();
    let sleep = |start: bool| {
        fake.emit_signal(
            None::<&str>,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            &start,
        )
        .unwrap();
    };
    until(&calls, &["claim", "start"]);
    sleep(true);
    until(&calls, &["claim", "start", "stop", "release"]);
    sleep(false);
    until(
        &calls,
        &["claim", "start", "stop", "release", "claim", "start"],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn no_enrolled_finger_leaves_only_the_password() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let (_fake, calls) = fprintd(&bus, &[], &["verify-match"]);
    let (code, out) = lock(home.path(), &bus, "finger");
    assert_eq!(
        (code, out.as_str()),
        (Some(2), "Off(\"no enrolled finger\")\n")
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn no_reader_leaves_only_the_password() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let (code, out) = lock(home.path(), &bus, "finger");
    assert_eq!(code, Some(2));
    assert!(out.starts_with("Off(\"no fingerprint reader"), "{out}");
}

#[test]
fn check_prints_the_reader_and_fingers() {
    let (home, bus) = (tempfile::tempdir().unwrap(), bus());
    let (_fake, calls) = fprintd(&bus, &["right-index-finger"], &[]);
    let (code, out) = lock(home.path(), &bus, "check");
    assert_eq!(code, Some(2), "no compositor here\n{out}");
    assert!(out.contains("reader\tFake reader (press)"), "{out}");
    assert!(out.contains("fingers\tright-index-finger"), "{out}");
    assert!(out.contains("compositor\tnone"), "{out}");
    assert!(calls.lock().unwrap().is_empty());
}

fn logs(dir: &Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            text.push_str(&logs(&path));
        } else if path.extension().is_some_and(|e| e == "log") {
            text.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    text
}

fn password(home: &Path, typed: &str) -> Output {
    let pam = home.join("pam.d");
    std::fs::create_dir_all(&pam).unwrap();
    let script = home.join("expect.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\n[ \"$(tr -d '\\000')\" = {CANARY} ]\n"),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(
        pam.join("glass-shell-lock"),
        format!(
            "auth [success=done default=ignore] pam_exec.so expose_authtok quiet {}\nauth requisite pam_deny.so\n",
            script.display()
        ),
    )
    .unwrap();
    let mut command = Command::new("unshare");
    command
        .args(["--user", "--map-root-user", "--mount", "sh", "-c"])
        .arg("mount --bind \"$1\" /etc/pam.d && exec \"$2\" auth")
        .arg("sh")
        .arg(&pam)
        .arg(LOCK)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    environment(&mut command, home, "unix:path=/nonexistent");
    let mut child = command.spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{typed}").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn pam_accepts_only_the_right_password_and_never_logs_it() {
    let wrong = format!("{CANARY}-wrong");
    for (typed, code, said) in [(CANARY, 0, "accepted"), (wrong.as_str(), 2, "refused")] {
        let home = tempfile::tempdir().unwrap();
        let done = password(home.path(), typed);
        let out = String::from_utf8_lossy(&done.stdout);
        let err = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(code), "{out}{err}");
        assert_eq!(out, format!("glass-shell-lock\t{said}\n"), "{err}");
        let log = logs(home.path());
        assert!(
            log.contains("PAM glass-shell-lock: authenticating"),
            "{log}"
        );
        for text in [log.as_str(), &out, &err] {
            assert!(!text.contains(CANARY), "the password leaked: {text}");
        }
    }
}
