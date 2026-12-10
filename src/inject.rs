use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use thiserror::Error;

use crate::commit::{CommitClient, CommitError};
use crate::config::{ClipboardMode, Config, InjectMode};
use crate::status::Status;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationVerb {
    Toggle,
    Start,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub address: String,
}

#[derive(Debug, Error)]
pub enum InjectError {
    #[error("no focused window")]
    NoWindow,
    #[error("fcitx5 addon is not loaded: {0}")]
    AddonMissing(String),
    #[error("fcitx5 is not running: {0}")]
    FcitxDown(String),
    #[error("no focused text input")]
    FocusLost,
    #[error("commit failed: {0}")]
    CommitFailed(String),
    #[error("paste failed: {0}")]
    Paste(String),
    #[error("clipboard failed: {0}")]
    Clipboard(String),
}

impl InjectError {
    pub fn status(&self) -> Status {
        match self {
            Self::NoWindow | Self::FocusLost => Status::FocusLost,
            Self::AddonMissing(_) => Status::AddonMissing,
            Self::FcitxDown(_) => Status::FcitxDown,
            Self::CommitFailed(_) => Status::CommitFailed,
            Self::Paste(_) => Status::PasteFailed,
            Self::Clipboard(_) => Status::ClipboardFailed,
        }
    }
}

impl From<CommitError> for InjectError {
    fn from(error: CommitError) -> Self {
        match error {
            CommitError::FocusLost => Self::FocusLost,
            CommitError::AddonMissing(detail) => Self::AddonMissing(detail),
            CommitError::FcitxDown(detail) => Self::FcitxDown(detail),
            other @ (CommitError::Timeout(_) | CommitError::Failed(_)) => {
                Self::CommitFailed(other.to_string())
            }
        }
    }
}

#[allow(async_fn_in_trait)]
pub trait WindowProbe {
    async fn active(&self) -> Result<Window, InjectError>;
}

#[allow(async_fn_in_trait)]
pub trait PasteSink {
    async fn paste(&self, text: &str) -> Result<(), InjectError>;
    async fn copy(&self, text: &str) -> Result<(), InjectError>;
}

pub trait Notifier {
    fn notify(&self, message: &str);
}

#[allow(async_fn_in_trait)]
impl<T: WindowProbe + ?Sized> WindowProbe for Arc<T> {
    async fn active(&self) -> Result<Window, InjectError> {
        (**self).active().await
    }
}

#[allow(async_fn_in_trait)]
impl<T: PasteSink + ?Sized> PasteSink for Arc<T> {
    async fn paste(&self, text: &str) -> Result<(), InjectError> {
        (**self).paste(text).await
    }

    async fn copy(&self, text: &str) -> Result<(), InjectError> {
        (**self).copy(text).await
    }
}

impl<T: Notifier + ?Sized> Notifier for Arc<T> {
    fn notify(&self, message: &str) {
        (**self).notify(message);
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub mode: InjectMode,
    pub live_preedit: bool,
    pub hold_live: bool,
}

impl From<&Config> for Settings {
    fn from(config: &Config) -> Self {
        Self {
            mode: config.inject,
            live_preedit: config.live_preedit,
            hold_live: config.hold_live,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    Live,
    Deferred,
    LiveUnavailable { status: Status, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    Committed,
    Pasted,
    Copied,
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Live,
    Deferred,
    LiveUnavailable,
}

pub struct Router<C, W, P, N> {
    client: C,
    window: W,
    paste: P,
    notifier: N,
    settings: Settings,
    state: State,
    start_window: Option<String>,
    committed: String,
    pending: String,
    needs_space: bool,
    remainder_copied: bool,
    preedit_cleared: bool,
}

impl<C, W, P, N> Router<C, W, P, N>
where
    C: CommitClient,
    W: WindowProbe,
    P: PasteSink,
    N: Notifier,
{
    pub fn new(client: C, window: W, paste: P, notifier: N, settings: Settings) -> Self {
        Self {
            client,
            window,
            paste,
            notifier,
            settings,
            state: State::Idle,
            start_window: None,
            committed: String::new(),
            pending: String::new(),
            needs_space: false,
            remainder_copied: false,
            preedit_cleared: false,
        }
    }

    pub fn committed(&self) -> &str {
        &self.committed
    }

    pub fn pending(&self) -> &str {
        &self.pending
    }

    pub async fn start(&mut self, verb: DictationVerb) -> Result<StartOutcome, InjectError> {
        self.reset();
        let window = self.window.active().await?;
        self.start_window = Some(window.address);

        if self.settings.mode == InjectMode::Deferred {
            self.state = State::Deferred;
            return Ok(StartOutcome::Deferred);
        }

        let eligible = verb == DictationVerb::Toggle || self.settings.hold_live;
        if !eligible {
            if self.settings.mode == InjectMode::Live {
                self.state = State::LiveUnavailable;
                return Ok(StartOutcome::LiveUnavailable {
                    status: Status::LiveDisabled,
                    detail: "live is disabled for push-to-talk".to_string(),
                });
            }
            self.state = State::Deferred;
            return Ok(StartOutcome::Deferred);
        }

        match self.client.probe().await {
            Ok(true) => {
                self.state = State::Live;
                Ok(StartOutcome::Live)
            }
            Ok(false) => self.no_live_context(),
            Err(error) => {
                let status = error.status();
                self.no_live_context_with(status, error.to_string())
            }
        }
    }

    fn no_live_context(&mut self) -> Result<StartOutcome, InjectError> {
        self.no_live_context_with(Status::FocusLost, "no focused text input".to_string())
    }

    fn no_live_context_with(
        &mut self,
        status: Status,
        detail: String,
    ) -> Result<StartOutcome, InjectError> {
        if self.settings.mode == InjectMode::Auto {
            self.state = State::Deferred;
            Ok(StartOutcome::Deferred)
        } else {
            self.state = State::LiveUnavailable;
            Ok(StartOutcome::LiveUnavailable { status, detail })
        }
    }

    pub async fn partial(&mut self, text: &str) -> Result<(), InjectError> {
        if self.state != State::Live || !self.settings.live_preedit {
            return Ok(());
        }
        match self.client.set_preedit(text).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                self.live_lost(Status::FocusLost, "focus lost").await?;
                Ok(())
            }
            Err(error) => {
                let status = error.status();
                self.live_lost(status, &error.to_string()).await?;
                Ok(())
            }
        }
    }

    pub async fn commit(&mut self, text: &str) -> Result<(), InjectError> {
        if text.is_empty() {
            return Ok(());
        }
        let payload = self.payload(text);

        match self.state {
            State::Live => {
                if !self.same_window().await {
                    self.pending.push_str(&payload);
                    self.live_lost(Status::FocusLost, "focus changed").await?;
                    return Ok(());
                }
                match self.client.commit(&payload).await {
                    Ok(true) => {
                        self.committed.push_str(&payload);
                        self.needs_space = true;
                    }
                    Ok(false) => {
                        self.pending.push_str(&payload);
                        self.live_lost(Status::FocusLost, "commit rejected").await?;
                    }
                    Err(error) => {
                        self.pending.push_str(&payload);
                        let status = error.status();
                        self.live_lost(status, &error.to_string()).await?;
                    }
                }
                Ok(())
            }
            State::Deferred | State::LiveUnavailable => {
                self.pending.push_str(&payload);
                self.needs_space = true;
                Ok(())
            }
            State::Idle => Ok(()),
        }
    }

    pub async fn stop(&mut self) -> Result<StopOutcome, InjectError> {
        let outcome = match self.state {
            State::Live => {
                self.clear_preedit().await;
                StopOutcome::Committed
            }
            State::Deferred => {
                if self.pending.is_empty() {
                    StopOutcome::Nothing
                } else if !self.same_window().await {
                    self.paste
                        .copy(&self.pending)
                        .await
                        .map_err(|error| InjectError::Clipboard(error.to_string()))?;
                    self.notifier
                        .notify("Focus changed (focus_lost); transcript copied instead of pasted");
                    StopOutcome::Copied
                } else {
                    self.paste
                        .paste(&self.pending)
                        .await
                        .map_err(|error| InjectError::Paste(error.to_string()))?;
                    StopOutcome::Pasted
                }
            }
            State::LiveUnavailable => {
                if self.pending.is_empty() {
                    StopOutcome::Nothing
                } else if self.remainder_copied {
                    StopOutcome::Copied
                } else {
                    self.copy_remainder().await?;
                    StopOutcome::Copied
                }
            }
            State::Idle => StopOutcome::Nothing,
        };
        self.reset();
        Ok(outcome)
    }

    pub async fn cancel(&mut self) {
        if self.state == State::Live {
            self.clear_preedit().await;
        }
        self.reset();
    }

    /// Stop after a hard failure: clear the preedit and copy any committed
    /// remainder, but do not paste and do not notify (the error notification
    /// is the one the user sees).
    pub async fn abort(&mut self) -> Result<(), InjectError> {
        if self.state == State::Live {
            self.clear_preedit().await;
        }
        if !self.pending.is_empty() && !self.remainder_copied {
            self.paste
                .copy(&self.pending)
                .await
                .map_err(|error| InjectError::Clipboard(error.to_string()))?;
            self.remainder_copied = true;
        }
        self.reset();
        Ok(())
    }

    async fn live_lost(&mut self, status: Status, detail: &str) -> Result<(), InjectError> {
        if self.state != State::Live {
            return Ok(());
        }
        self.clear_preedit().await;
        self.state = State::LiveUnavailable;
        if self.pending.is_empty() {
            self.notifier.notify(&format!(
                "Live typing stopped ({}): {detail}",
                status.as_str()
            ));
            return Ok(());
        }
        self.copy_remainder().await?;
        self.notifier.notify(&format!(
            "Live typing stopped ({}): {detail}; remaining text copied",
            status.as_str()
        ));
        Ok(())
    }

    async fn copy_remainder(&mut self) -> Result<(), InjectError> {
        if self.remainder_copied {
            return Ok(());
        }
        self.paste
            .copy(&self.pending)
            .await
            .map_err(|error| InjectError::Clipboard(error.to_string()))?;
        self.remainder_copied = true;
        Ok(())
    }

    async fn clear_preedit(&mut self) {
        if self.preedit_cleared {
            return;
        }
        let _ = self.client.set_preedit("").await;
        self.preedit_cleared = true;
    }

    async fn same_window(&self) -> bool {
        match self.window.active().await {
            Ok(window) => self
                .start_window
                .as_deref()
                .is_some_and(|start| start == window.address),
            Err(_) => false,
        }
    }

    fn payload(&mut self, text: &str) -> String {
        if self.needs_space {
            format!(" {text}")
        } else {
            text.to_string()
        }
    }

    fn reset(&mut self) {
        self.state = State::Idle;
        self.start_window = None;
        self.committed.clear();
        self.pending.clear();
        self.needs_space = false;
        self.remainder_copied = false;
        self.preedit_cleared = false;
    }
}

pub struct OmarchyPaste {
    pub clipboard: ClipboardMode,
    pub settle: Duration,
    bin_dir: Option<PathBuf>,
}

pub struct HyprctlWindow;

impl WindowProbe for HyprctlWindow {
    async fn active(&self) -> Result<Window, InjectError> {
        let output = tokio::process::Command::new("hyprctl")
            .args(["-j", "activewindow"])
            .output()
            .await
            .map_err(|_| InjectError::NoWindow)?;
        if !output.status.success() {
            return Err(InjectError::NoWindow);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|_| InjectError::NoWindow)?;
        let address = value
            .get("address")
            .and_then(serde_json::Value::as_str)
            .filter(|address| !address.is_empty())
            .ok_or(InjectError::NoWindow)?;
        Ok(Window {
            address: address.to_string(),
        })
    }
}

impl OmarchyPaste {
    pub fn new(config: &Config) -> Self {
        Self {
            clipboard: config.clipboard,
            settle: Duration::from_millis(config.paste_settle_ms),
            bin_dir: None,
        }
    }

    /// Put test doubles in front of `PATH`. Production never calls this.
    pub fn with_bin_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.bin_dir = Some(dir.into());
        self
    }

    fn command(&self, program: &str) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(program);
        if let Some(dir) = &self.bin_dir {
            let mut paths = vec![dir.clone()];
            if let Some(current) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&current));
            }
            if let Ok(path) = std::env::join_paths(paths) {
                command.env("PATH", path);
            }
        }
        command
    }

    fn on_path(&self, program: &str) -> bool {
        if let Some(dir) = &self.bin_dir {
            // The test directory is the whole world for lookup, so a missing
            // double cannot silently fall back to the real executable.
            return is_executable(&dir.join(program));
        }
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| is_executable(&dir.join(program)))
        })
    }

    async fn run(
        &self,
        program: &str,
        args: &[&str],
        input: Option<&str>,
    ) -> Result<(), InjectError> {
        use tokio::io::AsyncWriteExt;

        let mut command = self.command(program);
        command.args(args);
        let mut child = if input.is_some() {
            command
                .stdin(std::process::Stdio::piped())
                .spawn()
                .map_err(|error| InjectError::Paste(error.to_string()))?
        } else {
            command
                .spawn()
                .map_err(|error| InjectError::Paste(error.to_string()))?
        };
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin
                .write_all(input.as_bytes())
                .await
                .map_err(|error| InjectError::Paste(error.to_string()))?;
        }
        let status = child
            .wait()
            .await
            .map_err(|error| InjectError::Paste(error.to_string()))?;
        if !status.success() {
            return Err(InjectError::Paste(format!("{program} exited {status}")));
        }
        Ok(())
    }

    /// Read the previous clipboard, text only. Images and other types are left
    /// alone: restoring them would need a temporary file and is out of scope.
    async fn saved_clipboard(&self) -> Option<String> {
        if self.clipboard != ClipboardMode::Restore {
            return None;
        }
        for mime in ["text/plain;charset=utf-8", "text/plain", "text"] {
            let output = match self
                .command("wl-paste")
                .args(["--no-newline", "--type", mime])
                .output()
                .await
            {
                Ok(output) if output.status.success() => output,
                _ => continue,
            };
            if output.stdout.is_empty() {
                continue;
            }
            return Some(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        None
    }

    async fn deliver(&self, text: &str) -> Result<(), InjectError> {
        // The helper is the normal path; go direct when it is missing, when
        // the argv would be too long, or when the text looks like a flag.
        if text.len() > 32 * 1024
            || text.starts_with('-')
            || !self.on_path("omarchy-clipboard-paste-text")
        {
            self.run("wl-copy", &[], Some(text)).await?;
            tokio::time::sleep(self.settle).await;
            self.run("hyprctl", &["dispatch", "o.universal_paste"], None)
                .await?;
        } else {
            self.run("omarchy-clipboard-paste-text", &["--universal", text], None)
                .await?;
        }
        Ok(())
    }
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

impl PasteSink for OmarchyPaste {
    async fn paste(&self, text: &str) -> Result<(), InjectError> {
        let previous = self.saved_clipboard().await;
        let result = self.deliver(text).await;
        if result.is_ok() {
            // The target app reads the clipboard right after the paste key;
            // give it the same settle time before putting the old text back.
            tokio::time::sleep(self.settle).await;
        }
        if let Some(previous) = previous {
            // Best effort: a vanished clipboard must not fail the dictation.
            let _ = self.run("wl-copy", &[], Some(&previous)).await;
        }
        result
    }

    async fn copy(&self, text: &str) -> Result<(), InjectError> {
        self.run("wl-copy", &[], Some(text)).await?;
        tokio::time::sleep(self.settle).await;
        Ok(())
    }
}

/// A test-only window probe used by the router tests.
pub struct ScriptedWindow {
    addresses: Mutex<VecDeque<String>>,
}

impl ScriptedWindow {
    pub fn new(addresses: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            addresses: Mutex::new(addresses.into_iter().map(Into::into).collect()),
        }
    }
}

impl WindowProbe for ScriptedWindow {
    async fn active(&self) -> Result<Window, InjectError> {
        let mut addresses = self.addresses.lock().unwrap();
        let address = if addresses.len() > 1 {
            addresses.pop_front().unwrap()
        } else {
            addresses.front().cloned().unwrap_or_default()
        };
        if address.is_empty() {
            return Err(InjectError::NoWindow);
        }
        Ok(Window { address })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct FakeCommit {
        probe: bool,
        probe_error: Option<CommitError>,
        fail_preedit: bool,
        fail_commit: bool,
        calls: Mutex<Vec<String>>,
    }

    impl FakeCommit {
        fn new(probe: bool) -> Self {
            Self {
                probe,
                probe_error: None,
                fail_preedit: false,
                fail_commit: false,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn with_probe_error(error: CommitError) -> Self {
            Self {
                probe: false,
                probe_error: Some(error),
                fail_preedit: false,
                fail_commit: false,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl CommitClient for FakeCommit {
        async fn probe(&self) -> Result<bool, CommitError> {
            if let Some(error) = &self.probe_error {
                return Err(error.clone());
            }
            Ok(self.probe)
        }

        async fn set_preedit(&self, text: &str) -> Result<bool, CommitError> {
            self.calls.lock().unwrap().push(format!("preedit:{text}"));
            if self.fail_preedit {
                return Err(CommitError::FocusLost);
            }
            Ok(true)
        }

        async fn commit(&self, text: &str) -> Result<bool, CommitError> {
            self.calls.lock().unwrap().push(format!("commit:{text}"));
            if self.fail_commit {
                return Err(CommitError::FocusLost);
            }
            Ok(true)
        }
    }

    #[derive(Default)]
    struct FakePaste {
        pasted: Mutex<Vec<String>>,
        copied: Mutex<Vec<String>>,
    }

    impl PasteSink for FakePaste {
        async fn paste(&self, text: &str) -> Result<(), InjectError> {
            self.pasted.lock().unwrap().push(text.to_string());
            Ok(())
        }

        async fn copy(&self, text: &str) -> Result<(), InjectError> {
            self.copied.lock().unwrap().push(text.to_string());
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeNotify {
        messages: Mutex<Vec<String>>,
    }

    impl Notifier for FakeNotify {
        fn notify(&self, message: &str) {
            self.messages.lock().unwrap().push(message.to_string());
        }
    }

    fn settings(mode: InjectMode) -> Settings {
        Settings {
            mode,
            live_preedit: true,
            hold_live: true,
        }
    }

    #[tokio::test]
    async fn auto_live_commits_with_spacing_and_never_pastes() {
        let client = Arc::new(FakeCommit::new(true));
        let paste = Arc::new(FakePaste::default());
        let notify = Arc::new(FakeNotify::default());
        let mut router = Router::new(
            client.clone(),
            ScriptedWindow::new(["win-1"]),
            paste.clone(),
            notify,
            settings(InjectMode::Auto),
        );

        assert_eq!(
            router.start(DictationVerb::Toggle).await.unwrap(),
            StartOutcome::Live
        );
        router.partial("hel").await.unwrap();
        router.commit("hello").await.unwrap();
        router.commit("world").await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Committed);

        let calls = client.calls.lock().unwrap();
        assert_eq!(
            *calls,
            vec![
                "preedit:hel".to_string(),
                "commit:hello".to_string(),
                "commit: world".to_string(),
                "preedit:".to_string(),
            ]
        );
        assert!(paste.pasted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn auto_without_focus_pastes_once_at_stop() {
        let client = Arc::new(FakeCommit::new(false));
        let paste = Arc::new(FakePaste::default());
        let mut router = Router::new(
            client,
            ScriptedWindow::new(["win-1"]),
            paste.clone(),
            FakeNotify::default(),
            settings(InjectMode::Auto),
        );

        assert_eq!(
            router.start(DictationVerb::Toggle).await.unwrap(),
            StartOutcome::Deferred
        );
        router.commit("hello").await.unwrap();
        router.commit("world").await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Pasted);
        assert_eq!(*paste.pasted.lock().unwrap(), vec!["hello world"]);
    }

    #[tokio::test]
    async fn live_without_focus_copies_and_never_pastes() {
        let client = Arc::new(FakeCommit::new(false));
        let paste = Arc::new(FakePaste::default());
        let mut router = Router::new(
            client,
            ScriptedWindow::new(["win-1"]),
            paste.clone(),
            FakeNotify::default(),
            settings(InjectMode::Live),
        );

        assert!(matches!(
            router.start(DictationVerb::Toggle).await.unwrap(),
            StartOutcome::LiveUnavailable { .. }
        ));
        router.commit("hello").await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Copied);
        assert_eq!(*paste.copied.lock().unwrap(), vec!["hello"]);
        assert!(paste.pasted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn focus_change_mid_live_clears_and_copies_the_remainder() {
        let client = Arc::new(FakeCommit::new(true));
        let paste = Arc::new(FakePaste::default());
        let notify = Arc::new(FakeNotify::default());
        let mut router = Router::new(
            client.clone(),
            ScriptedWindow::new(["win-1", "win-1", "win-2"]),
            paste.clone(),
            notify.clone(),
            settings(InjectMode::Auto),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        router.commit("committed").await.unwrap();
        router.commit("remainder").await.unwrap();

        assert!(paste.pasted.lock().unwrap().is_empty());
        assert_eq!(*paste.copied.lock().unwrap(), vec![" remainder"]);
        assert!(notify.messages.lock().unwrap()[0].contains("focus changed"));
        assert!(
            client
                .calls
                .lock()
                .unwrap()
                .contains(&"preedit:".to_string())
        );
    }

    #[tokio::test]
    async fn deferred_focus_change_copies_instead_of_pasting() {
        let paste = Arc::new(FakePaste::default());
        let mut router = Router::new(
            FakeCommit::new(false),
            ScriptedWindow::new(["win-1", "win-2"]),
            paste.clone(),
            FakeNotify::default(),
            settings(InjectMode::Deferred),
        );

        router.start(DictationVerb::Start).await.unwrap();
        router.commit("hello").await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Copied);
        assert_eq!(*paste.copied.lock().unwrap(), vec!["hello"]);
        assert!(paste.pasted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn live_with_a_missing_addon_names_the_status() {
        let mut router = Router::new(
            FakeCommit::with_probe_error(CommitError::AddonMissing("no /scribe".into())),
            ScriptedWindow::new(["win-1"]),
            FakePaste::default(),
            FakeNotify::default(),
            settings(InjectMode::Live),
        );

        match router.start(DictationVerb::Toggle).await.unwrap() {
            StartOutcome::LiveUnavailable { status, detail } => {
                assert_eq!(status, Status::AddonMissing);
                assert!(detail.contains("no /scribe"));
            }
            other => panic!("expected LiveUnavailable, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn auto_with_a_missing_addon_defers_instead_of_failing() {
        let mut router = Router::new(
            FakeCommit::with_probe_error(CommitError::FcitxDown("no bus".into())),
            ScriptedWindow::new(["win-1"]),
            FakePaste::default(),
            FakeNotify::default(),
            settings(InjectMode::Auto),
        );

        assert_eq!(
            router.start(DictationVerb::Toggle).await.unwrap(),
            StartOutcome::Deferred
        );
    }

    #[tokio::test]
    async fn live_unavailable_with_no_text_does_not_touch_the_clipboard() {
        let paste = Arc::new(FakePaste::default());
        let mut router = Router::new(
            FakeCommit::new(false),
            ScriptedWindow::new(["win-1"]),
            paste.clone(),
            FakeNotify::default(),
            settings(InjectMode::Live),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Nothing);
        assert!(paste.copied.lock().unwrap().is_empty());
        assert!(paste.pasted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn focus_loss_notification_never_contains_the_transcript() {
        let notify = Arc::new(FakeNotify::default());
        let mut router = Router::new(
            FakeCommit::new(true),
            ScriptedWindow::new(["win-1", "win-2"]),
            FakePaste::default(),
            notify.clone(),
            settings(InjectMode::Live),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        router.partial("gizli").await.unwrap();
        router.commit("gizli metin").await.unwrap();

        let messages = notify.messages.lock().unwrap();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("focus_lost"));
        assert!(!messages[0].contains("gizli"));
    }

    #[tokio::test]
    async fn stop_after_a_lost_live_session_does_not_copy_twice() {
        let paste = Arc::new(FakePaste::default());
        let mut router = Router::new(
            FakeCommit::new(true),
            ScriptedWindow::new(["win-1", "win-1", "win-2"]),
            paste.clone(),
            FakeNotify::default(),
            settings(InjectMode::Live),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        router.commit("first").await.unwrap();
        router.commit("second").await.unwrap();
        assert_eq!(router.stop().await.unwrap(), StopOutcome::Copied);

        assert_eq!(*paste.copied.lock().unwrap(), vec![" second"]);
        assert!(paste.pasted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancel_clears_the_preedit_without_committing() {
        let client = Arc::new(FakeCommit::new(true));
        let mut router = Router::new(
            client.clone(),
            ScriptedWindow::new(["win-1"]),
            FakePaste::default(),
            FakeNotify::default(),
            settings(InjectMode::Live),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        router.partial("yarım").await.unwrap();
        router.cancel().await;

        let calls = client.calls.lock().unwrap();
        assert_eq!(calls.last().unwrap(), "preedit:");
        assert!(!calls.iter().any(|call| call.starts_with("commit:")));
    }

    #[tokio::test]
    async fn abort_copies_the_remainder_without_pasting_or_notifying() {
        let paste = Arc::new(FakePaste::default());
        let notify = Arc::new(FakeNotify::default());
        let mut router = Router::new(
            FakeCommit::new(false),
            ScriptedWindow::new(["win-1"]),
            paste.clone(),
            notify.clone(),
            settings(InjectMode::Deferred),
        );

        router.start(DictationVerb::Toggle).await.unwrap();
        router.commit("hello").await.unwrap();
        router.abort().await.unwrap();

        assert_eq!(*paste.copied.lock().unwrap(), vec!["hello"]);
        assert!(paste.pasted.lock().unwrap().is_empty());
        assert!(notify.messages.lock().unwrap().is_empty());
    }
}

#[cfg(all(test, unix))]
mod paste_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use tempfile::TempDir;

    fn script(dir: &Path, name: &str, body: &str) {
        let path = dir.join(name);
        let log = dir.join("calls.log");
        let quoted = format!("{:?}", log.to_str().unwrap());
        let body = body.replace("$LOG", &quoted);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn calls(dir: &Path) -> Vec<String> {
        fs::read_to_string(dir.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn install_scripts(dir: &Path) {
        script(
            dir,
            "wl-paste",
            r#"printf 'wl-paste %s\n' "$*" >> $LOG
printf 'old text'"#,
        );
        script(
            dir,
            "wl-copy",
            r#"printf 'wl-copy\n' >> $LOG
cat > "$0.stdin""#,
        );
        script(
            dir,
            "omarchy-clipboard-paste-text",
            r#"printf 'helper %s\n' "$*" >> $LOG"#,
        );
        script(dir, "hyprctl", r#"printf 'hyprctl %s\n' "$*" >> $LOG"#);
    }

    fn paste_with(clipboard: ClipboardMode, dir: &Path) -> OmarchyPaste {
        let config = Config {
            clipboard,
            paste_settle_ms: 1,
            ..Config::default()
        };
        OmarchyPaste::new(&config).with_bin_dir(dir)
    }

    #[tokio::test]
    async fn restore_puts_the_previous_text_back_after_a_paste() {
        let dir = TempDir::new().unwrap();
        install_scripts(dir.path());

        paste_with(ClipboardMode::Restore, dir.path())
            .paste("hello")
            .await
            .unwrap();

        assert_eq!(
            calls(dir.path()),
            vec![
                "wl-paste --no-newline --type text/plain;charset=utf-8".to_string(),
                "helper --universal hello".to_string(),
                "wl-copy".to_string(),
            ]
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("wl-copy.stdin")).unwrap(),
            "old text"
        );
    }

    #[tokio::test]
    async fn keep_leaves_the_clipboard_alone() {
        let dir = TempDir::new().unwrap();
        install_scripts(dir.path());

        paste_with(ClipboardMode::Keep, dir.path())
            .paste("hello")
            .await
            .unwrap();

        assert_eq!(
            calls(dir.path()),
            vec!["helper --universal hello".to_string()]
        );
    }

    #[tokio::test]
    async fn direct_paste_restores_the_previous_text_too() {
        let dir = TempDir::new().unwrap();
        install_scripts(dir.path());

        paste_with(ClipboardMode::Restore, dir.path())
            .paste("-starts with a dash")
            .await
            .unwrap();

        assert_eq!(
            calls(dir.path()),
            vec![
                "wl-paste --no-newline --type text/plain;charset=utf-8".to_string(),
                "wl-copy".to_string(),
                "hyprctl dispatch o.universal_paste".to_string(),
                "wl-copy".to_string(),
            ]
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("wl-copy.stdin")).unwrap(),
            "old text"
        );
    }

    #[tokio::test]
    async fn a_missing_helper_falls_back_to_the_direct_paste() {
        let dir = TempDir::new().unwrap();
        script(
            dir.path(),
            "wl-copy",
            r#"printf 'wl-copy\n' >> $LOG
cat > "$0.stdin""#,
        );
        script(
            dir.path(),
            "hyprctl",
            r#"printf 'hyprctl %s\n' "$*" >> $LOG"#,
        );

        paste_with(ClipboardMode::Keep, dir.path())
            .paste("hello")
            .await
            .unwrap();

        assert_eq!(
            calls(dir.path()),
            vec![
                "wl-copy".to_string(),
                "hyprctl dispatch o.universal_paste".to_string(),
            ]
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("wl-copy.stdin")).unwrap(),
            "hello"
        );
    }
}
