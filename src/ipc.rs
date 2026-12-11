//! JSON-lines over a Unix socket, shared by the CLI, the adapter and later the
//! panel. Responsive, versioned and local-only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::paths::Paths;
use crate::session::Snapshot;
use crate::settings::SettingsSnapshot;

pub const PROTOCOL_VERSION: u32 = 1;
pub const SOCKET_DIR: &str = "omarchy-scribe";
pub const SOCKET_NAME: &str = "daemon.sock";
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

pub const NOT_RUNNING: &str =
    "The scribe daemon is not running. Start it with: systemctl --user start omarchy-scribe";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Toggle,
    Start,
    Stop,
    Status,
    Quit,
    SettingsGet,
    SettingsSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub version: u32,
    pub command: Command,
    /// `settings_set` only: the values to change, keyed by config key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, String>>,
}

impl Request {
    pub fn new(command: Command) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            command,
            settings: None,
        }
    }

    /// A `settings_set` request: one or more key/value pairs.
    pub fn settings_set(changes: BTreeMap<String, String>) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            command: Command::SettingsSet,
            settings: Some(changes),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LiveStatus {
    pub addon_loaded: bool,
    pub probe_ok: bool,
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub phase: String,
    pub elapsed_ms: u64,
    pub phase_elapsed_ms: u64,
    pub model: String,
    pub last_error: Option<String>,
    pub last_transcript: Option<String>,
    pub spool: Option<String>,
    pub live: LiveStatus,
}

impl StatusSnapshot {
    pub fn new(snapshot: &Snapshot, live: &LiveStatus) -> Self {
        Self {
            phase: snapshot.phase.as_str().to_string(),
            elapsed_ms: duration_ms(snapshot.elapsed),
            phase_elapsed_ms: duration_ms(snapshot.phase_elapsed),
            model: snapshot.model.clone(),
            last_error: snapshot.last_error.clone(),
            last_transcript: snapshot.last_transcript.clone(),
            spool: snapshot
                .spool
                .as_ref()
                .map(|path| path.display().to_string()),
            live: live.clone(),
        }
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub version: u32,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsSnapshot>,
    /// A sentence for the human, never a key or transcript: what happened,
    /// or what to do next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Response {
    pub fn ok(status: StatusSnapshot) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            ok: true,
            error: None,
            status: Some(status),
            settings: None,
            note: None,
        }
    }

    /// A successful `settings_get`/`settings_set`.
    pub fn settings(settings: SettingsSnapshot, note: Option<String>) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            ok: true,
            error: None,
            status: None,
            settings: Some(settings),
            note,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            ok: false,
            error: Some(message.into()),
            status: None,
            settings: None,
            note: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("{NOT_RUNNING}")]
    NotRunning,
    #[error("the scribe daemon is already running")]
    AlreadyRunning,
    #[error("cannot prepare the daemon socket: {0}")]
    Socket(String),
    #[error("IPC protocol error: {0}")]
    Protocol(String),
}

pub fn socket_path(paths: &Paths) -> Result<PathBuf, IpcError> {
    let runtime = paths
        .runtime_dir
        .as_ref()
        .ok_or_else(|| IpcError::Socket("XDG_RUNTIME_DIR is not set".to_string()))?;
    Ok(runtime.join(SOCKET_DIR).join(SOCKET_NAME))
}

pub async fn prepare_listener(path: &Path) -> Result<UnixListener, IpcError> {
    let parent = path
        .parent()
        .ok_or_else(|| IpcError::Socket("the socket has no directory".to_string()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| IpcError::Socket(error.to_string()))?;
    set_mode(parent, 0o700)?;

    match UnixListener::bind(path) {
        Ok(listener) => {
            set_mode(path, 0o600)?;
            Ok(listener)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            // Only a refused connection proves the socket is stale; a live
            // daemon must keep its socket.
            match tokio::time::timeout(Duration::from_millis(500), UnixStream::connect(path)).await
            {
                Ok(Ok(_)) => Err(IpcError::AlreadyRunning),
                _ => {
                    let _ = std::fs::remove_file(path);
                    let listener = UnixListener::bind(path)
                        .map_err(|error| IpcError::Socket(error.to_string()))?;
                    set_mode(path, 0o600)?;
                    Ok(listener)
                }
            }
        }
        Err(error) => Err(IpcError::Socket(error.to_string())),
    }
}

pub async fn request(path: &Path, command: Command) -> Result<Response, IpcError> {
    send(path, &Request::new(command)).await
}

/// Send an arbitrary request; `settings_set` needs a body.
pub async fn send(path: &Path, request: &Request) -> Result<Response, IpcError> {
    let stream = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(IpcError::NotRunning);
        }
        Err(error) => return Err(IpcError::Socket(error.to_string())),
    };

    let exchange = async {
        let mut stream = stream;
        let line = serde_json::to_string(request)
            .map_err(|error| IpcError::Protocol(error.to_string()))?;
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|error| IpcError::Socket(error.to_string()))?;
        stream
            .write_all(b"\n")
            .await
            .map_err(|error| IpcError::Socket(error.to_string()))?;
        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader
            .read_line(&mut response)
            .await
            .map_err(|error| IpcError::Socket(error.to_string()))?;
        if response.trim().is_empty() {
            return Err(IpcError::Protocol(
                "the daemon closed without a reply".to_string(),
            ));
        }
        let response: Response = serde_json::from_str(response.trim())
            .map_err(|error| IpcError::Protocol(error.to_string()))?;
        if response.version != PROTOCOL_VERSION {
            return Err(IpcError::Protocol(format!(
                "the daemon speaks protocol version {}, expected {}",
                response.version, PROTOCOL_VERSION
            )));
        }
        Ok(response)
    };

    tokio::time::timeout(CLIENT_TIMEOUT, exchange)
        .await
        .map_err(|_| IpcError::Protocol("the daemon did not answer in time".to_string()))?
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), IpcError> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| IpcError::Socket(error.to_string()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), IpcError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Phase, Snapshot};

    #[test]
    fn status_snapshot_is_versioned_and_has_live_fields() {
        let snapshot = Snapshot {
            phase: Phase::Recording,
            elapsed: Duration::from_millis(1234),
            phase_elapsed: Duration::from_millis(234),
            model: "scribe_v3_live".to_string(),
            last_error: None,
            last_transcript: Some("merhaba".to_string()),
            spool: Some(PathBuf::from("/tmp/take.wav")),
        };
        let live = LiveStatus {
            addon_loaded: true,
            probe_ok: true,
            fallback_reason: None,
        };
        let status = StatusSnapshot::new(&snapshot, &live);
        assert_eq!(status.phase, "recording");
        assert_eq!(status.elapsed_ms, 1234);
        assert_eq!(status.spool.as_deref(), Some("/tmp/take.wav"));

        let json = serde_json::to_string(&Response::ok(status)).unwrap();
        let parsed: Response = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.version, PROTOCOL_VERSION);
        assert!(parsed.ok);
        assert!(parsed.status.unwrap().live.addon_loaded);
    }

    #[test]
    fn request_round_trips() {
        let json = serde_json::to_string(&Request::new(Command::Toggle)).unwrap();
        assert_eq!(json, r#"{"version":1,"command":"toggle"}"#);
        let parsed: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.command, Command::Toggle);
    }
}
