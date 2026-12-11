//! T26: settings validation and the atomic, comment-preserving write.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use scribe::config::Config;
use scribe::settings::{self, SettingsError};

fn temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omarchy-scribe/config.toml");
    (dir, path)
}

fn changes(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn creates_a_private_config_with_only_the_changed_keys() {
    let (_dir, path) = temp();
    let config = settings::apply(
        &path,
        &changes(&[("model", "scribe_v2_realtime"), ("osd", "false")]),
    )
    .unwrap();

    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert!(!path.with_extension("toml.tmp").exists());

    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("model = \"scribe_v2_realtime\""));
    assert!(text.contains("osd = false"));
    assert!(!text.contains("language ="));

    assert_eq!(config.model, "scribe_v2_realtime");
    assert!(!config.osd);
    // Everything not written keeps its default.
    assert_eq!(config.language, "auto");
}

#[test]
fn preserves_comments_order_and_other_keys() {
    let (_dir, path) = temp();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "# my own comment\nmodel = \"scribe_v3_live\" # inline note\nlanguage = \"tr\"\n\n# keep this too\nosd = true\n",
    )
    .unwrap();

    settings::apply(&path, &changes(&[("osd", "false")])).unwrap();

    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my own comment"), "{text}");
    assert!(text.contains("# inline note"), "{text}");
    assert!(text.contains("# keep this too"), "{text}");
    assert!(text.contains("osd = false"), "{text}");
    assert!(text.contains("language = \"tr\""), "{text}");
    assert!(!Config::load(&path).unwrap().0.osd);
}

#[test]
fn a_rejected_value_leaves_the_file_byte_identical() {
    let (_dir, path) = temp();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let before = "# c\nmodel = \"scribe_v3_live\"\n";
    fs::write(&path, before).unwrap();

    for (key, value) in [
        ("model", ""),
        ("language", "turkish"),
        ("commit", "auto"),
        ("vad_silence_threshold_secs", "42"),
        ("inject", "sometimes"),
        ("osd", "yes"),
        ("tones", "maybe"),
        ("history", "false"),
    ] {
        let error = settings::apply(&path, &changes(&[(key, value)])).unwrap_err();
        assert!(
            matches!(error, SettingsError::Invalid(_)),
            "{key}={value}: {error}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), before, "{key}={value}");
    }
    assert!(!path.with_extension("toml.tmp").exists());
}

#[test]
fn a_broken_file_is_refused_not_overwritten() {
    let (_dir, path) = temp();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "model = [not toml\n").unwrap();

    let error = settings::apply(&path, &changes(&[("osd", "false")])).unwrap_err();
    assert!(matches!(error, SettingsError::Invalid(_)));
    assert_eq!(fs::read_to_string(&path).unwrap(), "model = [not toml\n");
}

#[test]
fn language_is_normalised_and_checked() {
    let (_dir, path) = temp();
    settings::apply(&path, &changes(&[("language", "AUTO")])).unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("language = \"auto\"")
    );

    settings::apply(&path, &changes(&[("language", "tr")])).unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("language = \"tr\"")
    );
}

#[test]
fn an_empty_change_set_is_an_error() {
    let (_dir, path) = temp();
    let error = settings::apply(&path, &BTreeMap::new()).unwrap_err();
    assert!(error.to_string().contains("no settings"));
}
