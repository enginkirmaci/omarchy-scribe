//! Every way a dictation session can end badly, with fakes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use scribe::audio::{AudioError, SoundSource};
use scribe::inject::{DictationVerb, InjectError, StartOutcome, StopOutcome};
use scribe::realtime::{RealtimeError, RealtimeSettings, ServerError, ServerEvent};
use scribe::session::{
    Connector, Phase, Pump, RealtimeConnector, Session, SessionConfig, SessionEffects,
    SessionInjector, SourceFactory, Transcriber,
};
use tokio::sync::mpsc;

type Chunk = Result<Option<Vec<i16>>, AudioError>;

struct ChannelSource {
    chunks: mpsc::UnboundedReceiver<Chunk>,
}

impl SoundSource for ChannelSource {
    async fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, AudioError> {
        match self.chunks.recv().await {
            Some(chunk) => chunk,
            None => Ok(None),
        }
    }

    async fn stop(&mut self) {}
}

struct Factory {
    source: Option<ChannelSource>,
    open_error: Option<AudioError>,
}

impl SourceFactory for Factory {
    type Source = ChannelSource;

    fn open(&mut self) -> Result<Self::Source, AudioError> {
        if let Some(error) = &self.open_error {
            return Err(error.clone());
        }
        self.source.take().ok_or(AudioError::Missing)
    }
}

struct FakeClient {
    events: mpsc::UnboundedReceiver<ServerEvent>,
    drained: Vec<String>,
}

impl Transcriber for FakeClient {
    async fn send_audio(&mut self, _samples: &[i16]) -> Result<(), RealtimeError> {
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ServerEvent>, RealtimeError> {
        Ok(self.events.recv().await)
    }

    async fn stop_and_drain(&mut self) -> Result<Vec<String>, RealtimeError> {
        Ok(std::mem::take(&mut self.drained))
    }

    async fn close(&mut self) {}
}

struct ConnectorImpl {
    client: Option<FakeClient>,
    delay: Duration,
}

impl Connector for ConnectorImpl {
    type Client = FakeClient;

    async fn connect(&mut self) -> Result<Self::Client, RealtimeError> {
        tokio::time::sleep(self.delay).await;
        self.client
            .take()
            .ok_or_else(|| RealtimeError::Connect("the fake connector was used twice".to_string()))
    }
}

#[derive(Clone, Default)]
struct FakeInjector {
    calls: Arc<Mutex<Vec<String>>>,
    fail_commit: bool,
}

impl FakeInjector {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl SessionInjector for FakeInjector {
    async fn start(&mut self, verb: DictationVerb) -> Result<StartOutcome, InjectError> {
        self.calls.lock().unwrap().push(format!("start:{verb:?}"));
        Ok(StartOutcome::Live)
    }

    async fn partial(&mut self, text: &str) -> Result<(), InjectError> {
        self.calls.lock().unwrap().push(format!("partial:{text}"));
        Ok(())
    }

    async fn commit(&mut self, text: &str) -> Result<(), InjectError> {
        self.calls.lock().unwrap().push(format!("commit:{text}"));
        if self.fail_commit {
            return Err(InjectError::FocusLost);
        }
        Ok(())
    }

    async fn stop(&mut self) -> Result<StopOutcome, InjectError> {
        self.calls.lock().unwrap().push("stop".to_string());
        Ok(StopOutcome::Committed)
    }

    async fn cancel(&mut self) {
        self.calls.lock().unwrap().push("cancel".to_string());
    }

    async fn abort(&mut self) -> Result<(), InjectError> {
        self.calls.lock().unwrap().push("abort".to_string());
        Ok(())
    }
}

#[derive(Clone, Default)]
struct FakeEffects {
    calls: Arc<Mutex<Vec<String>>>,
    histories: Arc<Mutex<Vec<String>>>,
}

impl FakeEffects {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn histories(&self) -> Vec<String> {
        self.histories.lock().unwrap().clone()
    }
}

impl SessionEffects for FakeEffects {
    async fn listening(&mut self) {
        self.calls.lock().unwrap().push("listening".to_string());
    }

    async fn partial(&mut self, text: &str) {
        self.calls.lock().unwrap().push(format!("partial:{text}"));
    }

    async fn transcribing(&mut self) {
        self.calls.lock().unwrap().push("transcribing".to_string());
    }

    async fn done(&mut self) {
        self.calls.lock().unwrap().push("done".to_string());
    }

    async fn history(&mut self, text: &str, _duration: std::time::Duration) {
        self.histories.lock().unwrap().push(text.to_string());
    }

    async fn no_speech(&mut self) {
        self.calls.lock().unwrap().push("no_speech".to_string());
    }

    async fn error(&mut self, message: &str) {
        self.calls.lock().unwrap().push(format!("error:{message}"));
    }

    async fn heartbeat(&mut self) {
        self.calls.lock().unwrap().push("heartbeat".to_string());
    }
}

struct Harness {
    session: Session<Factory, ConnectorImpl, FakeInjector, FakeEffects>,
    chunks: mpsc::UnboundedSender<Chunk>,
    events: mpsc::UnboundedSender<ServerEvent>,
    injector: FakeInjector,
    effects: FakeEffects,
    _recordings: tempfile::TempDir,
}

fn harness(open_error: Option<AudioError>, drained: Vec<String>, fail_commit: bool) -> Harness {
    harness_with_delay(open_error, drained, fail_commit, Duration::ZERO)
}

fn harness_with_delay(
    open_error: Option<AudioError>,
    drained: Vec<String>,
    fail_commit: bool,
    connector_delay: Duration,
) -> Harness {
    let recordings = tempfile::TempDir::new().unwrap();
    let (chunk_tx, chunk_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let injector = FakeInjector {
        calls: Arc::default(),
        fail_commit,
    };
    let effects = FakeEffects::default();

    let session = Session::new(
        Factory {
            source: Some(ChannelSource { chunks: chunk_rx }),
            open_error,
        },
        ConnectorImpl {
            client: Some(FakeClient {
                events: event_rx,
                drained,
            }),
            delay: connector_delay,
        },
        injector.clone(),
        effects.clone(),
        SessionConfig {
            model: "scribe_v3_live".to_string(),
            keep_audio: false,
            recordings_dir: recordings.path().join("recordings"),
            heartbeat: Duration::from_secs(60),
        },
    );

    Harness {
        session,
        chunks: chunk_tx,
        events: event_tx,
        injector,
        effects,
        _recordings: recordings,
    }
}

fn started(harness: &Harness) {
    harness
        .events
        .send(ServerEvent::SessionStarted {
            session_id: "s-1".to_string(),
        })
        .unwrap();
}

#[tokio::test]
async fn a_server_error_sets_error_keeps_the_spool_and_aborts_injection() {
    let harness = harness(None, Vec::new(), false);
    started(&harness);
    harness
        .events
        .send(ServerEvent::Error(ServerError::new("quota_exceeded")))
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    let spool = session.status().spool.unwrap();
    let error = session.pump().await.unwrap_err();

    assert!(error.to_string().contains("quota"));
    assert_eq!(session.phase(), Phase::Error);
    assert!(session.status().last_error.unwrap().contains("quota"));
    assert!(spool.exists());
    assert!(harness.injector.calls().contains(&"abort".to_string()));
    assert!(
        harness
            .effects
            .calls()
            .iter()
            .any(|call| call.starts_with("error:"))
    );
}

#[tokio::test]
async fn a_microphone_failure_before_connect_keeps_the_spool() {
    let harness = harness(
        Some(AudioError::Exited("no target node".to_string())),
        Vec::new(),
        false,
    );
    let mut session = harness.session;
    let error = session.start(DictationVerb::Toggle).await.unwrap_err();
    assert!(error.to_string().contains("no target node"));
    assert_eq!(session.phase(), Phase::Error);
    assert!(session.status().spool.unwrap().exists());
    assert!(harness.injector.calls().contains(&"abort".to_string()));
}

#[tokio::test]
async fn a_microphone_failure_mid_session_keeps_the_spool() {
    let harness = harness(None, Vec::new(), false);
    started(&harness);
    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    let spool = session.status().spool.unwrap();
    harness
        .chunks
        .send(Err(AudioError::Exited("pipe broke".to_string())))
        .unwrap();

    assert!(session.pump().await.is_err());
    assert_eq!(session.phase(), Phase::Error);
    assert!(spool.exists());
}

#[tokio::test]
async fn an_empty_session_deletes_the_spool_and_says_no_speech() {
    let harness = harness(None, Vec::new(), false);
    started(&harness);
    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    let spool = session.status().spool.unwrap();

    let snapshot = session.stop().await.unwrap();
    assert_eq!(snapshot.phase, Phase::Idle);
    assert!(snapshot.last_transcript.is_none());
    assert!(snapshot.spool.is_none());
    assert!(!spool.exists());
    assert!(harness.effects.calls().contains(&"no_speech".to_string()));
    assert!(harness.effects.histories().is_empty());
}

#[tokio::test]
async fn a_commit_failure_aborts_without_panicking() {
    let harness = harness(None, vec!["son".to_string()], true);
    started(&harness);
    harness
        .events
        .send(ServerEvent::Committed("metin".to_string()))
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    let spool = session.status().spool.unwrap();
    assert!(session.pump().await.is_err());
    assert_eq!(session.phase(), Phase::Error);
    assert!(spool.exists());
    assert!(harness.injector.calls().contains(&"abort".to_string()));
}

#[tokio::test]
async fn double_stop_is_idempotent() {
    let harness = harness(None, vec!["son".to_string()], false);
    started(&harness);
    harness
        .events
        .send(ServerEvent::Committed("metin".to_string()))
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    session.pump().await.unwrap();
    session.stop().await.unwrap();
    session.stop().await.unwrap();

    let calls = harness.effects.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "transcribing")
            .count(),
        1
    );
}

#[tokio::test]
async fn repeated_start_while_recording_is_idempotent() {
    let harness = harness(None, Vec::new(), false);
    started(&harness);
    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    session.start(DictationVerb::Toggle).await.unwrap();

    assert_eq!(
        harness
            .injector
            .calls()
            .iter()
            .filter(|call| call.starts_with("start:"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_missing_key_is_a_readable_connect_error() {
    let settings = RealtimeSettings {
        model: "scribe_v3_live".to_string(),
        language: Some("tr".to_string()),
        commit: "vad".to_string(),
        vad_silence_threshold_secs: 1.0,
    };
    let mut connector = RealtimeConnector::new(settings, None);
    let error = match connector.connect().await {
        Ok(_) => panic!("expected a missing key"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("no ElevenLabs API key"));
}

#[tokio::test]
async fn auth_quota_and_rate_errors_all_end_in_error_with_the_spool() {
    for code in ["auth_error", "quota_exceeded", "rate_limited"] {
        let harness = harness(None, Vec::new(), false);
        started(&harness);
        harness
            .events
            .send(ServerEvent::Error(ServerError::new(code)))
            .unwrap();

        let mut session = harness.session;
        session.start(DictationVerb::Toggle).await.unwrap();
        let spool = session.status().spool.unwrap();
        let error = session.pump().await.unwrap_err();
        assert!(error.to_string().len() > 10, "no sentence for {code}");
        assert_eq!(session.phase(), Phase::Error, "wrong phase for {code}");
        assert!(spool.exists(), "spool deleted for {code}");
    }
}

#[tokio::test]
async fn a_source_that_ends_cleanly_stops_and_reports_no_speech() {
    let harness = harness(None, Vec::new(), false);
    started(&harness);
    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    let spool = session.status().spool.unwrap();
    harness.chunks.send(Ok(None)).unwrap();

    assert_eq!(session.pump().await.unwrap(), Pump::Finished);
    assert_eq!(session.phase(), Phase::Idle);
    assert!(!spool.exists());
    assert!(harness.effects.calls().contains(&"no_speech".to_string()));
    assert!(harness.effects.histories().is_empty());
}

#[tokio::test]
async fn stopping_while_connecting_drops_the_start_future_cleanly() {
    let harness = harness_with_delay(None, Vec::new(), false, Duration::from_secs(10));
    let mut session = harness.session;

    {
        let start = session.start(DictationVerb::Toggle);
        tokio::pin!(start);
        tokio::select! {
            result = &mut start => panic!("start finished unexpectedly: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }

    session.abort_connecting().await;
    assert_eq!(session.phase(), Phase::Idle);
    assert!(harness.injector.calls().contains(&"abort".to_string()));
    assert!(session.status().spool.unwrap().exists());
}
