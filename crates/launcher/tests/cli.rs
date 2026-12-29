use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(root: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_launcher"))
        .args(args)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_DATA_DIRS", root.join("system"))
        .env("GLASS_SHELL_LOG", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn entry(root: &Path, name: &str, body: &str) {
    let dir = root.join("system/applications");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(name),
        format!("[Desktop Entry]\nType=Application\n{body}"),
    )
    .unwrap();
}

#[test]
fn run_takes_a_command_line_and_never_logs_it() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("canary-marker");
    let ran = run(
        root.path(),
        &["run", &format!("touch {}", marker.display())],
        "",
    );
    assert!(ran.status.success(), "{ran:?}");
    for _ in 0..200 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(marker.exists());
    assert!(!String::from_utf8_lossy(&ran.stderr).contains("canary-marker"));
    assert!(!run(root.path(), &["run", "  "], "").status.success());
}

#[test]
fn list_filter_and_launch_work_without_a_window() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("marker");
    entry(
        root.path(),
        "touch.desktop",
        &format!("Name=Toucher\nExec=touch {}\n", marker.display()),
    );
    entry(root.path(), "other.desktop", "Name=Other\nExec=true\n");
    let listed = run(root.path(), &["list"], "");
    assert_eq!(stdout(&listed), "other\tOther\ntouch\tToucher\n");
    let found = run(root.path(), &["filter", "touc", "--json"], "");
    let found: serde_json::Value = serde_json::from_str(&stdout(&found)).unwrap();
    assert_eq!(found[0]["id"], "touch");
    assert_eq!(
        run(root.path(), &["filter", "qqq"], "").status.code(),
        Some(1)
    );
    assert!(run(root.path(), &["plan", "touch"], "").status.success());
    assert!(!marker.exists());
    assert!(run(root.path(), &["launch", "touch"], "").status.success());
    for _ in 0..200 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(marker.exists());
    assert_eq!(
        run(root.path(), &["launch", "nope"], "").status.code(),
        Some(2)
    );
    let log = std::fs::read_to_string(
        root.path()
            .join("data/glass-shell/logs/launcher_rCURRENT.log"),
    )
    .unwrap();
    assert!(log.contains("launched touch as touch pid"), "{log}");
    assert!(log.contains("no app nope"), "{log}");
}

#[test]
fn lines_and_queries_never_reach_the_log_or_stderr() {
    let root = tempfile::tempdir().unwrap();
    let lines = "1\tcanary-line-7f3a\n2\tplain\n";
    let ranked = run(root.path(), &["filter", "--dmenu", "canary-line"], lines);
    assert_eq!(stdout(&ranked), "1\tcanary-line-7f3a\n");
    run(root.path(), &["filter", "canary-query-9b1c"], "");
    let opened = run(root.path(), &["--dmenu"], lines);
    assert_eq!(opened.status.code(), Some(2), "there is no compositor here");
    let mut seen = String::new();
    for o in [&ranked, &opened] {
        seen += &String::from_utf8_lossy(&o.stderr);
    }
    let logs = root.path().join("data/glass-shell/logs");
    for file in std::fs::read_dir(logs).unwrap() {
        seen += &std::fs::read_to_string(file.unwrap().path()).unwrap();
    }
    assert!(seen.contains("read 2 lines"));
    for canary in ["canary-line", "canary-query"] {
        assert!(!seen.contains(canary), "{seen}");
    }
}

#[test]
fn the_config_file_seeds_and_the_cli_changes_the_store() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("seed.toml");
    std::fs::write(&file, "[launcher]\nrows = 3\n").unwrap();
    let path = file.to_str().unwrap();
    let get = |args: &[&str]| stdout(&run(root.path(), args, ""));
    assert_eq!(
        get(&["--config", path, "config", "get", "launcher.rows"]),
        "3\n"
    );
    assert!(
        run(root.path(), &["config", "set", "launcher.rows", "5"], "")
            .status
            .success()
    );
    assert_eq!(
        get(&["--config", path, "config", "get", "launcher.rows"]),
        "5\n"
    );
    let bad = run(root.path(), &["config", "set", "launcher.rowz", "5"], "");
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("launcher.rowz"));
}

#[test]
fn help_and_unknown_arguments_start_nothing() {
    let root = tempfile::tempdir().unwrap();
    assert!(run(root.path(), &["--help"], "").status.success());
    assert_eq!(run(root.path(), &["--nonsense"], "").status.code(), Some(2));
    assert_eq!(run(root.path(), &["nonsense"], "").status.code(), Some(2));
    assert!(!root.path().join("data").exists());
}
