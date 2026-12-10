//! Microphone capture.
//!
//! `pw-record` is a child process so a wedged PipeWire graph cannot wedge the
//! daemon; the raw stream is cut into 100 ms chunks for the realtime client and
//! handed to the spool in the same pass.

use std::process::Stdio;
use std::time::{Duration, Instant};

use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdout, Command};

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHANNELS: u16 = 1;
pub const CHUNK_SAMPLES: usize = 1_600;
const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2;
const STOP_GRACE: Duration = Duration::from_millis(300);

/// `pw-record` 1.6 rejects the short aliases; keep the long forms exactly.
pub const PW_RECORD_ARGS: [&str; 10] = [
    "--rate",
    "16000",
    "--channels",
    "1",
    "--raw",
    "--format",
    "s16",
    "--latency",
    "20ms",
    "-",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AudioError {
    #[error("pw-record not found")]
    Missing,
    #[error("pw-record failed: {0}")]
    Exited(String),
    #[error("audio read failed: {0}")]
    Io(String),
}

#[allow(async_fn_in_trait)]
pub trait SoundSource {
    /// The next 100 ms chunk, or `None` once the source has ended.
    async fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, AudioError>;
    async fn stop(&mut self);
}

/// A deterministic source for the daemon tests (T13).
#[derive(Default)]
pub struct ScriptedSource {
    chunks: std::collections::VecDeque<Vec<i16>>,
    stopped: bool,
}

impl ScriptedSource {
    pub fn new(chunks: impl IntoIterator<Item = Vec<i16>>) -> Self {
        Self {
            chunks: chunks.into_iter().collect(),
            stopped: false,
        }
    }
}

impl SoundSource for ScriptedSource {
    async fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, AudioError> {
        if self.stopped {
            return Ok(None);
        }
        Ok(self.chunks.pop_front())
    }

    async fn stop(&mut self) {
        self.stopped = true;
    }
}

pub struct PwRecord {
    child: Option<Child>,
    stdout: Option<ChildStdout>,
    buffer: Vec<u8>,
    started: Instant,
    max_session: Option<Duration>,
    finished: bool,
    stopped: bool,
}

impl PwRecord {
    pub fn spawn(max_session: Option<Duration>) -> Result<Self, AudioError> {
        Self::from_command(default_command(), max_session)
    }

    /// Start a capture from any command that writes raw s16le to stdout. The
    /// tests use a shell script; production uses [`PwRecord::spawn`].
    pub fn from_command(
        mut command: Command,
        max_session: Option<Duration>,
    ) -> Result<Self, AudioError> {
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                AudioError::Missing
            } else {
                AudioError::Io(error.to_string())
            }
        })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AudioError::Io("pw-record has no stdout".to_string()))?;
        Ok(Self {
            child: Some(child),
            stdout: Some(stdout),
            buffer: Vec::with_capacity(CHUNK_BYTES * 2),
            started: Instant::now(),
            max_session,
            finished: false,
            stopped: false,
        })
    }

    async fn finish(&mut self) -> Result<(), AudioError> {
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        let status = child
            .wait()
            .await
            .map_err(|error| AudioError::Io(error.to_string()))?;
        let mut stderr = String::new();
        if let Some(mut error_pipe) = child.stderr.take() {
            let _ = error_pipe.read_to_string(&mut stderr).await;
        }
        if !status.success() && !self.stopped {
            let line = stderr
                .lines()
                .map(str::trim)
                .rfind(|line| !line.is_empty())
                .unwrap_or("pw-record exited unexpectedly");
            return Err(AudioError::Exited(line.to_string()));
        }
        Ok(())
    }
}

impl SoundSource for PwRecord {
    async fn next_chunk(&mut self) -> Result<Option<Vec<i16>>, AudioError> {
        if self.finished {
            return Ok(None);
        }
        if let Some(max) = self.max_session {
            if self.started.elapsed() >= max {
                self.stop().await;
                return Ok(None);
            }
        }

        loop {
            if self.buffer.len() >= CHUNK_BYTES {
                let chunk: Vec<u8> = self.buffer.drain(..CHUNK_BYTES).collect();
                return Ok(Some(samples(&chunk)));
            }

            let Some(stdout) = self.stdout.as_mut() else {
                self.finished = true;
                return Ok(None);
            };
            let mut bytes = [0u8; 8192];
            let read = match stdout.read(&mut bytes).await {
                Ok(read) => read,
                Err(error) => {
                    self.finished = true;
                    self.stop().await;
                    return Err(AudioError::Io(error.to_string()));
                }
            };

            if read == 0 {
                self.finished = true;
                self.stdout = None;
                self.finish().await?;
                if self.buffer.is_empty() {
                    return Ok(None);
                }
                let rest = std::mem::take(&mut self.buffer);
                return Ok(Some(samples(&rest)));
            }
            self.buffer.extend_from_slice(&bytes[..read]);
        }
    }

    async fn stop(&mut self) {
        self.stopped = true;
        self.finished = true;
        self.stdout = None;
        let Some(mut child) = self.child.take() else {
            return;
        };
        signal(child.id(), libc::SIGINT);
        match tokio::time::timeout(STOP_GRACE, child.wait()).await {
            Ok(Ok(_)) => {}
            _ => {
                let _ = child.start_kill();
                let _ = child.wait().await;
            }
        }
    }
}

impl Drop for PwRecord {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        signal(child.id(), libc::SIGINT);
        let _ = child.start_kill();
    }
}

fn signal(pid: Option<u32>, signal: libc::c_int) {
    if let Some(pid) = pid {
        // The child may already be gone; a failed kill is not an error here.
        unsafe {
            libc::kill(pid as libc::pid_t, signal);
        }
    }
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|pair| i16::from_ne_bytes([pair[0], pair[1]]))
        .collect()
}

fn default_command() -> Command {
    let mut command = Command::new("pw-record");
    command.args(PW_RECORD_ARGS);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;

    fn script(_dir: &Path, body: &str) -> Command {
        // A script file can hit ETXTBSY when another test forks while it is
        // open; `sh -c` needs no executable file and is just as faithful.
        let mut command = Command::new("sh");
        command.args(["-c", body]);
        command
    }

    fn raw(samples: &[i16]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect()
    }

    #[test]
    fn production_command_uses_long_options_only() {
        let command = default_command();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, PW_RECORD_ARGS);
        assert!(!args.iter().any(|arg| arg == "-r" || arg == "-c"));
    }

    #[tokio::test]
    async fn chunks_are_exactly_100_ms_and_the_last_is_short() {
        let dir = TempDir::new().unwrap();
        let mut samples = vec![0i16; CHUNK_SAMPLES + 5];
        samples[..5].copy_from_slice(&[1, -2, 300, 400, 500]);
        let data = raw(&samples);
        let data_path = dir.path().join("raw");
        fs::write(&data_path, &data).unwrap();
        let mut command = script(dir.path(), "cat \"$SCRIBE_TEST_DATA\"");
        command.env("SCRIBE_TEST_DATA", &data_path);

        let mut source = PwRecord::from_command(command, None).unwrap();
        let first = source.next_chunk().await.unwrap().unwrap();
        assert_eq!(first.len(), CHUNK_SAMPLES);
        assert_eq!(&first[..5], &[1, -2, 300, 400, 500]);
        let last = source.next_chunk().await.unwrap().unwrap();
        assert_eq!(last.len(), 5);
        assert_eq!(source.next_chunk().await.unwrap(), None);
    }

    #[tokio::test]
    async fn an_early_exit_reports_the_last_stderr_line() {
        let dir = TempDir::new().unwrap();
        let command = script(
            dir.path(),
            "printf 'first\\nno target node available\\n' >&2; exit 1",
        );
        let mut source = PwRecord::from_command(command, None).unwrap();
        let error = source.next_chunk().await.unwrap_err();
        assert_eq!(
            error,
            AudioError::Exited("no target node available".to_string())
        );
    }

    #[tokio::test]
    async fn a_missing_program_is_a_typed_error() {
        let mut command = Command::new("/nonexistent/pw-record");
        command.arg("--rate");
        let error = match PwRecord::from_command(command, None) {
            Ok(_) => panic!("expected a missing program"),
            Err(error) => error,
        };
        assert_eq!(error, AudioError::Missing);
    }

    #[tokio::test]
    async fn max_session_ends_the_source_without_an_error() {
        let dir = TempDir::new().unwrap();
        let data_path = dir.path().join("raw");
        fs::write(&data_path, raw(&vec![0i16; CHUNK_SAMPLES])).unwrap();
        let mut command = script(dir.path(), "sleep 0.1; cat \"$SCRIBE_TEST_DATA\"");
        command.env("SCRIBE_TEST_DATA", &data_path);

        let mut source = PwRecord::from_command(command, Some(Duration::from_millis(50))).unwrap();
        assert!(source.next_chunk().await.unwrap().is_some());
        assert_eq!(source.next_chunk().await.unwrap(), None);
    }

    #[tokio::test]
    async fn stop_is_bounded_even_when_the_child_ignores_sigint() {
        let dir = TempDir::new().unwrap();
        let command = script(dir.path(), "trap '' INT; sleep 30");
        let mut source = PwRecord::from_command(command, None).unwrap();

        let started = Instant::now();
        source.stop().await;
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn scripted_source_ends_after_its_chunks() {
        let mut source = ScriptedSource::new([vec![1i16; 4], vec![2i16; 2]]);
        assert_eq!(source.next_chunk().await.unwrap().unwrap().len(), 4);
        assert_eq!(source.next_chunk().await.unwrap().unwrap().len(), 2);
        assert_eq!(source.next_chunk().await.unwrap(), None);
        source.stop().await;
        assert_eq!(source.next_chunk().await.unwrap(), None);
    }
}
