//! Scribe — Omarchy-native dictation on top of ElevenLabs Scribe.
//!
//! Phase A keeps the engine in this crate and the process in `main.rs`.

pub mod audio;
pub mod cli;
pub mod commit;
pub mod config;
pub mod daemon;
pub mod doctor;
pub mod effects;
pub mod history;
pub mod hud;
pub mod inject;
pub mod ipc;
pub mod key;
pub mod panel;
pub mod paths;
pub mod realtime;
pub mod recovery;
pub mod session;
pub mod settings;
pub mod spool;
pub mod status;
pub mod tones;
pub mod transcribe;
pub mod usage;

/// The package version, used by `scribe --version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_not_empty() {
        assert!(!super::VERSION.is_empty());
        assert!(super::VERSION.starts_with(char::is_numeric));
    }
}
