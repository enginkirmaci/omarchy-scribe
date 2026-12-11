//! T26: `scribe copy-last` and `scribe paste-last` from the history file.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

struct Env {
    _dir: TempDir,
    root: PathBuf,
}

impl Env {
    fn new(entry_text: Option<&str>) -> Self {
        let entries: Vec<(&str, &str)> = match entry_text {
            Some(text) => vec![("1", text)],
            None => Vec::new(),
        };
        Self::with_entries(&entries)
    }

    /// One history file holding `(id, text)` entries in the order given, so
    /// `--id` can reach past the newest one.
    fn with_entries(entries: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        for name in ["home", "data", "config", "run", "bin"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let history = root.join("data/omarchy-scribe/history.json");
        fs::create_dir_all(history.parent().unwrap()).unwrap();
        let rendered: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(index, (id, text))| {
                format!(
                    r#"{{"id":"{id}","started_at":{},"ended_at":{},"model":"m","language":"tr","text":{},"duration_ms":1000}}"#,
                    index + 1,
                    index + 2,
                    serde_json::to_string(text).unwrap()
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

    fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    fn install(&self, name: &str, body: &str) {
        let path = self.bin().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_scribe"))
            .args(args)
            .env("HOME", self.root.join("home"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("PATH", self.bin())
            .output()
            .unwrap()
    }
}

#[test]
fn copy_last_puts_the_newest_transcript_on_the_clipboard() {
    let env = Env::new(Some("merhaba dünya"));
    env.install(
        "wl-copy",
        &format!("/bin/cat > {}", env.root.join("clip").display()),
    );

    let output = env.run(&["copy-last"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(env.log("clip"), "merhaba dünya");
}

#[test]
fn paste_last_pastes_once_through_the_universal_helper() {
    let env = Env::new(Some("günaydın"));
    env.install(
        "omarchy-clipboard-paste-text",
        &format!(
            "printf '%s\\n' \"$*\" >> {}",
            env.root.join("paste").display()
        ),
    );

    let output = env.run(&["paste-last"]);
    assert!(output.status.success(), "{output:?}");
    let log = env.log("paste");
    assert!(log.contains("--universal"), "{log}");
    assert!(log.contains("günaydın"), "{log}");
}

#[test]
fn an_empty_history_says_so_and_exits_non_zero() {
    let env = Env::new(None);
    let output = env.run(&["paste-last"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no transcript"), "{stderr}");
}

#[test]
fn an_id_selects_an_older_entry_instead_of_the_newest() {
    let env = Env::with_entries(&[("old", "birinci"), ("new", "ikinci")]);
    env.install(
        "omarchy-clipboard-paste-text",
        &format!(
            "printf '%s\\n' \"$*\" >> {}",
            env.root.join("paste").display()
        ),
    );
    env.install(
        "wl-copy",
        &format!("/bin/cat > {}", env.root.join("clip").display()),
    );

    let output = env.run(&["paste-last", "--id", "old"]);
    assert!(output.status.success(), "{output:?}");
    let log = env.log("paste");
    assert!(log.contains("birinci"), "{log}");
    assert!(!log.contains("ikinci"), "{log}");

    let output = env.run(&["copy-last", "--id", "new"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(env.log("clip"), "ikinci");
}

#[test]
fn an_unknown_id_names_the_id_and_exits_non_zero() {
    let env = Env::new(Some("merhaba"));
    let output = env.run(&["paste-last", "--id", "yok"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no history entry with id `yok`"),
        "{stderr}"
    );
}

#[test]
fn a_missing_id_value_is_a_usage_error() {
    let env = Env::new(Some("merhaba"));
    let output = env.run(&["copy-last", "--id"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--id needs an entry id"), "{stderr}");
}
