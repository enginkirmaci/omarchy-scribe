//! Client-side helpers for the daemon commands.

use std::path::Path;

use crate::ipc::{self, Command, IpcError, Response, StatusSnapshot};

pub async fn request(path: &Path, command: Command) -> Result<Response, IpcError> {
    ipc::request(path, command).await
}

pub async fn send(path: &Path, request: &crate::ipc::Request) -> Result<Response, IpcError> {
    ipc::send(path, request).await
}

/// Render a settings snapshot for the CLI. The key itself is never available
/// to this function, only whether one is present.
pub fn render_settings(settings: &crate::settings::SettingsSnapshot, json: bool) -> String {
    if json {
        return serde_json::to_string(settings).unwrap_or_else(|_| "{}".to_string());
    }
    let key = if settings.key_present {
        "present"
    } else {
        "missing"
    };
    [
        format!("config: {}", settings.path),
        format!("model: {}", settings.model),
        format!("language: {}", settings.language),
        format!("commit: {}", settings.commit),
        format!(
            "vad_silence_threshold_secs: {}",
            settings.vad_silence_threshold_secs
        ),
        format!("inject: {}", settings.inject),
        format!("osd: {}", settings.osd),
        format!("tones: {}", settings.tones),
        format!("key: {key}"),
    ]
    .join("\n")
}

pub fn render_status(status: &StatusSnapshot, json: bool) -> String {
    if json {
        return serde_json::to_string(status).unwrap_or_else(|_| "{}".to_string());
    }
    let live = format!(
        "addon_loaded={} probe_ok={} fallback_reason={}",
        status.live.addon_loaded,
        status.live.probe_ok,
        status.live.fallback_reason.as_deref().unwrap_or("none")
    );
    let mut lines = vec![
        format!("phase: {}", status.phase),
        format!("elapsed: {:.1}s", status.elapsed_ms as f64 / 1000.0),
        format!("model: {}", status.model),
        format!("live: {live}"),
    ];
    if let Some(error) = &status.last_error {
        lines.push(format!("last error: {error}"));
    }
    if let Some(transcript) = &status.last_transcript {
        lines.push(format!("last transcript: {transcript}"));
    }
    if let Some(spool) = &status.spool {
        lines.push(format!("spool: {spool}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::LiveStatus;

    fn status() -> StatusSnapshot {
        StatusSnapshot {
            phase: "recording".to_string(),
            elapsed_ms: 1_500,
            phase_elapsed_ms: 1_000,
            model: "scribe_v3_live".to_string(),
            last_error: None,
            last_transcript: Some("merhaba".to_string()),
            spool: None,
            live: LiveStatus {
                addon_loaded: true,
                probe_ok: true,
                fallback_reason: None,
            },
        }
    }

    #[test]
    fn json_is_the_snapshot_alone() {
        let json = render_status(&status(), true);
        let parsed: StatusSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.phase, "recording");
        assert!(json.starts_with('{'));
    }

    #[test]
    fn human_output_names_the_live_fields() {
        let text = render_status(&status(), false);
        assert!(text.contains("phase: recording"));
        assert!(text.contains("addon_loaded=true"));
        assert!(text.contains("elapsed: 1.5s"));
    }
}
