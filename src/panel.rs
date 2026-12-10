//! The small state document the Quickshell bar widget receives.
//!
//! It is deliberately separate from [`crate::ipc::StatusSnapshot`]: the fake
//! panel only needs a phase, the last transcript and the last error, and the
//! version lets it reject a daemon from a newer protocol instead of rendering
//! half-understood state.

use serde::{Deserialize, Serialize};

use crate::session::Snapshot;

/// The Quickshell IPC target owned by `share/panel/BarWidget.qml`.
pub const PANEL_TARGET: &str = "scribe.panel";
/// Bumped whenever the panel document changes shape.
pub const PANEL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelState {
    pub version: u32,
    pub phase: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PanelState {
    pub fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            version: PANEL_VERSION,
            phase: snapshot.phase.as_str().to_string(),
            transcript: snapshot.last_transcript.clone(),
            error: snapshot.last_error.clone(),
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Phase;
    use std::time::Duration;

    #[test]
    fn a_snapshot_becomes_a_versioned_panel_document() {
        let snapshot = Snapshot {
            phase: Phase::Recording,
            elapsed: Duration::from_secs(3),
            phase_elapsed: Duration::from_secs(2),
            model: "scribe_v3_live".to_string(),
            last_error: None,
            last_transcript: Some("merhaba".to_string()),
            spool: None,
        };
        let state = PanelState::from_snapshot(&snapshot);
        assert_eq!(state.version, PANEL_VERSION);
        assert_eq!(state.phase, "recording");
        assert_eq!(state.transcript.as_deref(), Some("merhaba"));
        let json = state.to_json().unwrap();
        assert_eq!(
            json,
            r#"{"version":1,"phase":"recording","transcript":"merhaba"}"#
        );
    }

    #[test]
    fn an_empty_snapshot_omits_null_fields() {
        let snapshot = Snapshot {
            phase: Phase::Idle,
            elapsed: Duration::ZERO,
            phase_elapsed: Duration::ZERO,
            model: String::new(),
            last_error: None,
            last_transcript: None,
            spool: None,
        };
        assert_eq!(
            PanelState::from_snapshot(&snapshot).to_json().unwrap(),
            r#"{"version":1,"phase":"idle"}"#
        );
    }

    #[test]
    fn every_catalog_has_the_same_nonempty_strings() {
        fn catalog(raw: &str) -> serde_json::Map<String, serde_json::Value> {
            serde_json::from_str(raw).expect("catalog is a JSON object")
        }

        let en = catalog(include_str!("../share/panel/i18n/en.json"));
        let da = catalog(include_str!("../share/panel/i18n/da.json"));
        let ar = catalog(include_str!("../share/panel/i18n/ar.json"));
        let mut keys: Vec<&String> = en.keys().collect();
        keys.sort();

        for (name, catalog) in [("da", &da), ("ar", &ar)] {
            let mut translated: Vec<&String> = catalog.keys().collect();
            translated.sort();
            assert_eq!(translated, keys, "{name}.json has a different key set");
            for (key, value) in catalog {
                assert!(
                    value.as_str().is_some_and(|text| !text.trim().is_empty()),
                    "{name}.json: {key} is empty or not a string"
                );
            }
        }
        for (key, value) in &en {
            assert!(
                value.as_str().is_some_and(|text| !text.trim().is_empty()),
                "en.json: {key} is empty or not a string"
            );
        }
        assert!(en.contains_key("state.recording"));
        assert!(en.contains_key("tooltip.last"));
    }
}
