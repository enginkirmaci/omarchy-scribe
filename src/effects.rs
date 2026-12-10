//! Cards, tones and notifications for a dictation.
//!
//! Everything the user sees or hears during a dictation lives here. The
//! session controller drives one [`Effects`] value:
//!
//! * [`Effects::listening`] shows the persistent `Listening…` card, plays the
//!   start cue and starts the recording phase. When the Scribe shell plugin is
//!   installed and answers its ping, the card is the animated HUD in
//!   `share/panel/hud/Hud.qml`; otherwise it is Omarchy's stock OSD.
//! * [`Effects::partial`] shows the last 40 characters of the live hypothesis,
//!   throttled to four updates per second. It is ignored unless a session is
//!   recording.
//! * [`Effects::level`] folds each 100 ms capture chunk into the HUD's
//!   recent-peak meter and pushes the voice level, at most once per
//!   [`crate::hud::LEVEL_INTERVAL`]. Without the HUD it does nothing.
//! * [`Effects::transcribing`] replaces the card with `Transcribing…` and
//!   plays the stop cue.
//! * [`Effects::done`], [`Effects::no_speech`] and [`Effects::error`] show the
//!   short final cards (800 ms, 1,200 ms and 1,600 ms); `error` also plays
//!   the error cue and sends one notification with a `Retry` action that runs
//!   `scribe retry-last`.
//! * [`Effects::heartbeat`] re-sends the current in-progress card every two
//!   seconds. `omarchy osd -d 0` keeps a stock card open until another OSD
//!   replaces it, and a volume or brightness OSD would otherwise hide the
//!   dictation card for good. The HUD is a shell panel, so the heartbeat also
//!   re-summons it: a shell restart or a lost open recovers within two
//!   seconds.
//!
//! All shell helpers are optional. A missing `omarchy`, `pw-play`,
//! `omarchy-shell` or `omarchy-notification-send` is announced once per
//! process (see [`Effects::take_warnings`]) and then skipped; no method returns
//! an error or panics, so a session without a desktop never breaks dictation.
//!
//! Commands are only ever spawned, never awaited, except the one HUD health
//! probe at the start of a recording: cards and playback must not add latency
//! to the session. A background task reaps each child so the daemon does not
//! accumulate zombies. [`Effects::with_bin_dir`] and [`Effects::with_clock`]
//! are the test seams; production uses `PATH` and the monotonic system clock.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::history::{self, Entry, History};
use crate::hud::{self, HudPayload, LevelMeter};
use crate::panel::{PANEL_TARGET, PanelState};
use crate::paths::Paths;
use crate::session::Snapshot;
use crate::tones::{Cue, ToneBank};

/// Minimum spacing between two partial cards: four updates per second.
pub const PARTIAL_INTERVAL: Duration = Duration::from_millis(250);
/// How often the current in-progress card is re-sent.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
/// Tolerance so a caller's 2 s timer is not missed by the microseconds between
/// its own deadline and the moment this module recorded the card.
const HEARTBEAT_GRACE: Duration = Duration::from_millis(50);
/// Number of characters kept from the end of a partial hypothesis.
pub const PARTIAL_TAIL_CHARS: usize = 40;

/// The final card durations, as accepted by `omarchy osd -d`.
const DONE_MS: u32 = 800;
const NO_SPEECH_MS: u32 = 1_200;
const ERROR_MS: u32 = 1_600;
/// `-d 0` keeps an in-progress card open until the next OSD replaces it.
const HOLD_MS: u32 = 0;

const OSD_ICON: &str = "microphone";
const LISTENING_MESSAGE: &str = "Listening…";
const TRANSCRIBING_MESSAGE: &str = "Transcribing…";
const DONE_MESSAGE: &str = "Done";
const NO_SPEECH_MESSAGE: &str = "No speech";
const ERROR_MESSAGE: &str = "Error";

const NOTIFICATION_APP: &str = "Scribe";
const NOTIFICATION_GLYPH: &str = "\u{f036c}"; // nf-md-microphone
const NOTIFICATION_HEADLINE: &str = "Dictation failed";
const NOTIFICATION_MAX_CHARS: usize = 300;
/// `omarchy-notification-send --action <label> <program> [words...]` runs
/// `scribe retry-last`, which recovers the newest failed take (T16).
const NOTIFICATION_ACTION_LABEL: &str = "Retry";
const RETRY_PROGRAM: &str = "scribe";
const RETRY_ARGUMENT: &str = "retry-last";

// One announcement per helper and process. A daemon that starts before Omarchy
// finishes logging in must not repeat the same warning on every card.
static OMARCHY_WARNED: AtomicBool = AtomicBool::new(false);
static PW_PLAY_WARNED: AtomicBool = AtomicBool::new(false);
static NOTIFICATION_WARNED: AtomicBool = AtomicBool::new(false);
static TONES_WARNED: AtomicBool = AtomicBool::new(false);
static SHELL_WARNED: AtomicBool = AtomicBool::new(false);
static HISTORY_WARNED: AtomicBool = AtomicBool::new(false);

/// Monotonic clock used for the OSD throttle and heartbeat.
///
/// Production uses [`SystemClock`]; tests replace it to advance time without
/// sleeping. A card update reads it once when it records or checks a deadline.
pub trait Clock: Send + Sync {
    /// The current monotonic time.
    fn now(&self) -> Instant;
}

/// The system's monotonic clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Announce a history problem once per process: a missing or corrupt file is
/// not worth a line per dictation.
fn warn_history(message: &str) {
    if !HISTORY_WARNED.swap(true, Ordering::Relaxed) {
        eprintln!("scribe: {message}");
    }
}

/// True when a card last sent at `last_sent` is due for its 2 s heartbeat.
///
/// This is a pure decision function: tests can pass a synthetic `now` instead
/// of waiting. A 50 ms tolerance keeps a caller that schedules its tick at
/// exactly 2 s from missing the deadline because it started its timer a few
/// microseconds before the card was recorded. `now` before `last_sent` never
/// counts as due.
pub fn heartbeat_due(last_sent: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_sent) + HEARTBEAT_GRACE >= HEARTBEAT_INTERVAL
}

/// True when a partial card may be shown.
///
/// `None` means no partial has been shown yet, so the first one always goes
/// through. Afterwards updates are limited to one per [`PARTIAL_INTERVAL`],
/// which is the 4/s throttle from the plan.
pub fn partial_due(last_sent: Option<Instant>, now: Instant) -> bool {
    match last_sent {
        None => true,
        Some(last_sent) => now.saturating_duration_since(last_sent) >= PARTIAL_INTERVAL,
    }
}

/// The last [`PARTIAL_TAIL_CHARS`] characters of `text`, with a leading
/// ellipsis: `"…the tail"`.
///
/// Characters, not bytes, so a UTF-8 letter is never cut in half.
pub fn partial_tail(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(PARTIAL_TAIL_CHARS).collect();
    chars.reverse();
    format!("…{}", chars.into_iter().collect::<String>())
}

/// The card currently on screen, if it is still an in-progress one.
#[derive(Debug, Clone)]
struct ActiveCard {
    phase: &'static str,
    message: String,
    sent_at: Instant,
}

#[derive(Debug, Default)]
struct CardState {
    active: Option<ActiveCard>,
    last_partial: Option<Instant>,
    /// Partials belong to the recording phase; late partial events that arrive
    /// after [`Effects::transcribing`] must not resurrect the card.
    recording: bool,
}

/// Cards (the HUD or the stock OSD), tones and notifications for one daemon.
///
/// Construct once from the loaded [`Config`] and [`Paths`] and share it with
/// the session controller. Every method is cheap: it either updates local
/// state and returns, or spawns a helper and returns without waiting for it.
pub struct Effects {
    osd: bool,
    /// The animated HUD is installed and the shell mounts it.
    hud: bool,
    /// `Some(true)` once the shell has answered the HUD's ping; `None` until
    /// then, so a shell start after the daemon can still enable it.
    hud_live: Mutex<Option<bool>>,
    /// Whether this recording shows the HUD rather than the stock OSD.
    session_hud: Mutex<bool>,
    meter: Mutex<LevelMeter>,
    last_level: Mutex<Option<Instant>>,
    tones: bool,
    bin_dir: Option<PathBuf>,
    tone_bank: ToneBank,
    clock: Arc<dyn Clock>,
    state: Mutex<CardState>,
    panel_manifest: PathBuf,
    last_panel: Mutex<Option<String>>,
    history: Option<HistorySink>,
    warnings: Mutex<Vec<String>>,
}

/// Where a finished dictation is recorded, and with which retention.
///
/// Built once from [`Config`] and [`Paths`]; `None` when `history = false`.
#[derive(Debug, Clone)]
struct HistorySink {
    path: PathBuf,
    retention_days: u64,
    retention_entries: usize,
    model: String,
    language: String,
}

impl Effects {
    /// Build the effects for a daemon. Nothing is generated or spawned here;
    /// the HUD check reads the plugin entry and the shell's disabled list, and
    /// tones are produced the first time one is played.
    pub fn new(config: &Config, paths: &Paths) -> Self {
        let history = config.history.then(|| HistorySink {
            path: paths.history_file(),
            retention_days: config.history_retention_days,
            retention_entries: config.history_retention_entries,
            model: config.model.clone(),
            language: config
                .resolved_language(paths)
                .unwrap_or_else(|| "auto".to_string()),
        });
        Self {
            osd: config.osd,
            hud: config.osd && hud::available(paths),
            hud_live: Mutex::new(None),
            session_hud: Mutex::new(false),
            meter: Mutex::new(LevelMeter::new()),
            last_level: Mutex::new(None),
            tones: config.tones,
            bin_dir: None,
            tone_bank: ToneBank::new(paths),
            clock: Arc::new(SystemClock),
            state: Mutex::new(CardState::default()),
            panel_manifest: paths
                .config_home
                .join("omarchy/plugins/scribe.panel/manifest.json"),
            last_panel: Mutex::new(None),
            history,
            warnings: Mutex::new(Vec::new()),
        }
    }

    /// Look for helpers in `dir` only. Production never calls this; tests use
    /// it so a missing double cannot silently fall back to the real program.
    pub fn with_bin_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.bin_dir = Some(dir.into());
        self
    }

    /// Replace the clock. Tests use this to exercise throttle and heartbeat
    /// decisions without sleeping.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Drain the warnings announced by this instance since the last call.
    ///
    /// A missing helper is announced once per process on stderr as well; the
    /// buffer lets `scribe doctor` (T17) and status expose the same fact
    /// without parsing logs.
    pub fn take_warnings(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.warnings))
    }

    /// Append a finished dictation to the history file.
    ///
    /// Disabled with `history = false`, and a session without text writes
    /// nothing. A read/write failure is announced once and never fails the
    /// dictation; the transcript was already delivered.
    pub async fn history(&self, text: &str, duration: Duration) {
        let Some(sink) = &self.history else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }

        let (mut history, warnings) = History::open(&sink.path);
        for warning in warnings {
            warn_history(&warning);
        }
        let entry = Entry::finished(
            &sink.model,
            &sink.language,
            text,
            duration,
            history::now_ms(),
        );
        let now = history::now_ms();
        if let Err(error) =
            history.append_with(entry, sink.retention_days, sink.retention_entries, now)
        {
            warn_history(&format!(
                "cannot write the dictation history {}: {error}",
                sink.path.display()
            ));
        }
    }

    /// Start of a recording: show the persistent listening card and play the
    /// start cue.
    pub async fn listening(&self) {
        let now = self.clock.now();
        let hud = self.hud_ready().await;
        *lock(&self.session_hud) = hud;
        if self.cards_enabled() {
            {
                let mut state = lock(&self.state);
                state.active = Some(ActiveCard {
                    phase: "listening",
                    message: LISTENING_MESSAGE.to_string(),
                    sent_at: now,
                });
                state.last_partial = None;
                state.recording = true;
            }
            lock(&self.meter).reset();
            *lock(&self.last_level) = None;
            self.card("listening", LISTENING_MESSAGE, HOLD_MS, true);
        }
        self.play(Cue::Start);
    }

    /// Show the tail of a live partial hypothesis.
    ///
    /// Empty text and partials outside a recording phase are ignored. When
    /// the previous partial was less than [`PARTIAL_INTERVAL`] ago the update
    /// is dropped entirely (the next one is shown instead).
    pub async fn partial(&self, text: &str) {
        if !self.cards_enabled() || text.is_empty() {
            return;
        }
        let now = self.clock.now();
        let message = partial_tail(text);
        {
            let mut state = lock(&self.state);
            if !state.recording || !partial_due(state.last_partial, now) {
                return;
            }
            state.last_partial = Some(now);
            state.active = Some(ActiveCard {
                phase: "recording",
                message: message.clone(),
                sent_at: now,
            });
        }
        // The HUD's next level update carries this line, so it is not sent
        // twice; the stock OSD has no other channel.
        if !*lock(&self.session_hud) {
            self.send_osd(&message, HOLD_MS);
        }
    }

    /// Recording stopped and the session is finalising: show the persistent
    /// transcribing card and play the stop cue.
    pub async fn transcribing(&self) {
        let now = self.clock.now();
        if self.cards_enabled() {
            {
                let mut state = lock(&self.state);
                state.active = Some(ActiveCard {
                    phase: "transcribing",
                    message: TRANSCRIBING_MESSAGE.to_string(),
                    sent_at: now,
                });
                state.last_partial = None;
                state.recording = false;
            }
            lock(&self.meter).reset();
            *lock(&self.last_level) = None;
            self.card("transcribing", TRANSCRIBING_MESSAGE, HOLD_MS, true);
        }
        self.play(Cue::Stop);
    }

    /// The transcript was delivered: show `Done` for 800 ms. No tone plays
    /// here; the stop cue already marked the end of the recording.
    pub async fn done(&self) {
        self.finish("done", DONE_MESSAGE, DONE_MS);
    }

    /// The session heard nothing usable: show `No speech` for 1,200 ms.
    pub async fn no_speech(&self) {
        self.finish("no_speech", NO_SPEECH_MESSAGE, NO_SPEECH_MS);
    }

    /// The session failed: show `Error` for 1,600 ms, play the error cue and
    /// send one notification whose body is `message`.
    ///
    /// The notification carries the Scribe app name, a microphone glyph and a
    /// `Retry` action that runs `scribe retry-last`, the recovery command for
    /// the WAV this failure kept. The helper syntax is
    /// `--action <label> <program> [words...]`, so the action is passed as
    /// separate argv words (never a shell string).
    /// There is no notifications switch, so this fires even when `osd` and
    /// `tones` are both off: a failed dictation is always worth reporting.
    pub async fn error(&self, message: &str) {
        self.finish("error", ERROR_MESSAGE, ERROR_MS);
        self.play(Cue::Error);
        self.notify_error(message);
    }

    /// Re-send the current in-progress card when the 2 s heartbeat is due.
    ///
    /// The session controller calls this from its tick. It does nothing when
    /// no recording or transcribing card is on screen, so a final `Done` card
    /// is never resurrected after its 800 ms.
    pub async fn heartbeat(&self) {
        if !self.cards_enabled() {
            return;
        }
        let now = self.clock.now();
        let (phase, message) = {
            let mut state = lock(&self.state);
            match &mut state.active {
                Some(card) if heartbeat_due(card.sent_at, now) => {
                    card.sent_at = now;
                    (card.phase, card.message.clone())
                }
                _ => return,
            }
        };
        self.card(phase, &message, HOLD_MS, true);
    }

    /// Fold one captured chunk into the HUD's voice meter.
    ///
    /// Called for every 100 ms chunk the session sends upstream. Without the
    /// HUD this is a no-op, so a session never pays for a card it does not
    /// show. The shell gets at most one update per
    /// [`hud::LEVEL_INTERVAL`]; the panel interpolates between them.
    pub async fn level(&self, chunk: &[i16]) {
        if !self.hud || !*lock(&self.session_hud) {
            return;
        }
        let now = self.clock.now();
        let level = lock(&self.meter).push(chunk, now);
        {
            let mut last = lock(&self.last_level);
            if (*last).is_some_and(|sent| now.saturating_duration_since(sent) < hud::LEVEL_INTERVAL)
            {
                return;
            }
            *last = Some(now);
        }
        let message = {
            let state = lock(&self.state);
            if !state.recording {
                return;
            }
            match &state.active {
                Some(card) => card.message.clone(),
                None => return,
            }
        };
        self.send_hud("recording", &message, level, HOLD_MS, false);
    }

    /// Push the panel document after a phase or transcript change.
    ///
    /// Only a daemon with the bar widget installed does any work: the manifest
    /// is the opt-in. The command is spawned without waiting, exactly like the
    /// OSD helpers, and a duplicate document is dropped so a `pump` tick that
    /// changed nothing does not wake the shell.
    pub async fn panel(&self, snapshot: &Snapshot) {
        if !self.panel_manifest.is_file() {
            return;
        }
        let Ok(document) = PanelState::from_snapshot(snapshot).to_json() else {
            return;
        };
        if lock(&self.last_panel).as_deref() == Some(document.as_str()) {
            return;
        }
        if !self.has_helper(Helper::Shell) {
            return;
        }
        let args = vec![
            "-q".to_string(),
            PANEL_TARGET.to_string(),
            "update".to_string(),
            document.clone(),
        ];
        self.spawn_checked(Helper::Shell, &args);
        *lock(&self.last_panel) = Some(document);
    }

    /// Clear any in-progress card and show a short final one.
    fn finish(&self, phase: &'static str, message: &str, duration_ms: u32) {
        {
            let mut state = lock(&self.state);
            state.active = None;
            state.last_partial = None;
            state.recording = false;
        }
        lock(&self.meter).reset();
        *lock(&self.last_level) = None;
        self.card(phase, message, duration_ms, false);
    }

    fn cards_enabled(&self) -> bool {
        self.osd || self.hud
    }

    /// Show one card on the surface that is available.
    ///
    /// `summon` also opens (or re-opens) the HUD panel; a plain `update` only
    /// works while it is already open. Phase changes summon so a shell restart
    /// or a lost open recovers; level and partial updates only update.
    fn card(&self, phase: &str, message: &str, duration_ms: u32, summon: bool) {
        if self.hud && *lock(&self.session_hud) {
            let level = lock(&self.meter).level();
            self.send_hud(phase, message, level, duration_ms, summon);
        } else {
            self.send_osd(message, duration_ms);
        }
    }

    fn send_hud(&self, phase: &str, message: &str, level: f32, duration_ms: u32, summon: bool) {
        if !self.has_helper(Helper::Shell) {
            return;
        }
        let Ok(document) = HudPayload::new(phase, message, level, duration_ms).to_json() else {
            return;
        };
        let args = if summon {
            vec![
                "-q".to_string(),
                "shell".to_string(),
                "summon".to_string(),
                PANEL_TARGET.to_string(),
                document,
            ]
        } else {
            vec![
                "-q".to_string(),
                hud::IPC_TARGET.to_string(),
                "update".to_string(),
                document,
            ]
        };
        self.spawn_checked(Helper::Shell, &args);
    }

    /// True once the shell has answered the HUD's ping.
    ///
    /// A successful answer is remembered for the process; a failure is
    /// re-checked on the next recording, so a shell that starts after the
    /// daemon (or a plugin re-enabled later) is picked up without a restart.
    async fn hud_ready(&self) -> bool {
        if !self.hud {
            return false;
        }
        if *lock(&self.hud_live) == Some(true) {
            return true;
        }
        let ready = self.probe_hud().await;
        *lock(&self.hud_live) = if ready { Some(true) } else { None };
        ready
    }

    /// Ask the running shell whether the HUD panel is mounted.
    ///
    /// A missing or disabled plugin, a shell that is still starting and a slow
    /// answer all mean the stock OSD shows this recording instead.
    async fn probe_hud(&self) -> bool {
        if !self.has_helper(Helper::Shell) {
            return false;
        }
        let mut command = self.command(Helper::Shell.program());
        command
            .arg(hud::IPC_TARGET)
            .arg("ping")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        match tokio::time::timeout(Duration::from_millis(400), command.output()).await {
            Ok(Ok(output)) => {
                output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "ok"
            }
            _ => false,
        }
    }

    fn send_osd(&self, message: &str, duration_ms: u32) {
        if !self.osd {
            return;
        }
        let args = vec![
            "osd".to_string(),
            "-i".to_string(),
            OSD_ICON.to_string(),
            "-m".to_string(),
            message.to_string(),
            "-d".to_string(),
            duration_ms.to_string(),
        ];
        self.spawn(Helper::Omarchy, &args);
    }

    fn notify_error(&self, message: &str) {
        let body = notification_body(message);
        let args = vec![
            "--app-name".to_string(),
            NOTIFICATION_APP.to_string(),
            "-g".to_string(),
            NOTIFICATION_GLYPH.to_string(),
            "-u".to_string(),
            "normal".to_string(),
            NOTIFICATION_HEADLINE.to_string(),
            body,
            // The actions come after the headline and description, as
            // `omarchy-notification-send` requires.
            "--action".to_string(),
            NOTIFICATION_ACTION_LABEL.to_string(),
            RETRY_PROGRAM.to_string(),
            RETRY_ARGUMENT.to_string(),
        ];
        self.spawn(Helper::Notification, &args);
    }

    fn play(&self, cue: Cue) {
        if !self.tones || !self.has_helper(Helper::PwPlay) {
            return;
        }
        let path = match self.tone_bank.ensure(cue) {
            Ok(path) => path,
            Err(error) => {
                self.announce(
                    &TONES_WARNED,
                    format!("cannot generate the {} cue: {error}", cue.file_name()),
                );
                return;
            }
        };
        self.spawn_checked(Helper::PwPlay, &[path.to_string_lossy().into_owned()]);
    }

    fn spawn(&self, helper: Helper, args: &[String]) {
        if self.has_helper(helper) {
            self.spawn_checked(helper, args);
        }
    }

    fn has_helper(&self, helper: Helper) -> bool {
        if self.on_path(helper.program()) {
            return true;
        }
        self.announce(helper.flag(), helper.missing_message());
        false
    }

    /// Spawn without waiting; a background task reaps the child. Stdio is
    /// closed so helpers can never pollute the daemon's terminal or block on
    /// a pipe nobody reads.
    fn spawn_checked(&self, helper: Helper, args: &[String]) {
        let mut command = self.command(helper.program());
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        match command.spawn() {
            Ok(mut child) => {
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
            }
            Err(error) => {
                self.announce(
                    helper.flag(),
                    format!("cannot run {}: {error}", helper.program()),
                );
            }
        }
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

    fn announce(&self, flag: &AtomicBool, message: String) {
        if flag.swap(true, Ordering::Relaxed) {
            return;
        }
        eprintln!("scribe: warning: {message}");
        lock(&self.warnings).push(message);
    }
}

#[derive(Debug, Clone, Copy)]
enum Helper {
    Omarchy,
    PwPlay,
    Notification,
    Shell,
}

impl Helper {
    fn program(self) -> &'static str {
        match self {
            Self::Omarchy => "omarchy",
            Self::PwPlay => "pw-play",
            Self::Notification => "omarchy-notification-send",
            Self::Shell => "omarchy-shell",
        }
    }

    fn flag(self) -> &'static AtomicBool {
        match self {
            Self::Omarchy => &OMARCHY_WARNED,
            Self::PwPlay => &PW_PLAY_WARNED,
            Self::Notification => &NOTIFICATION_WARNED,
            Self::Shell => &SHELL_WARNED,
        }
    }

    fn missing_message(self) -> String {
        match self {
            Self::Omarchy => "omarchy is not on PATH; no on-screen display".to_string(),
            Self::PwPlay => "pw-play is not on PATH; dictation tones are disabled".to_string(),
            Self::Notification => {
                "omarchy-notification-send is not on PATH; notifications are disabled".to_string()
            }
            Self::Shell => {
                "omarchy-shell is not on PATH; the bar widget and dictation HUD are disabled"
                    .to_string()
            }
        }
    }
}

fn notification_body(message: &str) -> String {
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return "The session ended with an error.".to_string();
    }
    if one_line.chars().count() <= NOTIFICATION_MAX_CHARS {
        return one_line;
    }
    let mut body: String = one_line.chars().take(NOTIFICATION_MAX_CHARS).collect();
    body.push('…');
    body
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_partial_tail_counts_characters_not_bytes() {
        assert_eq!(partial_tail("short"), "…short");
        let text = format!("{}{}", "a".repeat(30), "ışğüçö".repeat(4));
        let tail = partial_tail(&text);
        assert_eq!(tail.chars().count(), PARTIAL_TAIL_CHARS + 1);
        assert_eq!(tail.chars().nth(1).unwrap(), 'a');
        assert!(tail.ends_with("ışğüçö"));
    }

    #[test]
    fn effects_heartbeat_and_partial_decisions_are_pure() {
        let base = Instant::now();
        assert!(!heartbeat_due(base, base));
        assert!(!heartbeat_due(base, base + Duration::from_millis(1_900)));
        // At the deadline the session timer and the card timestamp differ by
        // microseconds; the grace still makes this tick due.
        assert!(heartbeat_due(
            base,
            base + HEARTBEAT_INTERVAL - Duration::from_micros(1)
        ));
        assert!(heartbeat_due(base, base + HEARTBEAT_INTERVAL));
        assert!(heartbeat_due(base, base + HEARTBEAT_INTERVAL * 2));

        assert!(partial_due(None, base));
        assert!(!partial_due(Some(base), base + Duration::from_millis(249)));
        assert!(partial_due(Some(base), base + Duration::from_millis(250)));
    }

    #[test]
    fn effects_notification_body_is_one_bounded_line() {
        assert_eq!(notification_body("a\n  b\tc"), "a b c");
        assert_eq!(
            notification_body(" \n "),
            "The session ended with an error."
        );
        let long = "x".repeat(NOTIFICATION_MAX_CHARS + 10);
        let body = notification_body(&long);
        assert_eq!(body.chars().count(), NOTIFICATION_MAX_CHARS + 1);
        assert!(body.ends_with('…'));
    }
}
