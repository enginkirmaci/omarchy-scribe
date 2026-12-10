use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::paths::{Env, Paths};

const ENV_KEY: &str = "ELEVENLABS_API_KEY";

#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into().trim().to_string();
        if value.is_empty() {
            None
        } else {
            Some(Self(value))
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Env,
    Configured,
    Default,
    Legacy,
}

impl fmt::Display for KeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Env => ENV_KEY,
            Self::Configured => "configured key_file",
            Self::Default => "~/.config/omarchy-scribe/api-key",
            Self::Legacy => "~/.config/elevenlabs/api-key",
        };
        f.write_str(name)
    }
}

#[derive(Debug, Clone, Default)]
pub struct LoadedKey {
    pub key: Option<ApiKey>,
    pub source: Option<KeySource>,
    pub warnings: Vec<String>,
}

pub fn load(paths: &Paths, config: &Config, env: &Env) -> LoadedKey {
    let mut warnings = Vec::new();

    if let Some(value) = env.get(ENV_KEY) {
        if let Some(key) = ApiKey::new(value) {
            return LoadedKey {
                key: Some(key),
                source: Some(KeySource::Env),
                warnings,
            };
        }
    }

    let mut candidates: Vec<(KeySource, PathBuf)> = Vec::new();
    if let Some(path) = &config.key_file {
        let path = if path.is_absolute() {
            path.clone()
        } else {
            paths.config_dir.join(path)
        };
        candidates.push((KeySource::Configured, path));
    }
    candidates.push((KeySource::Default, paths.key_file.clone()));
    candidates.push((KeySource::Legacy, paths.legacy_key_file.clone()));

    for (source, path) in candidates {
        match read_key(&path) {
            Ok(Some(key)) => {
                warn_if_readable(&path, &mut warnings);
                return LoadedKey {
                    key: Some(key),
                    source: Some(source),
                    warnings,
                };
            }
            Ok(None) => {}
            Err(error) => warnings.push(format!("{}: {error}", path.display())),
        }
    }

    LoadedKey {
        key: None,
        source: None,
        warnings,
    }
}

fn read_key(path: &Path) -> Result<Option<ApiKey>, std::io::Error> {
    if !path.exists() {
        return Ok(None);
    }
    let value = fs::read_to_string(path)?;
    Ok(ApiKey::new(value))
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

    fn setup() -> (tempfile::TempDir, Paths, Config) {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);
        let paths = Paths::discover(&env).unwrap();
        (dir, paths, Config::default())
    }

    #[test]
    fn env_wins_and_debug_redacts() {
        let (dir, paths, config) = setup();
        let env = Env::new([
            ("HOME".to_string(), dir.path().to_string_lossy().to_string()),
            (ENV_KEY.to_string(), " env-key \r\n".to_string()),
        ]);
        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Env));
        assert_eq!(loaded.key.as_ref().unwrap().expose(), "env-key");
        assert!(format!("{:?}", loaded.key.as_ref().unwrap()).contains("redacted"));
    }

    #[test]
    fn env_wins_over_an_existing_key_file() {
        let (dir, paths, config) = setup();
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.key_file, "file-key\n").unwrap();
        let env = Env::new([
            ("HOME".to_string(), dir.path().to_string_lossy().to_string()),
            (ENV_KEY.to_string(), "env-key".to_string()),
        ]);

        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Env));
        assert_eq!(loaded.key.unwrap().expose(), "env-key");
    }

    #[test]
    fn configured_key_file_wins_over_the_default_file() {
        let (dir, paths, mut config) = setup();
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.key_file, "default-key\n").unwrap();
        fs::write(paths.config_dir.join("other-key"), "configured-key\n").unwrap();
        config.key_file = Some(PathBuf::from("other-key"));
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);

        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Configured));
        assert_eq!(loaded.key.unwrap().expose(), "configured-key");
    }

    #[test]
    fn default_then_legacy_then_empty() {
        let (dir, paths, config) = setup();
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);

        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.key_file, "  key-file  \n").unwrap();
        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Default));
        assert_eq!(loaded.key.unwrap().expose(), "key-file");

        fs::write(&paths.key_file, "").unwrap();
        fs::create_dir_all(paths.legacy_key_file.parent().unwrap()).unwrap();
        fs::write(&paths.legacy_key_file, "legacy\r\n").unwrap();
        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Legacy));
        assert_eq!(loaded.key.unwrap().expose(), "legacy");

        fs::remove_file(&paths.legacy_key_file).unwrap();
        assert!(load(&paths, &config, &env).key.is_none());
        drop(dir);
    }

    #[test]
    fn configured_key_file_is_relative_to_config_dir() {
        let (dir, paths, mut config) = setup();
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);
        config.key_file = Some(PathBuf::from("other-key"));
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(paths.config_dir.join("other-key"), "configured\n").unwrap();
        let loaded = load(&paths, &config, &env);
        assert_eq!(loaded.source, Some(KeySource::Configured));
        assert_eq!(loaded.key.unwrap().expose(), "configured");
        drop(dir);
    }

    #[test]
    fn readable_key_warns() {
        let (dir, paths, config) = setup();
        let env = Env::new([("HOME", dir.path().to_string_lossy())]);
        fs::create_dir_all(&paths.config_dir).unwrap();
        let mut file = fs::File::create(&paths.key_file).unwrap();
        file.write_all(b"secret\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&paths.key_file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let loaded = load(&paths, &config, &env);
        assert!(loaded.warnings.iter().any(|w| w.contains("0600")));
        assert!(!format!("{loaded:?}").contains("secret"));
        drop(dir);
    }
}
