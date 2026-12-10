//! T16: recording recovery, `retry-last`, `verify-key` and pruning.
//!
//! A failed dictation keeps its WAV in
//! `<state>/omarchy-scribe/recordings/take-<stamp>-<pid>.wav` (0600 in a 0700
//! directory). [`run`] turns the newest such take back into text:
//!
//! 1. find the newest WAV without a finished-take sidecar,
//! 2. batch-transcribe it through T12 (`read_wav` + `transcribe_batch`),
//! 3. paste it with `omarchy-clipboard-paste-text --universal`,
//! 4. write `<take>.txt` (0600) as a copy, and
//! 5. delete the WAV unless `keep_audio` is on.
//!
//! The `<take>.txt` sidecar is the finished-take marker. A second
//! `retry-last` ignores a take that has one, so it can neither paste the same
//! text twice nor pay for the same transcription twice. Nothing here retries
//! automatically when a session stops: a retry is another paid request and is
//! always the user's choice (the failure notification offers it as an action).
//!
//! [`verify_key`] is the cheap liveness check: it uploads 0.4 s of silence,
//! which Scribe bills at roughly $0.00002, with the same batch model and
//! fallback as `scribe transcribe --mode batch`.
//!
//! No function in this module prints, logs or includes the API key or the
//! transcript in an error. The transcript is returned in [`RetryResult::text`]
//! so the CLI can decide what to do with it.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::audio::{CHANNELS, SAMPLE_RATE};
use crate::config::Config;
use crate::inject::{OmarchyPaste, PasteSink};
use crate::key::ApiKey;
use crate::paths::Paths;
use crate::transcribe::{BATCH_TIMEOUT, BATCH_URL, read_wav, transcribe_batch_with_base};

/// Recordings older than this are pruned.
pub const PRUNE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The recordings directory is pruned back to this size, oldest first.
pub const PRUNE_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// `verify-key` uploads this much silence: 0.4 s at 16 kHz.
pub const VERIFY_SILENCE: Duration = Duration::from_millis(400);
/// 0.4 s at [`SAMPLE_RATE`], used to build the in-memory WAV.
pub const VERIFY_SAMPLES: usize = 6_400;

const WAV_EXTENSION: &str = "wav";
const TRANSCRIPT_EXTENSION: &str = "txt";
const WAV_HEADER_BYTES: usize = 44;
const MISSING_KEY: &str = "no ElevenLabs API key; run `scribe config check`";

// ---------------------------------------------------------------------------
// Spool lifecycle
// ---------------------------------------------------------------------------

/// The way one take ended. The session controller (T13) applies the first
/// four rows for live takes; [`retry_last`] applies the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeOutcome {
    /// Transcription delivered text.
    Success,
    /// The session failed; the WAV is the only copy of the audio.
    Failure,
    /// The take finished without usable text.
    Empty,
    /// A failed take was transcribed and pasted by [`retry_last`].
    RetriedSuccess,
}

/// What to do with the WAV after a take reaches [`TakeOutcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpoolAction {
    Keep,
    Delete,
}

/// The documented spool lifecycle matrix.
///
/// `keep_audio` only protects takes that produced text: an empty take is
/// always deleted, and a failed take is always kept so it can be retried.
pub fn spool_action(outcome: TakeOutcome, keep_audio: bool) -> SpoolAction {
    match outcome {
        TakeOutcome::Failure => SpoolAction::Keep,
        TakeOutcome::Empty => SpoolAction::Delete,
        TakeOutcome::Success | TakeOutcome::RetriedSuccess => {
            if keep_audio {
                SpoolAction::Keep
            } else {
                SpoolAction::Delete
            }
        }
    }
}

fn apply_spool_action(path: &Path, action: SpoolAction) {
    if action == SpoolAction::Delete {
        // Best effort: the result already reports the delivery and the text
        // copy, so a delete that loses a race with the daemon must not turn a
        // successful retry into an error.
        let _ = fs::remove_file(path);
    }
}

// ---------------------------------------------------------------------------
// Finding a failed take
// ---------------------------------------------------------------------------

/// One WAV in the recordings directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    /// A `<take>.txt` sidecar exists, so the take is finished.
    pub finished: bool,
}

impl Recording {
    /// The transcript copy that belongs to this take.
    pub fn transcript_path(&self) -> PathBuf {
        self.path.with_extension(TRANSCRIPT_EXTENSION)
    }
}

/// The newest take that has no `<take>.txt` sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedTake {
    pub wav: PathBuf,
    pub transcript: PathBuf,
    pub modified: SystemTime,
}

/// Find the newest failed take in `recordings_dir`.
///
/// A finished take has a `<take>.txt` sidecar and is ignored. Only finalised
/// Scribe spools count: the WAV data size is 0 while a spool is still being
/// recorded, so invoking the notification action mid-dictation cannot pick up
/// (and then delete) the take that is currently being written.
///
/// A successful live take is normally deleted by T13. The one exception is a
/// success kept with `keep_audio = true`: T13 leaves that WAV as an archive
/// without a sidecar, so it is indistinguishable from a failed take and is
/// selected if it is the newest WAV. Deliberately re-running an archive should
/// use `scribe transcribe --file <take.wav>`.
pub fn newest_failed_take(recordings_dir: &Path) -> Result<Option<FailedTake>, RecoveryError> {
    let mut failed: Vec<Recording> = scan_recordings(recordings_dir)?
        .into_iter()
        .filter(|recording| !recording.finished)
        .collect();
    failed.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(failed.pop().map(|recording| FailedTake {
        transcript: recording.transcript_path(),
        wav: recording.path,
        modified: recording.modified,
    }))
}

/// List the finalised Scribe WAVs in `recordings_dir`, finished or not.
///
/// A missing directory is an empty list: a first run has no recordings yet.
/// Transcript `.txt` files are never included; they are user data and are not
/// pruned.
pub fn scan_recordings(recordings_dir: &Path) -> Result<Vec<Recording>, RecoveryError> {
    let entries = match fs::read_dir(recordings_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(RecoveryError::Directory(format!(
                "{}: {error}",
                recordings_dir.display()
            )));
        }
    };

    let mut recordings = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| RecoveryError::Directory(error.to_string()))?;
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        // Never follow a symlink out of the recordings directory.
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension() != Some(OsStr::new(WAV_EXTENSION)) {
            continue;
        }
        if !spool_finalised(&path) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let finished = path.with_extension(TRANSCRIPT_EXTENSION).exists();
        recordings.push(Recording {
            path,
            size: metadata.len(),
            modified,
            finished,
        });
    }
    Ok(recordings)
}

/// True when the spool header says the take was finalised and has audio.
///
/// [`crate::spool::Spool`] writes a zero data size until it patches the header
/// on finish (or drop), so a recording in progress reads as not ready.
fn spool_finalised(path: &Path) -> bool {
    let mut header = [0u8; WAV_HEADER_BYTES];
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" || &header[36..40] != b"data" {
        return false;
    }
    let data_bytes = u32::from_le_bytes(header[40..44].try_into().unwrap_or([0; 4]));
    data_bytes > 0
}

// ---------------------------------------------------------------------------
// retry-last
// ---------------------------------------------------------------------------

/// Inputs for one `retry-last` run.
///
/// Production uses [`RetryOptions::new`]; the base URL and timeout are public
/// so the integration tests can point at a local server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryOptions {
    pub recordings_dir: PathBuf,
    pub language: Option<String>,
    pub keep_audio: bool,
    pub base: String,
    pub timeout: Duration,
}

impl RetryOptions {
    /// The daemon's recordings directory and the configured language and
    /// audio-retention policy.
    pub fn new(config: &Config, paths: &Paths) -> Self {
        Self {
            recordings_dir: paths.recordings_dir(),
            language: config.resolved_language(paths),
            keep_audio: config.keep_audio,
            base: BATCH_URL.to_string(),
            timeout: BATCH_TIMEOUT,
        }
    }

    /// Point the batch request at a test server.
    #[doc(hidden)]
    pub fn with_base(mut self, base: impl Into<String>, timeout: Duration) -> Self {
        self.base = base.into();
        self.timeout = timeout;
        self
    }
}

/// What `retry-last` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryAction {
    /// There was no failed take to retry.
    NoTake,
    /// The universal paste succeeded.
    Pasted,
    /// The paste failed, so the text was left on the clipboard instead.
    Copied,
    /// The take transcribed to nothing; it was retired without a paste.
    NoSpeech,
    /// The take is still on disk and can be retried again.
    Failed,
}

/// The typed result the CLI renders.
#[derive(Clone, PartialEq, Eq)]
pub struct RetryResult {
    pub action: RetryAction,
    /// The transcript, for the CLI. This module never prints it.
    pub text: String,
    /// The WAV that was selected, when there was one.
    pub take: Option<PathBuf>,
    /// The `<take>.txt` copy, when one was written.
    pub transcript: Option<PathBuf>,
    /// A failure or warning without the key or the transcript text.
    pub error: Option<String>,
}

impl fmt::Debug for RetryResult {
    /// Redact the transcript: a stray `{:?}` in a log must not print it.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RetryResult")
            .field("action", &self.action)
            .field("text_chars", &self.text.chars().count())
            .field("take", &self.take)
            .field("transcript", &self.transcript)
            .field("error", &self.error)
            .finish()
    }
}

impl RetryResult {
    /// The command failed; `NoTake` is a successful no-op.
    pub fn failed(&self) -> bool {
        self.action == RetryAction::Failed
    }

    /// One human-readable line for the CLI. It names paths and counts but
    /// never contains the transcript itself.
    pub fn line(&self) -> String {
        let name = self
            .take
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "the recording".to_string());
        let transcript = self
            .transcript
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "nowhere".to_string());
        match self.action {
            RetryAction::NoTake => "No failed recording to retry.".to_string(),
            RetryAction::NoSpeech => {
                format!("Retried {name}: no speech was detected; the take was removed.")
            }
            RetryAction::Pasted => format!(
                "Retried {name}: pasted {} characters; transcript saved to {transcript}.",
                self.text.chars().count()
            ),
            RetryAction::Copied => format!(
                "Retried {name}: the paste failed, so the text is on the clipboard; \
                 transcript saved to {transcript}."
            ),
            RetryAction::Failed => format!(
                "Cannot retry {name}: {}",
                self.error.as_deref().unwrap_or("unknown error")
            ),
        }
    }

    fn no_take() -> Self {
        Self {
            action: RetryAction::NoTake,
            text: String::new(),
            take: None,
            transcript: None,
            error: None,
        }
    }

    fn failure(take: Option<PathBuf>, message: impl Into<String>) -> Self {
        Self {
            action: RetryAction::Failed,
            text: String::new(),
            take,
            transcript: None,
            error: Some(message.into()),
        }
    }
}

/// Production `scribe retry-last`.
///
/// The paste helper is [`OmarchyPaste`], the same universal-paste sink the
/// session uses. A missing key is reported only after a failed take exists,
/// so `retry-last` with an empty spool stays a quiet no-op.
pub async fn run(config: &Config, paths: &Paths, key: Option<&ApiKey>) -> RetryResult {
    let options = RetryOptions::new(config, paths);
    let paste = OmarchyPaste::new(config);
    retry_last(&options, key, &paste).await
}

/// Retry the newest failed take through T12 and paste the result.
///
/// `paste` is a [`PasteSink`] so tests never spawn a clipboard helper. The
/// typed result carries the text and paths; no key, transcript or request body
/// is logged or put into [`RetryResult::error`].
pub async fn retry_last<P: PasteSink>(
    options: &RetryOptions,
    key: Option<&ApiKey>,
    paste: &P,
) -> RetryResult {
    let take = match newest_failed_take(&options.recordings_dir) {
        Ok(Some(take)) => take,
        Ok(None) => return RetryResult::no_take(),
        Err(error) => return RetryResult::failure(None, error.to_string()),
    };

    let Some(key) = key else {
        return RetryResult::failure(Some(take.wav), MISSING_KEY);
    };

    let wav = match read_wav(&take.wav) {
        Ok(wav) => wav,
        Err(error) => return RetryResult::failure(Some(take.wav), error.to_string()),
    };
    let file_name = take
        .wav
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "take.wav".to_string());

    let transcript = match transcribe_batch_with_base(
        &options.base,
        &file_name,
        &wav.bytes,
        key,
        options.language.as_deref(),
        options.timeout,
    )
    .await
    {
        Ok(transcript) => transcript,
        Err(error) => return RetryResult::failure(Some(take.wav), error.to_string()),
    };

    let text = transcript.text;
    if text.trim().is_empty() {
        // An empty take is deleted even with keep_audio, matching the live
        // lifecycle. There is no transcript to save or paste.
        apply_spool_action(
            &take.wav,
            spool_action(TakeOutcome::Empty, options.keep_audio),
        );
        return RetryResult {
            action: RetryAction::NoSpeech,
            text,
            take: Some(take.wav),
            transcript: None,
            error: None,
        };
    }

    // Save first: a failed paste must never lose the text. The sidecar is
    // also the idempotency marker, so a second run will not re-paste.
    if let Err(error) = write_transcript(&take.transcript, &text) {
        return RetryResult::failure(Some(take.wav), error.to_string());
    }

    let (action, error) = match paste.paste(&text).await {
        Ok(()) => (RetryAction::Pasted, None),
        Err(paste_error) => match paste.copy(&text).await {
            Ok(()) => (RetryAction::Copied, None),
            Err(_) => (
                RetryAction::Failed,
                Some(format!(
                    "cannot paste the transcript: {paste_error}; the text is saved in {}",
                    take.transcript.display()
                )),
            ),
        },
    };

    if action != RetryAction::Failed {
        apply_spool_action(
            &take.wav,
            spool_action(TakeOutcome::RetriedSuccess, options.keep_audio),
        );
    }

    RetryResult {
        action,
        text,
        take: Some(take.wav),
        transcript: Some(take.transcript),
        error,
    }
}

/// Write the 0600 transcript copy with a trailing newline.
///
/// The write goes to a 0600 temporary file in the same directory and is then
/// renamed, so a reader never sees a half-written sidecar and an existing file
/// is never truncated in place.
fn write_transcript(path: &Path, text: &str) -> Result<(), RecoveryError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "take.txt".to_string());
    let pid = std::process::id();

    for attempt in 0..100 {
        let temporary = parent.join(format!(".{file_name}.tmp-{pid}-{attempt}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(save_error(path, error)),
        };

        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.write_all(b"\n"))
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(save_error(path, error));
        }
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(save_error(path, error));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // rename preserves the temporary's mode, but be explicit for a
            // pre-existing file on filesystems that surprise us.
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        return Ok(());
    }

    Err(save_error(
        path,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot create a temporary file",
        ),
    ))
}

fn save_error(path: &Path, error: io::Error) -> RecoveryError {
    RecoveryError::Save {
        path: path.display().to_string(),
        message: error.to_string(),
    }
}

// ---------------------------------------------------------------------------
// verify-key
// ---------------------------------------------------------------------------

/// The result of [`verify_key`]. It never contains the key or any transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyCheck {
    /// Scribe accepted the key with the configured batch model.
    Valid { model: String },
    /// Scribe refused the request; `reason` is its mapped explanation.
    Refused { reason: String },
}

impl KeyCheck {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }

    /// The server's reason, or `None` for a valid key.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Valid { .. } => None,
            Self::Refused { reason } => Some(reason),
        }
    }

    /// The single line `scribe verify-key` prints: `valid` or the reason.
    pub fn line(&self) -> String {
        match self {
            Self::Valid { .. } => "valid".to_string(),
            Self::Refused { reason } => reason.clone(),
        }
    }
}

impl fmt::Display for KeyCheck {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.line())
    }
}

/// Prove the key can transcribe by uploading [`VERIFY_SILENCE`].
///
/// 0.4 s of silence is the cheapest playable request Scribe bills: about
/// $0.00002 at the current per-hour price. The WAV is generated in memory, so
/// this writes nothing to disk. The batch model and its one-step fallback are
/// exactly those of `scribe transcribe --mode batch`.
pub async fn verify_key(key: &ApiKey) -> KeyCheck {
    verify_key_with_base(BATCH_URL, key, BATCH_TIMEOUT).await
}

/// The base URL and timeout are parameters so tests use a local server.
#[doc(hidden)]
pub async fn verify_key_with_base(base: &str, key: &ApiKey, timeout: Duration) -> KeyCheck {
    let wav = silence_wav(VERIFY_SAMPLES);
    match transcribe_batch_with_base(base, "verify-key.wav", &wav, key, None, timeout).await {
        Ok(transcript) => KeyCheck::Valid {
            model: transcript.model,
        },
        Err(error) => KeyCheck::Refused {
            reason: error.to_string(),
        },
    }
}

/// A 16 kHz mono 16-bit PCM WAV of `samples` zero samples, in memory.
fn silence_wav(samples: usize) -> Vec<u8> {
    let data_bytes = (samples * 2) as u32;
    let mut wav = Vec::with_capacity(WAV_HEADER_BYTES + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    let byte_rate = SAMPLE_RATE * u32::from(CHANNELS) * 2;
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&(CHANNELS * 2).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(wav.len() + data_bytes as usize, 0);
    wav
}

// ---------------------------------------------------------------------------
// Pruning
// ---------------------------------------------------------------------------

/// The age and size budget for the recordings directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneLimits {
    pub max_age: Duration,
    pub max_bytes: u64,
}

impl Default for PruneLimits {
    fn default() -> Self {
        Self {
            max_age: PRUNE_MAX_AGE,
            max_bytes: PRUNE_MAX_BYTES,
        }
    }
}

/// The files a prune removed and the space it recovered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub deleted: Vec<PathBuf>,
    pub bytes_freed: u64,
    pub kept: usize,
}

impl PruneReport {
    pub fn line(&self) -> String {
        format!(
            "pruned {} recordings ({} bytes); {} kept",
            self.deleted.len(),
            self.bytes_freed,
            self.kept
        )
    }
}

/// Pure prune planning: decide which WAVs to delete without touching disk.
///
/// Everything older than `limits.max_age` goes first. If the remaining files
/// are still over `limits.max_bytes`, the oldest are removed until the budget
/// is met. The newest failed take (the only WAV without a `.txt` sidecar) is
/// never selected, even when it is the oldest or the largest file.
pub fn plan_prune(recordings: &[Recording], now: SystemTime, limits: &PruneLimits) -> Vec<PathBuf> {
    let protected = recordings
        .iter()
        .filter(|recording| !recording.finished)
        .max_by(|left, right| {
            left.modified
                .cmp(&right.modified)
                .then_with(|| left.path.cmp(&right.path))
        })
        .map(|recording| recording.path.as_path());

    let mut ordered: Vec<&Recording> = recordings.iter().collect();
    ordered.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });

    let mut chosen: Vec<&Recording> = Vec::new();
    for recording in &ordered {
        if protected == Some(recording.path.as_path()) {
            continue;
        }
        if age(now, recording.modified) > limits.max_age {
            chosen.push(recording);
        }
    }

    let mut remaining_bytes: u64 = recordings
        .iter()
        .filter(|recording| !chosen.iter().any(|kept| kept.path == recording.path))
        .map(|recording| recording.size)
        .sum();

    for recording in &ordered {
        if remaining_bytes <= limits.max_bytes {
            break;
        }
        if protected == Some(recording.path.as_path())
            || chosen.iter().any(|kept| kept.path == recording.path)
        {
            continue;
        }
        chosen.push(recording);
        remaining_bytes = remaining_bytes.saturating_sub(recording.size);
    }

    chosen.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });
    chosen
        .into_iter()
        .map(|recording| recording.path.clone())
        .collect()
}

fn age(now: SystemTime, modified: SystemTime) -> Duration {
    now.duration_since(modified).unwrap_or_default()
}

/// Prune the recordings directory with the default 7-day / 200 MB budget.
pub fn prune_now(recordings_dir: &Path) -> Result<PruneReport, RecoveryError> {
    prune(recordings_dir, SystemTime::now(), &PruneLimits::default())
}

/// Apply [`plan_prune`] to `recordings_dir`.
///
/// Only WAVs are considered; `.txt` transcript copies are never deleted.
pub fn prune(
    recordings_dir: &Path,
    now: SystemTime,
    limits: &PruneLimits,
) -> Result<PruneReport, RecoveryError> {
    let recordings = scan_recordings(recordings_dir)?;
    let plan = plan_prune(&recordings, now, limits);
    let mut report = PruneReport {
        deleted: Vec::new(),
        bytes_freed: 0,
        kept: recordings.len(),
    };

    for path in plan {
        let size = recordings
            .iter()
            .find(|recording| recording.path == path)
            .map(|recording| recording.size)
            .unwrap_or(0);
        match fs::remove_file(&path) {
            Ok(()) => {
                report.deleted.push(path);
                report.bytes_freed += size;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(RecoveryError::Remove {
                    path: path.display().to_string(),
                    message: error.to_string(),
                });
            }
        }
    }
    report.kept = recordings.len().saturating_sub(report.deleted.len());
    Ok(report)
}

#[derive(Debug, Error)]
pub enum RecoveryError {
    #[error("cannot read the recordings directory: {0}")]
    Directory(String),
    #[error("cannot save the transcript {path}: {message}")]
    Save { path: String, message: String },
    #[error("cannot remove {path}: {message}")]
    Remove { path: String, message: String },
}
