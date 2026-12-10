//! The dictation state machine.
//!
//! One session: open the microphone, connect, flush up to two seconds of
//! pre-roll, stream chunks, inject committed text in order, drain on stop, and
//! delete the spool only after the transcript is safe. No IPC here (T15 owns
//! the socket); the daemon drives `pump` until `stop`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::audio::{AudioError, PwRecord, SoundSource};
use crate::commit::CommitClient;
use crate::config::Config;
use crate::inject::{
    DictationVerb, InjectError, Notifier, PasteSink, Router, StartOutcome, StopOutcome, WindowProbe,
};
use crate::key::ApiKey;
use crate::paths::Paths;
use crate::realtime::{RealtimeClient, RealtimeError, RealtimeSettings, ServerEvent};
use crate::spool::{Spool, SpoolError};

const PRE_ROLL_CHUNKS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Connecting,
    Recording,
    Finalising,
    Error,
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Recording => "recording",
            Self::Finalising => "finalising",
            Self::Error => "error",
        }
    }
}

impl std::fmt::Display for Phase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub elapsed: Duration,
    pub phase_elapsed: Duration,
    pub model: String,
    pub last_error: Option<String>,
    pub last_transcript: Option<String>,
    pub spool: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pump {
    Continue,
    Finished,
}

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("a dictation session is already running")]
    Busy,
    #[error("no session is running")]
    NotStarted,
    #[error(transparent)]
    Spool(#[from] SpoolError),
    #[error(transparent)]
    Audio(#[from] AudioError),
    #[error(transparent)]
    Realtime(#[from] RealtimeError),
    #[error(transparent)]
    Inject(#[from] InjectError),
    #[error("the realtime connection closed before it started")]
    Closed,
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub model: String,
    pub keep_audio: bool,
    pub recordings_dir: PathBuf,
    pub heartbeat: Duration,
}

impl SessionConfig {
    pub fn from_config(config: &Config, paths: &Paths) -> Self {
        Self {
            model: config.model.clone(),
            keep_audio: config.keep_audio,
            recordings_dir: paths.recordings_dir(),
            heartbeat: Duration::from_secs(2),
        }
    }
}

pub trait SourceFactory {
    type Source: SoundSource;
    fn open(&mut self) -> Result<Self::Source, AudioError>;
}

pub struct PwRecordFactory {
    pub max_session: Option<Duration>,
}

impl SourceFactory for PwRecordFactory {
    type Source = PwRecord;

    fn open(&mut self) -> Result<Self::Source, AudioError> {
        PwRecord::spawn(self.max_session)
    }
}

#[allow(async_fn_in_trait)]
pub trait Connector {
    type Client: Transcriber;
    async fn connect(&mut self) -> Result<Self::Client, RealtimeError>;
}

pub struct RealtimeConnector {
    pub settings: RealtimeSettings,
    pub key: Option<ApiKey>,
}

impl RealtimeConnector {
    pub fn new(settings: RealtimeSettings, key: Option<ApiKey>) -> Self {
        Self { settings, key }
    }
}

impl Connector for RealtimeConnector {
    type Client = RealtimeClient;

    async fn connect(&mut self) -> Result<Self::Client, RealtimeError> {
        let key = self.key.as_ref().ok_or_else(|| {
            RealtimeError::Connect("no ElevenLabs API key; run `scribe config check`".to_string())
        })?;
        RealtimeClient::connect(&self.settings, key).await
    }
}

#[allow(async_fn_in_trait)]
pub trait Transcriber {
    async fn send_audio(&mut self, samples: &[i16]) -> Result<(), RealtimeError>;
    async fn next_event(&mut self) -> Result<Option<ServerEvent>, RealtimeError>;
    async fn stop_and_drain(&mut self) -> Result<Vec<String>, RealtimeError>;
    async fn close(&mut self);
}

impl Transcriber for RealtimeClient {
    async fn send_audio(&mut self, samples: &[i16]) -> Result<(), RealtimeError> {
        RealtimeClient::send_audio(self, samples).await
    }

    async fn next_event(&mut self) -> Result<Option<ServerEvent>, RealtimeError> {
        RealtimeClient::next_event(self).await
    }

    async fn stop_and_drain(&mut self) -> Result<Vec<String>, RealtimeError> {
        RealtimeClient::stop_and_drain(self).await
    }

    async fn close(&mut self) {
        RealtimeClient::close(self).await;
    }
}

#[allow(async_fn_in_trait)]
pub trait SessionInjector {
    async fn start(&mut self, verb: DictationVerb) -> Result<StartOutcome, InjectError>;
    async fn partial(&mut self, text: &str) -> Result<(), InjectError>;
    async fn commit(&mut self, text: &str) -> Result<(), InjectError>;
    async fn stop(&mut self) -> Result<StopOutcome, InjectError>;
    async fn cancel(&mut self);
    async fn abort(&mut self) -> Result<(), InjectError>;
}

impl<C, W, P, N> SessionInjector for Router<C, W, P, N>
where
    C: CommitClient,
    W: WindowProbe,
    P: PasteSink,
    N: Notifier,
{
    async fn start(&mut self, verb: DictationVerb) -> Result<StartOutcome, InjectError> {
        Router::start(self, verb).await
    }

    async fn partial(&mut self, text: &str) -> Result<(), InjectError> {
        Router::partial(self, text).await
    }

    async fn commit(&mut self, text: &str) -> Result<(), InjectError> {
        Router::commit(self, text).await
    }

    async fn stop(&mut self) -> Result<StopOutcome, InjectError> {
        Router::stop(self).await
    }

    async fn cancel(&mut self) {
        Router::cancel(self).await;
    }

    async fn abort(&mut self) -> Result<(), InjectError> {
        Router::abort(self).await
    }
}

#[allow(async_fn_in_trait)]
pub trait SessionEffects {
    async fn listening(&mut self);
    async fn partial(&mut self, text: &str);
    async fn transcribing(&mut self);
    async fn done(&mut self);
    /// Record a finished dictation in the history file, when it is enabled.
    ///
    /// Called once per session that produced text, before `done`. A fake
    /// effects value has no history, so the default is a no-op.
    async fn history(&mut self, _text: &str, _duration: Duration) {}
    async fn no_speech(&mut self);
    async fn error(&mut self, message: &str);
    async fn heartbeat(&mut self);
    /// Fold one captured chunk into the animated HUD's voice meter.
    ///
    /// A fake effects value has no HUD, so the default is a no-op.
    async fn level(&mut self, _chunk: &[i16]) {}
    /// Push the bar-widget state after a phase or transcript change.
    ///
    /// A fake effects value in a test has no widget, so the default is a no-op.
    async fn panel(&mut self, _snapshot: &Snapshot) {}
}

/// The object the daemon drives. Implemented by [`Session`] for production and
/// by a small fake in the daemon tests.
#[allow(async_fn_in_trait)]
pub trait SessionControl {
    async fn start(&mut self, verb: DictationVerb) -> Result<(), SessionError>;
    async fn pump(&mut self) -> Result<Pump, SessionError>;
    async fn stop(&mut self) -> Result<Snapshot, SessionError>;
    async fn cancel(&mut self);
    async fn abort_connecting(&mut self);
    fn status(&self) -> Snapshot;
    fn phase(&self) -> Phase;
}

impl<F, C, I, E> SessionControl for Session<F, C, I, E>
where
    F: SourceFactory,
    C: Connector,
    I: SessionInjector,
    E: SessionEffects,
{
    async fn start(&mut self, verb: DictationVerb) -> Result<(), SessionError> {
        Session::start(self, verb).await
    }

    async fn pump(&mut self) -> Result<Pump, SessionError> {
        Session::pump(self).await
    }

    async fn stop(&mut self) -> Result<Snapshot, SessionError> {
        Session::stop(self).await
    }

    async fn cancel(&mut self) {
        Session::cancel(self).await;
    }

    async fn abort_connecting(&mut self) {
        Session::abort_connecting(self).await;
    }

    fn status(&self) -> Snapshot {
        Session::status(self)
    }

    fn phase(&self) -> Phase {
        Session::phase(self)
    }
}

impl SessionEffects for crate::effects::Effects {
    async fn listening(&mut self) {
        crate::effects::Effects::listening(self).await;
    }

    async fn partial(&mut self, text: &str) {
        crate::effects::Effects::partial(self, text).await;
    }

    async fn transcribing(&mut self) {
        crate::effects::Effects::transcribing(self).await;
    }

    async fn done(&mut self) {
        crate::effects::Effects::done(self).await;
    }

    async fn history(&mut self, text: &str, duration: Duration) {
        crate::effects::Effects::history(self, text, duration).await;
    }

    async fn no_speech(&mut self) {
        crate::effects::Effects::no_speech(self).await;
    }

    async fn error(&mut self, message: &str) {
        crate::effects::Effects::error(self, message).await;
    }

    async fn heartbeat(&mut self) {
        crate::effects::Effects::heartbeat(self).await;
    }

    async fn level(&mut self, chunk: &[i16]) {
        crate::effects::Effects::level(self, chunk).await;
    }

    async fn panel(&mut self, snapshot: &Snapshot) {
        crate::effects::Effects::panel(self, snapshot).await;
    }
}

pub struct Session<F, C, I, E>
where
    F: SourceFactory,
    C: Connector,
    I: SessionInjector,
    E: SessionEffects,
{
    factory: F,
    connector: C,
    injector: I,
    effects: E,
    config: SessionConfig,
    phase: Phase,
    started: Option<Instant>,
    phase_started: Instant,
    last_error: Option<String>,
    last_transcript: Option<String>,
    spool_path: Option<PathBuf>,
    source: Option<F::Source>,
    client: Option<C::Client>,
    spool: Option<Spool>,
    last_heartbeat: tokio::time::Instant,
}

impl<F, C, I, E> Session<F, C, I, E>
where
    F: SourceFactory,
    C: Connector,
    I: SessionInjector,
    E: SessionEffects,
{
    pub fn new(factory: F, connector: C, injector: I, effects: E, config: SessionConfig) -> Self {
        Self {
            factory,
            connector,
            injector,
            effects,
            config,
            phase: Phase::Idle,
            started: None,
            phase_started: Instant::now(),
            last_error: None,
            last_transcript: None,
            spool_path: None,
            source: None,
            client: None,
            spool: None,
            last_heartbeat: tokio::time::Instant::now(),
        }
    }

    pub fn status(&self) -> Snapshot {
        Snapshot {
            phase: self.phase,
            elapsed: self
                .started
                .map(|start| start.elapsed())
                .unwrap_or_default(),
            phase_elapsed: self.phase_started.elapsed(),
            model: self.config.model.clone(),
            last_error: self.last_error.clone(),
            last_transcript: self.last_transcript.clone(),
            spool: self.spool_path.clone(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub async fn start(&mut self, verb: DictationVerb) -> Result<(), SessionError> {
        match self.start_inner(verb).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.fail(&error).await;
                Err(error)
            }
        }
    }

    async fn start_inner(&mut self, verb: DictationVerb) -> Result<(), SessionError> {
        match self.phase {
            Phase::Recording | Phase::Connecting => return Ok(()),
            Phase::Finalising => return Err(SessionError::Busy),
            Phase::Idle | Phase::Error => {}
        }
        self.reset_for_start();
        self.set_phase(Phase::Connecting);
        self.started = Some(Instant::now());
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;

        self.injector.start(verb).await?;

        let mut spool = Spool::create(&self.config.recordings_dir)?;
        self.spool_path = Some(spool.path().to_path_buf());
        let mut source = self.factory.open()?;
        self.effects.listening().await;
        let mut pre_roll: VecDeque<Vec<i16>> = VecDeque::new();

        let connector = &mut self.connector;
        let mut connect = Box::pin(connector.connect());
        let mut client = loop {
            tokio::select! {
                result = &mut connect => break result?,
                chunk = source.next_chunk() => {
                    let Some(chunk) = chunk? else {
                        return Err(SessionError::Audio(AudioError::Exited(
                            "the microphone ended while connecting".to_string(),
                        )));
                    };
                    spool.write(&chunk)?;
                    push_pre_roll(&mut pre_roll, chunk);
                }
            }
        };
        drop(connect);

        loop {
            tokio::select! {
                event = client.next_event() => {
                    match event? {
                        Some(ServerEvent::SessionStarted { .. }) => break,
                        Some(ServerEvent::Error(error)) => {
                            return Err(SessionError::Realtime(RealtimeError::Server(error)));
                        }
                        Some(_) => {}
                        None => return Err(SessionError::Closed),
                    }
                }
                chunk = source.next_chunk() => {
                    let Some(chunk) = chunk? else {
                        return Err(SessionError::Audio(AudioError::Exited(
                            "the microphone ended while connecting".to_string(),
                        )));
                    };
                    spool.write(&chunk)?;
                    push_pre_roll(&mut pre_roll, chunk);
                }
            }
        }

        for chunk in pre_roll {
            client.send_audio(&chunk).await?;
        }

        self.spool = Some(spool);
        self.source = Some(source);
        self.client = Some(client);
        self.set_phase(Phase::Recording);
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
        self.last_heartbeat = tokio::time::Instant::now();
        Ok(())
    }

    /// One step of the recording loop. The daemon calls this until it returns
    /// `Finished` or `stop` is requested.
    pub async fn pump(&mut self) -> Result<Pump, SessionError> {
        match self.pump_inner().await {
            Ok(pump) => Ok(pump),
            Err(error) => {
                self.fail(&error).await;
                Err(error)
            }
        }
    }

    async fn pump_inner(&mut self) -> Result<Pump, SessionError> {
        if self.phase != Phase::Recording {
            return Ok(Pump::Finished);
        }
        enum Step {
            Source(Result<Option<Vec<i16>>, AudioError>),
            Event(Result<Option<ServerEvent>, RealtimeError>),
            Heartbeat,
        }

        let source = self.source.as_mut().ok_or(SessionError::NotStarted)?;
        let client = self.client.as_mut().ok_or(SessionError::NotStarted)?;
        let step = tokio::select! {
            result = source.next_chunk() => Step::Source(result),
            result = client.next_event() => Step::Event(result),
            _ = tokio::time::sleep_until(self.last_heartbeat + self.config.heartbeat) => Step::Heartbeat,
        };

        match step {
            Step::Source(Ok(Some(chunk))) => {
                self.spool
                    .as_mut()
                    .ok_or(SessionError::NotStarted)?
                    .write(&chunk)?;
                self.client
                    .as_mut()
                    .ok_or(SessionError::NotStarted)?
                    .send_audio(&chunk)
                    .await?;
                self.effects.level(&chunk).await;
                Ok(Pump::Continue)
            }
            Step::Source(Ok(None)) => {
                let _ = self.stop().await;
                Ok(Pump::Finished)
            }
            Step::Source(Err(error)) => Err(SessionError::Audio(error)),
            Step::Event(Ok(Some(ServerEvent::Partial(text)))) => {
                self.effects.partial(&text).await;
                self.injector.partial(&text).await?;
                Ok(Pump::Continue)
            }
            Step::Event(Ok(Some(ServerEvent::Committed(text)))) => {
                self.injector.commit(&text).await?;
                self.append_transcript(&text);
                let snapshot = self.status();
                self.effects.panel(&snapshot).await;
                Ok(Pump::Continue)
            }
            Step::Event(Ok(Some(ServerEvent::Final(text)))) => {
                self.injector.commit(&text).await?;
                self.append_transcript(&text);
                let snapshot = self.status();
                self.effects.panel(&snapshot).await;
                Ok(Pump::Continue)
            }
            Step::Event(Ok(Some(ServerEvent::Error(error)))) => {
                Err(SessionError::Realtime(RealtimeError::Server(error)))
            }
            Step::Event(Ok(Some(_))) => Ok(Pump::Continue),
            Step::Event(Ok(None)) => Err(SessionError::Closed),
            Step::Event(Err(error)) => Err(SessionError::Realtime(error)),
            Step::Heartbeat => {
                self.effects.heartbeat().await;
                self.last_heartbeat = tokio::time::Instant::now();
                Ok(Pump::Continue)
            }
        }
    }

    pub async fn stop(&mut self) -> Result<Snapshot, SessionError> {
        match self.stop_inner().await {
            Ok(()) => Ok(self.status()),
            Err(error) => {
                self.fail(&error).await;
                Err(error)
            }
        }
    }

    async fn stop_inner(&mut self) -> Result<(), SessionError> {
        if matches!(self.phase, Phase::Idle | Phase::Finalising | Phase::Error) {
            return Ok(());
        }
        if self.phase == Phase::Connecting {
            return Err(SessionError::NotStarted);
        }
        self.set_phase(Phase::Finalising);
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
        self.effects.transcribing().await;

        if let Some(source) = self.source.as_mut() {
            source.stop().await;
        }
        self.source = None;

        let tail = match self.client.as_mut() {
            Some(client) => client.stop_and_drain().await?,
            None => Vec::new(),
        };
        self.client = None;
        for text in tail {
            self.injector.commit(&text).await?;
            self.append_transcript(&text);
        }
        self.injector.stop().await?;

        let has_text = self
            .last_transcript
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        if has_text {
            let text = self.last_transcript.clone().unwrap_or_default();
            let duration = self
                .started
                .map(|start| start.elapsed())
                .unwrap_or_default();
            self.effects.history(&text, duration).await;
            self.effects.done().await;
        } else {
            self.effects.no_speech().await;
        }

        let spool_path = match self.spool.take() {
            Some(spool) => Some(spool.finish()?),
            None => self.spool_path.take(),
        };
        if !has_text || !self.config.keep_audio {
            if let Some(path) = &spool_path {
                let _ = std::fs::remove_file(path);
            }
            self.spool_path = None;
        } else {
            if let (Some(path), Some(text)) = (&spool_path, &self.last_transcript) {
                // A kept successful take gets the same sidecar retry-last uses
                // to mark a finished take; otherwise the next retry would
                // transcribe and paste it again.
                let _ = write_sidecar(path, text);
            }
            self.spool_path = spool_path;
        }
        self.set_phase(Phase::Idle);
        self.started = None;
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
        Ok(())
    }

    pub async fn cancel(&mut self) {
        if let Some(source) = self.source.as_mut() {
            source.stop().await;
        }
        if let Some(client) = self.client.as_mut() {
            client.close().await;
        }
        self.source = None;
        self.client = None;
        self.injector.cancel().await;
        if let Some(path) = &self.spool_path {
            let _ = std::fs::remove_file(path);
        }
        if let Some(spool) = self.spool.take() {
            let _ = spool.finish();
        }
        self.spool_path = None;
        self.set_phase(Phase::Idle);
        self.started = None;
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
    }

    /// Called by the daemon when a `start` future was cancelled while it was
    /// still connecting. The local source and spool were dropped by the
    /// cancelled future; the WAV stays on disk for `retry-last`.
    pub async fn abort_connecting(&mut self) {
        if self.phase != Phase::Connecting {
            return;
        }
        let _ = self.injector.abort().await;
        self.set_phase(Phase::Idle);
        self.started = None;
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
    }

    async fn fail(&mut self, error: &SessionError) {
        self.set_phase(Phase::Error);
        self.last_error = Some(error.to_string());
        if let Some(source) = self.source.as_mut() {
            source.stop().await;
        }
        if let Some(client) = self.client.as_mut() {
            client.close().await;
        }
        self.source = None;
        self.client = None;
        let _ = self.injector.abort().await;
        if let Some(spool) = self.spool.take() {
            let _ = spool.finish();
        }
        self.effects.error(&error.to_string()).await;
        let snapshot = self.status();
        self.effects.panel(&snapshot).await;
    }

    fn append_transcript(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        match &mut self.last_transcript {
            Some(existing) => {
                existing.push(' ');
                existing.push_str(text);
            }
            None => self.last_transcript = Some(text.to_string()),
        }
    }

    fn reset_for_start(&mut self) {
        self.last_error = None;
        self.last_transcript = None;
        self.spool_path = None;
        self.source = None;
        self.client = None;
        self.spool = None;
    }

    fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        self.phase_started = Instant::now();
    }
}

fn push_pre_roll(pre_roll: &mut VecDeque<Vec<i16>>, chunk: Vec<i16>) {
    pre_roll.push_back(chunk);
    if pre_roll.len() > PRE_ROLL_CHUNKS {
        pre_roll.pop_front();
    }
}

fn write_sidecar(wav: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(wav.with_extension("txt"))?;
    file.write_all(text.as_bytes())?;
    file.write_all(b"\n")
}
