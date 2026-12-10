//! T16: `retry-last`, `verify-key`, pruning and the spool lifecycle matrix.
//!
//! The batch client points at a raw `TcpListener` on localhost. Nothing here
//! reaches ElevenLabs, and every recording lives under a temporary `HOME`
//! (with `XDG` overrides) so the user's real spool is never touched.

use std::collections::HashMap;
use std::fs::{self, FileTimes, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use scribe::config::Config;
use scribe::inject::{InjectError, PasteSink};
use scribe::key::ApiKey;
use scribe::paths::{Env, Paths};
use scribe::recovery::{
    FailedTake, KeyCheck, PRUNE_MAX_AGE, PRUNE_MAX_BYTES, PruneLimits, Recording, RetryAction,
    RetryOptions, SpoolAction, TakeOutcome, VERIFY_SAMPLES, newest_failed_take, plan_prune, prune,
    retry_last, run, scan_recordings, spool_action, verify_key_with_base,
};
use scribe::spool::Spool;
use scribe::transcribe::{BATCH_FALLBACK_MODEL, BATCH_MODEL, parse_wav};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const KEY: &str = "test-key";

// ---------------------------------------------------------------------------
// Fakes and fixtures
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct FakePaste {
    calls: Arc<Mutex<Vec<String>>>,
    fail_paste: bool,
    fail_copy: bool,
}

impl FakePaste {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl PasteSink for FakePaste {
    async fn paste(&self, text: &str) -> Result<(), InjectError> {
        self.calls.lock().unwrap().push(format!("paste:{text}"));
        if self.fail_paste {
            Err(InjectError::Paste("no clipboard owner".to_string()))
        } else {
            Ok(())
        }
    }

    async fn copy(&self, text: &str) -> Result<(), InjectError> {
        self.calls.lock().unwrap().push(format!("copy:{text}"));
        if self.fail_copy {
            Err(InjectError::Clipboard("wl-copy failed".to_string()))
        } else {
            Ok(())
        }
    }
}

fn setup() -> (TempDir, Paths) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let config = dir.path().join("config");
    let state = dir.path().join("state");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&state).unwrap();
    // Every XDG root is a temporary directory; the real recordings spool is
    // never in reach of these tests.
    let env = Env::new([
        ("HOME", home.to_string_lossy()),
        ("XDG_CONFIG_HOME", config.to_string_lossy()),
        ("XDG_STATE_HOME", state.to_string_lossy()),
    ]);
    let paths = Paths::discover(&env).unwrap();
    assert!(paths.recordings_dir().starts_with(&state));
    (dir, paths)
}

fn key() -> ApiKey {
    ApiKey::new(KEY).unwrap()
}

fn options(paths: &Paths, base: impl Into<String>) -> RetryOptions {
    RetryOptions {
        recordings_dir: paths.recordings_dir(),
        language: Some("tr".to_string()),
        keep_audio: false,
        base: base.into(),
        timeout: Duration::from_secs(5),
    }
}

/// A finalised Spool WAV with an explicit modification time, so ordering never
/// depends on how fast the test creates takes.
fn make_take(dir: &Path, samples: &[i16], modified: SystemTime) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let mut spool = Spool::create(dir).unwrap();
    spool.write(samples).unwrap();
    let path = spool.finish().unwrap();
    let file = OpenOptions::new().write(true).open(&path).unwrap();
    file.set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    path
}

fn speech() -> Vec<i16> {
    (0..1_600)
        .map(|index| ((index % 64) as i16 - 32) * 100)
        .collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn same_paths(mut left: Vec<PathBuf>, mut right: Vec<PathBuf>) -> bool {
    left.sort();
    right.sort();
    left == right
}

// ---------------------------------------------------------------------------
// A raw HTTP server for the batch client
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

struct HttpServer {
    base: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    handle: JoinHandle<()>,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn multipart_field(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let marker = format!("name=\"{name}\"");
    let start = text.find(&marker)?;
    let rest = &text[start + marker.len()..];
    let value_start = rest.find("\r\n\r\n")? + 4;
    let tail = &rest[value_start..];
    let end = tail.find("\r\n--").unwrap_or(tail.len());
    Some(tail[..end].trim_end_matches(['\r', '\n']).to_string())
}

async fn read_request(stream: &mut TcpStream) -> CapturedRequest {
    let mut buffer = Vec::new();
    let header_end = loop {
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "connection closed before the request headers");
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position;
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap().to_string();
    let path = parts.next().unwrap().to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = [0u8; 8192];
        let read = stream.read(&mut chunk).await.unwrap();
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);

    CapturedRequest {
        method,
        path,
        headers,
        body,
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        _ => "Internal Server Error",
    }
}

async fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        reason(status),
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
    let _ = stream.shutdown().await;
}

async fn serve(responses: Vec<(u16, &'static str)>) -> HttpServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}/v1/speech-to-text",
        listener.local_addr().unwrap()
    );
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server_captured = captured.clone();
    let handle = tokio::spawn(async move {
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            server_captured.lock().unwrap().push(request);
            respond(&mut stream, status, body).await;
        }
    });
    HttpServer {
        base,
        captured,
        handle,
    }
}

/// A server that accepts the request and then never answers, for the timeout
/// cases. The test aborts it.
async fn hold() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}/v1/speech-to-text",
        listener.local_addr().unwrap()
    );
    let handle = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_request(&mut stream).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    (base, handle)
}

// ---------------------------------------------------------------------------
// Spool lifecycle matrix
// ---------------------------------------------------------------------------

#[test]
fn recovery_spool_lifecycle_matrix_matches_the_spec() {
    // T13 applies the first four rows to live takes; the last row belongs to
    // recovery. This table is the single test that covers all five.
    assert_eq!(
        spool_action(TakeOutcome::Success, false),
        SpoolAction::Delete
    );
    assert_eq!(spool_action(TakeOutcome::Success, true), SpoolAction::Keep);
    assert_eq!(spool_action(TakeOutcome::Failure, false), SpoolAction::Keep);
    assert_eq!(spool_action(TakeOutcome::Failure, true), SpoolAction::Keep);
    assert_eq!(spool_action(TakeOutcome::Empty, false), SpoolAction::Delete);
    assert_eq!(spool_action(TakeOutcome::Empty, true), SpoolAction::Delete);
    assert_eq!(
        spool_action(TakeOutcome::RetriedSuccess, false),
        SpoolAction::Delete
    );
    assert_eq!(
        spool_action(TakeOutcome::RetriedSuccess, true),
        SpoolAction::Keep
    );
}

// ---------------------------------------------------------------------------
// Selecting a failed take
// ---------------------------------------------------------------------------

#[test]
fn recovery_newest_failed_take_ignores_finished_and_unfinalised_takes() {
    let (_dir, paths) = setup();
    let recordings = paths.recordings_dir();
    let now = SystemTime::now();

    let older = make_take(&recordings, &speech(), now - Duration::from_secs(7_200));
    let newer = make_take(&recordings, &speech(), now - Duration::from_secs(3_600));

    // A finished take is newer than every failed one; it must still be ignored.
    let finished = make_take(&recordings, &speech(), now);
    fs::write(finished.with_extension("txt"), "already done\n").unwrap();

    let take = newest_failed_take(&recordings).unwrap().unwrap();
    assert_eq!(
        take,
        FailedTake {
            wav: newer.clone(),
            transcript: newer.with_extension("txt"),
            modified: fs::metadata(&newer).unwrap().modified().unwrap(),
        }
    );
    assert!(older.exists());

    // A spool that is still being recorded has a zero data size in its header
    // and must not be mistaken for a failed take the notification can retry.
    let mut live = Spool::create(&recordings).unwrap();
    live.write(&speech()).unwrap();
    assert_eq!(newest_failed_take(&recordings).unwrap().unwrap().wav, newer);
    let live = live.finish().unwrap();
    assert_eq!(newest_failed_take(&recordings).unwrap().unwrap().wav, live);
}

#[test]
fn recovery_scan_marks_txt_sidecars_as_finished() {
    let (_dir, paths) = setup();
    let recordings = paths.recordings_dir();
    let now = SystemTime::now();
    let failed = make_take(&recordings, &speech(), now - Duration::from_secs(60));
    let done = make_take(&recordings, &speech(), now);
    fs::write(done.with_extension("txt"), "done\n").unwrap();

    let scanned = scan_recordings(&recordings).unwrap();
    assert_eq!(scanned.len(), 2);
    let failed_entry = scanned
        .iter()
        .find(|recording| recording.path == failed)
        .unwrap();
    let done_entry = scanned
        .iter()
        .find(|recording| recording.path == done)
        .unwrap();
    assert!(!failed_entry.finished);
    assert!(done_entry.finished);
    assert_eq!(done_entry.transcript_path(), done.with_extension("txt"));
    assert_eq!(failed_entry.size, fs::metadata(&failed).unwrap().len());

    // The directory itself is private and the spool files are 0600.
    assert_eq!(mode(&recordings), 0o700);
    assert_eq!(mode(&failed), 0o600);
}

// ---------------------------------------------------------------------------
// retry-last: success, idempotency and retention
// ---------------------------------------------------------------------------

#[tokio::test]
async fn recovery_retry_last_batches_pastes_saves_and_deletes_the_wav() {
    let (_dir, paths) = setup();
    let take = make_take(
        &paths.recordings_dir(),
        &speech(),
        SystemTime::now() - Duration::from_secs(5),
    );
    let wav_bytes = fs::read(&take).unwrap();
    let server = serve(vec![(200, r#"{"text":"merhaba dünya"}"#)]).await;
    let paste = FakePaste::default();

    let result = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;

    assert_eq!(result.action, RetryAction::Pasted);
    assert!(!result.failed());
    assert_eq!(result.text, "merhaba dünya");
    assert_eq!(result.take.as_deref(), Some(take.as_path()));
    assert_eq!(result.transcript, Some(take.with_extension("txt")));
    assert_eq!(result.error, None);

    let transcript = take.with_extension("txt");
    assert_eq!(fs::read_to_string(&transcript).unwrap(), "merhaba dünya\n");
    assert_eq!(mode(&transcript), 0o600, "transcript must be private");
    assert!(!take.exists(), "a retried success deletes the WAV");
    assert_eq!(paste.calls(), vec!["paste:merhaba dünya"]);

    // The CLI line names paths and counts, never the transcript.
    let line = result.line();
    assert!(line.contains("pasted 13 characters"), "{line}");
    assert!(line.contains(&transcript.display().to_string()), "{line}");
    assert!(!line.contains("merhaba"), "{line}");
    assert!(
        !format!("{result:?}").contains("merhaba"),
        "Debug must redact the transcript: {result:?}"
    );

    server.handle.await.unwrap();
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/speech-to-text");
    assert_eq!(requests[0].header("xi-api-key"), Some(KEY));
    assert_eq!(
        multipart_field(&requests[0].body, "model_id").as_deref(),
        Some(BATCH_MODEL)
    );
    assert_eq!(
        multipart_field(&requests[0].body, "language_code").as_deref(),
        Some("tr")
    );
    assert_eq!(
        multipart_field(&requests[0].body, "tag_audio_events").as_deref(),
        Some("false")
    );
    assert!(
        find(&requests[0].body, &wav_bytes).is_some(),
        "the multipart body must carry the original WAV bytes"
    );
}

#[tokio::test]
async fn recovery_retry_last_is_idempotent_and_never_pastes_twice() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![(200, r#"{"text":"bir kez"}"#)]).await;
    let paste = FakePaste::default();

    let first = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;
    assert_eq!(first.action, RetryAction::Pasted);

    let second = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;
    assert_eq!(second.action, RetryAction::NoTake);
    assert!(second.text.is_empty());
    assert!(second.transcript.is_none());
    assert!(second.error.is_none());
    assert!(!second.failed());
    assert_eq!(second.line(), "No failed recording to retry.");

    assert_eq!(paste.calls(), vec!["paste:bir kez"]);
    assert!(!take.exists());

    server.handle.await.unwrap();
    assert_eq!(
        server.captured.lock().unwrap().len(),
        1,
        "the second run must not make another paid request"
    );
}

#[tokio::test]
async fn recovery_retry_last_ignores_a_finished_take_without_a_server() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    fs::write(take.with_extension("txt"), "already done\n").unwrap();
    let paste = FakePaste::default();

    // This address is never listened on: choosing the finished take would
    // surface a connect error instead of NoTake.
    let result = retry_last(
        &options(&paths, "http://127.0.0.1:1/v1/speech-to-text"),
        Some(&key()),
        &paste,
    )
    .await;

    assert_eq!(result.action, RetryAction::NoTake);
    assert!(result.error.is_none());
    assert!(paste.calls().is_empty());
    assert!(take.exists(), "a finished take must not be deleted");
}

#[tokio::test]
async fn recovery_retry_last_honours_keep_audio_but_still_marks_the_take_finished() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![(200, r#"{"text":"sakla"}"#)]).await;
    let paste = FakePaste::default();
    let mut options = options(&paths, &server.base);
    options.keep_audio = true;

    let first = retry_last(&options, Some(&key()), &paste).await;
    assert_eq!(first.action, RetryAction::Pasted);
    assert!(take.exists(), "keep_audio keeps the WAV after a retry");
    assert!(take.with_extension("txt").exists());

    let second = retry_last(&options, Some(&key()), &paste).await;
    assert_eq!(second.action, RetryAction::NoTake);
    assert_eq!(paste.calls(), vec!["paste:sakla"]);
    server.handle.await.unwrap();
}

#[tokio::test]
async fn recovery_retry_last_without_a_key_keeps_the_take() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let paste = FakePaste::default();

    let result = retry_last(
        &options(&paths, "http://127.0.0.1:1/v1/speech-to-text"),
        None,
        &paste,
    )
    .await;

    assert_eq!(result.action, RetryAction::Failed);
    assert!(result.failed());
    let error = result.error.unwrap();
    assert!(error.contains("no ElevenLabs API key"), "{error}");
    assert!(!error.contains(KEY));
    assert!(take.exists());
    assert!(!take.with_extension("txt").exists());
    assert!(paste.calls().is_empty());
}

// ---------------------------------------------------------------------------
// retry-last: failures never lose the WAV or the transcript
// ---------------------------------------------------------------------------

#[tokio::test]
async fn recovery_retry_last_keeps_the_wav_for_auth_and_server_errors() {
    for (status, body, needle) in [
        (
            401u16,
            r#"{"detail":"invalid api key"}"#,
            "rejected the API key",
        ),
        (500, r#"{"detail":"boom"}"#, "server error (HTTP 500)"),
    ] {
        let (_dir, paths) = setup();
        let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
        let server = serve(vec![(status, body)]).await;
        let paste = FakePaste::default();

        let result = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;

        assert_eq!(result.action, RetryAction::Failed);
        let error = result.error.as_deref().unwrap();
        assert!(error.contains(needle), "{error}");
        assert!(!error.contains(KEY), "{error}");
        assert!(result.text.is_empty());
        assert!(take.exists(), "a failed retry keeps the recording");
        assert!(!take.with_extension("txt").exists());
        assert!(paste.calls().is_empty());

        server.handle.await.unwrap();
        assert_eq!(server.captured.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn recovery_retry_last_times_out_and_keeps_the_wav() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let (base, server) = hold().await;
    let paste = FakePaste::default();
    let mut options = options(&paths, base);
    options.timeout = Duration::from_millis(200);

    let started = Instant::now();
    let result = retry_last(&options, Some(&key()), &paste).await;
    let elapsed = started.elapsed();

    assert_eq!(result.action, RetryAction::Failed);
    let error = result.error.as_deref().unwrap();
    assert!(error.contains("timed out"), "{error}");
    assert!(!error.contains(KEY), "{error}");
    assert!(
        elapsed < Duration::from_secs(2),
        "the retry timeout is not bounded: {elapsed:?}"
    );
    assert!(take.exists());
    assert!(!take.with_extension("txt").exists());
    assert!(paste.calls().is_empty());
    server.abort();
}

#[tokio::test]
async fn recovery_retry_last_retries_a_model_refusal_once_with_scribe_v2() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![
        (400, r#"{"detail":{"message":"model not found"}}"#),
        (200, r#"{"text":"model yedek"}"#),
    ])
    .await;
    let paste = FakePaste::default();

    let result = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;

    assert_eq!(result.action, RetryAction::Pasted);
    assert_eq!(result.text, "model yedek");
    assert!(!take.exists());
    assert_eq!(paste.calls(), vec!["paste:model yedek"]);

    server.handle.await.unwrap();
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        multipart_field(&requests[0].body, "model_id").as_deref(),
        Some(BATCH_MODEL)
    );
    assert_eq!(
        multipart_field(&requests[1].body, "model_id").as_deref(),
        Some(BATCH_FALLBACK_MODEL)
    );
}

#[tokio::test]
async fn recovery_retry_last_retires_an_empty_take_even_with_keep_audio() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![(200, r#"{"text":"   "}"#)]).await;
    let paste = FakePaste::default();
    let mut options = options(&paths, &server.base);
    options.keep_audio = true;

    let result = retry_last(&options, Some(&key()), &paste).await;

    assert_eq!(result.action, RetryAction::NoSpeech);
    assert!(!result.failed());
    assert!(result.text.trim().is_empty());
    assert!(result.transcript.is_none());
    assert!(paste.calls().is_empty(), "empty text is never pasted");
    assert!(
        !take.exists(),
        "an empty take is deleted even with keep_audio"
    );
    server.handle.await.unwrap();
}

#[tokio::test]
async fn recovery_retry_last_leaves_the_text_on_the_clipboard_when_the_paste_fails() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![(200, r#"{"text":"pano metni"}"#)]).await;
    let paste = FakePaste {
        fail_paste: true,
        ..FakePaste::default()
    };

    let result = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;

    assert_eq!(result.action, RetryAction::Copied);
    assert!(!result.failed());
    assert_eq!(
        paste.calls(),
        vec![
            "paste:pano metni".to_string(),
            "copy:pano metni".to_string()
        ]
    );
    let transcript = take.with_extension("txt");
    assert_eq!(fs::read_to_string(&transcript).unwrap(), "pano metni\n");
    assert!(!take.exists());
    assert!(result.line().contains("clipboard"), "{}", result.line());
    server.handle.await.unwrap();
}

#[tokio::test]
async fn recovery_retry_last_keeps_the_text_file_when_paste_and_copy_fail() {
    let (_dir, paths) = setup();
    let take = make_take(&paths.recordings_dir(), &speech(), SystemTime::now());
    let server = serve(vec![(200, r#"{"text":"kaybolmasın"}"#)]).await;
    let paste = FakePaste {
        fail_paste: true,
        fail_copy: true,
        ..FakePaste::default()
    };

    let result = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;

    assert_eq!(result.action, RetryAction::Failed);
    let error = result.error.as_deref().unwrap();
    assert!(error.contains("the text is saved in"), "{error}");
    assert!(!error.contains("kaybolmasın"), "{error}");
    let transcript = take.with_extension("txt");
    assert_eq!(fs::read_to_string(&transcript).unwrap(), "kaybolmasın\n");
    assert!(take.exists(), "both delivery paths failed, so keep the WAV");
    assert_eq!(mode(&transcript), 0o600);

    // The sidecar is the finished marker: retrying again cannot paste twice,
    // and the transcript stays recoverable from disk.
    let second = retry_last(&options(&paths, &server.base), Some(&key()), &paste).await;
    assert_eq!(second.action, RetryAction::NoTake);
    server.handle.await.unwrap();
}

#[tokio::test]
async fn recovery_run_without_a_key_is_quiet_with_no_failed_take() {
    let (_dir, paths) = setup();
    let result = run(&Config::default(), &paths, None).await;
    assert_eq!(result.action, RetryAction::NoTake);

    let take = make_take(
        &paths.recordings_dir(),
        &speech(),
        SystemTime::now() - Duration::from_secs(10),
    );
    let result = run(&Config::default(), &paths, None).await;
    assert_eq!(result.action, RetryAction::Failed);
    assert!(result.error.unwrap().contains("no ElevenLabs API key"));
    assert!(take.exists());
}

// ---------------------------------------------------------------------------
// verify-key
// ---------------------------------------------------------------------------

#[tokio::test]
async fn recovery_verify_key_uploads_400_ms_of_silence_and_reports_valid() {
    let server = serve(vec![(200, r#"{"text":""}"#)]).await;

    let check = verify_key_with_base(&server.base, &key(), Duration::from_secs(5)).await;

    assert_eq!(
        check,
        KeyCheck::Valid {
            model: BATCH_MODEL.to_string()
        }
    );
    assert!(check.is_valid());
    assert_eq!(check.reason(), None);
    assert_eq!(check.line(), "valid");
    assert_eq!(check.to_string(), "valid");
    assert!(!format!("{check:?}").contains(KEY));

    server.handle.await.unwrap();
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].header("xi-api-key"), Some(KEY));
    assert_eq!(
        multipart_field(&requests[0].body, "model_id").as_deref(),
        Some(BATCH_MODEL)
    );
    assert_eq!(
        multipart_field(&requests[0].body, "language_code"),
        None,
        "a key check must not depend on the configured language"
    );

    let start = find(&requests[0].body, b"RIFF").unwrap();
    let audio = parse_wav(&requests[0].body[start..]).unwrap();
    assert_eq!(audio.sample_rate, 16_000);
    assert_eq!(audio.samples.len(), VERIFY_SAMPLES);
    assert_eq!(VERIFY_SAMPLES * 2, 12_800, "0.4 s at 16 kHz");
    assert!(audio.samples.iter().all(|sample| *sample == 0));
}

#[tokio::test]
async fn recovery_verify_key_surfaces_the_server_reason_without_the_key() {
    for (status, body, needle) in [
        (
            401u16,
            r#"{"detail":"invalid api key"}"#,
            "rejected the API key",
        ),
        (500, r#"{"detail":"boom"}"#, "server error (HTTP 500)"),
    ] {
        let server = serve(vec![(status, body)]).await;
        let check = verify_key_with_base(&server.base, &key(), Duration::from_secs(5)).await;
        assert!(!check.is_valid());
        let reason = check.reason().unwrap();
        assert!(reason.contains(needle), "{reason}");
        assert!(!reason.contains(KEY), "{reason}");
        assert_eq!(check.line(), reason);
        server.handle.await.unwrap();
    }
}

#[tokio::test]
async fn recovery_verify_key_names_both_models_when_the_model_is_refused() {
    let server = serve(vec![
        (400, r#"{"detail":{"message":"model not found"}}"#),
        (422, r#"{"detail":"model not found"}"#),
    ])
    .await;

    let check = verify_key_with_base(&server.base, &key(), Duration::from_secs(5)).await;

    assert!(!check.is_valid());
    let reason = check.reason().unwrap();
    assert!(reason.contains(BATCH_MODEL), "{reason}");
    assert!(reason.contains(BATCH_FALLBACK_MODEL), "{reason}");
    assert!(!reason.contains(KEY), "{reason}");
    server.handle.await.unwrap();
    assert_eq!(server.captured.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn recovery_verify_key_times_out() {
    let (base, server) = hold().await;
    let started = Instant::now();
    let check = verify_key_with_base(&base, &key(), Duration::from_millis(200)).await;
    let elapsed = started.elapsed();

    assert!(!check.is_valid());
    assert!(check.reason().unwrap().contains("timed out"));
    assert!(
        elapsed < Duration::from_secs(2),
        "verify-key timeout is not bounded: {elapsed:?}"
    );
    server.abort();
}

// ---------------------------------------------------------------------------
// Pruning
// ---------------------------------------------------------------------------

fn recording(name: &str, size: u64, modified: SystemTime, finished: bool) -> Recording {
    Recording {
        path: PathBuf::from(name),
        size,
        modified,
        finished,
    }
}

#[test]
fn recovery_prune_defaults_match_seven_days_and_200_mb() {
    assert_eq!(PRUNE_MAX_AGE, Duration::from_secs(7 * 24 * 60 * 60));
    assert_eq!(PRUNE_MAX_BYTES, 200 * 1024 * 1024);
    assert_eq!(PruneLimits::default().max_age, PRUNE_MAX_AGE);
    assert_eq!(PruneLimits::default().max_bytes, PRUNE_MAX_BYTES);
}

#[test]
fn recovery_plan_prune_drops_expired_takes_but_never_the_newest_failed() {
    let now = SystemTime::now();
    let old_finished = recording(
        "old-finished.wav",
        1_000,
        now - Duration::from_secs(8 * 24 * 60 * 60),
        true,
    );
    let old_failed = recording(
        "old-failed.wav",
        1_000,
        now - Duration::from_secs(9 * 24 * 60 * 60),
        false,
    );
    let boundary = recording("exactly-7-days.wav", 1_000, now - PRUNE_MAX_AGE, true);
    let fresh = recording("fresh.wav", 1_000, now - Duration::from_secs(60), true);
    let entries = vec![
        old_finished.clone(),
        old_failed.clone(),
        boundary.clone(),
        fresh.clone(),
    ];

    let plan = plan_prune(&entries, now, &PruneLimits::default());

    assert!(
        same_paths(plan, vec![old_finished.path]),
        "only the older-than-7-days finished take may go"
    );

    // Even when the only failed take is the oldest item, its path is protected.
    let only_failed = vec![old_failed.clone()];
    assert!(plan_prune(&only_failed, now, &PruneLimits::default()).is_empty());
}

#[test]
fn recovery_plan_prune_moves_oldest_takes_until_it_is_under_200_mb() {
    let now = SystemTime::now();
    let mb = 1024 * 1024;
    let limits = PruneLimits {
        max_age: Duration::from_secs(365 * 24 * 60 * 60),
        max_bytes: 200 * mb,
    };
    let entries: Vec<Recording> = (0..5)
        .map(|index| {
            recording(
                &format!("take-{index}.wav"),
                60 * mb,
                now - Duration::from_secs(60 * (5 - index)),
                index == 4,
            )
        })
        .collect();

    let plan = plan_prune(&entries, now, &limits);

    // 5 x 60 MB = 300 MB; removing the two oldest leaves 180 MB. The newest
    // failed take is the newest entry and is never selected.
    assert_eq!(
        plan,
        vec![PathBuf::from("take-0.wav"), PathBuf::from("take-1.wav"),]
    );
}

#[test]
fn recovery_plan_prune_keeps_the_protected_take_even_when_it_is_alone_and_huge() {
    let now = SystemTime::now();
    let protected = recording("protected.wav", 500 * 1024 * 1024, now, false);
    let other = recording("other.wav", 10, now - Duration::from_secs(1), true);
    let limits = PruneLimits {
        max_age: Duration::from_secs(365 * 24 * 60 * 60),
        max_bytes: 0,
    };

    let plan = plan_prune(&[protected.clone(), other.clone()], now, &limits);
    assert_eq!(plan, vec![other.path]);
}

#[test]
fn recovery_prune_deletes_expired_wavs_but_keeps_transcripts_and_the_newest_failed() {
    let (_dir, paths) = setup();
    let recordings = paths.recordings_dir();
    let now = SystemTime::now();

    let old = make_take(
        &recordings,
        &speech(),
        now - Duration::from_secs(8 * 24 * 60 * 60),
    );
    let fresh = make_take(
        &recordings,
        &speech(),
        now - Duration::from_secs(24 * 60 * 60),
    );
    let newest_failed = make_take(&recordings, &speech(), now - Duration::from_secs(60));
    let transcript = old.with_extension("txt");
    fs::write(&transcript, "kept text\n").unwrap();

    let report = prune(&recordings, now, &PruneLimits::default()).unwrap();

    assert_eq!(report.deleted, vec![old.clone()]);
    assert!(report.bytes_freed > 0);
    assert_eq!(report.kept, 2);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(newest_failed.exists());
    assert!(
        transcript.exists(),
        "pruning a WAV never deletes its transcript"
    );
    assert_eq!(fs::read_to_string(&transcript).unwrap(), "kept text\n");
    assert!(report.line().contains("pruned 1 recordings"));
}

#[test]
fn recovery_prune_ignores_a_missing_recordings_directory() {
    let (_dir, paths) = setup();
    let report = prune(
        &paths.recordings_dir(),
        SystemTime::now(),
        &PruneLimits::default(),
    )
    .unwrap();
    assert!(report.deleted.is_empty());
    assert_eq!(report.kept, 0);
    assert_eq!(scan_recordings(&paths.recordings_dir()).unwrap(), vec![]);
    assert!(
        newest_failed_take(&paths.recordings_dir())
            .unwrap()
            .is_none()
    );
}
