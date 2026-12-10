//! Stable machine names for the live-typing fallbacks.
//!
//! These names are part of the IPC and `doctor` contract (T13, T17), so they
//! are snake_case and must not be reworded without updating the plan.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// fcitx5 is running but `/scribe` is not exported.
    AddonMissing,
    /// No usable fcitx5 D-Bus service (or no session bus).
    FcitxDown,
    /// The input context went away before the text could be committed.
    FocusLost,
    /// fcitx5 answered, but the call failed or timed out.
    CommitFailed,
    /// The clipboard helper or the universal paste dispatch failed.
    PasteFailed,
    /// Copying the transcript to the clipboard failed.
    ClipboardFailed,
    /// `inject = live` was asked for a push-to-talk session.
    LiveDisabled,
}

impl Status {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AddonMissing => "addon_missing",
            Self::FcitxDown => "fcitx_down",
            Self::FocusLost => "focus_lost",
            Self::CommitFailed => "commit_failed",
            Self::PasteFailed => "paste_failed",
            Self::ClipboardFailed => "clipboard_failed",
            Self::LiveDisabled => "live_disabled",
        }
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_names_are_stable() {
        assert_eq!(Status::AddonMissing.as_str(), "addon_missing");
        assert_eq!(Status::FcitxDown.as_str(), "fcitx_down");
        assert_eq!(Status::FocusLost.as_str(), "focus_lost");
        assert_eq!(Status::CommitFailed.as_str(), "commit_failed");
    }

    #[test]
    fn serde_uses_the_same_names() {
        let json = serde_json::to_string(&Status::FocusLost).unwrap();
        assert_eq!(json, "\"focus_lost\"");
        let parsed: Status = serde_json::from_str("\"addon_missing\"").unwrap();
        assert_eq!(parsed, Status::AddonMissing);
    }
}
