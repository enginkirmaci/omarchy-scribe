//! The session state machine with a fake microphone, server, injector and effects.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use scribe::audio::{AudioError, SoundSource};
use scribe::inject::{DictationVerb, InjectError, StartOutcome, StopOutcome};
use scribe::realtime::{RealtimeError, ServerEvent};
use scribe::session::{
    Connector, Phase, Pump, Session, SessionConfig, SessionEffects, SessionInjector, Snapshot,
    SourceFactory, Transcriber,
};
use tokio::sync::mpsc;

struct ChannelSource {
    chunks: mpsc::UnboundedReceiver<Option<Vec<i16>>>,
}

impl SoundSource for ChannelSource {
    async fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, AudioError> {
        Ok(self.chunks.recv().await.flatten())
    }

    async fn stop(&mut self) {}
}

struct ChannelFactory {
    source: Option<ChannelSource>,
}

impl SourceFactory for ChannelFactory {
    type Source = ChannelSource;

    fn open(&mut self) -> Result<Self::Source, AudioError> {
        self.source.take().ok_or(AudioError::Missing)
    }
}

struct FakeClient {
    events: mpsc::UnboundedReceiver<ServerEvent>,
    sent: Arc<Mutex<Vec<Vec<i16>>>>,
    drained: Vec<String>,
    closed: bool,
}

impl Transcriber for FakeClient {
    async fn send_audio(&mut self, samples: &[i16]) -> Result<(), RealtimeError> {
        self.sent.lock().unwrap().push(samples.to_vec());
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ServerEvent>, RealtimeError> {
        Ok(self.events.recv().await)
    }

    async fn stop_and_drain(&mut self) -> Result<Vec<String>, RealtimeError> {
        Ok(std::mem::take(&mut self.drained))
    }

    async fn close(&mut self) {
        self.closed = true;
    }
}

struct FakeConnector {
    client: Option<FakeClient>,
    delay: Duration,
    fail: bool,
}

impl Connector for FakeConnector {
    type Client = FakeClient;

    async fn connect(&mut self) -> Result<Self::Client, RealtimeError> {
        tokio::time::sleep(self.delay).await;
        if self.fail {
            return Err(RealtimeError::Connect("no network".to_string()));
        }
        self.client
            .take()
            .ok_or_else(|| RealtimeError::Connect("the fake connector was used twice".to_string()))
    }
}

#[derive(Clone, Default)]
struct FakeInjector {
    calls: Arc<Mutex<Vec<String>>>,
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
    panels: Arc<Mutex<Vec<String>>>,
    histories: Arc<Mutex<Vec<(String, u128)>>>,
}

impl FakeEffects {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn panels(&self) -> Vec<String> {
        self.panels.lock().unwrap().clone()
    }

    fn histories(&self) -> Vec<(String, u128)> {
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

    async fn history(&mut self, text: &str, duration: Duration) {
        self.calls.lock().unwrap().push(format!("history:{text}"));
        self.histories
            .lock()
            .unwrap()
            .push((text.to_string(), duration.as_millis()));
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

    async fn panel(&mut self, snapshot: &Snapshot) {
        self.panels.lock().unwrap().push(format!(
            "{}:{:?}",
            snapshot.phase.as_str(),
            snapshot.last_transcript
        ));
    }
}

struct Harness {
    session: Session<ChannelFactory, FakeConnector, FakeInjector, FakeEffects>,
    chunks: mpsc::UnboundedSender<Option<Vec<i16>>>,
    events: mpsc::UnboundedSender<ServerEvent>,
    sent: Arc<Mutex<Vec<Vec<i16>>>>,
    injector: FakeInjector,
    effects: FakeEffects,
    _recordings: tempfile::TempDir,
}

fn harness(keep_audio: bool, connector_delay: Duration, fail: bool) -> Harness {
    harness_with_heartbeat(keep_audio, connector_delay, fail, Duration::from_secs(60))
}

fn harness_with_heartbeat(
    keep_audio: bool,
    connector_delay: Duration,
    fail: bool,
    heartbeat: Duration,
) -> Harness {
    let recordings = tempfile::TempDir::new().unwrap();
    let (chunk_tx, chunk_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let injector = FakeInjector::default();
    let effects = FakeEffects::default();

    let client = FakeClient {
        events: event_rx,
        sent: sent.clone(),
        drained: vec!["son".to_string()],
        closed: false,
    };
    let source = ChannelSource { chunks: chunk_rx };

    let session = Session::new(
        ChannelFactory {
            source: Some(source),
        },
        FakeConnector {
            client: Some(client),
            delay: connector_delay,
            fail,
        },
        injector.clone(),
        effects.clone(),
        SessionConfig {
            model: "scribe_v3_live".to_string(),
            keep_audio,
            recordings_dir: recordings.path().join("recordings"),
            heartbeat,
        },
    );

    Harness {
        session,
        chunks: chunk_tx,
        events: event_tx,
        sent,
        injector,
        effects,
        _recordings: recordings,
    }
}

fn chunk(first: i16) -> Vec<i16> {
    let mut chunk = vec![0i16; 1_600];
    chunk[0] = first;
    chunk
}

#[tokio::test]
async fn pre_roll_is_capped_and_flushed_before_live_audio() {
    let harness = harness(false, Duration::from_millis(30), false);
    for index in 0..25 {
        harness.chunks.send(Some(chunk(index))).unwrap();
    }
    harness
        .events
        .send(ServerEvent::SessionStarted {
            session_id: "s-1".to_string(),
        })
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    assert_eq!(session.status().phase, Phase::Recording);

    {
        let sent = harness.sent.lock().unwrap();
        assert_eq!(sent.len(), 20);
        assert_eq!(sent[0][0], 5);
        assert_eq!(sent[19][0], 24);
    }

    let spool_before_stop = session.status().spool.clone().unwrap();
    assert!(spool_before_stop.exists());

    harness
        .events
        .send(ServerEvent::Partial("mer".to_string()))
        .unwrap();
    harness
        .events
        .send(ServerEvent::Committed("merhaba".to_string()))
        .unwrap();
    harness
        .events
        .send(ServerEvent::Final("dünya".to_string()))
        .unwrap();
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);

    let snapshot = session.stop().await.unwrap();
    assert_eq!(snapshot.phase, Phase::Idle);
    assert_eq!(
        snapshot.last_transcript.as_deref(),
        Some("merhaba dünya son")
    );
    assert!(!spool_before_stop.exists());
    assert!(snapshot.spool.is_none());

    assert_eq!(
        harness.injector.calls(),
        vec![
            "start:Toggle".to_string(),
            "partial:mer".to_string(),
            "commit:merhaba".to_string(),
            "commit:dünya".to_string(),
            "commit:son".to_string(),
            "stop".to_string(),
        ]
    );
    assert_eq!(
        harness.effects.calls(),
        vec![
            "listening".to_string(),
            "partial:mer".to_string(),
            "transcribing".to_string(),
            "history:merhaba dünya son".to_string(),
            "done".to_string(),
        ]
    );
    let histories = harness.effects.histories();
    assert_eq!(histories.len(), 1);
    assert_eq!(histories[0].0, "merhaba dünya son");
    assert!(histories[0].1 > 0);

    let panels = harness.effects.panels();
    assert_eq!(panels.first().map(String::as_str), Some("connecting:None"));
    assert!(panels.iter().any(|panel| panel == "recording:None"));
    assert!(
        panels
            .iter()
            .any(|panel| panel == "idle:Some(\"merhaba dünya son\")"),
        "{panels:?}"
    );
}

#[tokio::test]
async fn keep_audio_keeps_the_spool_after_success() {
    let harness = harness(true, Duration::ZERO, false);
    harness
        .events
        .send(ServerEvent::SessionStarted {
            session_id: "s-1".to_string(),
        })
        .unwrap();
    harness
        .events
        .send(ServerEvent::Committed("tamam".to_string()))
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);
    let path = session.status().spool.clone().unwrap();
    session.stop().await.unwrap();
    assert!(path.exists());
    assert_eq!(
        std::fs::read_to_string(path.with_extension("txt")).unwrap(),
        "tamam son\n"
    );
}

#[tokio::test]
async fn a_partial_never_commits_text() {
    let harness = harness(false, Duration::ZERO, false);
    harness
        .events
        .send(ServerEvent::SessionStarted {
            session_id: "s-1".to_string(),
        })
        .unwrap();
    harness
        .events
        .send(ServerEvent::Partial("yarım".to_string()))
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);
    assert!(
        !harness
            .injector
            .calls()
            .iter()
            .any(|call| call.starts_with("commit:"))
    );
}

#[tokio::test]
async fn a_connect_failure_keeps_the_spool_and_sets_error() {
    let harness = harness(false, Duration::from_millis(20), true);
    harness.chunks.send(Some(chunk(1))).unwrap();

    let mut session = harness.session;
    let error = session.start(DictationVerb::Toggle).await.unwrap_err();
    assert!(error.to_string().contains("no network"));
    let snapshot = session.status();
    assert_eq!(snapshot.phase, Phase::Error);
    assert!(snapshot.last_error.unwrap().contains("no network"));
    assert!(snapshot.spool.unwrap().exists());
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
async fn a_quiet_session_heartbeats_the_current_card() {
    let harness = harness_with_heartbeat(false, Duration::ZERO, false, Duration::from_millis(20));
    harness
        .events
        .send(ServerEvent::SessionStarted {
            session_id: "s-1".to_string(),
        })
        .unwrap();

    let mut session = harness.session;
    session.start(DictationVerb::Toggle).await.unwrap();
    assert_eq!(session.pump().await.unwrap(), Pump::Continue);
    assert!(harness.effects.calls().contains(&"heartbeat".to_string()));
}
