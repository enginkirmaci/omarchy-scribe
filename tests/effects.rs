//! T11: OSD, tones and notifications against fake Omarchy helpers.
//!
//! Every test puts an executable `omarchy`, `omarchy-notification-send` or
//! `pw-play` in a temporary directory and points [`Effects::with_bin_dir`] at
//! it. No real desktop, audio server or Omarchy installation is needed, and a
//! missing helper cannot silently fall back to a real one on `PATH`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use scribe::config::Config;
use scribe::effects::{Clock, Effects};
use scribe::paths::{Env, Paths};
use scribe::session::{Phase, Snapshot};
use tempfile::TempDir;

const OSD_LOG: &str = "osd.log";
const TONE_LOG: &str = "tone.log";
const NOTIFICATION_LOG: &str = "notification.log";
const PANEL_LOG: &str = "panel.log";
const SHELL_LOG: &str = "shell.log";
const GLYPH: &str = "\u{f036c}";

/// A clock the test advances by hand, so throttle and heartbeat tests never
/// sleep to reach a deadline.
struct ManualClock {
    now: Mutex<Instant>,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            now: Mutex::new(Instant::now()),
        }
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
}

fn setup() -> (TempDir, Paths, PathBuf) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let env = Env::new([("HOME", home.to_string_lossy())]);
    let paths = Paths::discover(&env).unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    (dir, paths, bin)
}

fn config(osd: bool, tones: bool) -> Config {
    Config {
        osd,
        tones,
        ..Config::default()
    }
}

fn effects(config: &Config, paths: &Paths, bin: &Path, clock: &Arc<ManualClock>) -> Effects {
    Effects::new(config, paths)
        .with_bin_dir(bin)
        .with_clock(clock.clone())
}

fn sh_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn script(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn install_osd(bin: &Path) {
    script(
        bin,
        "omarchy",
        &format!("printf '%s\\n' \"$*\" >> {}", sh_quote(&bin.join(OSD_LOG))),
    );
}

fn install_tone(bin: &Path) {
    script(
        bin,
        "pw-play",
        &format!("printf '%s\\n' \"$*\" >> {}", sh_quote(&bin.join(TONE_LOG))),
    );
}

fn install_notification(bin: &Path) {
    script(
        bin,
        "omarchy-notification-send",
        &format!(
            "printf '%s\\n' \"$*\" >> {}",
            sh_quote(&bin.join(NOTIFICATION_LOG))
        ),
    );
}

fn install_shell(bin: &Path) {
    script(
        bin,
        "omarchy-shell",
        &format!(
            "printf '%s\\n' \"$*\" >> {}",
            sh_quote(&bin.join(PANEL_LOG))
        ),
    );
}

fn install_all(bin: &Path) {
    install_osd(bin);
    install_tone(bin);
    install_notification(bin);
}

/// Put the HUD panel where the daemon looks for it and make `omarchy-shell`
/// answer its ping. Every call is logged so a test can read the documents.
fn install_hud(paths: &Paths, bin: &Path) {
    let plugin = paths.config_home.join("omarchy/plugins/scribe.panel");
    fs::create_dir_all(plugin.join("hud")).unwrap();
    fs::write(plugin.join("hud/Hud.qml"), "Item {}\n").unwrap();
    script(
        bin,
        "omarchy-shell",
        &format!(
            "printf '%s\\n' \"$*\" >> {}\nif [ \"$1\" = \"scribe.hud\" ] && [ \"$2\" = \"ping\" ]; then printf 'ok\\n'; fi",
            sh_quote(&bin.join(SHELL_LOG))
        ),
    );
}

/// The JSON document a logged shell call carries, starting at `index`.
fn call_json(call: &str, index: usize) -> serde_json::Value {
    let raw = call
        .splitn(index + 1, ' ')
        .nth(index)
        .unwrap_or_else(|| panic!("no argument {index} in {call:?}"));
    serde_json::from_str(raw).unwrap_or_else(|error| panic!("{call:?}: {error}"))
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Wait for the helper to have logged `count` calls. Helpers are spawned
/// without waiting, so this polls instead of relying on scheduling.
async fn wait_for(bin: &Path, log: &str, count: usize) -> Vec<String> {
    let path = bin.join(log);
    for _ in 0..500 {
        let calls = lines(&path);
        if calls.len() >= count {
            return calls;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!(
        "timed out waiting for {count} calls in {} (saw {:?})",
        path.display(),
        lines(&path)
    );
}

/// Give any unexpected background helper a moment to run before asserting a
/// count did not change.
async fn assert_no_more(bin: &Path, log: &str, count: usize) {
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        lines(&bin.join(log)).len(),
        count,
        "unexpected extra calls in {log}"
    );
}

fn last_tail(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(40).collect();
    chars.reverse();
    chars.into_iter().collect()
}

fn wav(path: &Path) -> (u32, u16, u16, Vec<i16>) {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 16);
    let format = u16::from_le_bytes(bytes[20..22].try_into().unwrap());
    let channels = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let byte_rate = u32::from_le_bytes(bytes[28..32].try_into().unwrap());
    let block_align = u16::from_le_bytes(bytes[32..34].try_into().unwrap());
    let bits = u16::from_le_bytes(bytes[34..36].try_into().unwrap());
    let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;

    assert_eq!(format, 1, "PCM");
    assert_eq!(byte_rate, 96_000);
    assert_eq!(block_align, 2);
    assert_eq!(data_len, bytes.len() - 44);
    let pcm = bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    (rate, channels, bits, pcm)
}

fn frequency(pcm: &[i16]) -> f64 {
    let from = pcm.len() / 4;
    let to = pcm.len() * 3 / 4;
    let crossings = pcm[from..to]
        .windows(2)
        .filter(|pair| (pair[0] < 0) != (pair[1] < 0))
        .count();
    crossings as f64 / 2.0 / ((to - from) as f64 / 48_000.0)
}

#[tokio::test]
async fn effects_listening_and_transcribing_cards_hold_the_osd() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.listening().await;

    assert_eq!(
        wait_for(&bin, OSD_LOG, 1).await,
        vec!["osd -i microphone -m Listening… -d 0".to_string()]
    );

    effects.transcribing().await;
    let osd = wait_for(&bin, OSD_LOG, 2).await;
    assert_eq!(osd[1], "osd -i microphone -m Transcribing… -d 0");
    assert!(effects.take_warnings().is_empty());
}

#[tokio::test]
async fn effects_partial_tail_is_the_last_40_characters_and_throttled() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.listening().await;
    wait_for(&bin, OSD_LOG, 1).await;

    // Characters, not bytes: 30 ASCII plus 24 multibyte Turkish letters.
    let long = format!("{}{}", "a".repeat(30), "ışğüçö".repeat(4));
    clock.advance(Duration::from_millis(10));
    effects.partial(&long).await;
    let osd = wait_for(&bin, OSD_LOG, 2).await;
    assert_eq!(
        osd[1],
        format!("osd -i microphone -m …{} -d 0", last_tail(&long))
    );

    // 100 ms after the first partial: too early for a second one.
    clock.advance(Duration::from_millis(100));
    effects.partial("throttled").await;
    assert_no_more(&bin, OSD_LOG, 2).await;

    // 250 ms after the first partial: due again.
    clock.advance(Duration::from_millis(150));
    effects.partial("next").await;
    let osd = wait_for(&bin, OSD_LOG, 3).await;
    assert_eq!(osd[2], "osd -i microphone -m …next -d 0".to_string());
}

#[tokio::test]
async fn effects_partial_is_ignored_outside_a_recording() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.partial("too early").await;
    assert_no_more(&bin, OSD_LOG, 0).await;

    effects.listening().await;
    wait_for(&bin, OSD_LOG, 1).await;
    effects.done().await;
    wait_for(&bin, OSD_LOG, 2).await;

    clock.advance(Duration::from_secs(1));
    effects.partial("too late").await;
    assert_no_more(&bin, OSD_LOG, 2).await;
}

#[tokio::test]
async fn effects_heartbeat_resends_the_in_progress_card_every_two_seconds() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.listening().await;
    let listening = wait_for(&bin, OSD_LOG, 1).await;

    // Well before the deadline: no refresh.
    clock.advance(Duration::from_millis(1_900));
    effects.heartbeat().await;
    assert_no_more(&bin, OSD_LOG, 1).await;

    // At the deadline (with the scheduler grace) the card is re-sent.
    clock.advance(Duration::from_millis(100));
    effects.heartbeat().await;
    let osd = wait_for(&bin, OSD_LOG, 2).await;
    assert_eq!(osd[1], listening[0]);

    // The heartbeat follows the newest card, not only the listening one.
    effects.partial("hello").await;
    let osd = wait_for(&bin, OSD_LOG, 3).await;
    assert_eq!(osd[2], "osd -i microphone -m …hello -d 0");

    clock.advance(Duration::from_secs(2));
    effects.heartbeat().await;
    let osd = wait_for(&bin, OSD_LOG, 4).await;
    assert_eq!(osd[3], osd[2]);

    // A finished session has no in-progress card to keep alive.
    effects.done().await;
    wait_for(&bin, OSD_LOG, 5).await;
    clock.advance(Duration::from_secs(2));
    effects.heartbeat().await;
    assert_no_more(&bin, OSD_LOG, 5).await;
}

#[tokio::test]
async fn effects_final_cards_use_the_documented_durations_and_error_notifies() {
    let (_dir, paths, bin) = setup();
    install_all(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.done().await;
    let osd = wait_for(&bin, OSD_LOG, 1).await;
    assert_eq!(osd[0], "osd -i microphone -m Done -d 800");

    effects.no_speech().await;
    let osd = wait_for(&bin, OSD_LOG, 2).await;
    assert_eq!(osd[1], "osd -i microphone -m No speech -d 1200");

    effects
        .error("no API key\n  found in the config directory")
        .await;
    let osd = wait_for(&bin, OSD_LOG, 3).await;
    assert_eq!(osd[2], "osd -i microphone -m Error -d 1600");

    let notifications = wait_for(&bin, NOTIFICATION_LOG, 1).await;
    assert_eq!(
        notifications[0],
        format!(
            "--app-name Scribe -g {GLYPH} -u normal Dictation failed no API key found in the config directory --action Retry scribe retry-last"
        )
    );
    assert!(
        notifications[0].ends_with("--action Retry scribe retry-last"),
        "the failure notification must offer the T16 recovery action: {}",
        notifications[0]
    );
    assert_no_more(&bin, NOTIFICATION_LOG, 1).await;
}

#[tokio::test]
async fn effects_tones_are_generated_privately_and_played_with_pw_play() {
    let (_dir, paths, bin) = setup();
    install_all(&bin);
    let clock = Arc::new(ManualClock::new());
    // OSD off so only the tone and notification logs matter.
    let effects = effects(&config(false, true), &paths, &bin, &clock);

    effects.listening().await;
    let tones = wait_for(&bin, TONE_LOG, 1).await;
    let start = paths.state_dir.join("cues/start.wav");
    assert_eq!(tones[0], start.to_string_lossy().into_owned());

    effects.transcribing().await;
    let tones = wait_for(&bin, TONE_LOG, 2).await;
    assert_eq!(
        tones[1],
        paths
            .state_dir
            .join("cues/stop.wav")
            .to_string_lossy()
            .into_owned()
    );

    effects.error("boom").await;
    let tones = wait_for(&bin, TONE_LOG, 3).await;
    assert_eq!(
        tones[2],
        paths
            .state_dir
            .join("cues/error.wav")
            .to_string_lossy()
            .into_owned()
    );

    let cues = paths.state_dir.join("cues");
    assert_eq!(
        fs::metadata(&cues).unwrap().permissions().mode() & 0o777,
        0o700,
        "cue directory must be private"
    );

    let expected = [
        ("start.wav", 3_840usize, 880.0f64),
        ("stop.wav", 4_800, 587.0),
        ("error.wav", 8_640, 311.0),
    ];
    for (name, samples, hertz) in expected {
        let path = cues.join(name);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "{name} must be private"
        );
        let (rate, channels, bits, pcm) = wav(&path);
        assert_eq!(rate, 48_000, "{name} sample rate");
        assert_eq!(channels, 1, "{name} channels");
        assert_eq!(bits, 16, "{name} bits per sample");
        assert_eq!(pcm.len(), samples, "{name} sample count");
        let measured = frequency(&pcm);
        let error = (measured - hertz).abs() / hertz;
        assert!(error < 0.05, "{name}: {measured} Hz, expected {hertz} Hz");
    }

    // Final cards have no tone of their own.
    effects.done().await;
    effects.no_speech().await;
    assert_no_more(&bin, TONE_LOG, 3).await;
}

#[tokio::test]
async fn effects_missing_helpers_warn_once_and_never_fail() {
    let (_dir, paths, bin) = setup();
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, true), &paths, &bin, &clock);

    // Two sessions with no helpers at all: the methods still return normally.
    effects.listening().await;
    effects.listening().await;

    let warnings = effects.take_warnings();
    assert_eq!(
        warnings.len(),
        2,
        "one warning per missing helper: {warnings:?}"
    );
    assert!(warnings.iter().any(|warning| warning.contains("omarchy ")));
    assert!(warnings.iter().any(|warning| warning.contains("pw-play")));
    assert!(
        effects.take_warnings().is_empty(),
        "the once-flag must suppress repeats"
    );
    assert!(
        !paths.state_dir.join("cues").exists(),
        "no cue is generated when pw-play is missing"
    );

    effects.error("boom").await;
    let warnings = effects.take_warnings();
    assert_eq!(warnings.len(), 1, "notification warning: {warnings:?}");
    assert!(warnings[0].contains("omarchy-notification-send"));

    effects.error("boom again").await;
    assert!(effects.take_warnings().is_empty());
}

#[tokio::test]
async fn effects_disabled_config_makes_no_osd_or_tone_calls() {
    let (_dir, paths, bin) = setup();
    install_all(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(false, false), &paths, &bin, &clock);

    effects.listening().await;
    effects.partial("hello").await;
    effects.transcribing().await;
    effects.done().await;
    effects.no_speech().await;
    effects.error("boom").await;

    assert_no_more(&bin, OSD_LOG, 0).await;
    assert_no_more(&bin, TONE_LOG, 0).await;
    // Notifications have no config switch of their own; failures still notify.
    wait_for(&bin, NOTIFICATION_LOG, 1).await;
    assert!(effects.take_warnings().is_empty());
}

#[tokio::test]
async fn effects_shell_calls_do_not_block_the_caller() {
    let (_dir, paths, bin) = setup();
    // Both helpers take two seconds; spawning must return long before that.
    script(
        &bin,
        "omarchy",
        &format!(
            "sleep 2\nprintf '%s\\n' \"$*\" >> {}",
            sh_quote(&bin.join(OSD_LOG))
        ),
    );
    script(
        &bin,
        "pw-play",
        &format!(
            "sleep 2\nprintf '%s\\n' \"$*\" >> {}",
            sh_quote(&bin.join(TONE_LOG))
        ),
    );
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, true), &paths, &bin, &clock);

    let started = Instant::now();
    effects.listening().await;
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(1_500),
        "listening awaited a helper for {elapsed:?}"
    );
}

#[tokio::test]
async fn effects_panel_pushes_a_versioned_document_only_when_installed() {
    let (_dir, paths, bin) = setup();
    install_shell(&bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, true), &paths, &bin, &clock);

    let recording = Snapshot {
        phase: Phase::Recording,
        elapsed: Duration::from_secs(1),
        phase_elapsed: Duration::from_secs(1),
        model: "scribe_v3_live".to_string(),
        last_error: None,
        last_transcript: Some("merhaba dünya".to_string()),
        spool: None,
    };

    // No plugin manifest: the daemon must not touch the shell at all.
    effects.panel(&recording).await;
    assert_no_more(&bin, PANEL_LOG, 0).await;

    let plugin = paths.config_home.join("omarchy/plugins/scribe.panel");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("manifest.json"), "{}").unwrap();

    effects.panel(&recording).await;
    let calls = wait_for(&bin, PANEL_LOG, 1).await;
    assert!(
        calls[0].starts_with("-q scribe.panel update "),
        "{}",
        calls[0]
    );
    assert!(calls[0].contains(r#""version":1"#), "{}", calls[0]);
    assert!(calls[0].contains(r#""phase":"recording""#), "{}", calls[0]);
    assert!(
        calls[0].contains(r#""transcript":"merhaba dünya""#),
        "{}",
        calls[0]
    );

    // The same snapshot again is a no-op; a phase change is a new document.
    effects.panel(&recording).await;
    assert_no_more(&bin, PANEL_LOG, 1).await;
    let idle = Snapshot {
        phase: Phase::Idle,
        last_transcript: Some("merhaba dünya".to_string()),
        ..recording
    };
    effects.panel(&idle).await;
    let calls = wait_for(&bin, PANEL_LOG, 2).await;
    assert!(calls[1].contains(r#""phase":"idle""#), "{}", calls[1]);
}

#[tokio::test]
async fn effects_hud_is_summoned_and_follows_the_voice() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    install_hud(&paths, &bin);
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);

    effects.listening().await;

    // The first call is the availability probe, the second opens the panel.
    let calls = wait_for(&bin, SHELL_LOG, 2).await;
    assert_eq!(calls[0], "scribe.hud ping");
    assert!(
        calls[1].starts_with("-q shell summon scribe.panel "),
        "{}",
        calls[1]
    );
    let doc = call_json(&calls[1], 4);
    assert_eq!(doc["phase"], "listening");
    assert_eq!(doc["message"], "Listening…");
    assert_eq!(doc["level"], 0.0);
    assert!(doc.get("duration").is_none(), "{}", calls[1]);
    assert_no_more(&bin, OSD_LOG, 0).await;

    // A partial only updates the local card: the level document carries it.
    effects.partial("hello").await;
    assert_no_more(&bin, SHELL_LOG, 2).await;

    clock.advance(Duration::from_millis(100));
    effects.level(&[16_000; 1_600]).await;
    let calls = wait_for(&bin, SHELL_LOG, 3).await;
    assert!(
        calls[2].starts_with("-q scribe.hud update "),
        "{}",
        calls[2]
    );
    let doc = call_json(&calls[2], 3);
    assert_eq!(doc["phase"], "recording");
    assert_eq!(doc["message"], "…hello");
    assert_eq!(doc["level"], 1.0);

    // The level is throttled to one document per LEVEL_INTERVAL.
    effects.level(&[16_000; 1_600]).await;
    assert_no_more(&bin, SHELL_LOG, 3).await;
    clock.advance(Duration::from_millis(80));
    effects.level(&[16_000; 1_600]).await;
    wait_for(&bin, SHELL_LOG, 4).await;

    // A phase change summons again, so a shell restart cannot lose the card,
    // and processing shows the braid at rest.
    effects.transcribing().await;
    let calls = wait_for(&bin, SHELL_LOG, 5).await;
    assert!(
        calls[4].starts_with("-q shell summon scribe.panel "),
        "{}",
        calls[4]
    );
    let doc = call_json(&calls[4], 4);
    assert_eq!(doc["phase"], "transcribing");
    assert_eq!(doc["message"], "Transcribing…");
    assert_eq!(doc["level"], 0.0);

    effects.done().await;
    let calls = wait_for(&bin, SHELL_LOG, 6).await;
    assert!(
        calls[5].starts_with("-q scribe.hud update "),
        "{}",
        calls[5]
    );
    let doc = call_json(&calls[5], 3);
    assert_eq!(doc["phase"], "done");
    assert_eq!(doc["message"], "Done");
    assert_eq!(doc["duration"], 800);
    assert_no_more(&bin, OSD_LOG, 0).await;
}

#[tokio::test]
async fn effects_hud_falls_back_to_the_osd_when_the_plugin_is_disabled() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    install_hud(&paths, &bin);
    fs::create_dir_all(paths.config_home.join("omarchy")).unwrap();
    fs::write(
        paths.config_home.join("omarchy/shell.json"),
        r#"{"disabledPlugins":["scribe.panel"]}"#,
    )
    .unwrap();

    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);
    effects.listening().await;

    let osd = wait_for(&bin, OSD_LOG, 1).await;
    assert_eq!(osd[0], "osd -i microphone -m Listening… -d 0");
    assert_no_more(&bin, SHELL_LOG, 0).await;
}

#[tokio::test]
async fn effects_hud_falls_back_to_the_osd_when_the_shell_never_answers() {
    let (_dir, paths, bin) = setup();
    install_osd(&bin);
    install_hud(&paths, &bin);
    // A shell that logs but never answers the ping: the panel did not load.
    script(
        &bin,
        "omarchy-shell",
        &format!(
            "printf '%s\\n' \"$*\" >> {}",
            sh_quote(&bin.join(SHELL_LOG))
        ),
    );

    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(true, false), &paths, &bin, &clock);
    effects.listening().await;

    let osd = wait_for(&bin, OSD_LOG, 1).await;
    assert_eq!(osd[0], "osd -i microphone -m Listening… -d 0");
    let calls = wait_for(&bin, SHELL_LOG, 1).await;
    assert_eq!(calls[0], "scribe.hud ping");
}

#[tokio::test]
async fn a_finished_dictation_is_written_to_the_history_file() {
    let (_dir, paths, bin) = setup();
    let clock = Arc::new(ManualClock::new());
    let effects = effects(&config(false, false), &paths, &bin, &clock);

    effects
        .history("merhaba dünya", Duration::from_millis(1_500))
        .await;

    let (history, warnings) = scribe::history::History::open(paths.history_file());
    assert!(warnings.is_empty());
    assert_eq!(history.len(), 1);
    let entry = &history.entries()[0];
    assert_eq!(entry.text, "merhaba dünya");
    assert_eq!(entry.duration_ms, 1_500);
    assert_eq!(entry.model, "scribe_v3_live");
    assert_eq!(entry.language, "auto");
    assert_eq!(entry.ended_at - entry.started_at, 1_500);

    // Empty text is not a dictation.
    effects.history("   ", Duration::from_secs(1)).await;
    assert_eq!(
        scribe::history::History::open(paths.history_file()).0.len(),
        1
    );

    // `history = false` writes nothing.
    let off = Effects::new(
        &Config {
            history: false,
            ..config(false, false)
        },
        &paths,
    );
    off.history("gizli", Duration::from_secs(1)).await;
    assert_eq!(
        scribe::history::History::open(paths.history_file()).0.len(),
        1
    );
}
