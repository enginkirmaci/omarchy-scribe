//! T12: `scribe transcribe` batch and realtime file mode.
//!
//! The binary owns HTTP so the package never depends on `curl` or `jq`. Batch
//! mode uploads the WAV to the synchronous speech-to-text endpoint; realtime
//! mode reuses the T09 client and walks the same file in 100 ms PCM chunks.
//!
//! Every network seam takes a base URL so the integration tests can point at a
//! local HTTP or WebSocket server. Nothing in this module logs the API key or a
//! transcript to stderr.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::VERSION;
use crate::audio::{CHUNK_SAMPLES, SAMPLE_RATE};
use crate::config::Config;
use crate::key::ApiKey;
use crate::paths::Paths;
use crate::realtime::{self, RealtimeClient, RealtimeSettings, ServerEvent};

pub const BATCH_URL: &str = "https://api.elevenlabs.io/v1/speech-to-text";
pub const BATCH_MODEL: &str = "scribe_v3";
pub const BATCH_FALLBACK_MODEL: &str = "scribe_v2";
pub const BATCH_TIMEOUT: Duration = Duration::from_secs(120);

pub const USAGE: &str = "\
Usage: scribe transcribe --file <wav> [--mode batch|realtime] [--json] [--events] [--pace realtime|none]

Transcribe a 16 kHz mono 16-bit WAV with ElevenLabs Scribe.

  --file <wav>       the recording to transcribe (required)
  --mode <mode>      batch (POST /v1/speech-to-text) or realtime (default)
  --json             print {text, segments, model, duration_s, error?}
  --events           print partial/committed events as they arrive;
                     goes to stderr when --json is set
  --pace <pace>      realtime sends 100 ms chunks at real-time pace (default);
                     none sends as fast as possible";

const MISSING_KEY: &str = "no ElevenLabs API key; run `scribe config check`";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    Batch,
    #[default]
    Realtime,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pace {
    #[default]
    Realtime,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub file: PathBuf,
    pub mode: Mode,
    pub json: bool,
    pub events: bool,
    pub pace: Pace,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UsageError {
    #[error("--file <wav> is required")]
    MissingFile,
    #[error("`{0}` needs a value")]
    MissingValue(String),
    #[error("unexpected argument `{0}`")]
    Unexpected(String),
    #[error("--mode must be `batch` or `realtime`, not `{0}`")]
    InvalidMode(String),
    #[error("--pace must be `realtime` or `none`, not `{0}`")]
    InvalidPace(String),
}

/// Parse the arguments after `transcribe`. Manual parsing keeps the binary free
/// of a CLI framework for four flags.
pub fn parse_args(args: Vec<String>) -> Result<Options, UsageError> {
    let mut options = Options {
        file: PathBuf::new(),
        mode: Mode::Realtime,
        json: false,
        events: false,
        pace: Pace::Realtime,
    };
    let mut file = None;
    let mut iter = args.into_iter();

    while let Some(argument) = iter.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_string(), Some(value.to_string()))
            }
            _ => (argument, None),
        };
        match flag.as_str() {
            "--file" => file = Some(PathBuf::from(take_value(&flag, inline, &mut iter)?)),
            "--mode" => {
                let value = take_value(&flag, inline, &mut iter)?;
                options.mode = match value.as_str() {
                    "batch" => Mode::Batch,
                    "realtime" => Mode::Realtime,
                    _ => return Err(UsageError::InvalidMode(value)),
                };
            }
            "--pace" => {
                let value = take_value(&flag, inline, &mut iter)?;
                options.pace = match value.as_str() {
                    "realtime" => Pace::Realtime,
                    "none" => Pace::None,
                    _ => return Err(UsageError::InvalidPace(value)),
                };
            }
            "--json" if inline.is_none() => options.json = true,
            "--events" if inline.is_none() => options.events = true,
            other => return Err(UsageError::Unexpected(other.to_string())),
        }
    }

    options.file = file.ok_or(UsageError::MissingFile)?;
    Ok(options)
}

fn take_value(
    flag: &str,
    inline: Option<String>,
    iter: &mut impl Iterator<Item = String>,
) -> Result<String, UsageError> {
    let value = inline
        .or_else(|| iter.next())
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or_else(|| UsageError::MissingValue(flag.to_string()))?;
    Ok(value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavAudio {
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

impl WavAudio {
    pub fn duration_s(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.samples.len() as f64 / f64::from(self.sample_rate)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavFile {
    pub bytes: Vec<u8>,
    pub audio: WavAudio,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum WavError {
    #[error("cannot read {path}: {message}")]
    Read { path: String, message: String },
    #[error("not a WAV file (the RIFF/WAVE header is missing)")]
    NotWav,
    #[error("the WAV file is truncated")]
    Truncated,
    #[error("the WAV file has no fmt chunk")]
    MissingFormat,
    #[error("the WAV file has no data chunk")]
    MissingData,
    #[error("the WAV data chunk comes before the fmt chunk")]
    DataBeforeFormat,
    #[error("unsupported WAV encoding {encoding}; only 16-bit PCM is supported")]
    UnsupportedEncoding { encoding: u16 },
    #[error("unsupported WAV channel count {channels}; only mono is supported")]
    UnsupportedChannels { channels: u16 },
    #[error("unsupported WAV sample rate {rate} Hz; expected {SAMPLE_RATE} Hz")]
    UnsupportedSampleRate { rate: u32 },
    #[error("unsupported WAV bit depth {bits}; expected 16-bit")]
    UnsupportedBits { bits: u16 },
    #[error("the WAV fmt chunk is malformed")]
    MalformedFormat,
}

/// Read and validate a WAV file, keeping the original bytes for the multipart
/// upload in batch mode.
pub fn read_wav(path: &Path) -> Result<WavFile, WavError> {
    let bytes = fs::read(path).map_err(|error| WavError::Read {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    let audio = parse_wav(&bytes)?;
    Ok(WavFile { bytes, audio })
}

/// A small chunk-walking parser: only what Scribe needs, and a clear rejection
/// for every format the API does not accept.
pub fn parse_wav(bytes: &[u8]) -> Result<WavAudio, WavError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWav);
    }

    let mut format: Option<WavFormat> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32_at(bytes, offset + 4) as usize;
        let body_start = offset + 8;
        if body_start > bytes.len() {
            return Err(WavError::Truncated);
        }

        match id {
            b"fmt " => {
                if size < 16 || body_start + 16 > bytes.len() {
                    return Err(WavError::Truncated);
                }
                format = Some(WavFormat {
                    encoding: u16_at(bytes, body_start),
                    channels: u16_at(bytes, body_start + 2),
                    sample_rate: u32_at(bytes, body_start + 4),
                    block_align: u16_at(bytes, body_start + 12),
                    bits: u16_at(bytes, body_start + 14),
                });
            }
            b"data" => {
                let Some(format) = format else {
                    return Err(WavError::DataBeforeFormat);
                };
                validate_format(&format)?;
                let available = bytes.len() - body_start;
                let length = size.min(available);
                if length % 2 != 0 {
                    return Err(WavError::Truncated);
                }
                let data = &bytes[body_start..body_start + length];
                let samples = data
                    .chunks_exact(2)
                    .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                return Ok(WavAudio {
                    sample_rate: format.sample_rate,
                    samples,
                });
            }
            _ => {}
        }

        offset = match body_start.checked_add(size).and_then(|end| {
            // RIFF chunks are word aligned; an odd payload has one pad byte.
            end.checked_add(size & 1)
        }) {
            Some(next) if next <= bytes.len() => next,
            _ => return Err(WavError::Truncated),
        };
    }

    if format.is_none() {
        return Err(WavError::MissingFormat);
    }
    Err(WavError::MissingData)
}

struct WavFormat {
    encoding: u16,
    channels: u16,
    sample_rate: u32,
    block_align: u16,
    bits: u16,
}

fn validate_format(format: &WavFormat) -> Result<(), WavError> {
    if format.encoding != 1 {
        return Err(WavError::UnsupportedEncoding {
            encoding: format.encoding,
        });
    }
    if format.channels != 1 {
        return Err(WavError::UnsupportedChannels {
            channels: format.channels,
        });
    }
    if format.sample_rate != SAMPLE_RATE {
        return Err(WavError::UnsupportedSampleRate {
            rate: format.sample_rate,
        });
    }
    if format.bits != 16 {
        return Err(WavError::UnsupportedBits { bits: format.bits });
    }
    if format.block_align != 2 {
        return Err(WavError::MalformedFormat);
    }
    Ok(())
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchTranscript {
    pub text: String,
    pub model: String,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BatchError {
    #[error("the ElevenLabs batch request timed out")]
    Timeout,
    #[error("cannot reach ElevenLabs: {0}")]
    Connect(String),
    #[error("ElevenLabs rejected the API key (401). Check it with `scribe config check`.")]
    Unauthorized,
    #[error("the ElevenLabs quota is exhausted (402). Check the plan or billing.")]
    QuotaExceeded,
    #[error("ElevenLabs is rate limiting (429). Wait a few seconds and try again.")]
    RateLimited,
    #[error("ElevenLabs had a server error (HTTP {status}). Try again shortly.")]
    ServerError { status: u16 },
    #[error("ElevenLabs rejected the request (HTTP {status}).")]
    Rejected { status: u16 },
    #[error(
        "ElevenLabs refused the model `{model}` (HTTP {status}) and `{fallback}` was refused too."
    )]
    ModelRefused {
        status: u16,
        model: String,
        fallback: String,
    },
    #[error("ElevenLabs returned an unexpected batch response")]
    BadResponse,
}

/// Batch-transcribe a WAV with the production endpoint and timeout.
pub async fn transcribe_batch(
    file_name: &str,
    wav: &[u8],
    key: &ApiKey,
    language: Option<&str>,
) -> Result<BatchTranscript, BatchError> {
    transcribe_batch_with_base(BATCH_URL, file_name, wav, key, language, BATCH_TIMEOUT).await
}

/// The base URL and timeout are parameters so tests can use a local server.
#[doc(hidden)]
pub async fn transcribe_batch_with_base(
    base: &str,
    file_name: &str,
    wav: &[u8],
    key: &ApiKey,
    language: Option<&str>,
    timeout: Duration,
) -> Result<BatchTranscript, BatchError> {
    realtime::install_crypto_provider();
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(format!("omarchy-scribe/{VERSION}"))
        .build()
        .map_err(|error| BatchError::Connect(error.to_string()))?;

    match post_batch(&client, base, file_name, wav, key, BATCH_MODEL, language).await {
        Ok(text) => Ok(BatchTranscript {
            text: normalized(&text),
            model: BATCH_MODEL.to_string(),
        }),
        Err(BatchError::ModelRefused { .. }) => {
            match post_batch(
                &client,
                base,
                file_name,
                wav,
                key,
                BATCH_FALLBACK_MODEL,
                language,
            )
            .await
            {
                Ok(text) => Ok(BatchTranscript {
                    text: normalized(&text),
                    model: BATCH_FALLBACK_MODEL.to_string(),
                }),
                Err(BatchError::ModelRefused {
                    status: fallback_status,
                    ..
                }) => Err(BatchError::ModelRefused {
                    status: fallback_status,
                    model: BATCH_MODEL.to_string(),
                    fallback: BATCH_FALLBACK_MODEL.to_string(),
                }),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

async fn post_batch(
    client: &reqwest::Client,
    base: &str,
    file_name: &str,
    wav: &[u8],
    key: &ApiKey,
    model: &str,
    language: Option<&str>,
) -> Result<String, BatchError> {
    let file = Part::bytes(wav.to_vec())
        .file_name(file_name.to_string())
        .mime_str("audio/wav")
        .map_err(|error| BatchError::Connect(error.to_string()))?;
    let mut form = Form::new()
        .part("file", file)
        .text("model_id", model.to_string())
        .text("tag_audio_events", "false");
    if let Some(language) = language {
        form = form.text("language_code", language.to_string());
    }

    let response = client
        .post(base)
        .header("xi-api-key", key.expose())
        .multipart(form)
        .send()
        .await
        .map_err(map_request_error)?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(map_request_error)?;

    if (200..300).contains(&status) {
        return parse_batch_body(&body);
    }
    Err(classify_status(status, &body))
}

fn parse_batch_body(body: &str) -> Result<String, BatchError> {
    #[derive(Deserialize)]
    struct Response {
        text: Option<String>,
    }
    let response: Response = serde_json::from_str(body).map_err(|_| BatchError::BadResponse)?;
    response.text.ok_or(BatchError::BadResponse)
}

fn classify_status(status: u16, body: &str) -> BatchError {
    match status {
        401 => BatchError::Unauthorized,
        402 => BatchError::QuotaExceeded,
        429 => BatchError::RateLimited,
        400 | 404 | 422 if looks_like_model_refusal(status, body) => BatchError::ModelRefused {
            status,
            model: String::new(),
            fallback: String::new(),
        },
        500..=599 => BatchError::ServerError { status },
        _ => BatchError::Rejected { status },
    }
}

fn looks_like_model_refusal(status: u16, body: &str) -> bool {
    // Scribe reports a missing model as 400 with a message, or as 404/422.
    status == 404 || status == 422 || (status == 400 && body.to_ascii_lowercase().contains("model"))
}

fn map_request_error(error: reqwest::Error) -> BatchError {
    if error.is_timeout() {
        BatchError::Timeout
    } else {
        BatchError::Connect(error.to_string())
    }
}

fn normalized(text: &str) -> String {
    text.trim().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealtimeTranscript {
    pub segments: Vec<String>,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventRecord {
    Partial(String),
    Committed(String),
    Error(String),
}

impl EventRecord {
    /// One line, safe for a terminal: event text never carries a newline.
    pub fn line(&self) -> String {
        match self {
            Self::Partial(text) => format!("partial: {}", one_line(text)),
            Self::Committed(text) => format!("committed: {}", one_line(text)),
            Self::Error(message) => format!("error: {}", one_line(message)),
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Stream a WAV through the production realtime endpoint.
pub async fn transcribe_realtime(
    audio: &WavAudio,
    settings: &RealtimeSettings,
    key: &ApiKey,
    pace: Pace,
    on_event: &mut dyn FnMut(EventRecord),
) -> Result<RealtimeTranscript, realtime::RealtimeError> {
    transcribe_realtime_with_base(realtime::REALTIME_URL, audio, settings, key, pace, on_event)
        .await
}

/// The base URL is a parameter so tests can point at a local WebSocket server.
#[doc(hidden)]
pub async fn transcribe_realtime_with_base(
    base: &str,
    audio: &WavAudio,
    settings: &RealtimeSettings,
    key: &ApiKey,
    pace: Pace,
    on_event: &mut dyn FnMut(EventRecord),
) -> Result<RealtimeTranscript, realtime::RealtimeError> {
    let mut client = RealtimeClient::connect_with_base(base, settings, key).await?;
    let mut segments = Vec::new();
    let chunk_duration = chunk_duration();

    for (index, chunk) in audio.samples.chunks(CHUNK_SAMPLES).enumerate() {
        if index > 0 && pace == Pace::Realtime {
            wait_until(
                &mut client,
                tokio::time::Instant::now() + chunk_duration,
                &mut segments,
                on_event,
            )
            .await?;
        } else {
            drain_ready(&mut client, &mut segments, on_event).await?;
        }
        client.send_audio(chunk).await?;
    }

    let tail = client.stop_and_drain().await?;
    for text in tail {
        on_event(EventRecord::Committed(text.clone()));
        push_segment(&mut segments, text);
    }

    Ok(RealtimeTranscript {
        segments,
        model: settings.model.clone(),
    })
}

fn chunk_duration() -> Duration {
    Duration::from_secs_f64(CHUNK_SAMPLES as f64 / f64::from(SAMPLE_RATE))
}

/// Wait for the next chunk's real-time slot, surfacing events as they arrive.
async fn wait_until(
    client: &mut RealtimeClient,
    deadline: tokio::time::Instant,
    segments: &mut Vec<String>,
    on_event: &mut dyn FnMut(EventRecord),
) -> Result<(), realtime::RealtimeError> {
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => return Ok(()),
            event = client.next_event() => match event? {
                Some(event) => handle_event(event, segments, on_event)?,
                None => return Err(closed_early()),
            },
        }
    }
}

/// Read whatever the server has already queued without waiting. `select!`
/// polls the socket first; the zero-length timer only ends the loop when the
/// next message is not ready yet.
async fn drain_ready(
    client: &mut RealtimeClient,
    segments: &mut Vec<String>,
    on_event: &mut dyn FnMut(EventRecord),
) -> Result<(), realtime::RealtimeError> {
    loop {
        tokio::select! {
            biased;
            event = client.next_event() => match event? {
                Some(event) => handle_event(event, segments, on_event)?,
                None => return Err(closed_early()),
            },
            _ = tokio::time::sleep(Duration::ZERO) => return Ok(()),
        }
    }
}

fn handle_event(
    event: ServerEvent,
    segments: &mut Vec<String>,
    on_event: &mut dyn FnMut(EventRecord),
) -> Result<(), realtime::RealtimeError> {
    match event {
        ServerEvent::Partial(text) => on_event(EventRecord::Partial(text)),
        ServerEvent::Committed(text)
        | ServerEvent::Final(text)
        | ServerEvent::CommittedWithTimestamps(text) => {
            on_event(EventRecord::Committed(text.clone()));
            push_segment(segments, text);
        }
        ServerEvent::Error(error) => return Err(realtime::RealtimeError::Server(error)),
        ServerEvent::SessionStarted { .. } | ServerEvent::Ignored => {}
    }
    Ok(())
}

fn push_segment(segments: &mut Vec<String>, text: String) {
    let text = text.trim().to_string();
    if !text.is_empty() {
        segments.push(text);
    }
}

fn closed_early() -> realtime::RealtimeError {
    realtime::RealtimeError::Transport(
        "the connection closed before the audio finished".to_string(),
    )
}

/// The committed segments in order, joined for the plain and JSON `text`.
pub fn join_segments(segments: &[String]) -> String {
    segments.join(" ")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcription {
    pub text: String,
    pub segments: Vec<String>,
    pub model: String,
    pub duration_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Transcription {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            "{\"text\":\"\",\"segments\":[],\"model\":\"\",\"duration_s\":0.0,\
             \"error\":\"cannot encode the result\"}"
                .to_string()
        })
    }

    pub fn failed(&self) -> bool {
        self.error.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub output: Transcription,
    pub success: bool,
}

/// Run one `scribe transcribe` invocation. The caller prints the output; this
/// function keeps every failure inside a valid [`Transcription`] so `--json`
/// stays machine-readable even when the request never starts.
pub async fn run(
    options: &Options,
    config: &Config,
    paths: &Paths,
    key: Option<&ApiKey>,
    events: &mut dyn Write,
) -> RunResult {
    let requested_model = match options.mode {
        Mode::Batch => BATCH_MODEL.to_string(),
        Mode::Realtime => config.model.clone(),
    };

    let wav = match read_wav(&options.file) {
        Ok(wav) => wav,
        Err(error) => return failure(requested_model, 0.0, error.to_string()),
    };
    let duration_s = wav.audio.duration_s();

    let Some(key) = key else {
        let message = format!(
            "{MISSING_KEY}; store one in {} (0600) or set ELEVENLABS_API_KEY",
            paths.key_file.display()
        );
        return failure(requested_model, duration_s, message);
    };

    match options.mode {
        Mode::Batch => {
            let language = config.resolved_language(paths);
            let file_name = options
                .file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "audio.wav".to_string());
            match transcribe_batch(&file_name, &wav.bytes, key, language.as_deref()).await {
                Ok(batch) => {
                    let segments = if batch.text.is_empty() {
                        Vec::new()
                    } else {
                        vec![batch.text.clone()]
                    };
                    RunResult {
                        output: Transcription {
                            text: batch.text,
                            segments,
                            model: batch.model,
                            duration_s,
                            error: None,
                        },
                        success: true,
                    }
                }
                Err(error) => failure(requested_model, duration_s, error.to_string()),
            }
        }
        Mode::Realtime => {
            let settings = RealtimeSettings::from_config(config, paths);
            let mut observer = |event: EventRecord| {
                if options.events {
                    let _ = writeln!(events, "{}", event.line());
                }
            };
            let result =
                transcribe_realtime(&wav.audio, &settings, key, options.pace, &mut observer).await;
            drop(observer);
            match result {
                Ok(realtime) => {
                    let text = join_segments(&realtime.segments);
                    RunResult {
                        output: Transcription {
                            text,
                            segments: realtime.segments,
                            model: realtime.model,
                            duration_s,
                            error: None,
                        },
                        success: true,
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if options.events {
                        let _ = writeln!(events, "{}", EventRecord::Error(message.clone()).line());
                    }
                    failure(requested_model, duration_s, message)
                }
            }
        }
    }
}

fn failure(model: String, duration_s: f64, error: String) -> RunResult {
    RunResult {
        success: false,
        output: Transcription {
            text: String::new(),
            segments: Vec::new(),
            model,
            duration_s,
            error: Some(error),
        },
    }
}
