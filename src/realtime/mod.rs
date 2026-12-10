//! The Scribe Realtime WebSocket client.
//!
//! It is deliberately small: one socket, one event enum, bounded drain on stop.
//! The session controller owns buffering and retry policy.

pub mod protocol;

use std::sync::Once;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use thiserror::Error;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use url::Url;

use crate::VERSION;
use crate::audio::SAMPLE_RATE;
use crate::config::Config;
use crate::key::ApiKey;
use crate::paths::Paths;

pub use protocol::{ProtocolError, ServerError, ServerEvent};

pub const REALTIME_URL: &str = "wss://api.elevenlabs.io/v1/speech-to-text/realtime";
pub const FALLBACK_MODEL: &str = "scribe_v2_realtime";
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const DRAIN_QUIET: Duration = Duration::from_millis(200);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

static INSTALL_CRYPTO: Once = Once::new();

#[derive(Debug, Clone, PartialEq)]
pub struct RealtimeSettings {
    pub model: String,
    pub language: Option<String>,
    pub commit: String,
    pub vad_silence_threshold_secs: f64,
}

impl RealtimeSettings {
    pub fn from_config(config: &Config, paths: &Paths) -> Self {
        Self {
            model: config.model.clone(),
            language: config.resolved_language(paths),
            commit: config.commit.clone(),
            vad_silence_threshold_secs: config.vad_silence_threshold_secs,
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RealtimeError {
    #[error("cannot build the realtime URL: {0}")]
    Url(String),
    #[error("cannot reach ElevenLabs: {0}")]
    Connect(String),
    #[error("ElevenLabs rejected the connection ({status}): {message}")]
    Handshake { status: u16, message: String },
    #[error("{0}")]
    Server(ServerError),
    #[error("realtime transport failed: {0}")]
    Transport(String),
    #[error("unexpected realtime message: {0}")]
    Protocol(String),
}

impl RealtimeError {
    fn is_model_rejection(&self) -> bool {
        match self {
            Self::Handshake { status, message } => {
                *status == 404
                    || *status == 422
                    || (*status == 400 && message.to_ascii_lowercase().contains("model"))
            }
            _ => false,
        }
    }
}

#[derive(Serialize)]
struct AudioMessage {
    message_type: &'static str,
    audio_base_64: String,
    commit: bool,
    sample_rate: u32,
}

pub struct RealtimeClient {
    stream: Socket,
    closed: bool,
}

impl RealtimeClient {
    pub async fn connect(settings: &RealtimeSettings, key: &ApiKey) -> Result<Self, RealtimeError> {
        Self::connect_with_base(REALTIME_URL, settings, key).await
    }

    /// The base URL is a parameter so tests can point at a local server.
    #[doc(hidden)]
    pub async fn connect_with_base(
        base: &str,
        settings: &RealtimeSettings,
        key: &ApiKey,
    ) -> Result<Self, RealtimeError> {
        let primary = url_for(base, settings, &settings.model)?;
        match connect_once(primary, key).await {
            Ok(client) => Ok(client),
            Err(error) if error.is_model_rejection() && settings.model != FALLBACK_MODEL => {
                let fallback = url_for(base, settings, FALLBACK_MODEL)?;
                connect_once(fallback, key).await.map_err(|fallback_error| {
                    RealtimeError::Connect(format!(
                        "{error}; retry with {FALLBACK_MODEL} failed: {fallback_error}"
                    ))
                })
            }
            Err(error) => Err(error),
        }
    }

    pub async fn send_audio(&mut self, samples: &[i16]) -> Result<(), RealtimeError> {
        self.send_audio_with_commit(samples, false).await
    }

    async fn send_audio_with_commit(
        &mut self,
        samples: &[i16],
        commit: bool,
    ) -> Result<(), RealtimeError> {
        if samples.is_empty() && !commit {
            return Ok(());
        }
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let message = AudioMessage {
            message_type: "input_audio_chunk",
            audio_base_64: STANDARD.encode(bytes),
            commit,
            sample_rate: SAMPLE_RATE,
        };
        self.send_text(serde_json::to_string(&message).map_err(|error| {
            RealtimeError::Transport(format!("cannot encode the audio chunk: {error}"))
        })?)
        .await
    }

    pub async fn commit(&mut self) -> Result<(), RealtimeError> {
        // An empty audio chunk with `commit: true` is the commit the server
        // actually acts on. A standalone `{"message_type":"commit"}` was not
        // enough for a segment that ends on speech: the server kept returning
        // partials and never a committed transcript. Verified against the live
        // API in both vad and manual strategies.
        self.send_audio_with_commit(&[], true).await
    }

    pub async fn next_event(&mut self) -> Result<Option<ServerEvent>, RealtimeError> {
        if self.closed {
            return Ok(None);
        }
        loop {
            match self.stream.next().await {
                None => {
                    self.closed = true;
                    return Ok(None);
                }
                Some(Err(tungstenite::Error::ConnectionClosed))
                | Some(Err(tungstenite::Error::AlreadyClosed)) => {
                    self.closed = true;
                    return Ok(None);
                }
                Some(Err(error)) => return Err(map_transport(error)),
                Some(Ok(Message::Text(text))) => {
                    let event = protocol::parse_server_message(text.as_str())
                        .map_err(|error| RealtimeError::Protocol(error.to_string()))?;
                    if event == ServerEvent::Ignored {
                        continue;
                    }
                    return Ok(Some(event));
                }
                Some(Ok(Message::Close(_))) => {
                    self.closed = true;
                    return Ok(None);
                }
                Some(Ok(_)) => continue,
            }
        }
    }

    /// Ask the server to commit, then wait for the final segment. Returns the
    /// committed text received during the drain (usually one segment).
    pub async fn stop_and_drain(&mut self) -> Result<Vec<String>, RealtimeError> {
        self.commit().await?;
        let deadline = tokio::time::Instant::now() + DRAIN_TIMEOUT;
        let mut committed = Vec::new();
        let mut quiet_until = None;
        loop {
            let until = quiet_until.unwrap_or(deadline);
            match tokio::time::timeout_at(until, self.next_event()).await {
                Err(_) => break,
                Ok(Ok(Some(ServerEvent::Committed(text)))) => {
                    committed.push(text);
                    quiet_until = Some(tokio::time::Instant::now() + DRAIN_QUIET);
                }
                Ok(Ok(Some(ServerEvent::Final(text)))) => {
                    committed.push(text);
                    quiet_until = Some(tokio::time::Instant::now() + DRAIN_QUIET);
                }
                Ok(Ok(Some(ServerEvent::CommittedWithTimestamps(text)))) => {
                    committed.push(text);
                    quiet_until = Some(tokio::time::Instant::now() + DRAIN_QUIET);
                }
                Ok(Ok(Some(ServerEvent::Error(error)))) => {
                    self.close().await;
                    return Err(RealtimeError::Server(error));
                }
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) => break,
                Ok(Err(error)) => {
                    self.close().await;
                    return Err(error);
                }
            }
        }
        self.close().await;
        Ok(committed)
    }

    pub async fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.stream.close(None).await;
    }

    async fn send_text(&mut self, text: String) -> Result<(), RealtimeError> {
        if self.closed {
            return Err(RealtimeError::Transport("connection is closed".to_string()));
        }
        self.stream
            .send(Message::Text(text.into()))
            .await
            .map_err(map_transport)
    }
}

pub fn url_for(base: &str, settings: &RealtimeSettings, model: &str) -> Result<Url, RealtimeError> {
    let mut url = Url::parse(base).map_err(|error| RealtimeError::Url(error.to_string()))?;
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("model_id", model)
            .append_pair("audio_format", "pcm_16000")
            .append_pair("commit_strategy", &settings.commit)
            .append_pair(
                "vad_silence_threshold_secs",
                &settings.vad_silence_threshold_secs.to_string(),
            )
            .append_pair("include_timestamps", "false");
        if let Some(language) = &settings.language {
            query.append_pair("language_code", language);
        }
    }
    Ok(url)
}

async fn connect_once(url: Url, key: &ApiKey) -> Result<RealtimeClient, RealtimeError> {
    install_crypto_provider();
    let mut request = url.as_str().into_client_request().map_err(map_transport)?;
    let key_header = HeaderValue::from_str(key.expose())
        .map_err(|_| RealtimeError::Connect("the API key has invalid characters".to_string()))?;
    let user_agent = HeaderValue::from_str(&format!("omarchy-scribe/{VERSION}"))
        .map_err(|_| RealtimeError::Connect("cannot build the User-Agent".to_string()))?;
    request.headers_mut().insert("xi-api-key", key_header);
    request.headers_mut().insert("user-agent", user_agent);

    let (stream, _response) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| {
            RealtimeError::Connect(format!(
                "the connection timed out after {} s",
                CONNECT_TIMEOUT.as_secs()
            ))
        })?
        .map_err(map_transport)?;
    Ok(RealtimeClient {
        stream,
        closed: false,
    })
}

#[allow(deprecated)] // ring's provider lacks post-quantum support; it is the small, packagable choice.
/// Install ring as the rustls provider for every TLS client in the process.
pub fn install_crypto_provider() {
    INSTALL_CRYPTO.call_once(|| {
        // rustls is built without a default provider, so the process chooses
        // one; ring keeps the dependency small.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn map_transport(error: tungstenite::Error) -> RealtimeError {
    match error {
        tungstenite::Error::Http(response) => {
            let status = response.status().as_u16();
            let message = response
                .body()
                .as_ref()
                .map(|body| String::from_utf8_lossy(body).trim().to_string())
                .filter(|body| !body.is_empty())
                .unwrap_or_else(|| response.status().to_string());
            RealtimeError::Handshake {
                status,
                message: truncate(message, 200),
            }
        }
        tungstenite::Error::Io(error) => RealtimeError::Connect(error.to_string()),
        tungstenite::Error::Url(error) => RealtimeError::Url(error.to_string()),
        other => RealtimeError::Transport(other.to_string()),
    }
}

fn truncate(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(language: Option<&str>) -> RealtimeSettings {
        RealtimeSettings {
            model: "scribe_v3_live".to_string(),
            language: language.map(str::to_string),
            commit: "vad".to_string(),
            vad_silence_threshold_secs: 1.0,
        }
    }

    #[test]
    fn url_carries_the_protocol_parameters() {
        let url = url_for(
            "wss://example.test/realtime",
            &settings(Some("tr")),
            "scribe_v3_live",
        )
        .unwrap();
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["model_id"], "scribe_v3_live");
        assert_eq!(pairs["audio_format"], "pcm_16000");
        assert_eq!(pairs["commit_strategy"], "vad");
        assert_eq!(pairs["vad_silence_threshold_secs"], "1");
        assert_eq!(pairs["language_code"], "tr");
        assert_eq!(pairs["include_timestamps"], "false");
    }

    #[test]
    fn auto_language_is_omitted() {
        let url = url_for(
            "wss://example.test/realtime",
            &settings(None),
            "scribe_v3_live",
        )
        .unwrap();
        assert!(!url.query().unwrap().contains("language_code"));
    }
}
