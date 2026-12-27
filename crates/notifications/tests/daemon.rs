use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy, connection};
use zbus::zvariant::Value;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const WAIT: Duration = Duration::from_secs(20);

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Desk {
    root: tempfile::TempDir,
    address: String,
    _bus: Killed,
}

impl Desk {
    fn new() -> Desk {
        let root = tempfile::tempdir().unwrap();
        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .arg(format!(
                "--address=unix:path={}",
                root.path().join("bus").display()
            ))
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Desk {
            root,
            address: address.trim().into(),
            _bus: Killed(bus),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_notifications"));
        let at = |name: &str| self.root.path().join(name);
        c.args(args)
            .env_clear()
            .env("HOME", self.root.path())
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_RUNTIME_DIR", self.root.path())
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .env("GLASS_SHELL_LOG", "trace")
            .stdin(Stdio::null());
        c
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        let out = self.cli(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn connect(&self) -> Connection {
        connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .unwrap()
    }

    fn start(&self) -> Killed {
        let child = self
            .command(&[])
            .stderr(std::fs::File::create(self.root.path().join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let bus = self.connect();
        let started = Instant::now();
        let driver = zbus::blocking::fdo::DBusProxy::new(&bus).unwrap();
        while !driver.name_has_owner(NAME.try_into().unwrap()).unwrap() {
            assert!(started.elapsed() < WAIT, "the daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Killed(child)
    }

    fn written(&self) -> String {
        let logs = self.root.path().join("data/glass-shell/logs");
        let mut all = read(&self.root.path().join("stderr"));
        for f in std::fs::read_dir(logs).unwrap() {
            all.push_str(&read(&f.unwrap().path()));
        }
        all
    }
}

fn read(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}

fn signals(bus: &Connection) -> Receiver<(String, u32, String)> {
    let proxy = Proxy::new(bus, NAME, PATH, NAME).unwrap();
    let all = proxy.receive_all_signals().unwrap();
    let (send, got) = channel();
    std::thread::spawn(move || {
        for message in all {
            let member = message.header().member().unwrap().to_string();
            let body = message.body();
            let (id, detail) = match member.as_str() {
                "ActionInvoked" => body.deserialize::<(u32, String)>().unwrap(),
                _ => {
                    let (id, reason): (u32, u32) = body.deserialize().unwrap();
                    (id, reason.to_string())
                }
            };
            if send.send((member, id, detail)).is_err() {
                break;
            }
        }
    });
    got
}

fn notify(
    bus: &Connection,
    replaces: u32,
    summary: &str,
    body: &str,
    actions: &[&str],
    urgency: u8,
    expire: i32,
) -> u32 {
    let hints = HashMap::from([("urgency", Value::U8(urgency))]);
    Proxy::new(bus, NAME, PATH, NAME)
        .unwrap()
        .call(
            "Notify",
            &(
                "canary-app",
                replaces,
                "canary-icon",
                summary,
                body,
                actions,
                hints,
                expire,
            ),
        )
        .unwrap()
}

#[test]
fn the_daemon_serves_the_spec_and_the_cli_and_logs_no_content() {
    let desk = Desk::new();
    let none = desk.cli(&["list"]);
    assert_eq!(none.status.code(), Some(2), "{none:?}");
    let _daemon = desk.start();
    let bus = desk.connect();
    let got = signals(&bus);
    let server = Proxy::new(&bus, NAME, PATH, NAME).unwrap();
    let info: (String, String, String, String) = server.call("GetServerInformation", &()).unwrap();
    assert_eq!((info.0.as_str(), info.3.as_str()), ("glass-shell", "1.2"));
    let caps: Vec<String> = server.call("GetCapabilities", &()).unwrap();
    assert_eq!(caps, ["actions", "body"]);

    let actions = ["default", "canary-open", "canary-key", "canary-label"];
    let first = notify(
        &bus,
        0,
        "canary-summary",
        "<b>canary-body</b>",
        &actions,
        1,
        0,
    );
    let again = notify(
        &bus,
        first,
        "canary-replaced",
        "canary-body",
        &actions,
        1,
        0,
    );
    assert_eq!(again, first);
    let second = notify(&bus, 0, "canary-second", "", &[], 1, 0);
    let brief = notify(&bus, 0, "canary-brief", "", &[], 1, 50);
    let closed = |id: u32, reason: u32| ("NotificationClosed".to_string(), id, reason.to_string());
    assert_eq!(got.recv_timeout(WAIT).unwrap(), closed(brief, 1));

    let listed = desk.text(&["list"]);
    let ids: Vec<_> = listed
        .lines()
        .map(|l| l.split('\t').next().unwrap())
        .collect();
    assert_eq!(ids, [second.to_string(), first.to_string()]);
    assert!(listed.contains("canary-replaced\tcanary-body\tdefault,canary-key"));

    desk.text(&["action", &first.to_string(), "canary-key"]);
    assert_eq!(
        got.recv_timeout(WAIT).unwrap(),
        ("ActionInvoked".into(), first, "canary-key".into())
    );
    assert_eq!(got.recv_timeout(WAIT).unwrap(), closed(first, 2));
    desk.text(&["dismiss", &second.to_string()]);
    assert_eq!(got.recv_timeout(WAIT).unwrap(), closed(second, 2));
    assert_eq!(desk.cli(&["dismiss", "999"]).status.code(), Some(1));

    let third = notify(&bus, 0, "canary-third", "", &[], 1, 0);
    server
        .call::<_, _, ()>("CloseNotification", &(third,))
        .unwrap();
    assert_eq!(got.recv_timeout(WAIT).unwrap(), closed(third, 3));

    let history: serde_json::Value =
        serde_json::from_str(&desk.text(&["history", "--json"])).unwrap();
    let kept: Vec<u64> = history
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_u64().unwrap())
        .collect();
    assert_eq!(kept, [third, second, first, brief].map(u64::from));

    desk.text(&["pause"]);
    notify(&bus, 0, "canary-held", "", &[], 1, -1);
    assert!(
        desk.text(&["check"])
            .contains("paused true, open 0, held 1, history 4")
    );
    desk.text(&["resume"]);
    desk.text(&["dismiss", "--all"]);
    desk.text(&["forget", &second.to_string()]);
    desk.text(&["forget", "--all"]);
    assert_eq!(desk.text(&["history"]), "");

    let written = desk.written();
    assert!(written.contains("serving org.freedesktop.Notifications"));
    assert!(written.contains(&format!("notification {first}: Normal")));
    let leaks: Vec<_> = written.lines().filter(|l| l.contains("canary-")).collect();
    assert!(
        leaks.is_empty(),
        "{} lines, first {:?}",
        leaks.len(),
        leaks.first()
    );
}

#[test]
fn a_second_daemon_refuses_to_start_and_says_why() {
    let desk = Desk::new();
    let _daemon = desk.start();
    let second = desk.cli(&[]);
    assert_eq!(second.status.code(), Some(2));
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(said.contains("another notification daemon"), "{said}");
}
