use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const LOCK: &str = env!("CARGO_BIN_EXE_lock");
const PATIENCE: Duration = Duration::from_secs(60);

struct Sway {
    child: Child,
    dir: tempfile::TempDir,
}

impl Drop for Sway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = get() {
            return found;
        }
        assert!(started.elapsed() < PATIENCE, "no {what} after {PATIENCE:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn clean(program: &str, home: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home)
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent");
    command
}

fn socket(dir: &Path, prefix: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).unwrap().find_map(|entry| {
        let path = entry.unwrap().path();
        let name = path.file_name()?.to_str()?.to_string();
        (name.starts_with(prefix) && !name.ends_with(".lock")).then_some(path)
    })
}

fn sway(outputs: u32) -> Sway {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("sway.conf");
    std::fs::write(&config, "xwayland disable\n").unwrap();
    let child = clean("sway", dir.path())
        .env("WLR_BACKENDS", "headless")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("WLR_HEADLESS_OUTPUTS", outputs.to_string())
        .arg("-c")
        .arg(&config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("these tests need sway");
    let sway = Sway { child, dir };
    wait_for("sway socket", || socket(sway.dir.path(), "wayland-"));
    sway
}

impl Sway {
    fn lock(&self, args: &[&str]) -> Command {
        let mut command = clean(LOCK, self.dir.path());
        let wayland = socket(self.dir.path(), "wayland-").unwrap();
        command
            .env("WAYLAND_DISPLAY", wayland)
            .arg("--software")
            .args(args);
        command
    }

    fn daemonize(&self) -> Option<i32> {
        let mut child = self
            .lock(&["-f"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_for("answer from lock -f", || child.try_wait().unwrap()).code()
    }

    fn data(&self) -> PathBuf {
        let data = self.dir.path().join(".local/share/glass-shell");
        std::fs::create_dir_all(&data).unwrap();
        data
    }
}

type Damage = (&'static str, fn(&Sway));

fn store(sway: &Sway, key: &str, value: &str) {
    let set = sway
        .lock(&["config", "set", "lock.width", "400"])
        .status()
        .unwrap();
    assert!(set.success());
    rusqlite::Connection::open(sway.data().join("config.db"))
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO setting (key, value) VALUES (?1, ?2)",
            [key, value],
        )
        .unwrap();
}

const DAMAGE: [Damage; 8] = [
    ("nothing", |_| {}),
    ("a corrupt store", |s| {
        std::fs::write(s.data().join("config.db"), "not a database".repeat(100)).unwrap();
    }),
    ("an unreadable store", |s| {
        std::fs::create_dir(s.data().join("config.db")).unwrap();
    }),
    ("a log directory that cannot be made", |s| {
        std::fs::write(s.data().join("logs"), "").unwrap();
    }),
    ("a PAM service that does not exist", |s| {
        let set = s
            .lock(&["config", "set", "lock.pam_service", "no-such-service"])
            .status()
            .unwrap();
        assert!(set.success());
    }),
    ("a config file that does not parse", |s| {
        let dir = s.dir.path().join(".config/glass-shell");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "[lock\nwidth = ").unwrap();
    }),
    ("a stored setting of the wrong type", |s| {
        store(s, "lock.width", "\"wide\"");
    }),
    ("a theme that does not exist", |s| {
        store(s, "theme.colors.no_such_colour", "\"#zz\"");
    }),
];

#[test]
fn the_screen_locks_whatever_is_broken() {
    for (what, damage) in DAMAGE {
        let sway = sway(1);
        damage(&sway);
        assert_eq!(sway.daemonize(), Some(0), "with {what}");
        assert_eq!(sway.daemonize(), Some(2), "not held with {what}");
    }
}

#[test]
fn locking_with_no_output_returns() {
    let sway = sway(0);
    assert_eq!(sway.daemonize(), Some(0));
}

#[test]
fn a_killed_lock_screen_can_be_replaced() {
    let sway = sway(2);
    let mut first = sway
        .lock(&["--report-locked"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(first.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "locked\n");
    first.kill().unwrap();
    first.wait().unwrap();
    assert_eq!(sway.daemonize(), Some(0));
}
