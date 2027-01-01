use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bar"))
        .args(args)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("HYPRLAND_INSTANCE_SIGNATURE", "fake")
        .env("GLASS_SHELL_LOG", "trace")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn answer(request: &str) -> String {
    let json = request.trim_start_matches("j/").trim_end();
    let workspace = |id: i32| {
        format!(
            r#"{{"id":{id},"name":"{id}","monitor":"DP-9","monitorID":0,"windows":1,"hasfullscreen":false,"lastwindow":"0xabc","lastwindowtitle":"canary-title"}}"#
        )
    };
    match json {
        "monitors all" => r#"[{"id":0,"name":"DP-9","description":"d","make":"m","model":"m","serial":"","width":1920,"height":1080,"refreshRate":60.0,"x":0,"y":0,"activeWorkspace":{"id":2,"name":"2"},"specialWorkspace":{"id":0,"name":""},"reserved":[0,0,0,0],"scale":1.0,"transform":0,"focused":true,"dpmsStatus":true,"vrr":false,"disabled":false}]"#.into(),
        "workspaces" => format!("[{},{}]", workspace(2), workspace(1)),
        "activewindow" => r#"{"address":"0xabc","mapped":true,"hidden":false,"at":[0,0],"size":[1,1],"workspace":{"id":2,"name":"2"},"floating":false,"fullscreen":0,"fullscreenClient":0,"monitor":0,"class":"c","title":"canary-title","initialClass":"c","initialTitle":"c","pid":1,"xwayland":false,"pinned":false,"grouped":[],"tags":[],"swallowing":"0x0","focusHistoryID":0}"#.into(),
        _ => "ok".into(),
    }
}

fn fake_hyprland(root: &Path) -> Arc<Mutex<Vec<String>>> {
    let dir = root.join("hypr/fake");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = [0u8; 4096];
            let n = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            log.lock().unwrap().push(request.clone());
            stream.write_all(answer(&request).as_bytes()).unwrap();
        }
    });
    seen
}

#[test]
fn network_prints_what_was_read_and_says_when_networkmanager_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let told = run(dir.path(), &["network"]);
    let text = String::from_utf8_lossy(&told.stdout);
    assert!(text.contains("wifi\tfailed: NetworkManager"), "{text}");
    assert!(text.contains("network\tdefault route"), "{text}");
    assert!(!told.status.success());
    let json = run(dir.path(), &["network", "--json"]);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"wifi\""));
}

#[test]
fn bluetooth_says_when_bluez_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let told = run(dir.path(), &["bluetooth"]);
    let text = String::from_utf8_lossy(&told.stdout);
    assert!(text.contains("bluetooth\tfailed: BlueZ"), "{text}");
    assert!(!told.status.success());
    let json = run(dir.path(), &["bluetooth", "--json"]);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"failed\""));
}

#[test]
fn pages_are_listed_and_drawn_to_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let listed = run(dir.path(), &["pages"]);
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout),
        "network\tNetwork\nbluetooth\tBluetooth\nsound\tSound\npower\tPower\nmedia\tMedia\ndemo\tDemo\n"
    );
    let json = run(dir.path(), &["pages", "--json"]);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"demo\""));
    let silent = run(dir.path(), &["audio"]);
    assert!(!silent.status.success(), "{silent:?}");
    let why = String::from_utf8_lossy(&silent.stderr);
    assert!(why.contains("PulseAudio"), "{why}");
    let file = dir.path().join("demo.png");
    let drawn = run(dir.path(), &["pages", "demo", file.to_str().unwrap()]);
    assert!(drawn.status.success(), "{drawn:?}");
    assert!(std::fs::metadata(&file).unwrap().len() > 1000);
    assert!(
        !run(dir.path(), &["pages", "nope", "x.png"])
            .status
            .success()
    );
}

#[test]
fn devices_says_what_could_not_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let read = run(dir.path(), &["devices"]);
    assert_eq!(read.status.code(), Some(1), "{read:?}");
    let text = String::from_utf8_lossy(&read.stdout);
    for part in ["screens", "profiles", "battery", "actions", "players"] {
        assert!(text.lines().any(|l| l.starts_with(part)), "{part}: {text}");
    }
    assert!(text.contains("profiles\tfailed: "), "{text}");
    let json = run(dir.path(), &["devices", "--json"]);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"players\""));
}

#[test]
fn still_draws_the_bar_to_a_file_and_refuses_a_bad_size() {
    let root = tempfile::tempdir().unwrap();
    fake_hyprland(root.path());
    let file = root.path().join("bar.png");
    let path = file.to_str().unwrap();
    let out = run(
        root.path(),
        &["still", path, "--width", "900", "--scale", "2"],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    for want in ["gauge\tCPU", "gauge\tRAM", "wrote\t"] {
        assert!(text.contains(want), "{want:?} missing from\n{text}");
    }
    let picture = image::open(&file).unwrap().to_rgba8();
    assert_eq!(picture.width(), 1800);
    let first = picture.get_pixel(0, 0);
    assert!(picture.pixels().any(|p| p != first));
    for bad in [["--width", "0"], ["--scale", "0"]] {
        let out = run(root.path(), &[&["still", path], &bad[..]].concat());
        assert!(!out.status.success(), "{bad:?}");
    }
}

#[test]
fn check_prints_what_each_item_read_and_fails_for_the_ones_it_could_not() {
    let root = tempfile::tempdir().unwrap();
    fake_hyprland(root.path());
    let out = run(root.path(), &["check"]);
    let text = String::from_utf8_lossy(&out.stdout);
    for want in [
        "desktop\tmonitor DP-9 shows 2, focused",
        "desktop\tworkspace 1 on DP-9 with 1 windows",
        "desktop\ttitle \"canary-title\"",
        "tray\tfailed:",
        "network\tdefault route",
        "audio\tfailed:",
        "bluetooth\tfailed:",
        "battery\tfailed:",
        "clock\t",
    ] {
        assert!(text.contains(want), "{want:?} missing from\n{text}");
    }
    assert_eq!(out.status.code(), Some(2));
    let json = run(root.path(), &["check", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["items"]["desktop"]["ready"]["title"], "canary-title");
    let logs = root.path().join("data/glass-shell/logs/bar_rCURRENT.log");
    let log = std::fs::read_to_string(logs).unwrap();
    assert!(log.contains("bar 0.1.0"), "{log}");
}

#[test]
fn do_asks_hyprland_and_keeps_copied_text_out_of_the_log() {
    let root = tempfile::tempdir().unwrap();
    let seen = fake_hyprland(root.path());
    assert!(run(root.path(), &["do", "workspace", "3"]).status.success());
    assert!(
        run(root.path(), &["do", "workspace-step", "-1"])
            .status
            .success()
    );
    let asked = seen.lock().unwrap().join("\n");
    assert!(asked.contains("dispatch workspace 3"), "{asked}");
    assert!(asked.contains("dispatch workspace e-1"), "{asked}");
    let copy = run(root.path(), &["do", "copy", "canary-secret"]);
    assert_eq!(copy.status.code(), Some(2));
    let logs = root.path().join("data/glass-shell/logs/bar_rCURRENT.log");
    let log = std::fs::read_to_string(logs).unwrap();
    assert!(!log.contains("canary-secret"), "{log}");
}

#[test]
fn an_unknown_argument_never_starts_the_bar() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(run(root.path(), &["--nope"]).status.code(), Some(2));
    assert!(run(root.path(), &["--help"]).status.success());
    assert!(!root.path().join("data").exists());
}
