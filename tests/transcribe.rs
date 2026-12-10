//! `scribe transcribe` against local HTTP and WebSocket servers.
//!
//! Nothing here touches ElevenLabs: batch requests go to a raw `TcpListener`
//! that records the multipart body, and realtime requests go to a
//! `tokio-tungstenite` server that checks every PCM chunk and the commit.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use scribe::audio::{CHUNK_SAMPLES, SAMPLE_RATE};
use scribe::key::ApiKey;
use scribe::realtime::{RealtimeError, RealtimeSettings};
use scribe::transcribe::{
    BATCH_FALLBACK_MODEL, BATCH_MODEL, BatchError, EventRecord, Mode, Pace, Transcription,
    UsageError, WavAudio, WavError, join_segments, parse_args, parse_wav,
    transcribe_batch_with_base, transcribe_realtime_with_base,
};

// ---------------------------------------------------------------------------
// WAV fixtures
// ---------------------------------------------------------------------------

fn pcm(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect()
}

fn push_chunk(out: &mut Vec<u8>, id: &str, payload: &[u8]) {
    out.extend_from_slice(&id.as_bytes()[..4]);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

fn wav_bytes(
    encoding: u16,
    channels: u16,
    sample_rate: u32,
    bits: u16,
    data: &[u8],
    before_fmt: &[(&str, Vec<u8>)],
    after_fmt: &[(&str, Vec<u8>)],
) -> Vec<u8> {
    let block_align = channels * bits / 8;
    let byte_rate = sample_rate * u32::from(block_align);
    let mut fmt = Vec::with_capacity(16);
    fmt.extend_from_slice(&encoding.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());

    let mut chunks = Vec::new();
    for (id, payload) in before_fmt {
        push_chunk(&mut chunks, id, payload);
    }
    push_chunk(&mut chunks, "fmt ", &fmt);
    for (id, payload) in after_fmt {
        push_chunk(&mut chunks, id, payload);
    }
    push_chunk(&mut chunks, "data", data);

    let mut out = Vec::with_capacity(12 + chunks.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((chunks.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(&chunks);
    out
}

fn mono_wav(samples: &[i16]) -> Vec<u8> {
    wav_bytes(1, 1, SAMPLE_RATE, 16, &pcm(samples), &[], &[])
}

fn audio(samples: Vec<i16>) -> WavAudio {
    WavAudio {
        sample_rate: SAMPLE_RATE,
        samples,
    }
}

// ---------------------------------------------------------------------------
// Parser tests
// ---------------------------------------------------------------------------

#[test]
fn transcribe_parses_16khz_mono_pcm_and_tolerates_extra_chunks() {
    let bytes = wav_bytes(
        1,
        1,
        16_000,
        16,
        &pcm(&[1, -2, 300, 400]),
        &[("JUNK", vec![0xaa; 7])],
        &[("LIST", b"INFOISFT\x05\x00\x00\x00test\0".to_vec())],
    );
    let audio = parse_wav(&bytes).unwrap();
    assert_eq!(audio.sample_rate, 16_000);
    assert_eq!(audio.samples, vec![1, -2, 300, 400]);
    assert!((audio.duration_s() - 0.000_25).abs() < 1e-12);
}

#[test]
fn transcribe_rejects_stereo_8_bit_float_and_wrong_rates() {
    let stereo = wav_bytes(1, 2, 16_000, 16, &pcm(&[1, 2, 3, 4]), &[], &[]);
    assert!(matches!(
        parse_wav(&stereo),
        Err(WavError::UnsupportedChannels { channels: 2 })
    ));
    assert!(
        WavError::UnsupportedChannels { channels: 2 }
            .to_string()
            .contains("mono")
    );

    let eight_bit = wav_bytes(1, 1, 16_000, 8, &[0, 1, 2], &[], &[]);
    assert!(matches!(
        parse_wav(&eight_bit),
        Err(WavError::UnsupportedBits { bits: 8 })
    ));

    let float = wav_bytes(3, 1, 16_000, 32, &[0; 8], &[], &[]);
    let error = parse_wav(&float).unwrap_err();
    assert!(matches!(
        error,
        WavError::UnsupportedEncoding { encoding: 3 }
    ));
    assert!(error.to_string().contains("PCM"));

    let wrong_rate = wav_bytes(1, 1, 44_100, 16, &pcm(&[0; 4]), &[], &[]);
    assert!(matches!(
        parse_wav(&wrong_rate),
        Err(WavError::UnsupportedSampleRate { rate: 44_100 })
    ));
}

#[test]
fn transcribe_rejects_non_wav_and_truncated_files() {
    assert_eq!(parse_wav(b"not a wave file"), Err(WavError::NotWav));

    let bytes = mono_wav(&[1, 2, 3, 4]);
    // Drop three bytes of the payload so the last 16-bit sample is incomplete.
    let truncated = &bytes[..bytes.len() - 3];
    assert!(matches!(parse_wav(truncated), Err(WavError::Truncated)));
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

/// Serve one scripted response per request, recording every request.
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

async fn batch_call(
    base: &str,
    wav: &[u8],
    language: Option<&str>,
    timeout: Duration,
) -> Result<scribe::transcribe::BatchTranscript, BatchError> {
    let key = ApiKey::new("test-key").unwrap();
    transcribe_batch_with_base(base, "sample.wav", wav, &key, language, timeout).await
}

async fn batch_error(status: u16, body: &'static str) -> BatchError {
    // The second response is bait: a client that incorrectly retries would
    // succeed and make `unwrap_err` panic below.
    let server = serve(vec![(status, body), (200, r#"{"text":"retried"}"#)]).await;
    let wav = mono_wav(&[1, -2, 300, 400]);
    let result = batch_call(&server.base, &wav, None, Duration::from_secs(5)).await;
    server.handle.abort();
    result.unwrap_err()
}

// ---------------------------------------------------------------------------
// Batch tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn transcribe_batch_posts_the_expected_multipart_and_reads_the_text() {
    let server = serve(vec![(
        200,
        r#"{"text":"merhaba dünya","language_code":"tr"}"#,
    )])
    .await;
    let wav = mono_wav(&[1, -2, 300, 400]);
    let transcript = batch_call(&server.base, &wav, Some("tr"), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(transcript.text, "merhaba dünya");
    assert_eq!(transcript.model, BATCH_MODEL);

    server.handle.await.unwrap();
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/speech-to-text");
    assert_eq!(request.header("xi-api-key"), Some("test-key"));
    assert!(
        request
            .header("user-agent")
            .unwrap()
            .starts_with("omarchy-scribe/")
    );
    assert!(
        request
            .header("content-type")
            .unwrap()
            .starts_with("multipart/form-data; boundary=")
    );

    assert_eq!(
        multipart_field(&request.body, "model_id").as_deref(),
        Some(BATCH_MODEL)
    );
    assert_eq!(
        multipart_field(&request.body, "tag_audio_events").as_deref(),
        Some("false")
    );
    assert_eq!(
        multipart_field(&request.body, "language_code").as_deref(),
        Some("tr")
    );
    let text = String::from_utf8_lossy(&request.body);
    assert!(text.contains("name=\"file\""));
    assert!(text.contains("filename=\"sample.wav\""));
    assert!(text.contains("Content-Type: audio/wav"));
    assert!(
        find(&request.body, &wav).is_some(),
        "the multipart body must carry the original WAV bytes"
    );
}

#[tokio::test]
async fn transcribe_batch_omits_the_language_field_for_auto() {
    let server = serve(vec![(200, r#"{"text":"hello"}"#)]).await;
    let wav = mono_wav(&[0, 1, 2, 3]);
    batch_call(&server.base, &wav, None, Duration::from_secs(5))
        .await
        .unwrap();
    server.handle.await.unwrap();
    let requests = server.captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(multipart_field(&requests[0].body, "language_code"), None);
}

#[tokio::test]
async fn transcribe_batch_maps_auth_quota_rate_and_server_errors_without_retrying() {
    assert_eq!(
        batch_error(401, r#"{"detail":"invalid api key"}"#).await,
        BatchError::Unauthorized
    );
    assert_eq!(
        batch_error(402, r#"{"detail":"quota exceeded"}"#).await,
        BatchError::QuotaExceeded
    );
    assert_eq!(
        batch_error(429, r#"{"detail":"rate limited"}"#).await,
        BatchError::RateLimited
    );
    assert_eq!(
        batch_error(500, r#"{"detail":"boom"}"#).await,
        BatchError::ServerError { status: 500 }
    );
}

#[tokio::test]
async fn transcribe_batch_does_not_retry_a_non_model_400() {
    assert_eq!(
        batch_error(400, r#"{"detail":"invalid audio"}"#).await,
        BatchError::Rejected { status: 400 }
    );
}

#[tokio::test]
async fn transcribe_batch_retries_a_model_refusal_once_with_scribe_v2() {
    let server = serve(vec![
        (400, r#"{"detail":{"message":"model not found"}}"#),
        (200, r#"{"text":"merhaba"}"#),
    ])
    .await;
    let wav = mono_wav(&[1, -2]);
    let transcript = batch_call(&server.base, &wav, None, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(transcript.text, "merhaba");
    assert_eq!(transcript.model, BATCH_FALLBACK_MODEL);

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
async fn transcribe_batch_reports_both_models_when_the_fallback_is_refused_too() {
    let server = serve(vec![
        (400, r#"{"detail":{"message":"model not found"}}"#),
        (404, r#"{"detail":"model not found"}"#),
    ])
    .await;
    let wav = mono_wav(&[1, -2]);
    let error = batch_call(&server.base, &wav, None, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        BatchError::ModelRefused { status: 404, .. }
    ));
    let message = error.to_string();
    assert!(message.contains(BATCH_MODEL), "{message}");
    assert!(message.contains(BATCH_FALLBACK_MODEL), "{message}");
    server.handle.await.unwrap();
}

#[tokio::test]
async fn transcribe_batch_rejects_a_response_without_text() {
    let server = serve(vec![(200, r#"{"language_code":"tr"}"#)]).await;
    let wav = mono_wav(&[1, -2]);
    let error = batch_call(&server.base, &wav, None, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(error, BatchError::BadResponse);
    server.handle.await.unwrap();
}

#[tokio::test]
async fn transcribe_batch_maps_a_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "http://{}/v1/speech-to-text",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = read_request(&mut stream).await;
        // Hold the socket open without answering.
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let wav = mono_wav(&[1, -2]);
    let started = Instant::now();
    let error = batch_call(&base, &wav, None, Duration::from_millis(200))
        .await
        .unwrap_err();
    assert_eq!(error, BatchError::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the timeout must be bounded: {:?}",
        started.elapsed()
    );
    server.abort();
}

// ---------------------------------------------------------------------------
// Realtime tests
// ---------------------------------------------------------------------------

fn settings() -> RealtimeSettings {
    RealtimeSettings {
        model: "scribe_v3_live".to_string(),
        language: Some("tr".to_string()),
        commit: "vad".to_string(),
        vad_silence_threshold_secs: 1.0,
    }
}

fn pcm_message(message: &Message) -> Value {
    let text = message.to_text().expect("a text WebSocket message");
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn transcribe_realtime_streams_pcm16_chunks_then_commits() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );

    let samples: Vec<i16> = (0..CHUNK_SAMPLES + 5)
        .map(|index| (index as i16).wrapping_mul(3).wrapping_sub(100))
        .collect();
    let samples_for_server = samples.clone();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"session_started","session_id":"s-1"}"#,
            ))
            .await
            .unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"partial_transcript","text":"mer"}"#,
            ))
            .await
            .unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"committed_transcript","text":"merhaba"}"#,
            ))
            .await
            .unwrap();

        let expected = [
            &samples_for_server[..CHUNK_SAMPLES],
            &samples_for_server[CHUNK_SAMPLES..],
        ];
        for chunk in expected {
            let message = socket.next().await.unwrap().unwrap();
            let value = pcm_message(&message);
            assert_eq!(value["message_type"], "input_audio_chunk");
            assert_eq!(value["sample_rate"].as_u64(), Some(16_000));
            assert_eq!(value["commit"].as_bool(), Some(false));
            let decoded = STANDARD
                .decode(value["audio_base_64"].as_str().unwrap())
                .unwrap();
            assert_eq!(decoded, pcm(chunk));
        }

        let commit = socket.next().await.unwrap().unwrap();
        let value = pcm_message(&commit);
        assert_eq!(value["message_type"], "input_audio_chunk");
        assert_eq!(value["commit"].as_bool(), Some(true));
        assert_eq!(value["audio_base_64"].as_str(), Some(""));
        socket
            .send(Message::text(
                r#"{"message_type":"committed_transcript","text":"son"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let mut events = Vec::new();
    let transcript = transcribe_realtime_with_base(
        &base,
        &audio(samples),
        &settings(),
        &key,
        Pace::None,
        &mut |event| events.push(event),
    )
    .await
    .unwrap();

    assert_eq!(
        transcript.segments,
        vec!["merhaba".to_string(), "son".to_string()]
    );
    assert_eq!(join_segments(&transcript.segments), "merhaba son");
    assert_eq!(transcript.model, "scribe_v3_live");
    assert_eq!(
        events,
        vec![
            EventRecord::Partial("mer".to_string()),
            EventRecord::Committed("merhaba".to_string()),
            EventRecord::Committed("son".to_string()),
        ]
    );
    server.await.unwrap();
}

#[tokio::test]
async fn transcribe_pace_none_does_not_wait_100_ms_per_chunk() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let chunks = 20usize;

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        for _ in 0..chunks {
            let message = socket.next().await.unwrap().unwrap();
            let value = pcm_message(&message);
            assert_eq!(value["message_type"], "input_audio_chunk");
        }
        let commit = socket.next().await.unwrap().unwrap();
        let value = pcm_message(&commit);
        assert_eq!(value["message_type"], "input_audio_chunk");
        assert_eq!(value["commit"].as_bool(), Some(true));
        assert_eq!(value["audio_base_64"].as_str(), Some(""));
        socket
            .send(Message::text(
                r#"{"message_type":"committed_transcript","text":"done"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let samples = vec![0i16; CHUNK_SAMPLES * chunks];
    let started = Instant::now();
    let transcript = transcribe_realtime_with_base(
        &base,
        &audio(samples),
        &settings(),
        &key,
        Pace::None,
        &mut |_| {},
    )
    .await
    .unwrap();
    let elapsed = started.elapsed();

    assert_eq!(transcript.segments, vec!["done".to_string()]);
    assert!(
        elapsed < Duration::from_secs(1),
        "pace=none took {elapsed:?}; it must not sleep 100 ms per chunk"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn transcribe_realtime_surfaces_a_server_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"error","error":"auth_error"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let error = transcribe_realtime_with_base(
        &base,
        &audio(Vec::new()),
        &settings(),
        &key,
        Pace::None,
        &mut |_| {},
    )
    .await
    .unwrap_err();
    match error {
        RealtimeError::Server(error) => {
            assert_eq!(error.code, "auth_error");
            assert!(error.sentence.contains("API key"));
        }
        other => panic!("expected a server error, got {other:?}"),
    }
    server.abort();
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn transcribe_cli_defaults_to_realtime_and_validates_options() {
    let options = parse_args(args(&["--file", "take.wav"])).unwrap();
    assert_eq!(options.mode, Mode::Realtime);
    assert_eq!(options.pace, Pace::Realtime);
    assert!(!options.json);
    assert!(!options.events);

    let options = parse_args(args(&[
        "--file=take.wav",
        "--mode=batch",
        "--json",
        "--events",
        "--pace=none",
    ]))
    .unwrap();
    assert_eq!(options.mode, Mode::Batch);
    assert_eq!(options.pace, Pace::None);
    assert!(options.json);
    assert!(options.events);
    assert_eq!(options.file.to_string_lossy(), "take.wav");

    assert_eq!(parse_args(Vec::new()).unwrap_err(), UsageError::MissingFile);
    assert!(matches!(
        parse_args(args(&["--file", "x.wav", "--mode", "live"])),
        Err(UsageError::InvalidMode(_))
    ));
    assert!(matches!(
        parse_args(args(&["--file", "x.wav", "--pace", "fast"])),
        Err(UsageError::InvalidPace(_))
    ));
    assert!(matches!(
        parse_args(args(&["--file", "x.wav", "--bogus"])),
        Err(UsageError::Unexpected(_))
    ));
    assert_eq!(
        parse_args(args(&["--file"])).unwrap_err(),
        UsageError::MissingValue("--file".to_string())
    );
}

#[test]
fn transcribe_json_has_an_error_only_on_failure() {
    let success = Transcription {
        text: "merhaba".to_string(),
        segments: vec!["merhaba".to_string()],
        model: BATCH_MODEL.to_string(),
        duration_s: 0.2,
        error: None,
    };
    let value: Value = serde_json::from_str(&success.to_json()).unwrap();
    assert_eq!(value["text"], "merhaba");
    assert_eq!(value["segments"], serde_json::json!(["merhaba"]));
    assert_eq!(value["model"], BATCH_MODEL);
    assert_eq!(value["duration_s"].as_f64(), Some(0.2));
    assert!(value.get("error").is_none());

    let failure = Transcription {
        text: String::new(),
        segments: Vec::new(),
        model: BATCH_MODEL.to_string(),
        duration_s: 0.2,
        error: Some("boom".to_string()),
    };
    let value: Value = serde_json::from_str(&failure.to_json()).unwrap();
    assert_eq!(value["error"], "boom");
}

#[test]
fn transcribe_cli_json_failure_is_valid_json_and_keeps_stdout_clean() {
    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("sample.wav");
    std::fs::write(&wav_path, mono_wav(&vec![0i16; 3_200])).unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scribe"))
        .args(["transcribe", "--file"])
        .arg(&wav_path)
        .arg("--json")
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env_remove("ELEVENLABS_API_KEY")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(value["text"], "");
    assert_eq!(value["segments"], serde_json::json!([]));
    assert!((value["duration_s"].as_f64().unwrap() - 0.2).abs() < 1e-9);
    assert!(
        value["error"].as_str().unwrap().contains("API key"),
        "{}",
        value["error"]
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("test-key"));
    assert!(!stderr.contains("0.2"));
}

#[test]
fn transcribe_cli_json_setup_failure_is_still_valid_json() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config/omarchy-scribe");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(config_dir.join("config.toml"), "inject = [\n").unwrap();
    let wav_path = dir.path().join("sample.wav");
    std::fs::write(&wav_path, mono_wav(&vec![0i16; 1_600])).unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scribe"))
        .args(["transcribe", "--file"])
        .arg(&wav_path)
        .arg("--json")
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env_remove("ELEVENLABS_API_KEY")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(value["duration_s"].as_f64(), Some(0.0));
    assert!(
        value["error"].as_str().unwrap().contains("invalid TOML"),
        "{}",
        value["error"]
    );
}

#[test]
fn transcribe_cli_help_lists_the_flags() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scribe"))
        .args(["transcribe", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    for flag in ["--file", "--mode", "--json", "--events", "--pace"] {
        assert!(stdout.contains(flag), "help omits {flag}:\n{stdout}");
    }
}
