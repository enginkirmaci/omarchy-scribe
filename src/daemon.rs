//! The long-lived process: one session, one Unix socket, JSON lines.

use std::path::PathBuf;

use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

use crate::commit::{CommitClient, CommitError, ZbusCommitClient};
use crate::config::Config;
use crate::effects::Effects;
use crate::inject::{DictationVerb, HyprctlWindow, Notifier, OmarchyPaste, Router, Settings};
use crate::ipc::{
    Command, IpcError, LiveStatus, Request, Response, StatusSnapshot, prepare_listener,
};
use crate::key::ApiKey;
use crate::paths::Paths;
use crate::realtime::RealtimeSettings;
use crate::session::{
    Phase, Pump, PwRecordFactory, RealtimeConnector, Session, SessionConfig, SessionControl,
};
use crate::settings::{self, SettingsSnapshot, SettingsSource};

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error(transparent)]
    Ipc(#[from] IpcError),
    #[error("cannot listen for termination signals: {0}")]
    Signal(String),
}

struct Incoming {
    request: Request,
    reply: oneshot::Sender<Response>,
}

pub struct Daemon<S: SessionControl> {
    path: PathBuf,
    listener: UnixListener,
    session: S,
    live: LiveStatus,
    commands: mpsc::Receiver<Incoming>,
    command_tx: mpsc::Sender<Incoming>,
    /// `None` in a bare daemon (tests); the panel's settings need it.
    settings: Option<SettingsSource>,
    /// The config the daemon started with, refreshed after a successful write
    /// so a second read shows what was saved (the restart is what applies it).
    config: Config,
}

impl<S: SessionControl + Send + 'static> Daemon<S> {
    pub async fn bind(path: PathBuf, session: S, live: LiveStatus) -> Result<Self, IpcError> {
        let listener = prepare_listener(&path).await?;
        let (command_tx, commands) = mpsc::channel(32);
        Ok(Self {
            path,
            listener,
            session,
            live,
            commands,
            command_tx,
            settings: None,
            config: Config::default(),
        })
    }

    /// Make the panel's settings available over IPC. The config is the one the
    /// daemon started with; `settings_set` updates this copy and restarts the
    /// unit so the new file takes effect.
    pub fn with_settings(mut self, source: SettingsSource, config: Config) -> Self {
        self.settings = Some(source);
        self.config = config;
        self
    }

    pub async fn run(mut self) -> Result<(), DaemonError> {
        let result = self.run_loop().await;
        let _ = self.session.stop().await;
        let _ = tokio::fs::remove_file(&self.path).await;
        result
    }

    async fn run_loop(&mut self) -> Result<(), DaemonError> {
        enum Event {
            Accept(std::io::Result<(UnixStream, tokio::net::unix::SocketAddr)>),
            Command(Option<Incoming>),
            Pump(Result<Pump, crate::session::SessionError>),
            Shutdown,
        }

        let ctrl_c = tokio::signal::ctrl_c();
        tokio::pin!(ctrl_c);
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|error| DaemonError::Signal(error.to_string()))?;

        loop {
            let recording = self.session.phase() == Phase::Recording;
            let event = tokio::select! {
                biased;
                _ = &mut ctrl_c => Event::Shutdown,
                _ = sigterm.recv() => Event::Shutdown,
                accepted = self.listener.accept() => Event::Accept(accepted),
                incoming = self.commands.recv() => Event::Command(incoming),
                result = self.session.pump(), if recording => Event::Pump(result),
            };

            match event {
                Event::Shutdown => break,
                Event::Accept(Ok((stream, _))) => {
                    tokio::spawn(serve_client(stream, self.command_tx.clone()));
                }
                Event::Accept(Err(error)) => {
                    eprintln!("scribe: cannot accept a client: {error}");
                }
                Event::Command(Some(incoming)) => {
                    if self.handle(incoming).await? {
                        break;
                    }
                }
                Event::Command(None) => break,
                Event::Pump(Err(error)) => {
                    eprintln!("scribe: dictation stopped: {error}");
                }
                Event::Pump(Ok(_)) => tokio::task::yield_now().await,
            }
        }
        Ok(())
    }

    async fn handle(&mut self, incoming: Incoming) -> Result<bool, DaemonError> {
        let reply = incoming.reply;
        let command = incoming.request.command;
        let changes = incoming.request.settings;
        let (shutdown, response) = match command {
            Command::Status => (false, Response::ok(self.status())),
            Command::Quit => (true, Response::ok(self.status())),
            Command::Start => (false, self.start(DictationVerb::Start).await),
            Command::Toggle => {
                if self.session.phase() == Phase::Recording {
                    (false, self.stop().await)
                } else {
                    (false, self.start(DictationVerb::Toggle).await)
                }
            }
            Command::Stop => (false, self.stop().await),
            Command::SettingsGet => (false, self.settings_get()),
            Command::SettingsSet => (false, self.settings_set(changes)),
        };
        let _ = reply.send(response);
        Ok(shutdown)
    }

    async fn start(&mut self, verb: DictationVerb) -> Response {
        match self.session.start(verb).await {
            Ok(()) => Response::ok(self.status()),
            Err(error) => Response::error(error.to_string()),
        }
    }

    async fn stop(&mut self) -> Response {
        match self.session.stop().await {
            Ok(_) => Response::ok(self.status()),
            Err(error) => Response::error(error.to_string()),
        }
    }

    fn status(&self) -> StatusSnapshot {
        StatusSnapshot::new(&self.session.status(), &self.live)
    }

    fn settings_get(&self) -> Response {
        let Some(source) = &self.settings else {
            return Response::error("settings are not available in this daemon");
        };
        let snapshot =
            SettingsSnapshot::from_config(&self.config, &source.config_path, source.key_present);
        Response::settings(snapshot, None)
    }

    /// Validate and write the config, then restart the unit so the change
    /// takes effect. Refused while a dictation is in flight: a restart would
    /// cut it off.
    fn settings_set(
        &mut self,
        changes: Option<std::collections::BTreeMap<String, String>>,
    ) -> Response {
        let Some(source) = &self.settings else {
            return Response::error("settings are not available in this daemon");
        };
        if self.session.phase() != Phase::Idle {
            return Response::error("stop the current dictation before changing settings");
        }
        let Some(changes) = changes else {
            return Response::error("settings_set needs at least one value");
        };

        match settings::apply(&source.config_path, &changes) {
            Ok(config) => {
                self.config = config;
                let snapshot = SettingsSnapshot::from_config(
                    &self.config,
                    &source.config_path,
                    source.key_present,
                );
                if source.restart {
                    schedule_restart();
                }
                Response::settings(
                    snapshot,
                    Some(if source.restart {
                        "saved; the daemon restarts to apply it".to_string()
                    } else {
                        "saved; restart the daemon to apply it".to_string()
                    }),
                )
            }
            Err(error) => Response::error(error.to_string()),
        }
    }
}

impl<S: SessionControl> Drop for Daemon<S> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Restart the user unit shortly after the reply is written, so the new
/// config is loaded. Best effort: a daemon started outside systemd keeps
/// running with the old config and the reply says the change was saved.
fn schedule_restart() {
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        let _ = tokio::process::Command::new("systemctl")
            .args(["--user", "try-restart", "omarchy-scribe"])
            .status()
            .await;
    });
}

async fn serve_client(stream: UnixStream, commands: mpsc::Sender<Incoming>) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        let response = match parse_request(&line) {
            Ok(request) => {
                let (reply, answer) = oneshot::channel();
                if commands.send(Incoming { request, reply }).await.is_err() {
                    break;
                }
                answer
                    .await
                    .unwrap_or_else(|_| Response::error("the daemon is shutting down"))
            }
            Err(message) => Response::error(message),
        };
        let Ok(mut line) = serde_json::to_string(&response) else {
            break;
        };
        line.push('\n');
        if writer.write_all(line.as_bytes()).await.is_err() {
            break;
        }
    }
}

fn parse_request(line: &str) -> Result<Request, String> {
    let request: Request =
        serde_json::from_str(line).map_err(|error| format!("invalid request: {error}"))?;
    if request.version != crate::ipc::PROTOCOL_VERSION {
        return Err(format!(
            "unsupported protocol version {}; expected {}",
            request.version,
            crate::ipc::PROTOCOL_VERSION
        ));
    }
    Ok(request)
}

/// Build the production session from the loaded config, paths and key.
pub async fn build_session(
    config: &Config,
    paths: &Paths,
    key: Option<ApiKey>,
) -> (impl SessionControl + Send + use<>, LiveStatus) {
    let settings = RealtimeSettings::from_config(config, paths);
    let connector = RealtimeConnector::new(settings, key);
    let (commit, live) = live_commit(config).await;
    let router = Router::new(
        commit,
        HyprctlWindow,
        OmarchyPaste::new(config),
        OmarchyNotifier,
        Settings::from(config),
    );
    let effects = Effects::new(config, paths);
    let factory = PwRecordFactory {
        max_session: Some(std::time::Duration::from_secs(config.max_session_secs)),
    };
    let session = Session::new(
        factory,
        connector,
        router,
        effects,
        SessionConfig::from_config(config, paths),
    );
    (session, live)
}

async fn live_commit(config: &Config) -> (LiveCommit, LiveStatus) {
    let timeout = std::time::Duration::from_millis(config.commit_timeout_ms);
    match ZbusCommitClient::connect(timeout).await {
        Ok(client) => {
            let probe = client.probe().await;
            let (addon_loaded, probe_ok, fallback_reason) = match &probe {
                Ok(true) => (true, true, None),
                Ok(false) => (true, false, Some("focus_lost".to_string())),
                Err(error) => {
                    let status = error.status().as_str().to_string();
                    (false, false, Some(status))
                }
            };
            let live = LiveStatus {
                addon_loaded,
                probe_ok,
                fallback_reason,
            };
            (LiveCommit::Zbus(client), live)
        }
        Err(error) => {
            let live = LiveStatus {
                addon_loaded: false,
                probe_ok: false,
                fallback_reason: Some(error.status().as_str().to_string()),
            };
            (LiveCommit::Down(error), live)
        }
    }
}

enum LiveCommit {
    Zbus(ZbusCommitClient),
    Down(CommitError),
}

impl CommitClient for LiveCommit {
    async fn probe(&self) -> Result<bool, CommitError> {
        match self {
            Self::Zbus(client) => client.probe().await,
            Self::Down(error) => Err(error.clone()),
        }
    }

    async fn set_preedit(&self, text: &str) -> Result<bool, CommitError> {
        match self {
            Self::Zbus(client) => client.set_preedit(text).await,
            Self::Down(error) => Err(error.clone()),
        }
    }

    async fn commit(&self, text: &str) -> Result<bool, CommitError> {
        match self {
            Self::Zbus(client) => client.commit(text).await,
            Self::Down(error) => Err(error.clone()),
        }
    }
}

pub struct OmarchyNotifier;

impl Notifier for OmarchyNotifier {
    fn notify(&self, message: &str) {
        let mut child = match std::process::Command::new("omarchy-notification-send")
            .args(["--app-name", "Scribe", "-g", "\u{f036c}", "Scribe", message])
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return,
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
