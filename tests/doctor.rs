//! T17: `scribe doctor` against a fake PATH and temp XDG directories.
//!
//! Every external program doctor runs (`systemctl`, `busctl`, `hyprctl`,
//! `pw-record`, ...) is a temporary shell script, and `PATH` holds only that
//! directory. No real desktop, systemd, fcitx5, daemon or API is contacted;
//! the two WebSocket tests use a local server and the daemon test binds a
//! temporary Unix socket.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixListener};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use scribe::doctor::{self, Level, Options, ids};
use scribe::ipc::{LiveStatus, Response, StatusSnapshot};
use scribe::paths::Env;

/// A value that must never appear in any output.
const SECRET: &str = "test-key-do-not-print-7f3a";

const DEFAULT_LUA: &str = r#"-- test bindings
o.bind("ALT + SPACE", "Toggle dictation", "omarchy-dictation toggle")
o.bind_hold("ALT + Alt_R", "Start dictation (push-to-talk)", "omarchy-dictation start", "Stop dictation (push-to-talk)", "omarchy-dictation stop")
"#;

const HYPRCTL_BINDS: &str = r#"[
 {"modmask":1,"key":"SPACE","description":"Toggle dictation","dispatcher":"exec","arg":"omarchy-dictation toggle"},
 {"modmask":1,"key":"Alt_R","description":"Start dictation (push-to-talk)","dispatcher":"exec","arg":"omarchy-dictation start"},
 {"modmask":1,"key":"Alt_R","description":"Stop dictation (push-to-talk)","dispatcher":"exec","arg":"omarchy-dictation stop"}
]"#;

const ADAPTER_GOOD: &str = r#"set -eu
case "$1" in
  start|stop|toggle) exec scribe "$1" ;;
  *) printf 'usage: omarchy-dictation-scribe start|stop|toggle\n' >&2; exit 2 ;;
esac"#;

const ADAPTER_COLLAPSED: &str = r#"set -eu
case "$1" in
  start|stop|toggle) exec scribe toggle ;;
  *) exit 2 ;;
esac"#;

struct Fixture {
    _dir: TempDir,
    home: PathBuf,
    bin: PathBuf,
    config_home: PathBuf,
    state_home: PathBuf,
    runtime: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        let config_home = home.join(".config");
        let state_home = home.join(".local/state");
        let runtime = home.join("run");
        for path in [&home, &bin, &config_home, &state_home, &runtime] {
            fs::create_dir_all(path).unwrap();
        }
        let fixture = Self {
            _dir: dir,
            home,
            bin,
            config_home,
            state_home,
            runtime,
        };
        fixture.install_defaults();
        fixture
    }

    fn env(&self) -> Env {
        self.env_with(None)
    }

    fn env_with_key(&self) -> Env {
        self.env_with(Some(SECRET))
    }

    fn env_with(&self, key: Option<&str>) -> Env {
        let mut vars = vec![
            ("HOME".to_string(), self.home.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".to_string(),
                self.config_home.to_string_lossy().into_owned(),
            ),
            (
                "XDG_STATE_HOME".to_string(),
                self.state_home.to_string_lossy().into_owned(),
            ),
            (
                "XDG_RUNTIME_DIR".to_string(),
                self.runtime.to_string_lossy().into_owned(),
            ),
            ("PATH".to_string(), self.bin.to_string_lossy().into_owned()),
        ];
        if let Some(key) = key {
            vars.push(("ELEVENLABS_API_KEY".to_string(), key.to_string()));
        }
        Env::new(vars)
    }

    fn install_defaults(&self) {
        self.write_key(SECRET);
        self.write_backend("scribe");
        self.write(&self.lua_path(), DEFAULT_LUA);
        self.script("systemctl", &systemctl_script("active", "active"));
        self.script("busctl", &busctl_script(true, Some(true)));
        self.script("hyprctl", &hyprctl_script(HYPRCTL_BINDS));
        for program in [
            "pw-record",
            "pw-play",
            "wl-copy",
            "omarchy",
            "omarchy-clipboard-paste-text",
        ] {
            self.script(program, "exit 0");
        }
        self.script("omarchy-dictation-scribe", ADAPTER_GOOD);
    }

    fn write(&self, path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn remove_script(&self, name: &str) {
        fs::remove_file(self.bin.join(name)).unwrap();
    }

    fn write_key(&self, value: &str) {
        let path = self.key_path();
        self.write(&path, &format!("{value}\n"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn key_path(&self) -> PathBuf {
        self.config_home.join("omarchy-scribe/api-key")
    }

    fn config_path(&self) -> PathBuf {
        self.config_home.join("omarchy-scribe/config.toml")
    }

    fn write_config(&self, contents: &str) {
        self.write(&self.config_path(), contents);
    }

    fn backend_path(&self) -> PathBuf {
        self.config_home.join("omarchy/defaults/dictation")
    }

    fn write_backend(&self, value: &str) {
        self.write(&self.backend_path(), &format!("{value}\n"));
    }

    fn lua_path(&self) -> PathBuf {
        self.config_home.join("hypr/bindings.lua")
    }

    fn socket_path(&self) -> PathBuf {
        self.runtime.join("omarchy-scribe/daemon.sock")
    }

    fn recordings_dir(&self) -> PathBuf {
        self.state_home.join("omarchy-scribe/recordings")
    }

    fn history_file(&self) -> PathBuf {
        self.home.join(".local/share/omarchy-scribe/history.json")
    }
}

fn systemctl_script(fcitx: &str, scribe: &str) -> String {
    format!(
        "case \"$*\" in\n  *\"is-active omarchy-fcitx5.service\"*) printf '{fcitx}\\n' ;;\n  *\"is-active omarchy-scribe.service\"*) printf '{scribe}\\n' ;;\n  *) printf 'unknown\\n' ;;\nesac"
    )
}

fn busctl_script(loaded: bool, probe: Option<bool>) -> String {
    let introspect = if loaded {
        "printf 'io.github.omarchy.Scribe1 interface - - -\\n.CommitString method s b -\\n.SetPreedit method s b -\\n'"
    } else {
        "printf 'Failed to introspect object /scribe: Unknown object\\n' >&2; exit 1"
    };
    let call = match probe {
        Some(true) => "printf 'b true\\n'",
        Some(false) => "printf 'b false\\n'",
        None => "printf 'Call failed\\n' >&2; exit 1",
    };
    format!(
        "case \"$2\" in\n  introspect)\n    {introspect}\n    ;;\n  call)\n    {call}\n    ;;\n  *)\n    printf 'unexpected busctl arguments\\n' >&2\n    exit 2\n    ;;\nesac"
    )
}

fn hyprctl_script(binds: &str) -> String {
    format!(
        "case \"$*\" in\n  *binds*) printf '%s\\n' '{binds}' ;;\n  *) printf '{{}}\\n' ;;\nesac"
    )
}

fn hyprctl_failure() -> String {
    "printf 'HYPRLAND_INSTANCE_SIGNATURE not set\\n' >&2\nexit 1".to_string()
}

/// A daemon that answers one `status` request and stops.
async fn serve_status(socket: &Path) -> JoinHandle<()> {
    if let Some(parent) = socket.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let listener = UnixListener::bind(socket).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        let _ = lines.next_line().await;
        let status = StatusSnapshot {
            phase: "idle".to_string(),
            elapsed_ms: 0,
            phase_elapsed_ms: 0,
            model: "scribe_v3_live".to_string(),
            last_error: None,
            last_transcript: Some("this transcript must stay out of doctor".to_string()),
            spool: None,
            live: LiveStatus::default(),
        };
        let mut line = serde_json::to_string(&Response::ok(status)).unwrap();
        line.push('\n');
        let _ = writer.write_all(line.as_bytes()).await;
    })
}

async fn fake_ws_session_started() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"session_started","session_id":"s-1"}"#,
            ))
            .await
            .unwrap();
        while socket.next().await.is_some() {}
    });
    (format!("ws://{address}/v1/speech-to-text/realtime"), server)
}

async fn fake_ws_error(code: &str) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let code = code.to_string();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::text(format!(
                r#"{{"message_type":"error","error":"{code}"}}"#
            )))
            .await
            .unwrap();
        while socket.next().await.is_some() {}
    });
    (format!("ws://{address}/v1/speech-to-text/realtime"), server)
}

fn online(base: String) -> Options {
    Options {
        online: true,
        realtime_base: Some(base),
        ..Options::default()
    }
}

#[tokio::test]
async fn doctor_all_checks_pass_on_a_healthy_setup() {
    let fixture = Fixture::new();
    let server = serve_status(&fixture.socket_path()).await;

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let rendered = report.render(false);
    assert_eq!(report.exit_code(), 0, "{rendered}");
    assert!(!report.failed(), "{rendered}");
    assert!(
        report.checks.iter().all(|check| check.level == Level::Ok),
        "{rendered}"
    );
    assert_eq!(report.get(ids::DAEMON_STATUS).unwrap().level, Level::Ok);
    assert!(
        report
            .get(ids::DAEMON_STATUS)
            .unwrap()
            .message
            .contains("idle")
    );
    assert_eq!(report.get(ids::TOGGLE_BIND).unwrap().level, Level::Ok);
    assert!(report.get(ids::ALT_SPACE_UNBOUND).is_none());
    assert!(report.get(ids::INJECT_LIVE_FALLBACK).is_none());
    // The daemon's last transcript is never printed by doctor.
    assert!(!rendered.contains("this transcript must stay out of doctor"));

    server.abort();
}

#[test]
fn doctor_run_works_without_an_existing_runtime() {
    let fixture = Fixture::new();
    let report = doctor::run(&fixture.env(), &Options::default());
    assert!(!report.checks.is_empty());
    assert!(report.get(ids::CONFIG).is_some());
    // Without a daemon the socket checks fail, so this is not a clean run.
    assert_eq!(report.get(ids::DAEMON_SOCKET).unwrap().level, Level::Fail);
}

#[tokio::test]
async fn doctor_missing_key_fails_and_points_at_the_key_file() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.key_path()).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::KEY_PRESENT).unwrap();
    assert_eq!(check.level, Level::Fail);
    assert!(
        check.message.contains("no ElevenLabs API key"),
        "{}",
        check.message
    );
    assert!(check.hint.contains("api-key"), "{}", check.hint);
    assert_eq!(report.exit_code(), 1);

    let online = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(online.level, Level::Ok);
    assert!(online.message.contains("skipped"), "{}", online.message);
}

#[tokio::test]
async fn doctor_readable_key_warns_with_a_chmod_hint_and_never_prints_it() {
    let fixture = Fixture::new();
    fs::set_permissions(fixture.key_path(), fs::Permissions::from_mode(0o644)).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::KEY_PERMISSIONS).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(check.hint.contains("chmod 600"), "{}", check.hint);
    assert!(check.message.contains("0600") || check.message.contains("0644"));
    assert!(!report.render(false).contains(SECRET));
    assert!(!report.render(true).contains(SECRET));
}

#[tokio::test]
async fn doctor_accepts_an_environment_key_without_a_key_file() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.key_path()).unwrap();

    let report = doctor::check(&fixture.env_with_key(), &Options::default()).await;
    let present = report.get(ids::KEY_PRESENT).unwrap();
    assert_eq!(present.level, Level::Ok);
    assert!(
        present.message.contains("ELEVENLABS_API_KEY"),
        "{}",
        present.message
    );
    let permissions = report.get(ids::KEY_PERMISSIONS).unwrap();
    assert_eq!(permissions.level, Level::Ok);
    assert!(
        permissions.message.contains("no key file"),
        "{}",
        permissions.message
    );
    assert!(!report.render(true).contains(SECRET));
}

#[tokio::test]
async fn doctor_invalid_config_fails_with_the_parser_error() {
    let fixture = Fixture::new();
    fixture.write_config("inject = \"sometimes\"\n");

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::CONFIG).unwrap();
    assert_eq!(check.level, Level::Fail, "{}", check.message);
    assert!(check.message.contains("config error"), "{}", check.message);
    assert!(check.hint.contains("config.toml"), "{}", check.hint);
    assert_eq!(report.exit_code(), 1);
}

#[tokio::test]
async fn doctor_readable_config_warns_with_a_chmod_hint() {
    let fixture = Fixture::new();
    fixture.write_config("inject = \"deferred\"\n");
    fs::set_permissions(fixture.config_path(), fs::Permissions::from_mode(0o644)).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::CONFIG).unwrap();
    assert_eq!(check.level, Level::Warn, "{}", check.message);
    assert!(check.hint.contains("chmod 600"), "{}", check.hint);
}

#[tokio::test]
async fn doctor_reports_each_missing_binary_with_a_hint() {
    let cases = [
        ("pw-record", ids::BIN_PW_RECORD, Level::Fail, "pipewire"),
        ("pw-play", ids::BIN_PW_PLAY, Level::Warn, "tones"),
        ("wl-copy", ids::BIN_WL_COPY, Level::Fail, "wl-clipboard"),
        (
            "omarchy-clipboard-paste-text",
            ids::BIN_OMARCHY_CLIPBOARD_PASTE_TEXT,
            Level::Warn,
            "wl-copy",
        ),
        ("omarchy", ids::BIN_OMARCHY, Level::Warn, "osd"),
        ("hyprctl", ids::BIN_HYPRCTL, Level::Fail, "hyprland"),
    ];

    for (program, id, level, fragment) in cases {
        let fixture = Fixture::new();
        fixture.remove_script(program);
        let report = doctor::check(&fixture.env(), &Options::default()).await;
        let check = report.get(id).unwrap_or_else(|| panic!("no check `{id}`"));
        assert_eq!(check.level, level, "{program}: {}", report.render(false));
        assert!(
            check.message.contains(program),
            "{program}: {}",
            check.message
        );
        assert!(
            check.hint.to_lowercase().contains(fragment),
            "{program}: {}",
            check.hint
        );
    }
}

#[tokio::test]
async fn doctor_wl_copy_is_only_a_warning_for_live_injection() {
    let fixture = Fixture::new();
    fixture.write_config("inject = \"live\"\n");
    fixture.remove_script("wl-copy");

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    assert_eq!(report.get(ids::BIN_WL_COPY).unwrap().level, Level::Warn);
}

#[tokio::test]
async fn doctor_live_injection_fails_when_fcitx5_and_the_addon_are_down() {
    let fixture = Fixture::new();
    fixture.write_config("inject = \"live\"\n");
    fixture.script("systemctl", &systemctl_script("inactive", "active"));
    fixture.script("busctl", &busctl_script(false, Some(true)));

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    assert_eq!(report.get(ids::FCITX5_SERVICE).unwrap().level, Level::Fail);
    assert_eq!(report.get(ids::ADDON_LOADED).unwrap().level, Level::Fail);
    assert_eq!(report.get(ids::ADDON_PROBE).unwrap().level, Level::Ok);
    let fallback = report.get(ids::INJECT_LIVE_FALLBACK).unwrap();
    assert_eq!(fallback.level, Level::Warn);
    assert!(fallback.message.contains("auto"), "{}", fallback.message);
    assert!(
        fallback.hint.contains("inject = \"auto\""),
        "{}",
        fallback.hint
    );
    assert_eq!(report.exit_code(), 1);
}

#[tokio::test]
async fn doctor_auto_injection_only_warns_when_fcitx5_and_the_addon_are_down() {
    let fixture = Fixture::new();
    fixture.script("systemctl", &systemctl_script("inactive", "active"));
    fixture.script("busctl", &busctl_script(false, Some(true)));

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    assert_eq!(report.get(ids::FCITX5_SERVICE).unwrap().level, Level::Warn);
    assert_eq!(report.get(ids::ADDON_LOADED).unwrap().level, Level::Warn);
    assert!(report.get(ids::INJECT_LIVE_FALLBACK).is_none());
}

#[tokio::test]
async fn doctor_probe_false_warns_about_the_focused_text_field() {
    let fixture = Fixture::new();
    fixture.script("busctl", &busctl_script(true, Some(false)));

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::ADDON_PROBE).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(check.message.contains("false"), "{}", check.message);
    assert!(check.hint.contains("text field"), "{}", check.hint);
}

#[tokio::test]
async fn doctor_daemon_down_fails_with_start_hints() {
    let fixture = Fixture::new();
    fixture.script("systemctl", &systemctl_script("active", "inactive"));

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let socket = report.get(ids::DAEMON_SOCKET).unwrap();
    assert_eq!(socket.level, Level::Fail);
    assert!(
        socket.hint.contains("systemctl --user start"),
        "{}",
        socket.hint
    );
    let status = report.get(ids::DAEMON_STATUS).unwrap();
    assert_eq!(status.level, Level::Fail);
    assert!(status.hint.contains("omarchy-scribe"), "{}", status.hint);
    let service = report.get(ids::DAEMON_SERVICE).unwrap();
    assert_eq!(service.level, Level::Warn);
    assert!(service.hint.contains("enable --now"), "{}", service.hint);
}

#[tokio::test]
async fn doctor_wrong_backend_fails_with_the_switch_command() {
    let fixture = Fixture::new();
    fixture.write_backend("elevenlabs");

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::BACKEND).unwrap();
    assert_eq!(check.level, Level::Fail);
    assert!(check.message.contains("elevenlabs"), "{}", check.message);
    assert!(
        check.hint.contains("omarchy-dictation-use scribe"),
        "{}",
        check.hint
    );
}

#[tokio::test]
async fn doctor_missing_backend_warns_with_the_switch_command() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.backend_path()).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::BACKEND).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(
        check.hint.contains("omarchy-dictation-use scribe"),
        "{}",
        check.hint
    );
}

#[tokio::test]
async fn doctor_alt_space_unbind_is_a_warning_and_never_edits_the_file() {
    let fixture = Fixture::new();
    let broken = "-- personal bindings\nhl.unbind(\"ALT + SPACE\")\n";
    fixture.write(&fixture.lua_path(), broken);
    fixture.script("hyprctl", &hyprctl_script("[]"));
    let before = fs::read_to_string(fixture.lua_path()).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let toggle = report.get(ids::TOGGLE_BIND).unwrap();
    assert_eq!(toggle.level, Level::Fail);
    assert!(
        toggle.message.contains("no dictation toggle bind"),
        "{}",
        toggle.message
    );
    assert!(
        toggle.message.contains("bindings.lua"),
        "{}",
        toggle.message
    );

    let unbind = report.get(ids::ALT_SPACE_UNBOUND).unwrap();
    assert_eq!(unbind.level, Level::Warn);
    assert!(unbind.message.contains("ALT + SPACE"), "{}", unbind.message);
    assert!(unbind.hint.contains("hl.unbind"), "{}", unbind.hint);
    assert!(unbind.hint.contains("ALT + SPACE"), "{}", unbind.hint);

    let after = fs::read_to_string(fixture.lua_path()).unwrap();
    assert_eq!(before, after, "doctor must never edit bindings.lua");
    assert_eq!(report.exit_code(), 1);
}

#[tokio::test]
async fn doctor_records_hyprctl_as_the_binding_source() {
    let fixture = Fixture::new();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::TOGGLE_BIND).unwrap();
    assert_eq!(check.level, Level::Ok);
    assert!(
        check.message.contains("hyprctl -j binds"),
        "{}",
        check.message
    );
}

#[tokio::test]
async fn doctor_falls_back_to_the_lua_file_when_hyprctl_cannot_answer() {
    let fixture = Fixture::new();
    fixture.script("hyprctl", &hyprctl_failure());

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::TOGGLE_BIND).unwrap();
    assert_eq!(check.level, Level::Ok, "{}", check.message);
    assert!(check.message.contains("bindings.lua"), "{}", check.message);
}

#[tokio::test]
async fn doctor_hold_live_false_with_a_right_alt_bind_warns() {
    let fixture = Fixture::new();
    fixture.write_config("hold_live = false\n");

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::HOLD_BIND).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(check.hint.contains("hold_live = true"), "{}", check.hint);
}

#[tokio::test]
async fn doctor_adapter_check_catches_collapsed_verbs() {
    let fixture = Fixture::new();
    fixture.script("omarchy-dictation-scribe", ADAPTER_COLLAPSED);
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::ADAPTER_VERBS).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(check.message.contains("forward"), "{}", check.message);
    assert!(check.hint.contains("exec scribe"), "{}", check.hint);

    let fixture = Fixture::new();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    assert_eq!(report.get(ids::ADAPTER_VERBS).unwrap().level, Level::Ok);

    let fixture = Fixture::new();
    fixture.remove_script("omarchy-dictation-scribe");
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::ADAPTER_VERBS).unwrap();
    assert_eq!(check.level, Level::Warn);
    assert!(check.hint.contains("bin/install"), "{}", check.hint);
}

#[tokio::test]
async fn doctor_accepts_the_shipped_adapter_that_resolves_scribe_beside_itself() {
    let fixture = Fixture::new();
    fixture.script(
        "omarchy-dictation-scribe",
        include_str!("../share/omarchy-dictation-scribe"),
    );

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::ADAPTER_VERBS).unwrap();
    assert_eq!(check.level, Level::Ok, "{}", check.message);
}

#[tokio::test]
async fn doctor_reports_the_language_and_spool_size() {
    let fixture = Fixture::new();
    fixture.write(&fixture.config_home.join("omarchy/language"), "tr-TR\n");
    let recordings = fixture.recordings_dir();
    fs::create_dir_all(&recordings).unwrap();
    fs::write(recordings.join("take-1.wav"), b"1234").unwrap();
    fs::write(recordings.join("take-2.wav"), b"5678").unwrap();
    let big = recordings.join("take-3.wav");
    let file = fs::File::create(&big).unwrap();
    file.set_len(doctor::SPOOL_WARN_BYTES + 1).unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let language = report.get(ids::LANGUAGE).unwrap();
    assert_eq!(language.level, Level::Ok);
    assert!(language.message.contains("tr"), "{}", language.message);

    let spool = report.get(ids::SPOOL).unwrap();
    assert_eq!(spool.level, Level::Warn, "{}", spool.message);
    assert!(spool.message.contains("3 file(s)"), "{}", spool.message);
    assert!(spool.hint.contains("retry-last"), "{}", spool.hint);
}

#[tokio::test]
async fn doctor_reports_the_history_file_and_its_mode() {
    use scribe::history::{Entry, History};

    let fixture = Fixture::new();
    let file = fixture.history_file();
    let (mut history, warnings) = History::open(&file);
    assert!(warnings.is_empty());
    history
        .append_with(
            Entry::finished(
                "scribe_v3_live",
                "tr",
                "merhaba",
                std::time::Duration::from_secs(1),
                scribe::history::now_ms(),
            ),
            30,
            1_000,
            scribe::history::now_ms(),
        )
        .unwrap();

    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::HISTORY).unwrap();
    assert_eq!(check.level, Level::Ok, "{}", check.message);
    assert!(check.message.contains("1 entry"), "{}", check.message);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::HISTORY).unwrap();
    assert_eq!(check.level, Level::Warn, "{}", check.message);
    assert!(check.hint.contains("chmod 600"), "{}", check.hint);

    fs::write(&file, b"{broken").unwrap();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::HISTORY).unwrap();
    assert_eq!(check.level, Level::Warn, "{}", check.message);
    assert!(check.hint.contains(".bak"), "{}", check.hint);
}

#[tokio::test]
async fn doctor_json_is_an_array_of_checks() {
    let fixture = Fixture::new();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let text = report.render(true);
    assert!(text.trim_start().starts_with('['), "{text}");
    let parsed: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed.len(), report.checks.len());
    for value in &parsed {
        assert!(value["id"].as_str().is_some_and(|id| !id.is_empty()));
        let level = value["level"].as_str().unwrap();
        assert!(matches!(level, "ok" | "warn" | "fail"), "{level}");
        assert!(
            value["message"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert!(value["hint"].as_str().is_some_and(|text| !text.is_empty()));
    }
}

#[tokio::test]
async fn doctor_skips_the_online_key_check_unless_asked_and_a_key_exists() {
    let fixture = Fixture::new();
    let report = doctor::check(&fixture.env(), &Options::default()).await;
    let check = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(check.level, Level::Ok);
    assert!(check.message.contains("skipped"), "{}", check.message);
    assert!(check.hint.contains("--online"), "{}", check.hint);

    fs::remove_file(fixture.key_path()).unwrap();
    let options = Options {
        online: true,
        ..Options::default()
    };
    let report = doctor::check(&fixture.env(), &options).await;
    let check = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(check.level, Level::Ok);
    assert!(check.message.contains("no key"), "{}", check.message);
}

#[tokio::test]
async fn doctor_online_probe_accepts_a_session_started() {
    let fixture = Fixture::new();
    let (base, server) = fake_ws_session_started().await;

    let report = doctor::check(&fixture.env(), &online(base)).await;
    let check = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(check.level, Level::Ok, "{}", check.message);
    assert!(check.message.contains("accepted"), "{}", check.message);

    server.abort();
}

#[tokio::test]
async fn doctor_online_probe_reports_a_rejected_key() {
    let fixture = Fixture::new();
    let (base, server) = fake_ws_error("auth_error").await;

    let report = doctor::check(&fixture.env(), &online(base)).await;
    let check = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(check.level, Level::Fail);
    assert!(check.message.contains("rejected"), "{}", check.message);
    assert!(check.hint.contains("dashboard"), "{}", check.hint);

    server.abort();
}

#[tokio::test]
async fn doctor_never_prints_the_key_even_when_a_server_echoes_it() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let secret = SECRET.to_string();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0u8; 4096];
        let _ = stream.read(&mut buffer).await;
        let body = format!("invalid api key: {secret}");
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let base = format!("ws://{address}/v1/speech-to-text/realtime");
    let report = doctor::check(&fixture.env(), &online(base)).await;
    let check = report.get(ids::KEY_ONLINE).unwrap();
    assert_eq!(check.level, Level::Fail);
    assert!(check.message.contains("401"), "{}", check.message);
    let json = report.render(true);
    assert!(!json.contains(SECRET), "the key leaked: {json}");

    server.abort();
}
