use std::path::Path;
use std::process::{Command, Output};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_osd"))
        .args(args)
        .env_clear()
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("GLASS_SHELL_LOG", "trace")
        .output()
        .unwrap()
}

#[test]
fn read_prints_the_backlight_and_says_the_sound_server_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("sys/class/backlight/gpu");
    std::fs::create_dir_all(&dir).unwrap();
    for (file, value) in [
        ("type", "raw"),
        ("brightness", "30"),
        ("max_brightness", "120"),
    ] {
        std::fs::write(dir.join(file), value).unwrap();
    }
    let sysfs = root.path().join("sys");
    let out = run(
        root.path(),
        &["read", "--json", "--sysfs", sysfs.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(2));
    let read: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(read["cards"][0]["kind"], "brightness");
    assert_eq!(read["cards"][0]["percent"], 25);
    assert_eq!(read["backlight"]["chosen"]["name"], "gpu");
    assert!(read["sound_error"].is_string());
    let log = std::fs::read_to_string(root.path().join("data/glass-shell/logs/osd_rCURRENT.log"))
        .unwrap();
    assert!(log.contains("backlight gpu (Raw) 30/120"), "{log}");
}

#[test]
fn settings_are_kept_and_checked() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        run(root.path(), &["config", "set", "osd.timeout_ms", "900"])
            .status
            .success()
    );
    let got = run(root.path(), &["config", "get", "osd.timeout_ms"]);
    assert_eq!(String::from_utf8_lossy(&got.stdout), "900\n");
    let bad = run(root.path(), &["config", "set", "osd.width", "0"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn an_unknown_argument_does_not_start_the_overlay() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(run(root.path(), &["--nope"]).status.code(), Some(2));
    assert!(run(root.path(), &["--help"]).status.success());
    assert!(!root.path().join("data").exists());
}
