//! T28: `scribe usage` sums the history file, without touching the network.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

struct Env {
    _dir: TempDir,
    root: PathBuf,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

impl Env {
    /// One history file with `(ended_at, duration_ms)` entries.
    fn with_entries(entries: &[(u64, u64)]) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        for name in ["home", "data", "config", "run"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let history = root.join("data/omarchy-scribe/history.json");
        fs::create_dir_all(history.parent().unwrap()).unwrap();
        let rendered: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(index, (ended_at, duration_ms))| {
                format!(
                    r#"{{"id":"{index}","started_at":{},"ended_at":{ended_at},"model":"scribe_v3_live","language":"tr","text":"merhaba","duration_ms":{duration_ms}}}"#,
                    ended_at.saturating_sub(*duration_ms)
                )
            })
            .collect();
        fs::write(
            &history,
            format!(r#"{{"version":1,"entries":[{}]}}"#, rendered.join(",")),
        )
        .unwrap();
        Self { _dir: dir, root }
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_scribe"))
            .args(args)
            .env("HOME", self.root.join("home"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .output()
            .unwrap()
    }
}

#[test]
fn usage_sums_this_month_and_all_time() {
    let now = now_ms();
    // One take now, one two months ago.
    let old = now - 60 * 24 * 60 * 60 * 1_000;
    let env = Env::with_entries(&[(now, 134_000), (old, 60_000)]);

    let output = env.run(&["usage"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("this month (UTC)"), "{stdout}");
    assert!(stdout.contains("2 min 14 s in 1 take"), "{stdout}");
    assert!(stdout.contains("3 min 14 s in 2 takes"), "{stdout}");
}

#[test]
fn usage_json_reports_both_windows() {
    let now = now_ms();
    let env = Env::with_entries(&[(now, 90_000)]);

    let output = env.run(&["usage", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["month"]["dictations"], 1);
    assert_eq!(value["month"]["duration_ms"], 90_000);
    assert_eq!(value["all"]["dictations"], 1);
    assert_eq!(value["all"]["duration_ms"], 90_000);
}

#[test]
fn an_empty_history_says_nothing_was_dictated() {
    let env = Env::with_entries(&[]);
    let output = env.run(&["usage"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.matches("no dictations yet").count(), 2, "{stdout}");
}

#[test]
fn a_missing_history_file_is_not_an_error() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let output = Command::new(env!("CARGO_BIN_EXE_scribe"))
        .arg("usage")
        .env("HOME", root.join("home"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("no dictations yet"), "{stdout}");
}

#[test]
fn an_unknown_argument_is_a_usage_error() {
    let env = Env::with_entries(&[]);
    let output = env.run(&["usage", "--nope"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown usage argument"), "{stderr}");
}
