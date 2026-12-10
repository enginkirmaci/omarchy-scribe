use std::collections::BTreeMap;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: BTreeMap<String, String>,
}

impl Env {
    pub fn from_process() -> Self {
        Self {
            vars: std::env::vars().collect(),
        }
    }

    pub fn new<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            vars: pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }
}

#[derive(Debug, Error)]
pub enum PathsError {
    #[error("HOME is not set and no XDG directory override exists")]
    NoHome,
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_home: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub key_file: PathBuf,
    pub legacy_key_file: PathBuf,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub runtime_dir: Option<PathBuf>,
    pub language_file: PathBuf,
}

impl Paths {
    pub fn discover(env: &Env) -> Result<Self, PathsError> {
        let home = env
            .get("HOME")
            .map(PathBuf::from)
            .ok_or(PathsError::NoHome)?;
        let config_home = env
            .get("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let state_home = env
            .get("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        let config_dir = config_home.join("omarchy-scribe");
        let state_dir = state_home.join("omarchy-scribe");
        let data_home = env
            .get("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let data_dir = data_home.join("omarchy-scribe");
        let language_file = env
            .get("OMARCHY_LANGUAGE_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| config_home.join("omarchy/language"));
        let runtime_dir = env.get("XDG_RUNTIME_DIR").map(PathBuf::from);

        Ok(Self {
            config_file: config_dir.join("config.toml"),
            key_file: config_dir.join("api-key"),
            legacy_key_file: config_home.join("elevenlabs/api-key"),
            config_home,
            config_dir,
            state_dir,
            data_dir,
            runtime_dir,
            language_file,
        })
    }

    pub fn recordings_dir(&self) -> PathBuf {
        self.state_dir.join("recordings")
    }

    /// The dictation history file, under `$XDG_DATA_HOME`.
    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join(crate::history::FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_overrides_are_used() {
        let env = Env::new([
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_STATE_HOME", "/state"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_RUNTIME_DIR", "/run/u"),
        ]);
        let paths = Paths::discover(&env).unwrap();
        assert_eq!(
            paths.config_file,
            PathBuf::from("/cfg/omarchy-scribe/config.toml")
        );
        assert_eq!(paths.key_file, PathBuf::from("/cfg/omarchy-scribe/api-key"));
        assert_eq!(
            paths.legacy_key_file,
            PathBuf::from("/cfg/elevenlabs/api-key")
        );
        assert_eq!(paths.state_dir, PathBuf::from("/state/omarchy-scribe"));
        assert_eq!(
            paths.history_file(),
            PathBuf::from("/data/omarchy-scribe/history.json")
        );
        assert_eq!(paths.language_file, PathBuf::from("/cfg/omarchy/language"));
        assert_eq!(paths.runtime_dir, Some(PathBuf::from("/run/u")));
        assert_eq!(
            paths.recordings_dir(),
            PathBuf::from("/state/omarchy-scribe/recordings")
        );
    }

    #[test]
    fn home_fallback_is_used() {
        let env = Env::new([("HOME", "/home/u")]);
        let paths = Paths::discover(&env).unwrap();
        assert_eq!(
            paths.config_file,
            PathBuf::from("/home/u/.config/omarchy-scribe/config.toml")
        );
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/u/.local/state/omarchy-scribe")
        );
        assert_eq!(
            paths.history_file(),
            PathBuf::from("/home/u/.local/share/omarchy-scribe/history.json")
        );
        assert_eq!(
            paths.language_file,
            PathBuf::from("/home/u/.config/omarchy/language")
        );
    }
}
