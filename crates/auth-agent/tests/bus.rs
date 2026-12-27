use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use futures_lite::future::block_on;
use zbus::Connection;
use zbus::message::Header;
use zbus_polkit::policykit1::{AuthenticationAgentProxy, Identity, Subject};

const WAIT: Duration = Duration::from_secs(20);
const HELPER: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";
const NAMESPACE: &str = r#"mount --bind "$1" "$2" && cmp -s "$1" "$2" && shift 2 && exec "$@""#;

struct Authority {
    registered: mpsc::Sender<(String, String, String)>,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    fn register_authentication_agent(
        &self,
        subject: Subject<'_>,
        _locale: &str,
        object_path: &str,
        #[zbus(header)] header: Header<'_>,
    ) {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let session = subject.session_id().unwrap_or_default().to_string();
        let _ = self
            .registered
            .send((sender, session, object_path.to_string()));
    }
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_bus() -> (Killed, String) {
    let mut bus = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon");
    let mut address = String::new();
    BufReader::new(bus.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    (Killed(bus), address.trim().to_string())
}

struct Rig {
    _bus: Killed,
    polkitd: Connection,
    registered: mpsc::Receiver<(String, String, String)>,
    agent: Killed,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    sender: String,
    path: String,
    seen: Vec<String>,
    home: tempfile::TempDir,
}

fn start_polkitd(address: &str, registered: mpsc::Sender<(String, String, String)>) -> Connection {
    block_on(async {
        zbus::connection::Builder::address(address)
            .name("org.freedesktop.PolicyKit1")
            .serve_at(
                "/org/freedesktop/PolicyKit1/Authority",
                Authority { registered },
            )
            .build()
            .await
    })
    .unwrap()
}

impl Rig {
    fn new() -> Rig {
        let home = tempfile::tempdir().unwrap();
        let (bus, address) = private_bus();
        let (tx, registered) = mpsc::channel();
        let polkitd = start_polkitd(&address, tx);
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-helper.sh");
        let mut agent = Command::new("unshare")
            .args(["--user", "--map-current-user", "--keep-caps", "--mount"])
            .args(["sh", "-c", NAMESPACE, "sh"])
            .arg(helper)
            .args([HELPER, env!("CARGO_BIN_EXE_auth-agent"), "--headless"])
            .env("DBUS_SYSTEM_BUS_ADDRESS", &address)
            .env("XDG_SESSION_ID", "test-session")
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("XDG_DATA_HOME", home.path().join("data"))
            .env("GLASS_SHELL_LOG", "trace")
            .env_remove("GLASS_SHELL_CONFIG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("unshare");
        let stdin = agent.stdin.take();
        let stdout = BufReader::new(agent.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        let mut stderr = agent.stderr.take().unwrap();
        let kept = home.path().join("stderr");
        std::thread::spawn(move || {
            let mut file = std::fs::File::create(kept).unwrap();
            let _ = std::io::copy(&mut stderr, &mut file);
        });
        let (sender, session, path) = registered
            .recv_timeout(WAIT)
            .expect("the agent registers with polkit");
        assert_eq!(session, "test-session");
        Rig {
            _bus: bus,
            polkitd,
            registered,
            agent: Killed(agent),
            stdin,
            lines,
            sender,
            path,
            seen: Vec::new(),
            home,
        }
    }

    fn begin(&self, cookie: &str) -> std::thread::JoinHandle<Result<(), String>> {
        let (polkitd, sender, path, cookie) = (
            self.polkitd.clone(),
            self.sender.clone(),
            self.path.clone(),
            cookie.to_string(),
        );
        std::thread::spawn(move || {
            block_on(async {
                let agent = AuthenticationAgentProxy::builder(&polkitd)
                    .destination(sender)
                    .path(path)
                    .build()
                    .await?;
                let uid = nix::unistd::getuid().as_raw();
                let details = HashMap::from([("program".into(), "/usr/bin/canary-program".into())]);
                agent
                    .begin_authentication(
                        "org.example.test",
                        "Authentication is needed to test",
                        "",
                        &details,
                        &cookie,
                        &[Identity::new_for_unix_user(uid)],
                    )
                    .await?;
                Ok::<_, zbus_polkit::policykit1::Error>(())
            })
            .map_err(|e| e.to_string())
        })
    }

    fn cancel(&self, cookie: &str) {
        block_on(async {
            AuthenticationAgentProxy::builder(&self.polkitd)
                .destination(self.sender.clone())
                .path(self.path.clone())
                .build()
                .await
                .unwrap()
                .cancel_authentication(cookie)
                .await
                .unwrap();
        })
    }

    fn until(&mut self, want: &str) {
        loop {
            let line = self.lines.recv_timeout(WAIT).unwrap_or_else(|_| {
                panic!("no {want:?} after {:?}\n{}", self.seen, self.written())
            });
            self.seen.push(line.clone());
            if line.starts_with(want) {
                return;
            }
        }
    }

    fn answer(&mut self, text: &str) {
        writeln!(self.stdin.as_mut().unwrap(), "{text}").unwrap();
    }

    fn written(&self) -> String {
        let logs = self.home.path().join("data/glass-shell/logs");
        let mut all = String::new();
        if let Ok(files) = std::fs::read_dir(logs) {
            for f in files {
                all += &std::fs::read_to_string(f.unwrap().path()).unwrap();
            }
        }
        if let Ok(mut f) = std::fs::File::open(self.home.path().join("stderr")) {
            let _ = f.read_to_string(&mut all);
        }
        all
    }
}

#[test]
fn polkit_requests_are_answered_through_the_helper_without_logging_secrets() {
    let mut rig = Rig::new();

    let call = rig.begin("canary-cookie-one");
    rig.until("prompt\tPassword");
    rig.answer("canary-wrong-password");
    rig.until("error\t");
    rig.until("prompt\tPassword");
    rig.answer("canary-right-password");
    rig.until("result\tAuthenticated");
    assert_eq!(call.join().unwrap(), Ok(()));
    assert!(
        rig.seen
            .iter()
            .any(|l| l == "info\tPlace your finger on the reader")
    );

    let call = rig.begin("canary-cookie-two");
    rig.until("prompt\tPassword");
    let queued = rig.begin("canary-cookie-queued");
    std::thread::sleep(Duration::from_millis(300));
    rig.cancel("canary-cookie-queued");
    let refused = queued.join().unwrap().unwrap_err();
    assert!(refused.contains("Cancelled"), "{refused}");
    rig.answer("canary-right-password");
    rig.until("result\tAuthenticated");
    assert_eq!(call.join().unwrap(), Ok(()));

    block_on(rig.polkitd.release_name("org.freedesktop.PolicyKit1")).unwrap();
    block_on(rig.polkitd.request_name("org.freedesktop.PolicyKit1")).unwrap();
    let (again, ..) = rig
        .registered
        .recv_timeout(WAIT)
        .expect("the agent registers again when polkit restarts");
    assert_eq!(again, rig.sender);

    let call = rig.begin("canary-cookie-three");
    rig.until("prompt\tPassword");
    drop(rig.stdin.take());
    rig.until("result\tDismissed");
    let refused = call.join().unwrap().unwrap_err();
    assert!(refused.contains("Cancelled"), "{refused}");
    assert!(rig.agent.0.try_wait().unwrap().is_none());

    let written = rig.written();
    assert!(written.contains("TRACE"), "the log is at trace");
    assert!(written.contains("org.example.test ended Authenticated"));
    for canary in [
        "canary-wrong-password",
        "canary-right-password",
        "canary-cookie",
        "canary-program",
    ] {
        let leaks: Vec<_> = written.lines().filter(|l| l.contains(canary)).collect();
        assert!(
            leaks.is_empty(),
            "{canary}: {} lines, first {:?}",
            leaks.len(),
            leaks.first()
        );
    }
}
