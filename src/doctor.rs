//! T17: `scribe doctor`.
//!
//! One read-only command that turns "dictation does nothing" into an
//! actionable list for users and support. Every check has a stable id (see
//! [`ids`]), an `ok`/`warn`/`fail` level, a one-line message and a hint.
//!
//! Nothing here edits a file, changes a service or records audio. The only
//! network call is the opt-in `--online` key probe: it opens a realtime
//! WebSocket, waits for `session_started` and closes without sending a chunk.
//! The API key value is never printed; checks name the source or the file, and
//! the finished report is scrubbed against the key before it is returned.
//!
//! The CLI wiring is deliberately small:
//!
//! ```ignore
//! let options = scribe::doctor::parse_args(args).unwrap_or_else(|_| ...);
//! let report = scribe::doctor::run(&Env::from_process(), &options);
//! print!("{}", report.render(options.json));
//! ExitCode::from(report.exit_code())
//! ```
//!
//! Every failure is a hard check: [`Report::exit_code`] is 1 when any check is
//! [`Level::Fail`]. Warnings never change the exit status.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;

use crate::config::{Config, InjectMode};
use crate::ipc::{self, Command, IpcError};
use crate::key::{self, KeySource, LoadedKey};
use crate::paths::{Env, Paths};
use crate::realtime::{RealtimeClient, RealtimeError, RealtimeSettings, ServerError, ServerEvent};

/// The `scribe doctor` command line, for `main.rs` to print.
pub const USAGE: &str = "\
Usage: scribe doctor [--json] [--online]

Explain why dictation is not working. Read-only: no file is edited and no
service is changed.

  --json     print the checks as a JSON array
  --online   verify the API key with a realtime session (uses the network;
             no audio is sent)";

/// Stable check ids. The CLI contract and tests use these names.
pub mod ids {
    pub const PATHS: &str = "paths";
    pub const RUNTIME: &str = "runtime";
    pub const CONFIG: &str = "config";
    pub const KEY_PRESENT: &str = "key_present";
    pub const KEY_PERMISSIONS: &str = "key_permissions";
    pub const KEY_ONLINE: &str = "key_online";
    pub const BIN_PW_RECORD: &str = "bin_pw_record";
    pub const BIN_PW_PLAY: &str = "bin_pw_play";
    pub const BIN_WL_COPY: &str = "bin_wl_copy";
    pub const BIN_OMARCHY_CLIPBOARD_PASTE_TEXT: &str = "bin_omarchy_clipboard_paste_text";
    pub const BIN_OMARCHY: &str = "bin_omarchy";
    pub const BIN_HYPRCTL: &str = "bin_hyprctl";
    pub const FCITX5_SERVICE: &str = "fcitx5_service";
    pub const ADDON_LOADED: &str = "addon_loaded";
    pub const ADDON_PROBE: &str = "addon_probe";
    pub const INJECT_LIVE_FALLBACK: &str = "inject_live_fallback";
    pub const DAEMON_SOCKET: &str = "daemon_socket";
    pub const DAEMON_SERVICE: &str = "daemon_service";
    pub const DAEMON_STATUS: &str = "daemon_status";
    pub const BACKEND: &str = "backend";
    pub const TOGGLE_BIND: &str = "toggle_bind";
    pub const ALT_SPACE_UNBOUND: &str = "alt_space_unbound";
    pub const HOLD_BIND: &str = "hold_bind";
    pub const ADAPTER_VERBS: &str = "adapter_verbs";
    pub const LANGUAGE: &str = "language";
    pub const SPOOL: &str = "spool";
    /// The dictation history file (T27).
    pub const HISTORY: &str = "history";
}

/// Above this the spool earns a warning: takes are kept until the user acts.
pub const SPOOL_WARN_BYTES: u64 = 50 * 1024 * 1024;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const ONLINE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_DETAIL: usize = 200;
const SOURCE_HYPRCTL: &str = "hyprctl -j binds";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }

    pub const fn is_fail(self) -> bool {
        matches!(self, Self::Fail)
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One diagnosis line. `hint` is always non-empty, even for `ok`; the human
/// renderer prints hints only for warnings and failures so the list stays
/// readable, while `--json` always carries every hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub level: Level,
    pub message: String,
    pub hint: String,
}

impl Check {
    pub fn new(
        id: &'static str,
        level: Level,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            id,
            level,
            message: message.into(),
            hint: hint.into(),
        }
    }

    pub fn ok(id: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(id, Level::Ok, message, hint)
    }

    pub fn warn(id: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(id, Level::Warn, message, hint)
    }

    pub fn fail(id: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(id, Level::Fail, message, hint)
    }

    pub fn is_fail(&self) -> bool {
        self.level.is_fail()
    }
}

/// The diagnosis. A failure is a hard check: it makes `scribe doctor` exit 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn new(checks: Vec<Check>) -> Self {
        Self { checks }
    }

    pub fn get(&self, id: &str) -> Option<&Check> {
        self.checks.iter().find(|check| check.id == id)
    }

    pub fn failed(&self) -> bool {
        self.checks.iter().any(Check::is_fail)
    }

    /// 0 when every check is `ok` or `warn`, 1 when any hard check failed.
    pub fn exit_code(&self) -> u8 {
        u8::from(self.failed())
    }

    /// `(ok, warn, fail)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut ok = 0;
        let mut warn = 0;
        let mut fail = 0;
        for check in &self.checks {
            match check.level {
                Level::Ok => ok += 1,
                Level::Warn => warn += 1,
                Level::Fail => fail += 1,
            }
        }
        (ok, warn, fail)
    }

    /// The JSON contract: an array of checks, each with `id`, `level`,
    /// `message` and `hint`. Ends with a newline for direct printing.
    pub fn to_json(&self) -> String {
        let mut output =
            serde_json::to_string_pretty(&self.checks).unwrap_or_else(|_| "[]".to_string());
        output.push('\n');
        output
    }

    /// JSON when asked, otherwise one line per check plus hints for problems.
    pub fn render(&self, json: bool) -> String {
        if json {
            return self.to_json();
        }
        let (ok, warn, fail) = self.counts();
        let mut lines = vec![format!(
            "scribe doctor: {fail} failure(s), {warn} warning(s), {ok} ok"
        )];
        for check in &self.checks {
            lines.push(format!(
                "{:<4}  {}: {}",
                check.level.as_str(),
                check.id,
                check.message
            ));
            if check.level != Level::Ok {
                lines.push(format!("      hint: {}", check.hint));
            }
        }
        let mut output = lines.join("\n");
        output.push('\n');
        output
    }

    /// Never let an API key reach a message or hint, even if a server echoes
    /// it back in an error body.
    fn redact(&mut self, secret: &str) {
        if secret.is_empty() {
            return;
        }
        for check in &mut self.checks {
            check.message = check.message.replace(secret, "<redacted>");
            check.hint = check.hint.replace(secret, "<redacted>");
        }
    }
}

/// `scribe doctor` options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub json: bool,
    pub online: bool,
    /// Test seam: point the realtime key probe at a local WebSocket server.
    /// The CLI never sets it.
    #[doc(hidden)]
    pub realtime_base: Option<String>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UsageError {
    #[error("unexpected argument `{0}`")]
    Unexpected(String),
}

/// Parse `scribe doctor` arguments. `--help` is handled by `main.rs`, which
/// prints [`USAGE`].
pub fn parse_args(args: Vec<String>) -> Result<Options, UsageError> {
    let mut options = Options::default();
    for arg in args {
        match arg.as_str() {
            "--json" => options.json = true,
            "--online" => options.online = true,
            other => return Err(UsageError::Unexpected(other.to_string())),
        }
    }
    Ok(options)
}

/// Run the checks on a current-thread runtime. This is what `main.rs` calls.
pub fn run(env: &Env, options: &Options) -> Report {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(check(env, options)),
        Err(error) => Report::new(vec![Check::fail(
            ids::RUNTIME,
            format!("cannot start the async runtime: {error}"),
            "this is a Scribe bug; report it with the output of `scribe --version`",
        )]),
    }
}

/// Run every check. Exposed for tests and for callers that already own a
/// runtime; the CLI should use [`run`].
pub async fn check(env: &Env, options: &Options) -> Report {
    let mut checks = Vec::new();
    let paths = match Paths::discover(env) {
        Ok(paths) => paths,
        Err(error) => {
            checks.push(Check::fail(
                ids::PATHS,
                format!("cannot resolve Scribe's directories: {error}"),
                "set HOME to your home directory and re-run `scribe doctor`",
            ));
            return Report::new(checks);
        }
    };

    let (config, config_warnings, config_error) = Config::load_or_default(&paths.config_file);
    checks.push(config_check(
        &paths,
        &config_warnings,
        config_error.as_deref(),
    ));

    let loaded = key::load(&paths, &config, env);
    checks.push(key_present_check(&paths, &config, &loaded));
    checks.push(key_permissions_check(&loaded));
    checks.push(key_online_check(options, &config, &paths, &loaded).await);

    let systemctl = find_on_path(env, "systemctl");
    let busctl = find_on_path(env, "busctl");
    let hyprctl = find_on_path(env, "hyprctl");

    checks.extend(binary_checks(env, config.inject));

    let fcitx = fcitx5_check(systemctl.as_deref(), config.inject).await;
    let addon = addon_check(busctl.as_deref(), config.inject).await;
    let fcitx_down = matches!(fcitx.state, ServiceState::Inactive);
    let addon_missing = matches!(addon.state, AddonState::Missing);
    checks.push(fcitx.check);
    checks.push(addon.check);
    checks.push(addon_probe_check(busctl.as_deref(), &addon.state, config.inject).await);

    if config.inject == InjectMode::Live && (fcitx_down || addon_missing) {
        checks.push(Check::warn(
            ids::INJECT_LIVE_FALLBACK,
            "inject = live but fcitx5 or the /scribe addon is unavailable; live commits will fail (auto would paste instead)",
            format!(
                "set `inject = \"auto\"` in {} to fall back to paste, or fix fcitx5/the addon above",
                paths.config_file.display()
            ),
        ));
    }

    let socket = ipc::socket_path(&paths);
    checks.push(daemon_socket_check(&socket));
    checks.push(daemon_service_check(systemctl.as_deref()).await);
    checks.push(daemon_status_check(&socket).await);

    checks.push(backend_check(&paths.config_home));

    let bindings = collect_bindings(hyprctl.as_deref(), &paths).await;
    checks.push(toggle_bind_check(&bindings));
    if let Some(check) = alt_space_check(&bindings) {
        checks.push(check);
    }
    checks.push(hold_check(&bindings, &config));
    checks.push(adapter_check(env));

    checks.push(language_check(&config, &paths));
    checks.push(spool_check(&paths));
    checks.push(history_check(&paths));

    let mut report = Report::new(checks);
    if let Some(key) = &loaded.key {
        report.redact(key.expose());
    }
    report
}

// ---------------------------------------------------------------------------
// Config, key and language
// ---------------------------------------------------------------------------

fn config_check(paths: &Paths, warnings: &[String], error: Option<&str>) -> Check {
    if let Some(error) = error {
        return Check::fail(
            ids::CONFIG,
            format!("config error: {}", clean(error, MAX_DETAIL)),
            format!(
                "fix {}; `scribe config check` prints the same parser error",
                paths.config_file.display()
            ),
        );
    }
    if !warnings.is_empty() {
        let joined = warnings
            .iter()
            .map(|warning| clean(warning, MAX_DETAIL))
            .collect::<Vec<_>>()
            .join("; ");
        let hint = if warnings.iter().any(|warning| warning.contains("0600")) {
            format!(
                "chmod 600 {} so it is not group/other readable",
                paths.config_file.display()
            )
        } else {
            "fix the values named above; Scribe clamps unsafe values to their limits".to_string()
        };
        return Check::warn(
            ids::CONFIG,
            format!("config parsed with warnings: {joined}"),
            hint,
        );
    }
    Check::ok(
        ids::CONFIG,
        format!("config parsed ({})", paths.config_file.display()),
        format!(
            "edit {} to change `inject`, `language` or `hold_live`",
            paths.config_file.display()
        ),
    )
}

fn key_present_check(paths: &Paths, config: &Config, loaded: &LoadedKey) -> Check {
    match (&loaded.key, loaded.source) {
        (Some(_), Some(source)) => Check::ok(
            ids::KEY_PRESENT,
            format!("API key present ({source})"),
            "the key value is never printed; rotate it in the ElevenLabs dashboard if it leaked",
        ),
        _ => Check::fail(
            ids::KEY_PRESENT,
            "no ElevenLabs API key found",
            format!(
                "write the key to {} with mode 600, set ELEVENLABS_API_KEY, or run the Scribe installer",
                key_hint_path(paths, config)
            ),
        ),
    }
}

fn key_permissions_check(loaded: &LoadedKey) -> Check {
    if loaded.source == Some(KeySource::Env) {
        return Check::ok(
            ids::KEY_PERMISSIONS,
            "the key comes from ELEVENLABS_API_KEY; there is no key file to check",
            "keep the variable out of shell history and out of this process's inherited environment when possible",
        );
    }
    if loaded.warnings.is_empty() {
        return if loaded.key.is_some() {
            Check::ok(
                ids::KEY_PERMISSIONS,
                "the key file is private (mode 0600 or better)",
                "no action needed",
            )
        } else {
            Check::ok(
                ids::KEY_PERMISSIONS,
                "no key file to check",
                "add a key to enable dictation",
            )
        };
    }

    let joined = loaded
        .warnings
        .iter()
        .map(|warning| clean(warning, MAX_DETAIL))
        .collect::<Vec<_>>()
        .join("; ");
    let hint = loaded
        .warnings
        .iter()
        .find(|warning| warning.contains("0600"))
        .and_then(|warning| warning.split(": ").next())
        .map(|path| format!("chmod 600 {path}"))
        .unwrap_or_else(|| "fix the file named above, then re-run `scribe doctor`".to_string());
    Check::warn(
        ids::KEY_PERMISSIONS,
        format!("key file permission problem: {joined}"),
        hint,
    )
}

fn key_hint_path(paths: &Paths, config: &Config) -> String {
    match &config.key_file {
        Some(path) if path.is_absolute() => path.display().to_string(),
        Some(path) => paths.config_dir.join(path).display().to_string(),
        None => paths.key_file.display().to_string(),
    }
}

async fn key_online_check(
    options: &Options,
    config: &Config,
    paths: &Paths,
    loaded: &LoadedKey,
) -> Check {
    if !options.online {
        return Check::ok(
            ids::KEY_ONLINE,
            "check skipped (offline)",
            "run `scribe doctor --online` to verify the key against ElevenLabs; no audio is sent",
        );
    }
    let Some(key) = &loaded.key else {
        return Check::ok(
            ids::KEY_ONLINE,
            "check skipped (no key)",
            "add a key first; an offline run cannot verify one",
        );
    };

    let settings = RealtimeSettings::from_config(config, paths);
    let attempt = async {
        let client = match &options.realtime_base {
            Some(base) => RealtimeClient::connect_with_base(base, &settings, key).await,
            None => RealtimeClient::connect(&settings, key).await,
        };
        let mut client = client.map_err(OnlineFailure::Realtime)?;
        loop {
            match client.next_event().await {
                Ok(Some(ServerEvent::SessionStarted { .. })) => {
                    client.close().await;
                    return Ok(());
                }
                Ok(Some(ServerEvent::Error(error))) => {
                    client.close().await;
                    return Err(OnlineFailure::Server(error));
                }
                Ok(Some(_)) => continue,
                Ok(None) => return Err(OnlineFailure::Closed),
                Err(error) => return Err(OnlineFailure::Realtime(error)),
            }
        }
    };

    match tokio::time::timeout(ONLINE_TIMEOUT, attempt).await {
        Err(_) => Check::fail(
            ids::KEY_ONLINE,
            format!(
                "ElevenLabs did not start a session within {} s",
                ONLINE_TIMEOUT.as_secs()
            ),
            "check the network, then retry `scribe doctor --online`",
        ),
        Ok(Ok(())) => Check::ok(
            ids::KEY_ONLINE,
            "the API key was accepted by ElevenLabs (session started, no audio sent)",
            "no action needed; the key works for realtime and batch",
        ),
        Ok(Err(failure)) => online_failure_check(&failure),
    }
}

enum OnlineFailure {
    Realtime(RealtimeError),
    Server(ServerError),
    Closed,
}

fn online_failure_check(failure: &OnlineFailure) -> Check {
    match failure {
        OnlineFailure::Realtime(RealtimeError::Handshake { status, message }) => {
            if *status == 401 || *status == 403 {
                Check::fail(
                    ids::KEY_ONLINE,
                    format!("ElevenLabs rejected the API key (HTTP {status})"),
                    "check the key in the ElevenLabs dashboard; `scribe config path` prints which file is used",
                )
            } else if *status == 404 || *status == 422 {
                Check::fail(
                    ids::KEY_ONLINE,
                    format!(
                        "ElevenLabs refused the realtime model (HTTP {status}): {}",
                        clean(message, MAX_DETAIL)
                    ),
                    "check `model` in the config; the default is `scribe_v3_live`",
                )
            } else {
                Check::fail(
                    ids::KEY_ONLINE,
                    format!(
                        "ElevenLabs refused the connection (HTTP {status}): {}",
                        clean(message, MAX_DETAIL)
                    ),
                    "check the network and the key, then retry `scribe doctor --online`",
                )
            }
        }
        OnlineFailure::Realtime(error) => Check::fail(
            ids::KEY_ONLINE,
            format!(
                "cannot verify the key: {}",
                clean(&error.to_string(), MAX_DETAIL)
            ),
            "check the network, then retry `scribe doctor --online`",
        ),
        OnlineFailure::Server(error) => match error.code.as_str() {
            "auth_error" => Check::fail(
                ids::KEY_ONLINE,
                format!("ElevenLabs rejected the API key: {}", error.sentence),
                "check the key in the ElevenLabs dashboard; it may have been revoked",
            ),
            "quota_exceeded" | "rate_limited" | "unaccepted_terms" => Check::warn(
                ids::KEY_ONLINE,
                format!(
                    "the key is valid but the account is not ready: {}",
                    error.sentence
                ),
                "fix the plan, quota or terms in the ElevenLabs dashboard, then retry",
            ),
            _ => Check::fail(
                ids::KEY_ONLINE,
                format!(
                    "ElevenLabs reported an error while verifying the key: {}",
                    error.sentence
                ),
                "retry `scribe doctor --online`; if it repeats, `scribe transcribe` prints the server's reason",
            ),
        },
        OnlineFailure::Closed => Check::fail(
            ids::KEY_ONLINE,
            "ElevenLabs closed the connection before `session_started`",
            "check the network, then retry `scribe doctor --online`",
        ),
    }
}

fn language_check(config: &Config, paths: &Paths) -> Check {
    match config.resolved_language(paths) {
        Some(language) => Check::ok(
            ids::LANGUAGE,
            format!("resolved language: {language}"),
            format!(
                "change `language` in {} or the Omarchy language file ({})",
                paths.config_file.display(),
                paths.language_file.display()
            ),
        ),
        None => Check::ok(
            ids::LANGUAGE,
            "resolved language: auto (English is omitted; the API detects it)",
            format!(
                "set `language` in {} for a fixed ISO code, or set an Omarchy language",
                paths.config_file.display()
            ),
        ),
    }
}

// ---------------------------------------------------------------------------
// Binaries and services
// ---------------------------------------------------------------------------

fn binary_checks(env: &Env, inject: InjectMode) -> Vec<Check> {
    let specs = [
        (
            "pw-record",
            ids::BIN_PW_RECORD,
            "Scribe records the microphone with it",
            "Install PipeWire (`sudo pacman -S pipewire`) or fix PATH.",
        ),
        (
            "pw-play",
            ids::BIN_PW_PLAY,
            "It plays the start and stop tones",
            "Install PipeWire (`sudo pacman -S pipewire`) or set `tones = false`.",
        ),
        (
            "wl-copy",
            ids::BIN_WL_COPY,
            "The paste fallback writes the transcript with it",
            "Install wl-clipboard (`sudo pacman -S wl-clipboard`).",
        ),
        (
            "omarchy-clipboard-paste-text",
            ids::BIN_OMARCHY_CLIPBOARD_PASTE_TEXT,
            "It pastes the transcript in Omarchy",
            "It ships with Omarchy; Scribe can fall back to wl-copy plus `hyprctl dispatch o.universal_paste`.",
        ),
        (
            "omarchy",
            ids::BIN_OMARCHY,
            "It shows the OSD cards",
            "It ships with Omarchy; set `osd = false` to run without it.",
        ),
        (
            "hyprctl",
            ids::BIN_HYPRCTL,
            "It checks the focused window and dispatches the fallback paste",
            "It ships with Hyprland; run Scribe inside a Hyprland session.",
        ),
    ];

    let mut checks = Vec::with_capacity(specs.len());
    for (program, id, purpose, install) in specs {
        match find_on_path(env, program) {
            Some(path) => checks.push(Check::ok(
                id,
                format!("`{program}` found at {}", path.display()),
                format!("{purpose}; no action needed"),
            )),
            None => {
                let level = if binary_missing_is_fatal(program, inject) {
                    Level::Fail
                } else {
                    Level::Warn
                };
                checks.push(Check::new(
                    id,
                    level,
                    format!("`{program}` is not on PATH"),
                    format!("{purpose}. {install}"),
                ));
            }
        }
    }
    checks
}

fn binary_missing_is_fatal(program: &str, inject: InjectMode) -> bool {
    match program {
        "pw-record" | "hyprctl" => true,
        // With `inject = live` the addon writes the text and wl-copy is only
        // the copy-on-failure path, so its absence is not fatal.
        "wl-copy" => inject != InjectMode::Live,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceState {
    Active,
    Inactive,
    Unknown,
}

struct ServiceResult {
    state: ServiceState,
    check: Check,
}

async fn fcitx5_check(systemctl: Option<&Path>, inject: InjectMode) -> ServiceResult {
    let Some(systemctl) = systemctl else {
        return ServiceResult {
            state: ServiceState::Unknown,
            check: Check::warn(
                ids::FCITX5_SERVICE,
                "cannot check omarchy-fcitx5.service: `systemctl` is not on PATH",
                "check it with `systemctl --user status omarchy-fcitx5` from a terminal",
            ),
        };
    };

    match run_command(
        systemctl,
        &["--user", "is-active", "omarchy-fcitx5.service"],
    )
    .await
    {
        Err(error) => ServiceResult {
            state: ServiceState::Unknown,
            check: Check::warn(
                ids::FCITX5_SERVICE,
                format!("cannot check omarchy-fcitx5.service: {error}"),
                "check it with `systemctl --user status omarchy-fcitx5` from a terminal",
            ),
        },
        Ok(output) => {
            let state = output.state();
            if state == "active" {
                ServiceResult {
                    state: ServiceState::Active,
                    check: Check::ok(
                        ids::FCITX5_SERVICE,
                        "omarchy-fcitx5.service is active",
                        "no action needed; live typing can use fcitx5",
                    ),
                }
            } else {
                let level = if inject == InjectMode::Live {
                    Level::Fail
                } else {
                    Level::Warn
                };
                ServiceResult {
                    state: ServiceState::Inactive,
                    check: Check::new(
                        ids::FCITX5_SERVICE,
                        level,
                        format!("omarchy-fcitx5.service is {state}"),
                        "start it with `systemctl --user start omarchy-fcitx5.service` (or `systemctl --user enable --now omarchy-fcitx5.service`)",
                    ),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddonState {
    Loaded,
    Missing,
    Unknown,
}

struct AddonResult {
    state: AddonState,
    check: Check,
}

async fn addon_check(busctl: Option<&Path>, inject: InjectMode) -> AddonResult {
    let Some(busctl) = busctl else {
        return AddonResult {
            state: AddonState::Unknown,
            check: Check::warn(
                ids::ADDON_LOADED,
                "cannot check the /scribe addon: `busctl` is not on PATH",
                "install systemd (busctl) or run `busctl --user introspect org.fcitx.Fcitx5 /scribe` manually",
            ),
        };
    };

    let hint = "restart fcitx5 (`systemctl --user restart omarchy-fcitx5`); if /scribe is still absent, install the fcitx5 addon (the package, or `bin/build-addon` then copy `libscribe_commit.so` to /usr/lib/fcitx5)";
    match run_command(
        busctl,
        &["--user", "introspect", "org.fcitx.Fcitx5", "/scribe"],
    )
    .await
    {
        Err(error) => AddonResult {
            state: AddonState::Unknown,
            check: Check::warn(
                ids::ADDON_LOADED,
                format!("cannot inspect the /scribe addon: {error}"),
                hint,
            ),
        },
        Ok(output) if !output.success => AddonResult {
            state: AddonState::Missing,
            check: Check::new(
                ids::ADDON_LOADED,
                severity_for_live(inject),
                format!("the /scribe addon is not available: {}", output.detail()),
                hint,
            ),
        },
        Ok(output) => {
            let text = &output.stdout;
            if text.contains("io.github.omarchy.Scribe1")
                && text.contains("CommitString")
                && text.contains("SetPreedit")
            {
                AddonResult {
                    state: AddonState::Loaded,
                    check: Check::ok(
                        ids::ADDON_LOADED,
                        "the /scribe addon is loaded (CommitString and SetPreedit)",
                        "live typing is available; keep a text field focused when starting a take",
                    ),
                }
            } else {
                AddonResult {
                    state: AddonState::Missing,
                    check: Check::new(
                        ids::ADDON_LOADED,
                        severity_for_live(inject),
                        "the /scribe object exists but does not export CommitString/SetPreedit",
                        hint,
                    ),
                }
            }
        }
    }
}

fn severity_for_live(inject: InjectMode) -> Level {
    if inject == InjectMode::Live {
        Level::Fail
    } else {
        Level::Warn
    }
}

async fn addon_probe_check(busctl: Option<&Path>, addon: &AddonState, inject: InjectMode) -> Check {
    if !matches!(addon, AddonState::Loaded) {
        return Check::ok(
            ids::ADDON_PROBE,
            "CommitString probe skipped (the /scribe addon is not loaded)",
            "fix the addon first; live typing needs it",
        );
    }
    let Some(busctl) = busctl else {
        return Check::ok(
            ids::ADDON_PROBE,
            "CommitString probe skipped (`busctl` is not on PATH)",
            "install systemd (busctl) to run the probe",
        );
    };

    let hint = "restart fcitx5 (`systemctl --user restart omarchy-fcitx5`) and try again";
    let arguments = [
        "--user",
        "call",
        "org.fcitx.Fcitx5",
        "/scribe",
        "io.github.omarchy.Scribe1",
        "CommitString",
        "s",
        "",
    ];
    match run_command(busctl, &arguments).await {
        Err(error) => Check::new(
            ids::ADDON_PROBE,
            severity_for_live(inject),
            format!("cannot run the CommitString probe: {error}"),
            hint,
        ),
        Ok(output) if !output.success => Check::new(
            ids::ADDON_PROBE,
            severity_for_live(inject),
            format!("the CommitString probe failed: {}", output.detail()),
            hint,
        ),
        Ok(output) => {
            let answer = output.stdout.trim();
            if answer == "b true" {
                Check::ok(
                    ids::ADDON_PROBE,
                    "the addon answered CommitString (a text field has focus)",
                    "live typing can reach the focused field; keep it focused when starting a take",
                )
            } else if answer == "b false" {
                Check::warn(
                    ids::ADDON_PROBE,
                    "the addon answered CommitString false (no focused text input)",
                    "click into a text field and run `scribe doctor` again; `auto` pastes where the probe fails",
                )
            } else {
                Check::warn(
                    ids::ADDON_PROBE,
                    format!(
                        "the CommitString probe returned `{}`",
                        clean(answer, MAX_DETAIL)
                    ),
                    hint,
                )
            }
        }
    }
}

async fn daemon_service_check(systemctl: Option<&Path>) -> Check {
    let Some(systemctl) = systemctl else {
        return Check::warn(
            ids::DAEMON_SERVICE,
            "cannot check the omarchy-scribe user unit: `systemctl` is not on PATH",
            "check it with `systemctl --user status omarchy-scribe` from a terminal",
        );
    };
    match run_command(
        systemctl,
        &["--user", "is-active", "omarchy-scribe.service"],
    )
    .await
    {
        Err(error) => Check::warn(
            ids::DAEMON_SERVICE,
            format!("cannot check omarchy-scribe.service: {error}"),
            "check it with `systemctl --user status omarchy-scribe` from a terminal",
        ),
        Ok(output) => {
            let state = output.state();
            if state == "active" {
                Check::ok(
                    ids::DAEMON_SERVICE,
                    "the omarchy-scribe user unit is active",
                    "no action needed; the daemon runs at login",
                )
            } else {
                Check::warn(
                    ids::DAEMON_SERVICE,
                    format!("the omarchy-scribe user unit is {state}"),
                    "enable and start it with `systemctl --user enable --now omarchy-scribe`; logs: `journalctl --user -u omarchy-scribe -e`",
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Daemon socket and status
// ---------------------------------------------------------------------------

fn daemon_socket_check(socket: &Result<PathBuf, IpcError>) -> Check {
    let path = match socket {
        Ok(path) => path,
        Err(error) => {
            return Check::fail(
                ids::DAEMON_SOCKET,
                format!("cannot locate the daemon socket: {error}"),
                "set XDG_RUNTIME_DIR (a normal login sets it) and restart the daemon",
            );
        }
    };

    match fs::symlink_metadata(path) {
        Ok(metadata) if is_socket(&metadata) => Check::ok(
            ids::DAEMON_SOCKET,
            format!("daemon socket present ({})", path.display()),
            "no action needed",
        ),
        Ok(_) => Check::fail(
            ids::DAEMON_SOCKET,
            format!("{} exists but is not a socket", path.display()),
            "remove it and restart the daemon: `systemctl --user restart omarchy-scribe`",
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Check::fail(
            ids::DAEMON_SOCKET,
            format!("the daemon is not running: {} is missing", path.display()),
            "start it with `systemctl --user start omarchy-scribe` (or run `scribe daemon` in a terminal)",
        ),
        Err(error) => Check::fail(
            ids::DAEMON_SOCKET,
            format!("cannot inspect {}: {error}", path.display()),
            "check the permissions on XDG_RUNTIME_DIR, then restart the daemon",
        ),
    }
}

async fn daemon_status_check(socket: &Result<PathBuf, IpcError>) -> Check {
    let path = match socket {
        Ok(path) => path,
        Err(_) => {
            return Check::fail(
                ids::DAEMON_STATUS,
                "the daemon cannot answer status: its socket path is unavailable",
                "fix the socket problem above first",
            );
        }
    };

    match ipc::request(path, Command::Status).await {
        Ok(response) if response.ok => {
            let detail = response
                .status
                .as_ref()
                .map(|status| format!("phase {}, model {}", status.phase, status.model))
                .unwrap_or_else(|| "no status payload".to_string());
            Check::ok(
                ids::DAEMON_STATUS,
                format!("the daemon answered status ({detail})"),
                "if dictation still fails, watch `journalctl --user -u omarchy-scribe -e` during a take",
            )
        }
        Ok(response) => Check::fail(
            ids::DAEMON_STATUS,
            format!(
                "the daemon answered with an error: {}",
                response
                    .error
                    .unwrap_or_else(|| "unknown error".to_string())
            ),
            "restart it with `systemctl --user restart omarchy-scribe`",
        ),
        Err(IpcError::NotRunning) => Check::fail(
            ids::DAEMON_STATUS,
            "the daemon is not answering on its socket",
            "start it with `systemctl --user start omarchy-scribe`",
        ),
        Err(error) => Check::fail(
            ids::DAEMON_STATUS,
            format!("cannot talk to the daemon: {error}"),
            "restart it with `systemctl --user restart omarchy-scribe`; for a manual daemon, check its terminal output",
        ),
    }
}

#[cfg(unix)]
fn is_socket(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;

    metadata.file_type().is_socket()
}

#[cfg(not(unix))]
fn is_socket(_metadata: &fs::Metadata) -> bool {
    false
}

// ---------------------------------------------------------------------------
// Omarchy backend and keybindings
// ---------------------------------------------------------------------------

fn backend_check(config_home: &Path) -> Check {
    let path = config_home.join("omarchy/defaults/dictation");
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::warn(
                ids::BACKEND,
                format!(
                    "no dictation backend is selected ({} is missing)",
                    path.display()
                ),
                "run `omarchy-dictation-use scribe` (or choose Scribe under Setup › Defaults › Dictation)",
            );
        }
        Err(error) => {
            return Check::warn(
                ids::BACKEND,
                format!("cannot read {}: {error}", path.display()),
                "check the file's permissions; it should be a world-readable one-line file",
            );
        }
    };

    let backend = raw.lines().next().unwrap_or("").trim();
    if backend.is_empty() {
        return Check::warn(
            ids::BACKEND,
            format!("the dictation backend file is empty ({})", path.display()),
            "run `omarchy-dictation-use scribe` to select Scribe",
        );
    }
    if backend == "scribe" {
        Check::ok(
            ids::BACKEND,
            "the Omarchy dictation backend is scribe",
            "to switch back, run `omarchy-dictation-use <previous-backend>`",
        )
    } else {
        let backend = clean(backend, 40);
        Check::fail(
            ids::BACKEND,
            format!("dictation is routed to the `{backend}` backend, not Scribe"),
            format!(
                "run `omarchy-dictation-use scribe`, then `omarchy-restart-hyprctl`; restore the old backend with `omarchy-dictation-use {backend}`"
            ),
        )
    }
}

#[derive(Debug, Default)]
struct Bindings {
    hyprctl_ok: bool,
    lua_seen: bool,
    toggle: bool,
    hold: bool,
    toggle_source: Option<String>,
    alt_space_unbound: bool,
    hyprctl_error: Option<String>,
    lua_error: Option<String>,
    lua_path: PathBuf,
}

async fn collect_bindings(hyprctl: Option<&Path>, paths: &Paths) -> Bindings {
    let lua_path = paths.config_home.join("hypr/bindings.lua");
    let mut bindings = Bindings {
        lua_path: lua_path.clone(),
        ..Bindings::default()
    };

    if let Some(hyprctl) = hyprctl {
        match run_command(hyprctl, &["-j", "binds"]).await {
            Ok(output) if output.success => {
                match serde_json::from_str::<Vec<serde_json::Value>>(output.stdout.trim()) {
                    Ok(entries) => {
                        bindings.hyprctl_ok = true;
                        bindings.toggle = entries.iter().any(is_toggle_bind);
                        bindings.hold = entries.iter().any(is_hold_bind);
                        if bindings.toggle {
                            bindings.toggle_source = Some(SOURCE_HYPRCTL.to_string());
                        } else {
                            bindings.hyprctl_error =
                                Some("hyprctl lists no dictation toggle bind".to_string());
                        }
                    }
                    Err(error) => {
                        bindings.hyprctl_error =
                            Some(format!("hyprctl -j binds returned invalid JSON: {error}"));
                    }
                }
            }
            Ok(output) => {
                bindings.hyprctl_error = Some(format!(
                    "hyprctl -j binds exited with {}: {}",
                    output.status_text(),
                    output.detail()
                ));
            }
            Err(error) => bindings.hyprctl_error = Some(error),
        }
    } else {
        bindings.hyprctl_error = Some("`hyprctl` is not on PATH".to_string());
    }

    match fs::read_to_string(&lua_path) {
        Ok(text) => {
            bindings.lua_seen = true;
            let scan = scan_lua(&text);
            bindings.alt_space_unbound = scan.alt_space_unbound;
            if !bindings.toggle {
                bindings.toggle = scan.toggle;
                if scan.toggle {
                    bindings.toggle_source = Some(lua_path.display().to_string());
                }
            }
            bindings.hold |= scan.hold;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            bindings.lua_error = Some(format!("cannot read {}: {error}", lua_path.display()));
        }
    }

    bindings
}

fn toggle_bind_check(bindings: &Bindings) -> Check {
    if bindings.toggle {
        let source = bindings
            .toggle_source
            .as_deref()
            .unwrap_or("an unknown source");
        return Check::ok(
            ids::TOGGLE_BIND,
            format!("a dictation toggle bind exists (source: {source})"),
            "ALT + SPACE runs `omarchy-dictation toggle`; inspect the raw list with `hyprctl -j binds`",
        );
    }

    let hint = if bindings.alt_space_unbound {
        format!(
            "remove the `hl.unbind(\"ALT + SPACE\")` line from {} (Scribe never edits it), then run `hyprctl reload`",
            bindings.lua_path.display()
        )
    } else {
        "select Scribe with `omarchy-dictation-use scribe`, then reload Hyprland (`omarchy-restart-hyprctl` or `hyprctl reload`)"
            .to_string()
    };

    if bindings.hyprctl_ok || bindings.lua_seen {
        let sources = match (bindings.hyprctl_ok, bindings.lua_seen) {
            (true, true) => "checked hyprctl -j binds and ~/.config/hypr/bindings.lua",
            (true, false) => "source: hyprctl -j binds",
            (false, true) => "source: ~/.config/hypr/bindings.lua",
            (false, false) => "no source",
        };
        Check::fail(
            ids::TOGGLE_BIND,
            format!("no dictation toggle bind found ({sources})"),
            hint,
        )
    } else {
        let mut reasons = Vec::new();
        if let Some(error) = &bindings.hyprctl_error {
            reasons.push(error.clone());
        }
        if let Some(error) = &bindings.lua_error {
            reasons.push(error.clone());
        }
        let reason = if reasons.is_empty() {
            "no bindings source is available".to_string()
        } else {
            reasons.join("; ")
        };
        Check::warn(
            ids::TOGGLE_BIND,
            format!("cannot check the dictation toggle bind: {reason}"),
            "run `scribe doctor` from the Hyprland session; or inspect `hyprctl -j binds` and ~/.config/hypr/bindings.lua manually",
        )
    }
}

fn alt_space_check(bindings: &Bindings) -> Option<Check> {
    if !bindings.alt_space_unbound {
        return None;
    }
    // A bind from Hyprland's live list means the key works despite the
    // personal file; another config loaded it after the unbind.
    if bindings.toggle && bindings.toggle_source.as_deref() == Some(SOURCE_HYPRCTL) {
        return None;
    }
    Some(Check::warn(
        ids::ALT_SPACE_UNBOUND,
        format!(
            "{} unbinds `ALT + SPACE`, so the stock dictation toggle key cannot fire",
            bindings.lua_path.display()
        ),
        format!(
            "remove the `hl.unbind(\"ALT + SPACE\")` line and run `hyprctl reload`; Scribe reports this and never edits {}",
            bindings.lua_path.display()
        ),
    ))
}

fn hold_check(bindings: &Bindings, config: &Config) -> Check {
    if !bindings.hold {
        return Check::ok(
            ids::HOLD_BIND,
            "no Right Alt push-to-talk bind found (toggle only)",
            "Omarchy adds the Right Alt hold bind when Scribe is the selected backend",
        );
    }
    if config.hold_live {
        Check::ok(
            ids::HOLD_BIND,
            "a Right Alt push-to-talk bind exists and hold_live = true",
            "no action needed; the hold path uses live typing",
        )
    } else {
        Check::warn(
            ids::HOLD_BIND,
            "hold_live = false but a Right Alt push-to-talk bind exists; holding Right Alt records and pastes at release",
            "set `hold_live = true` in the config (a held Right Alt is safe for the addon) or remove the Right Alt hold bind",
        )
    }
}

fn is_toggle_bind(bind: &serde_json::Value) -> bool {
    let text = bind_text(bind);
    text.contains("dictation") && text.contains("toggle")
}

fn is_hold_bind(bind: &serde_json::Value) -> bool {
    let text = bind_text(bind);
    if text.contains("push-to-talk") || text.contains("push to talk") {
        return true;
    }
    let right_alt = bind
        .get("key")
        .and_then(|value| value.as_str())
        .is_some_and(|key| key.eq_ignore_ascii_case("Alt_R") || key == "ISO_Level3_Shift")
        || bind.get("keycode").and_then(|value| value.as_u64()) == Some(100);
    right_alt && text.contains("dictation")
}

fn bind_text(bind: &serde_json::Value) -> String {
    let mut parts = Vec::new();
    for field in ["description", "arg", "dispatcher", "key"] {
        if let Some(text) = bind.get(field).and_then(|value| value.as_str()) {
            parts.push(text);
        }
    }
    parts.join(" ").to_ascii_lowercase()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct LuaScan {
    toggle: bool,
    hold: bool,
    alt_space_unbound: bool,
}

/// Read keybindings from `~/.config/hypr/bindings.lua` without running Lua.
///
/// Only active (uncommented) lines count. `hl.unbind("ALT + SPACE")` is the
/// known broken setup; a later active bind for the same combo clears it, so a
/// deliberate rebind is not reported.
fn scan_lua(text: &str) -> LuaScan {
    let mut scan = LuaScan::default();
    let mut unbind_at: Option<usize> = None;
    let mut rebound = false;

    for (index, raw) in text.lines().enumerate() {
        let line = strip_lua_comment(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let normalized: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
        let unbind = normalized.contains(".unbind(");
        let bind = !unbind && (normalized.contains(".bind(") || normalized.contains(".bind_hold("));

        if unbind && normalized.contains("alt+space") && unbind_at.is_none() {
            unbind_at = Some(index);
        }
        if bind && normalized.contains("alt+space") && unbind_at.is_some_and(|at| index > at) {
            rebound = true;
        }
        if bind && lower.contains("dictation") && lower.contains("toggle") {
            scan.toggle = true;
        }
        if bind
            && normalized.contains("bind_hold")
            && (normalized.contains("alt_r")
                || normalized.contains("iso_level3_shift")
                || lower.contains("right alt"))
        {
            scan.hold = true;
        }
    }

    scan.alt_space_unbound = unbind_at.is_some() && !rebound;
    scan
}

fn strip_lua_comment(line: &str) -> &str {
    match line.find("--") {
        Some(index) => &line[..index],
        None => line,
    }
}

// ---------------------------------------------------------------------------
// Adapter, spool and helpers
// ---------------------------------------------------------------------------

fn adapter_check(env: &Env) -> Check {
    let Some(path) = find_on_path(env, "omarchy-dictation-scribe") else {
        return Check::warn(
            ids::ADAPTER_VERBS,
            "the `omarchy-dictation-scribe` adapter is not on PATH",
            "run `bin/install` (it installs the adapter to ~/.local/bin) or install the Omarchy package",
        );
    };

    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            return Check::warn(
                ids::ADAPTER_VERBS,
                format!(
                    "cannot read {} to verify the adapter: {error}",
                    path.display()
                ),
                "reinstall the adapter with `bin/install`; it should be a small bash script",
            );
        }
    };

    let active = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    // The verb is forwarded as `$1` to a scribe command. That can be the
    // literal `scribe "$1"`, or a resolved path such as
    // `"$scribe_bin" "$1"` when the adapter finds the binary beside itself.
    let forwards = forwards_the_verb(&active);
    let verbs = ["start", "stop", "toggle"]
        .iter()
        .all(|verb| active.contains(verb));

    if forwards && verbs {
        Check::ok(
            ids::ADAPTER_VERBS,
            "the adapter forwards toggle/start/stop unchanged",
            "`toggle` stays `toggle` and the hold pair stays `start` then `stop`",
        )
    } else if !verbs {
        Check::warn(
            ids::ADAPTER_VERBS,
            "the adapter does not validate start/stop/toggle",
            "the adapter must accept `start`, `stop` and `toggle`; run `bin/install` to refresh it",
        )
    } else {
        Check::warn(
            ids::ADAPTER_VERBS,
            "the adapter does not forward the dictation verb unchanged",
            "the adapter must run `exec scribe \"$1\"`; collapsing the verbs breaks push-to-talk and `auto`",
        )
    }
}

/// True when a line passes the literal `$1` to a command whose name contains
/// `scribe`. Comments are already stripped by the caller.
fn forwards_the_verb(active: &str) -> bool {
    active.lines().any(|line| {
        let mut previous = "";
        for token in line.split_whitespace() {
            if matches!(token, "$1" | "\"$1\"" | "'$1'") {
                let command =
                    previous.trim_matches(|character| character == '"' || character == '\'');
                if command.to_ascii_lowercase().contains("scribe") {
                    return true;
                }
            }
            previous = token;
        }
        false
    })
}

fn spool_check(paths: &Paths) -> Check {
    let dir = paths.recordings_dir();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok(
                ids::SPOOL,
                format!("spool: empty (0 files, 0 B) at {}", dir.display()),
                "failed takes are kept here; `scribe retry-last` re-runs the newest",
            );
        }
        Err(error) => {
            return Check::warn(
                ids::SPOOL,
                format!("cannot read the spool directory {}: {error}", dir.display()),
                "check the permissions on the state directory; it should be 0700",
            );
        }
    };

    let mut files = 0u64;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file() {
            files += 1;
            bytes += metadata.len();
        }
    }

    let detail = format!(
        "spool: {files} file(s), {} at {}",
        human_bytes(bytes),
        dir.display()
    );
    if bytes > SPOOL_WARN_BYTES {
        Check::warn(
            ids::SPOOL,
            detail,
            format!(
                "delete old takes in {} or run `scribe retry-last` for the newest; nothing is removed automatically",
                dir.display()
            ),
        )
    } else {
        Check::ok(
            ids::SPOOL,
            detail,
            "failed takes stay here until `scribe retry-last` or you delete them",
        )
    }
}

fn history_check(paths: &Paths) -> Check {
    let path = paths.history_file();
    let metadata = match fs::metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok(
                ids::HISTORY,
                format!("history: empty (no dictations yet) at {}", path.display()),
                "`scribe history` lists it; `history = false` stops writing it",
            );
        }
        Err(error) => {
            return Check::warn(
                ids::HISTORY,
                format!("cannot read the history file {}: {error}", path.display()),
                "check the permissions on the data directory; it should be 0700",
            );
        }
        Ok(metadata) => metadata,
    };

    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode() & 0o777;
    match crate::history::inspect(&path) {
        Ok(entries) => {
            let detail = format!(
                "history: {entries} entr{} at {}",
                if entries == 1 { "y" } else { "ies" },
                path.display()
            );
            if mode & 0o077 != 0 {
                Check::warn(
                    ids::HISTORY,
                    format!("{detail}; mode {mode:o} is readable by group/other"),
                    format!("chmod 600 {}", path.display()),
                )
            } else {
                Check::ok(
                    ids::HISTORY,
                    detail,
                    "`scribe history` lists it, `scribe history clear --yes` removes it",
                )
            }
        }
        Err(error) => Check::warn(
            ids::HISTORY,
            format!("history: {error}"),
            format!(
                "the daemon keeps the unreadable file as {}.bak and starts a new one",
                path.display()
            ),
        ),
    }
}

fn human_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;

    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

// ---------------------------------------------------------------------------
// Process and PATH helpers
// ---------------------------------------------------------------------------

struct CommandOutput {
    code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
}

impl CommandOutput {
    fn state(&self) -> String {
        let line = self.stdout.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            if self.success {
                "unknown".to_string()
            } else {
                self.detail()
            }
        } else {
            clean(line, MAX_DETAIL)
        }
    }

    fn detail(&self) -> String {
        for text in [&self.stderr, &self.stdout] {
            if !text.trim().is_empty() {
                return clean(text, MAX_DETAIL);
            }
        }
        format!("no output ({})", self.status_text())
    }

    fn status_text(&self) -> String {
        match self.code {
            Some(code) => format!("status {code}"),
            None => "no exit status".to_string(),
        }
    }
}

async fn run_command(program: &Path, args: &[&str]) -> Result<CommandOutput, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(COMMAND_TIMEOUT, command.output()).await {
        Err(_) => {
            return Err(format!(
                "`{}` timed out after {} s",
                program.display(),
                COMMAND_TIMEOUT.as_secs()
            ));
        }
        Ok(Err(error)) => return Err(format!("cannot run `{}`: {error}", program.display())),
        Ok(Ok(output)) => output,
    };

    Ok(CommandOutput {
        code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn find_on_path(env: &Env, program: &str) -> Option<PathBuf> {
    let path = env.get("PATH")?;
    std::env::split_paths(path)
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Collapse untrusted text to one printable, bounded line. External command
/// output and file contents end up in messages, so control characters (which
/// could drive the terminal) never survive.
fn clean(text: &str, limit: usize) -> String {
    let printable: String = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let collapsed = printable.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let mut truncated: String = collapsed.chars().take(limit).collect();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_scan_lua_ignores_comments_and_detects_the_broken_unbind() {
        let text = "\
-- o.bind(\"ALT + SPACE\", \"Toggle dictation\", \"omarchy-dictation toggle\")
hl.unbind(\"ALT + SPACE\")
";
        let scan = scan_lua(text);
        assert!(!scan.toggle);
        assert!(scan.alt_space_unbound);
    }

    #[test]
    fn doctor_scan_lua_accepts_a_rebind_after_the_unbind() {
        let text = "\
hl.unbind(\"ALT + SPACE\")
o.bind(\"ALT + SPACE\", \"Toggle dictation\", \"omarchy-dictation toggle\")
o.bind_hold(\"ALT + Alt_R\", \"Start dictation (push-to-talk)\", \"omarchy-dictation start\", \"Stop dictation (push-to-talk)\", \"omarchy-dictation stop\")
";
        let scan = scan_lua(text);
        assert!(scan.toggle);
        assert!(scan.hold);
        assert!(!scan.alt_space_unbound);
    }

    #[test]
    fn doctor_scan_lua_reads_the_stock_hold_binding() {
        let text = "\
if o.dictation_installed() then
  o.bind(\"ALT + SPACE\", \"Toggle dictation\", \"omarchy-dictation toggle\")
  o.bind_hold(\"ALT + Alt_R\", \"Start dictation (push-to-talk)\", \"omarchy-dictation start\", \"Stop dictation (push-to-talk)\", \"omarchy-dictation stop\", { ignore_mods = true })
  o.bind_hold(\"ALT + ISO_Level3_Shift\", \"Start dictation (push-to-talk)\", \"omarchy-dictation start\", \"Stop dictation (push-to-talk)\", \"omarchy-dictation stop\")
end
";
        let scan = scan_lua(text);
        assert!(scan.toggle);
        assert!(scan.hold);
        assert!(!scan.alt_space_unbound);
    }

    #[test]
    fn doctor_clean_keeps_one_printable_line() {
        assert_eq!(clean("a\nb\tc\u{1b}[31m", 100), "a b c [31m");
        assert_eq!(clean("x".repeat(20).as_str(), 5), "xxxxx…");
    }

    #[test]
    fn doctor_human_bytes_uses_binary_units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(SPOOL_WARN_BYTES), "50.0 MiB");
    }

    #[test]
    fn doctor_report_redacts_a_secret_everywhere() {
        let mut report = Report::new(vec![
            Check::fail("one", "boom sk-secret", "try sk-secret"),
            Check::ok("two", "fine", "none"),
        ]);
        report.redact("sk-secret");
        let json = report.to_json();
        assert!(!json.contains("sk-secret"));
        assert!(json.contains("<redacted>"));
    }

    #[test]
    fn doctor_parse_args_reads_the_two_flags() {
        let options = parse_args(vec!["--json".to_string(), "--online".to_string()]).unwrap();
        assert!(options.json);
        assert!(options.online);
        assert!(parse_args(Vec::new()).unwrap() == Options::default());
        assert!(matches!(
            parse_args(vec!["--nope".to_string()]),
            Err(UsageError::Unexpected(argument)) if argument == "--nope"
        ));
    }
}
