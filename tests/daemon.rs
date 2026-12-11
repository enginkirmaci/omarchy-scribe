//! The daemon socket, protocol and shutdown, with a fake session.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use scribe::daemon::Daemon;
use scribe::inject::DictationVerb;
use scribe::ipc::{self, Command, IpcError, LiveStatus, PROTOCOL_VERSION, StatusSnapshot};
use scribe::session::{Phase, Pump, SessionControl, SessionError, Snapshot};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

struct FakeSession {
    phase: Phase,
    starts: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    stop_delay: Duration,
}

impl FakeSession {
    fn new(starts: Arc<AtomicUsize>, stops: Arc<AtomicUsize>) -> Self {
        Self {
            phase: Phase::Idle,
            starts,
            stops,
            stop_delay: Duration::ZERO,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase,
            elapsed: Duration::from_millis(42),
            phase_elapsed: Duration::from_millis(40),
            model: "scribe_v3_live".to_string(),
            last_error: None,
            last_transcript: None,
            spool: None,
        }
    }
}

impl SessionControl for FakeSession {
    async fn start(&mut self, _verb: DictationVerb) -> Result<(), SessionError> {
        if self.phase != Phase::Recording {
            self.phase = Phase::Recording;
            self.starts.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn pump(&mut self) -> Result<Pump, SessionError> {
        Ok(Pump::Continue)
    }

    async fn stop(&mut self) -> Result<Snapshot, SessionError> {
        tokio::time::sleep(self.stop_delay).await;
        if self.phase != Phase::Idle {
            self.phase = Phase::Idle;
            self.stops.fetch_add(1, Ordering::SeqCst);
        }
        Ok(self.snapshot())
    }

    async fn cancel(&mut self) {
        self.phase = Phase::Idle;
    }

    async fn abort_connecting(&mut self) {
        self.phase = Phase::Idle;
    }

    fn status(&self) -> Snapshot {
        self.snapshot()
    }

    fn phase(&self) -> Phase {
        self.phase
    }
}

fn live() -> LiveStatus {
    LiveStatus {
        addon_loaded: true,
        probe_ok: true,
        fallback_reason: None,
    }
}

fn socket(dir: &TempDir) -> PathBuf {
    dir.path().join("omarchy-scribe").join("daemon.sock")
}

async fn quit(path: &std::path::Path) {
    ipc::request(path, Command::Quit).await.unwrap();
}

#[tokio::test]
async fn two_clients_can_read_status_and_quit() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(starts.clone(), stops.clone()),
        live(),
    )
    .await
    .unwrap();

    let client = async {
        let (first, second) = tokio::join!(
            ipc::request(&path, Command::Status),
            ipc::request(&path, Command::Status)
        );
        assert!(first.unwrap().ok);
        assert!(second.unwrap().ok);

        let started = ipc::request(&path, Command::Start).await.unwrap();
        assert_eq!(started.status.as_ref().unwrap().phase, "recording");
        let stopped = ipc::request(&path, Command::Stop).await.unwrap();
        assert_eq!(stopped.status.as_ref().unwrap().phase, "idle");
        quit(&path).await;
    };

    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(!path.exists());
}

#[tokio::test]
async fn start_queued_during_finalise_runs_right_after_stop() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let mut fake = FakeSession::new(Arc::default(), Arc::default());
    fake.stop_delay = Duration::from_millis(100);
    let daemon = Daemon::bind(path.clone(), fake, live()).await.unwrap();

    let client = async {
        ipc::request(&path, Command::Start).await.unwrap();
        let stop = ipc::request(&path, Command::Stop);
        let queued_start = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            ipc::request(&path, Command::Start).await
        };
        let (stop, start) = tokio::join!(stop, queued_start);
        assert!(stop.unwrap().ok);
        let started = start.unwrap();
        assert!(started.ok);
        assert_eq!(started.status.unwrap().phase, "recording");
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
}

#[tokio::test]
async fn the_socket_is_private() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();

    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let client = async { quit(&path).await };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
}

#[tokio::test]
async fn a_stale_socket_is_removed_only_after_a_refused_connection() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"stale").unwrap();

    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();
    let client = async {
        let response = ipc::request(&path, Command::Status).await.unwrap();
        assert!(response.ok);
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn a_second_daemon_refuses_to_start_and_leaves_the_first_alive() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let first = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();
    let second = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await;
    assert!(matches!(second, Err(IpcError::AlreadyRunning)));

    let client = async {
        assert!(ipc::request(&path, Command::Status).await.unwrap().ok);
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(first.run(), client);
    result.unwrap();
}

#[tokio::test]
async fn a_wrong_protocol_version_is_refused_but_the_daemon_stays_up() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();

    let client = async {
        let stream = UnixStream::connect(&path).await.unwrap();
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(b"{\"version\":2,\"command\":\"status\"}\n")
            .await
            .unwrap();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: ipc::Response = serde_json::from_str(line.trim()).unwrap();
        assert!(!response.ok);
        assert!(response.error.unwrap().contains("protocol version"));

        assert!(ipc::request(&path, Command::Status).await.unwrap().ok);
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[tokio::test]
async fn a_missing_socket_is_not_running() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let error = ipc::request(&path, Command::Status).await.unwrap_err();
    assert!(matches!(error, IpcError::NotRunning));
    assert!(
        error
            .to_string()
            .contains("systemctl --user start omarchy-scribe")
    );
}

#[tokio::test]
async fn local_status_answers_under_20_ms() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();

    let client = async {
        let started = std::time::Instant::now();
        for _ in 0..5 {
            assert!(ipc::request(&path, Command::Status).await.unwrap().ok);
        }
        let average = started.elapsed() / 5;
        assert!(
            average < Duration::from_millis(20),
            "status averaged {average:?}"
        );
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
}

#[tokio::test]
async fn status_json_is_the_plain_snapshot() {
    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap();

    let client = async {
        let response = ipc::request(&path, Command::Status).await.unwrap();
        let status: StatusSnapshot = response.status.unwrap();
        let text = scribe::cli::render_status(&status, true);
        let parsed: StatusSnapshot = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.phase, "idle");
        assert!(parsed.live.addon_loaded);
        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
}

#[tokio::test]
async fn settings_are_read_and_written_over_the_socket() {
    use std::collections::BTreeMap;
    use std::fs;

    use scribe::config::Config;
    use scribe::ipc::Request;
    use scribe::settings::SettingsSource;

    let dir = TempDir::new().unwrap();
    let path = socket(&dir);
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, "# mine\nmodel = \"scribe_v3_live\"\n").unwrap();

    let daemon = Daemon::bind(
        path.clone(),
        FakeSession::new(Arc::default(), Arc::default()),
        live(),
    )
    .await
    .unwrap()
    .with_settings(
        SettingsSource::new(config_path.clone(), true),
        Config::default(),
    );

    let client = async {
        let got = ipc::send(&path, &Request::new(Command::SettingsGet))
            .await
            .unwrap();
        assert!(got.ok);
        let snapshot = got.settings.unwrap();
        assert!(snapshot.key_present);
        assert_eq!(snapshot.model, "scribe_v3_live");
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("sk_"));

        let mut changes = BTreeMap::new();
        changes.insert("model".to_string(), "scribe_v2_realtime".to_string());
        changes.insert("osd".to_string(), "false".to_string());
        let saved = ipc::send(&path, &Request::settings_set(changes))
            .await
            .unwrap();
        assert!(saved.ok, "{:?}", saved.error);
        assert_eq!(saved.settings.unwrap().model, "scribe_v2_realtime");

        let text = fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("# mine"), "{text}");
        assert!(text.contains("scribe_v2_realtime"), "{text}");
        assert!(text.contains("osd = false"), "{text}");

        let mut bad = BTreeMap::new();
        bad.insert("inject".to_string(), "sometimes".to_string());
        let refused = ipc::send(&path, &Request::settings_set(bad)).await.unwrap();
        assert!(!refused.ok);
        assert!(refused.error.unwrap().contains("auto, live or deferred"));

        quit(&path).await;
    };
    let (result, ()) = tokio::join!(daemon.run(), client);
    result.unwrap();
}
