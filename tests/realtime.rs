//! The WebSocket client against local scripted servers.
//!
//! No ElevenLabs call and no API key in CI: the tests assert the query, the
//! headers, the wire messages and the event mapping.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use url::Url;

use scribe::key::ApiKey;
use scribe::realtime::{RealtimeClient, RealtimeError, RealtimeSettings, ServerEvent};

#[derive(Default)]
struct Captured {
    uri: String,
    api_key: Option<String>,
    user_agent: Option<String>,
}

fn settings() -> RealtimeSettings {
    RealtimeSettings {
        model: "scribe_v3_live".to_string(),
        language: Some("tr".to_string()),
        commit: "vad".to_string(),
        vad_silence_threshold_secs: 1.0,
    }
}

fn callback(
    captured: Arc<Mutex<Captured>>,
) -> impl FnOnce(&Request, Response) -> Result<Response, ErrorResponse> {
    move |request, response| {
        let mut captured = captured.lock().unwrap();
        captured.uri = request.uri().to_string();
        captured.api_key = request
            .headers()
            .get("xi-api-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        captured.user_agent = request
            .headers()
            .get("user-agent")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        Ok(response)
    }
}

fn query(captured: &Captured) -> HashMap<String, String> {
    Url::parse(&format!("ws://localhost{}", captured.uri))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

async fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.unwrap();
        if read == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..read]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    request
}

#[tokio::test]
async fn sends_audio_then_commit_and_reads_scripted_events() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let captured = Arc::new(Mutex::new(Captured::default()));
    let server_captured = captured.clone();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, callback(server_captured))
            .await
            .unwrap();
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

        let audio = socket.next().await.unwrap().unwrap();
        let audio: Value = serde_json::from_str(audio.to_text().unwrap()).unwrap();
        assert_eq!(audio["message_type"], "input_audio_chunk");
        assert_eq!(audio["sample_rate"].as_u64(), Some(16_000));
        assert_eq!(audio["commit"].as_bool(), Some(false));
        let decoded = STANDARD
            .decode(audio["audio_base_64"].as_str().unwrap())
            .unwrap();
        assert_eq!(decoded, vec![1, 0, 0xfe, 0xff]);

        let commit = socket.next().await.unwrap().unwrap();
        let commit: Value = serde_json::from_str(commit.to_text().unwrap()).unwrap();
        assert_eq!(commit["message_type"], "input_audio_chunk");
        assert_eq!(commit["commit"].as_bool(), Some(true));
        assert_eq!(commit["audio_base_64"].as_str(), Some(""));
        socket
            .send(Message::text(
                r#"{"message_type":"committed_transcript","text":"son"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let mut client = RealtimeClient::connect_with_base(&base, &settings(), &key)
        .await
        .unwrap();
    assert_eq!(
        client.next_event().await.unwrap(),
        Some(ServerEvent::SessionStarted {
            session_id: "s-1".to_string()
        })
    );
    assert_eq!(
        client.next_event().await.unwrap(),
        Some(ServerEvent::Partial("mer".to_string()))
    );
    assert_eq!(
        client.next_event().await.unwrap(),
        Some(ServerEvent::Committed("merhaba".to_string()))
    );

    client.send_audio(&[1, -2]).await.unwrap();
    assert_eq!(client.stop_and_drain().await.unwrap(), vec!["son"]);
    server.await.unwrap();

    let captured = captured.lock().unwrap();
    assert_eq!(captured.api_key.as_deref(), Some("test-key"));
    assert!(
        captured
            .user_agent
            .as_deref()
            .unwrap()
            .starts_with("omarchy-scribe/")
    );
    let query = query(&captured);
    assert_eq!(query["model_id"], "scribe_v3_live");
    assert_eq!(query["audio_format"], "pcm_16000");
    assert_eq!(query["commit_strategy"], "vad");
    assert_eq!(query["language_code"], "tr");
    assert_eq!(query["include_timestamps"], "false");
}

#[tokio::test]
async fn a_rejected_model_retries_once_with_the_fallback() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let captured = Arc::new(Mutex::new(Captured::default()));
    let server_captured = captured.clone();

    let server = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.unwrap();
        let _ = read_request(&mut first).await;
        first
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain\r\ncontent-length: 15\r\nconnection: close\r\n\r\nmodel not found",
            )
            .await
            .unwrap();
        let _ = first.shutdown().await;

        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, callback(server_captured))
            .await
            .unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"session_started","session_id":"s-2"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let mut client = RealtimeClient::connect_with_base(&base, &settings(), &key)
        .await
        .unwrap();
    assert!(matches!(
        client.next_event().await.unwrap(),
        Some(ServerEvent::SessionStarted { .. })
    ));
    client.close().await;
    server.await.unwrap();

    let captured = captured.lock().unwrap();
    assert_eq!(query(&captured)["model_id"], "scribe_v2_realtime");
}

#[tokio::test]
async fn an_error_event_becomes_a_user_sentence() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let captured = Arc::new(Mutex::new(Captured::default()));

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, callback(captured)).await.unwrap();
        socket
            .send(Message::text(
                r#"{"message_type":"error","error":"auth_error"}"#,
            ))
            .await
            .unwrap();
        let _ = socket.next().await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let mut client = RealtimeClient::connect_with_base(&base, &settings(), &key)
        .await
        .unwrap();
    match client.next_event().await.unwrap() {
        Some(ServerEvent::Error(error)) => {
            assert_eq!(error.code, "auth_error");
            assert!(error.sentence.contains("API key"));
        }
        other => panic!("expected a server error, got {other:?}"),
    }
    client.close().await;
    server.await.unwrap();
}

#[tokio::test]
async fn a_local_server_timeout_is_a_connect_error() {
    // A listener that accepts but never answers the WebSocket handshake.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!(
        "ws://{}/v1/speech-to-text/realtime",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let key = ApiKey::new("test-key").unwrap();
    let started = std::time::Instant::now();
    let error = match RealtimeClient::connect_with_base(&base, &settings(), &key).await {
        Ok(_) => panic!("expected a timeout"),
        Err(error) => error,
    };
    assert!(matches!(error, RealtimeError::Connect(_)));
    assert!(started.elapsed() < Duration::from_secs(7));
    server.abort();
}
