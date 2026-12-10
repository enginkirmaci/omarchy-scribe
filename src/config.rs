use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

use crate::paths::Paths;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMode {
    #[default]
    Auto,
    Live,
    Deferred,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardMode {
    #[default]
    Keep,
    Restore,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub model: String,
    pub language: String,
    pub commit: String,
    pub vad_silence_threshold_secs: f64,
    pub inject: InjectMode,
    pub live_preedit: bool,
    pub hold_live: bool,
    pub commit_timeout_ms: u64,
    pub clipboard: ClipboardMode,
    pub paste_settle_ms: u64,
    pub osd: bool,
    pub tones: bool,
    pub max_session_secs: u64,
    pub keep_audio: bool,
    pub history: bool,
    pub history_retention_days: u64,
    pub history_retention_entries: usize,
    pub key_file: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: "scribe_v3_live".to_string(),
            language: "auto".to_string(),
            commit: "vad".to_string(),
            vad_silence_threshold_secs: 1.0,
            inject: InjectMode::Auto,
            live_preedit: true,
            hold_live: true,
            commit_timeout_ms: 500,
            clipboard: ClipboardMode::Keep,
            paste_settle_ms: 250,
            osd: true,
            tones: true,
            max_session_secs: 600,
            keep_audio: false,
            history: true,
            history_retention_days: crate::history::DEFAULT_RETENTION_DAYS,
            history_retention_entries: crate::history::DEFAULT_RETENTION_ENTRIES,
            key_file: None,
        }
    }
}

#[derive(Debug, Error)]
#[error("{path}: {message}")]
pub struct ConfigError {
    pub path: PathBuf,
    pub message: String,
}

impl ConfigError {
    fn new(path: &Path, message: impl Into<String>) -> Self {
        Self {
            path: path.to_path_buf(),
            message: one_line(&message.into()),
        }
    }
}

fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Config {
    /// Load the config file. A missing file is valid and yields defaults.
    /// Warnings never contain a key; they are meant for `doctor` and stderr.
    pub fn load(path: &Path) -> Result<(Self, Vec<String>), ConfigError> {
        if !path.exists() {
            return Ok((Self::default(), Vec::new()));
        }

        let text = fs::read_to_string(path)
            .map_err(|error| ConfigError::new(path, format!("cannot read: {error}")))?;
        let mut config: Self = toml::from_str(&text)
            .map_err(|error| ConfigError::new(path, format!("invalid TOML: {error}")))?;
        let mut warnings = Vec::new();

        warn_if_readable(path, &mut warnings);

        if config.commit_timeout_ms < 100 {
            warnings.push(format!(
                "{}: commit_timeout_ms {} is below 100 ms; using 100",
                path.display(),
                config.commit_timeout_ms
            ));
            config.commit_timeout_ms = 100;
        } else if config.commit_timeout_ms > 5_000 {
            warnings.push(format!(
                "{}: commit_timeout_ms {} is above 5000 ms; using 5000",
                path.display(),
                config.commit_timeout_ms
            ));
            config.commit_timeout_ms = 5_000;
        }

        if config.history_retention_days == 0 || config.history_retention_days > 3_650 {
            warnings.push(format!(
                "{}: history_retention_days {} is outside 1..=3650; using {}",
                path.display(),
                config.history_retention_days,
                crate::history::DEFAULT_RETENTION_DAYS
            ));
            config.history_retention_days = crate::history::DEFAULT_RETENTION_DAYS;
        }

        if config.history_retention_entries == 0 || config.history_retention_entries > 100_000 {
            warnings.push(format!(
                "{}: history_retention_entries {} is outside 1..=100000; using {}",
                path.display(),
                config.history_retention_entries,
                crate::history::DEFAULT_RETENTION_ENTRIES
            ));
            config.history_retention_entries = crate::history::DEFAULT_RETENTION_ENTRIES;
        }

        if !config.vad_silence_threshold_secs.is_finite() || config.vad_silence_threshold_secs < 0.0
        {
            return Err(ConfigError::new(
                path,
                "vad_silence_threshold_secs must be a finite, non-negative number",
            ));
        }

        Ok((config, warnings))
    }

    /// The daemon must start even with a broken config; T14/T15 expose the
    /// error in status while keeping defaults.
    pub fn load_or_default(path: &Path) -> (Self, Vec<String>, Option<String>) {
        match Self::load(path) {
            Ok((config, warnings)) => (config, warnings, None),
            Err(error) => (Self::default(), Vec::new(), Some(error.to_string())),
        }
    }

    /// Resolve `language = auto` from the Omarchy language file. `en` means
    /// "let the API detect"; an explicit ISO code is passed through.
    pub fn resolved_language(&self, paths: &Paths) -> Option<String> {
        if !self.language.eq_ignore_ascii_case("auto") {
            return Some(self.language.clone());
        }

        let raw = fs::read_to_string(&paths.language_file).ok()?;
        let code = raw.lines().next()?.trim();
        if code.is_empty() {
            return None;
        }
        let base = code
            .split(['-', '_'])
            .next()
            .unwrap_or(code)
            .to_ascii_lowercase();
        if base == "en" { None } else { Some(base) }
    }
}

fn warn_if_readable(path: &Path, warnings: &mut Vec<String>) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = fs::metadata(path) {
            let mode = metadata.permissions().mode();
            if mode & 0o077 != 0 {
                warnings.push(format!(
                    "{}: mode {:o} is readable by group/other; use 0600",
                    path.display(),
                    mode & 0o777
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;
    use std::io::Write;

    fn temp_paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);
        let paths = Paths::discover(&env).unwrap();
        (dir, paths)
    }

    #[test]
    fn defaults_match_the_plan() {
        let (dir, paths) = temp_paths();
        let (config, warnings) = Config::load(&paths.config_file).unwrap();
        assert_eq!(config.model, "scribe_v3_live");
        assert_eq!(config.inject, InjectMode::Auto);
        assert!(config.live_preedit);
        assert!(config.hold_live);
        assert_eq!(config.clipboard, ClipboardMode::Keep);
        assert_eq!(config.commit_timeout_ms, 500);
        assert!(warnings.is_empty());
        drop(dir);
    }

    #[test]
    fn unknown_key_is_an_error_with_the_key_name() {
        let (dir, paths) = temp_paths();
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.config_file, "inject = \"auto\"\nunknown_key = 1\n").unwrap();
        let error = Config::load(&paths.config_file).unwrap_err().to_string();
        assert!(error.contains("unknown_key"), "{error}");
        drop(dir);
    }

    #[test]
    fn invalid_enum_and_timeout_are_handled() {
        let (dir, paths) = temp_paths();
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.config_file, "inject = \"sometimes\"\n").unwrap();
        assert!(Config::load(&paths.config_file).is_err());

        fs::write(&paths.config_file, "clipboard = \"always\"\n").unwrap();
        assert!(Config::load(&paths.config_file).is_err());

        fs::write(&paths.config_file, "inject = [\n").unwrap();
        assert!(Config::load(&paths.config_file).is_err());

        fs::write(&paths.config_file, "commit_timeout_ms = 20\n").unwrap();
        let (config, warnings) = Config::load(&paths.config_file).unwrap();
        assert_eq!(config.commit_timeout_ms, 100);
        assert!(warnings.iter().any(|w| w.contains("commit_timeout_ms")));
        drop(dir);
    }

    #[test]
    fn readable_config_warns_without_reading_any_secret() {
        let (dir, paths) = temp_paths();
        fs::create_dir_all(&paths.config_dir).unwrap();
        let mut file = fs::File::create(&paths.config_file).unwrap();
        file.write_all(b"inject = \"deferred\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&paths.config_file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let (config, warnings) = Config::load(&paths.config_file).unwrap();
        assert_eq!(config.inject, InjectMode::Deferred);
        assert!(warnings.iter().any(|w| w.contains("0600")));
        drop(dir);
    }

    #[test]
    fn auto_language_maps_to_iso_and_english_is_omitted() {
        let (dir, paths) = temp_paths();
        fs::create_dir_all(paths.language_file.parent().unwrap()).unwrap();
        fs::write(&paths.language_file, "tr-TR\n").unwrap();
        let (config, _) = Config::load(&paths.config_file).unwrap();
        assert_eq!(config.resolved_language(&paths).as_deref(), Some("tr"));

        fs::write(&paths.language_file, "en\n").unwrap();
        assert_eq!(config.resolved_language(&paths), None);

        let mut explicit = config.clone();
        explicit.language = "de".to_string();
        assert_eq!(explicit.resolved_language(&paths).as_deref(), Some("de"));
        drop(dir);
    }
}
