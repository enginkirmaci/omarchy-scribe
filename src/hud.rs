//! The animated dictation HUD's voice level and payloads.
//!
//! The HUD is drawn by `share/panel/Hud.qml`, which the Omarchy shell loads as
//! the panel entry point of the Scribe plugin. The daemon only sends it small
//! JSON documents: the phase, the line to show and a 0..1 voice level. This
//! module owns the level math and the document, so the shell never sees audio
//! or a transcript it does not already show on screen.
//!
//! The level follows Hex's dot scope: the recent peak is the reference, the
//! gate sits 24 dB under it (and never under 16 dB above the −60 dB floor), and
//! silence is zero rather than a whisper. A chunk is 100 ms of 16 kHz mono
//! audio, so this costs a few thousand multiply-adds per second.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::paths::Paths;

/// The plugin id the shell knows the Scribe surfaces by.
pub const PLUGIN_ID: &str = "scribe.panel";
/// The IPC target the HUD panel registers. The bar widget already owns
/// `scribe.panel`, so the two surfaces have separate methods.
pub const IPC_TARGET: &str = "scribe.hud";
/// Where the panel entry point is installed, under `$XDG_CONFIG_HOME`.
pub const ENTRY: &str = "omarchy/plugins/scribe.panel/hud/Hud.qml";
/// Omarchy's own plugin list, which says whether the shell ever mounts the HUD.
pub const SHELL_CONFIG: &str = "omarchy/shell.json";
/// Loudness the meter treats as the floor.
pub const FLOOR_DB: f32 = -60.0;
/// Dynamic range from the gate to a full braid.
pub const RANGE_DB: f32 = 24.0;
/// The gate never sits closer than this to the room: 16 dB above the floor.
pub const GATE_FLOOR_DB: f32 = FLOOR_DB + 16.0;
/// A 24 dB peak decays over three seconds.
pub const PEAK_RELEASE_DB_PER_S: f32 = 8.0;
/// How often the level is pushed to the shell while recording.
pub const LEVEL_INTERVAL: Duration = Duration::from_millis(80);

/// The document the panel's `show`/`update` methods receive.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HudPayload<'a> {
    pub phase: &'a str,
    pub message: &'a str,
    /// Rounded to thousandths so two equal frames produce the same string and
    /// a test can assert an exact document.
    pub level: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub duration: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl<'a> HudPayload<'a> {
    pub fn new(phase: &'a str, message: &'a str, level: f32, duration: u32) -> Self {
        let level = (level.clamp(0.0, 1.0) * 1000.0).round() / 1000.0;
        Self {
            phase,
            message,
            level,
            duration,
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// True when the HUD panel is installed and the shell will mount it.
///
/// A plugin directory that exists but is listed in `disabledPlugins` is not a
/// reason to show nothing: the daemon then keeps the stock OSD card. The same
/// goes for an unreadable shell config, which is not ours to guess at.
pub fn available(paths: &Paths) -> bool {
    entry_path(paths).is_file() && !plugin_disabled(&paths.config_home.join(SHELL_CONFIG))
}

pub fn entry_path(paths: &Paths) -> PathBuf {
    paths.config_home.join(ENTRY)
}

fn plugin_disabled(shell_config: &Path) -> bool {
    let Ok(raw) = std::fs::read(shell_config) else {
        return false;
    };
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return false;
    };
    document
        .get("disabledPlugins")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|ids| {
            ids.iter()
                .any(|id| id.as_str().is_some_and(|id| id == PLUGIN_ID))
        })
}

/// The recent-peak meter the braid follows.
#[derive(Debug, Clone)]
pub struct LevelMeter {
    peak_db: f32,
    last: Option<std::time::Instant>,
    level: f32,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl LevelMeter {
    pub fn new() -> Self {
        Self {
            peak_db: FLOOR_DB,
            last: None,
            level: 0.0,
        }
    }

    /// Fold one chunk in and return the new 0..1 level.
    ///
    /// `now` is the monotonic clock, so the peak releases at a wall rate even
    /// when a test feeds chunks faster than real time.
    pub fn push(&mut self, samples: &[i16], now: std::time::Instant) -> f32 {
        let db = chunk_dbfs(samples);
        let elapsed = match self.last {
            Some(last) => now.saturating_duration_since(last).as_secs_f32().min(0.5),
            None => 0.1,
        };
        self.last = Some(now);
        self.peak_db = (self.peak_db - PEAK_RELEASE_DB_PER_S * elapsed)
            .max(db)
            .max(FLOOR_DB);
        let gate = (self.peak_db - RANGE_DB).max(GATE_FLOOR_DB);
        self.level = ((db - gate) / RANGE_DB).clamp(0.0, 1.0);
        self.level
    }

    /// The last level, for a card that changes phase between audio chunks.
    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// RMS of a chunk in dBFS, clamped to the meter's floor.
///
/// `pw-record` gives 16-bit signed samples; a full-scale sine sits near −3 dB.
pub fn chunk_dbfs(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return FLOOR_DB;
    }
    let sum: f64 = samples
        .iter()
        .map(|sample| {
            let value = f64::from(*sample) / 32768.0;
            value * value
        })
        .sum();
    let rms = (sum / samples.len() as f64).sqrt();
    if rms <= 1e-6 {
        return FLOOR_DB;
    }
    (20.0 * rms.log10()).clamp(f64::from(FLOOR_DB), 0.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sine(amplitude: f32, samples: usize) -> Vec<i16> {
        (0..samples)
            .map(|index| {
                let phase = std::f32::consts::TAU * 440.0 * index as f32 / 16_000.0;
                (amplitude * phase.sin() * 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn silence_and_empty_chunks_sit_on_the_floor() {
        assert_eq!(chunk_dbfs(&[]), FLOOR_DB);
        assert_eq!(chunk_dbfs(&[0; 1600]), FLOOR_DB);
    }

    #[test]
    fn a_full_scale_sine_is_about_three_db_below_zero() {
        let db = chunk_dbfs(&sine(1.0, 1600));
        assert!((-3.5..=-2.5).contains(&db), "dB = {db}");
    }

    #[test]
    fn the_recent_peak_makes_a_quiet_voice_fill_the_braid() {
        let start = Instant::now();
        let mut meter = LevelMeter::new();
        // A loud opening sets the reference, then a voice 12 dB under it: the
        // gate is 24 dB under the peak, so that voice is halfway up.
        let loud = meter.push(&sine(0.5, 1600), start);
        assert!(loud > 0.99, "level = {loud}");
        let quiet = meter.push(&sine(0.125, 1600), start + Duration::from_millis(100));
        assert!((0.45..0.55).contains(&quiet), "level = {quiet}");
    }

    #[test]
    fn silence_after_a_peak_drops_to_zero_and_the_peak_releases() {
        let start = Instant::now();
        let mut meter = LevelMeter::new();
        meter.push(&sine(0.5, 1600), start);
        let mut now = start;
        for _ in 0..10 {
            now += Duration::from_millis(100);
            let level = meter.push(&[0; 1600], now);
            assert_eq!(level, 0.0);
        }
        // Eight dB per second over a second: the peak fell but is still far
        // above the floor.
        assert!(meter.peak_db < -15.0, "peak = {}", meter.peak_db);
        assert!(meter.peak_db > -19.0, "peak = {}", meter.peak_db);
    }

    #[test]
    fn payloads_are_compact_and_round_the_level() {
        let payload = HudPayload::new("recording", "merhaba", 0.42356, 0);
        assert_eq!(
            payload.to_json().unwrap(),
            r#"{"phase":"recording","message":"merhaba","level":0.424}"#
        );
        let final_payload = HudPayload::new("done", "Done", 0.0, 800);
        assert_eq!(
            final_payload.to_json().unwrap(),
            r#"{"phase":"done","message":"Done","level":0.0,"duration":800}"#
        );
    }

    #[test]
    fn quotes_and_newlines_in_a_partial_stay_one_json_string() {
        let payload = HudPayload::new("recording", "a \"quote\"\nnext", 0.5, 0);
        let raw = payload.to_json().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["message"], "a \"quote\"\nnext");
    }

    #[test]
    fn a_disabled_plugin_falls_back_to_the_osd() {
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().join("home");
        let config = home.join(".config");
        std::fs::create_dir_all(config.join("omarchy/plugins/scribe.panel/hud")).unwrap();
        std::fs::write(
            config.join("omarchy/plugins/scribe.panel/hud/Hud.qml"),
            "Item {}",
        )
        .unwrap();
        let env = crate::paths::Env::new([("HOME", home.to_string_lossy())]);
        let paths = Paths::discover(&env).unwrap();
        assert!(available(&paths));

        std::fs::write(
            config.join("omarchy/shell.json"),
            r#"{"disabledPlugins":["omarchy.idle","scribe.panel"]}"#,
        )
        .unwrap();
        assert!(!available(&paths));

        std::fs::write(
            config.join("omarchy/shell.json"),
            r#"{"disabledPlugins":["omarchy.idle"]}"#,
        )
        .unwrap();
        assert!(available(&paths));

        // An unreadable config is not a reason to hide the HUD.
        std::fs::write(config.join("omarchy/shell.json"), "not json").unwrap();
        assert!(available(&paths));
    }
}
