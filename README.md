# omarchy-scribe

Omarchy-native dictation on top of ElevenLabs Scribe: toggle to record, words
land at the cursor while you speak, state shown in the Omarchy shell.

**Status:** idea. Nothing is implemented yet — the direction, assumptions and
MVP are in [docs/ideas/scribe.md](docs/ideas/scribe.md).

## Why

Omarchy's dictation backends are either local models that lag on Turkish and
technical jargon (Hex, Voxtype) or a closed app behind a Pro licence with the
cloud engine built in (Superwhisper). Scribe Realtime already streams partial
transcripts at roughly 150 ms; what is missing is an open, Omarchy-native
client around it, packaged for the users who want it and not installed by
default.

## Shape (provisional)

- **`scribed`** — Rust daemon: PipeWire capture → Scribe Realtime WebSocket →
  committed text at the cursor. OSD card and tones for state, toggle key for
  control.
- **Quickshell panel** — status, last transcript, settings in a popup, history
  (phase B).
- **Packaging** — `omarchy-pkgs` entry plus a menu installer, so it arrives as
  `Install › Dictation › Scribe` and never as a default dependency.

## Non-goals

Local models, meeting transcription, LLM rewriting profiles, push-to-talk
combined with live typing, macOS/Windows.
