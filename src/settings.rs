//! The small settings surface the panel edits (T26).
//!
//! Every value the panel may change lives in `config.toml`. Writing that file
//! with a fresh document would throw away the user's comments, ordering and
//! keys this build does not know about, so this module edits the parsed
//! document in place (`toml_edit`), validates the result as a whole with the
//! same parser the daemon uses, and only then replaces the file through a
//! temporary file and `rename`.
//!
//! A rejected value never reaches the disk and never changes the daemon's
//! running config: the daemon keeps the config it started with, and applying a
//! successful write is a restart.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use toml_edit::{DocumentMut, value as toml_value};

use crate::config::{Config, InjectMode};

/// The keys `settings_set` accepts. Anything else is rejected, including keys
/// that exist in the file: the panel edits this list and nothing more.
pub const FIELDS: [&str; 7] = [
    "model",
    "language",
    "commit",
    "vad_silence_threshold_secs",
    "inject",
    "osd",
    "tones",
];

/// One value as the CLI and the panel send it: always a string on the wire,
/// parsed by key here so the daemon holds the only validation rules.
pub type Changes = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsSnapshot {
    /// The file these values came from.
    pub path: String,
    pub model: String,
    pub language: String,
    pub commit: String,
    pub vad_silence_threshold_secs: f64,
    pub inject: String,
    pub osd: bool,
    pub tones: bool,
    /// Whether an API key is present. The key itself is never part of this
    /// document.
    pub key_present: bool,
}

impl SettingsSnapshot {
    pub fn from_config(config: &Config, path: &Path, key_present: bool) -> Self {
        Self {
            path: path.display().to_string(),
            model: config.model.clone(),
            language: config.language.clone(),
            commit: config.commit.clone(),
            vad_silence_threshold_secs: config.vad_silence_threshold_secs,
            inject: inject_name(config.inject).to_string(),
            osd: config.osd,
            tones: config.tones,
            key_present,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SettingsError {
    #[error("{0}")]
    Invalid(String),
    #[error("cannot write {path}: {message}")]
    Write { path: String, message: String },
}

impl SettingsError {
    fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

/// Validate `key = raw` against the documented values and return the edit to
/// apply. This is the only place a setting is judged.
enum Edit {
    Text(String),
    Number(f64),
    Bool(bool),
}

fn parse_inject(raw: &str) -> Result<InjectMode, SettingsError> {
    match raw {
        "auto" => Ok(InjectMode::Auto),
        "live" => Ok(InjectMode::Live),
        "deferred" => Ok(InjectMode::Deferred),
        other => Err(SettingsError::invalid(format!(
            "inject must be auto, live or deferred, not `{other}`"
        ))),
    }
}

fn inject_name(mode: InjectMode) -> &'static str {
    match mode {
        InjectMode::Auto => "auto",
        InjectMode::Live => "live",
        InjectMode::Deferred => "deferred",
    }
}

fn edit_for(key: &str, raw: &str) -> Result<Edit, SettingsError> {
    let raw = raw.trim();
    match key {
        "model" => {
            let valid = !raw.is_empty()
                && raw.len() <= 64
                && raw
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'));
            if !valid {
                return Err(SettingsError::invalid(format!(
                    "model must be 1-64 characters of letters, digits, `.`, `_` or `-`, not `{raw}`"
                )));
            }
            Ok(Edit::Text(raw.to_string()))
        }
        "language" => {
            let auto = raw.eq_ignore_ascii_case("auto");
            let code =
                (2..=3).contains(&raw.len()) && raw.chars().all(|ch| ch.is_ascii_alphabetic());
            if !auto && !code {
                return Err(SettingsError::invalid(format!(
                    "language must be `auto` or a 2-3 letter code such as `tr`, not `{raw}`"
                )));
            }
            Ok(Edit::Text(if auto {
                "auto".to_string()
            } else {
                raw.to_string()
            }))
        }
        "commit" => match raw {
            "vad" | "manual" => Ok(Edit::Text(raw.to_string())),
            other => Err(SettingsError::invalid(format!(
                "commit must be `vad` or `manual`, not `{other}`"
            ))),
        },
        "vad_silence_threshold_secs" => {
            let number: f64 = raw.parse().map_err(|_| {
                SettingsError::invalid(format!(
                    "vad_silence_threshold_secs must be a number, not `{raw}`"
                ))
            })?;
            if !number.is_finite() || !(0.0..=10.0).contains(&number) {
                return Err(SettingsError::invalid(
                    "vad_silence_threshold_secs must be between 0 and 10 seconds",
                ));
            }
            Ok(Edit::Number(number))
        }
        "inject" => parse_inject(raw).map(|mode| Edit::Text(inject_name(mode).to_string())),
        "osd" | "tones" => match raw.to_ascii_lowercase().as_str() {
            "true" => Ok(Edit::Bool(true)),
            "false" => Ok(Edit::Bool(false)),
            other => Err(SettingsError::invalid(format!(
                "{key} must be `true` or `false`, not `{other}`"
            ))),
        },
        other => Err(SettingsError::invalid(format!(
            "unknown setting `{other}`; the panel edits {}",
            FIELDS.join(", ")
        ))),
    }
}

/// Apply `changes` to the config at `config_path` atomically.
///
/// The file is parsed as a TOML document, each key is validated and set, the
/// whole document is parsed as a [`Config`] (so an edit can never make the
/// daemon's own config invalid), and only then is it written. On any error the
/// file is untouched.
pub fn apply(config_path: &Path, changes: &Changes) -> Result<Config, SettingsError> {
    if changes.is_empty() {
        return Err(SettingsError::invalid("no settings to change"));
    }

    let text = match fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(SettingsError::Write {
                path: config_path.display().to_string(),
                message: error.to_string(),
            });
        }
    };
    let mut doc: DocumentMut = text.parse().map_err(|error| {
        SettingsError::invalid(format!(
            "{} is not valid TOML ({error}); fix it by hand first",
            config_path.display()
        ))
    })?;

    for (key, raw) in changes {
        match edit_for(key, raw)? {
            Edit::Text(text) => doc[key] = toml_value(text),
            Edit::Number(number) => doc[key] = toml_value(number),
            Edit::Bool(flag) => doc[key] = toml_value(flag),
        }
    }

    let rendered = doc.to_string();
    let config: Config = toml::from_str(&rendered).map_err(|error| {
        SettingsError::invalid(format!(
            "that change would make the config invalid: {error}"
        ))
    })?;

    write_atomic(config_path, &rendered).map_err(|error| SettingsError::Write {
        path: config_path.display().to_string(),
        message: error.to_string(),
    })?;
    Ok(config)
}

/// Replace `path` with `text`, mode 0600, through a temporary file in the same
/// directory so a crash leaves either the old file or the new one.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("config path has no parent"))?;
    fs::create_dir_all(parent)?;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;

    let temp = path.with_extension("toml.tmp");
    let _ = fs::remove_file(&temp);
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        if !text.ends_with('\n') {
            file.write_all(b"\n")?;
        }
        file.sync_all()?;
    }
    fs::rename(&temp, path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// The settings file the daemon watches, resolved once at startup.
#[derive(Debug, Clone)]
pub struct SettingsSource {
    pub config_path: PathBuf,
    pub key_present: bool,
    /// Restart the user unit after a successful write. Off in tests, which
    /// must never touch the daemon of the machine running them.
    pub restart: bool,
}

impl SettingsSource {
    pub fn new(config_path: PathBuf, key_present: bool) -> Self {
        Self {
            config_path,
            key_present,
            restart: false,
        }
    }

    /// Ask the daemon to restart itself so a saved change takes effect.
    pub fn restarting(mut self, restart: bool) -> Self {
        self.restart = restart;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_accepts_the_documented_values() {
        assert!(edit_for("model", "scribe_v3_live").is_ok());
        assert!(edit_for("language", "auto").is_ok());
        assert!(edit_for("language", "tr").is_ok());
        assert!(edit_for("language", "tr-TR").is_err());
        assert!(edit_for("commit", "vad").is_ok());
        assert!(edit_for("commit", "manual").is_ok());
        assert!(edit_for("vad_silence_threshold_secs", "0").is_ok());
        assert!(edit_for("vad_silence_threshold_secs", "10").is_ok());
        assert!(edit_for("inject", "deferred").is_ok());
        assert!(edit_for("osd", "false").is_ok());
        assert!(edit_for("tones", "TRUE").is_ok());
    }

    #[test]
    fn validation_rejects_bad_values_with_a_readable_message() {
        for (key, raw) in [
            ("model", ""),
            ("model", "a b"),
            ("language", "turkish"),
            ("commit", "auto"),
            ("vad_silence_threshold_secs", "11"),
            ("vad_silence_threshold_secs", "-1"),
            ("vad_silence_threshold_secs", "nan"),
            ("vad_silence_threshold_secs", "soon"),
            ("inject", "sometimes"),
            ("osd", "yes"),
            ("history", "false"),
        ] {
            assert!(
                edit_for(key, raw).is_err(),
                "{key}={raw} should be rejected"
            );
        }
    }

    #[test]
    fn snapshot_has_no_secret() {
        let config = Config::default();
        let snapshot = SettingsSnapshot::from_config(&config, Path::new("/x/config.toml"), true);
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(snapshot.key_present);
        assert!(json.contains("key_present"));
        assert!(!json.contains("sk_"));
    }

    #[test]
    fn empty_changes_are_rejected() {
        let error = apply(Path::new("/nonexistent/config.toml"), &Changes::new()).unwrap_err();
        assert!(matches!(error, SettingsError::Invalid(_)));
    }
}
