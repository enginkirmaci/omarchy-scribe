# Scribe — dictation for Omarchy

*Working title. The name is still open; "Scribe" is ElevenLabs' model, so the
package will likely need a different one.*

## Problem Statement

**How might we** turn speaking into text on Omarchy into an experience where the
recording is obviously running and the words appear at the cursor while you
speak — with the accuracy of the best cloud model and the immediacy of the local
tools?

## Context

Omarchy's dictation is a backend contract, not an app: `omarchy-dictation start`
records, `stop` pastes one finished transcript. That shape cannot stream, which
is why every backend feels identical at the end — a pause, then a wall of text.
Hex and Superwhisper are real applications and show state because they own a
window; Voxtype is a Rust daemon with a Quickshell OSD, tones and an optional
streaming mode.

ElevenLabs Scribe has both modes: batch (`POST /v1/speech-to-text`) and Realtime
(`wss://api.elevenlabs.io/v1/speech-to-text/realtime`, models `scribe_v3_live`
and `scribe_v2_realtime`), the latter emitting `partial_transcript` as audio
arrives and `committed_transcript` when a segment is committed. Partial results
replace each other; committed ones are final and can carry word timestamps.

Constraints found while building the interim adapter:

1. **Live typing and a held key conflict.** Voxtype documents that injecting
   text while a modifier is physically held breaks libinput's held-key tracking
   on Hyprland/Sway, which is why its streaming mode requires `toggle`. Live
   text therefore means press-to-start/press-to-stop, not hold-to-talk.
2. **A cloud-only backend cannot be a default.** Every user brings their own
   API key and pays per minute; audio leaves the machine. It belongs in the
   installer menu, with onboarding and cost transparency, not in the base
   install.

## Recommended Direction

A Rust daemon with a Quickshell surface, built in two phases.

**Phase A — the invisible core.** `scribed` captures PipeWire audio, streams
16 kHz PCM to Scribe Realtime, and writes **committed** segments at the cursor;
the volatile `partial` tail lives in the OSD, never in the document. Control is
a toggle key. State is an Omarchy OSD card plus two tones. Configuration is
`~/.config/omarchy-scribe/config.toml` and an API key file. It also registers as
an `omarchy-dictation` backend so the existing keybindings keep working.

**Phase B — the surface.** A Quickshell panel: current state, last transcript,
re-paste, settings in the popup, SQLite history with search. Packaged for
`omarchy-pkgs`, installed from `Install › Dictation`.

Why this ordering: Phase A is the only part that cannot be borrowed, and it is
testable on one machine in a week. Phase B is where the product lives, but it is
worthless if the streaming engine feels wrong.

Positioning: **the open, Omarchy-native client for Scribe.** Superwhisper already
supports Realtime with Scribe as a cloud model, but it is closed and needs a Pro
licence; Voxtype and Hex are open and local but weaker on Turkish and jargon.
The bet is that accuracy plus ownership matters to a slice of Omarchy users.

## Key Assumptions to Validate

- [ ] **Realtime is close enough to batch on Turkish.** Twenty sentences, batch
      vs realtime, word error rate side by side. If realtime is materially worse,
      the whole premise weakens.
- [ ] **Committed chunks still feel live.** Segments of 1–2 s may read as "text
      arrives in bursts" rather than "text appears as I speak". Prototype with
      three people before committing to the interaction.
- [ ] **Text injection is safe in toggle mode.** Confirm `wtype` output cannot
      be altered by modifiers held at the moment of injection, and measure the
      backspace-repair path on slow apps.
- [ ] **People will paste an API key.** Test onboarding on three Omarchy users
      who are not the author.
- [ ] **Omarchy accepts a cloud-only dictation backend** in `omarchy-pkgs`.
      Ask in the project's issue tracker before building the package.

## MVP Scope (Phase A)

- PipeWire capture → Scribe Realtime → committed text at the cursor
- Toggle key; OSD states (listening, transcribing, done, empty, error) and tones
- API key file plus a first-run "no key yet" path that explains cost
- `omarchy-dictation` adapter registration
- Failing transcription never loses the recording

Out of scope for the MVP: history, panel, settings UI, meetings, local models.

## Not Doing (and Why)

- **Local models** — Voxtype already does this well and for free; fighting on
  two fronts produces a worse version of both.
- **Meeting transcription and diarization UI** — a different product with a
  different shape; batch Scribe can carry it later.
- **LLM rewriting profiles** — Voxtype has them; they add configuration surface
  without helping the core interaction.
- **A settings window** — a panel popup is enough, and a Qt shell would double
  the packaging work.
- **Hold-to-talk with live typing** — technically broken, not a preference.
- **macOS/Windows** — the value is Omarchy integration.

## Open Questions

- Name: `scribe` collides with the model and with an existing repo; `söylə`,
  `dikte`, `vox` are candidates.
- Where do partials live: OSD only, or also the panel?
- Punctuation policy: trust the model, or re-commit after a silence?
- Should the panel show credits spent this month?
- Licence: MIT, or GPL to match Omarchy's own tools?

## References

- ElevenLabs Realtime events: <https://elevenlabs.io/docs/eleven-api/guides/how-to/speech-to-text/realtime/event-reference>
- Commit strategies: <https://elevenlabs.io/docs/eleven-api/guides/how-to/speech-to-text/realtime/transcripts-and-commit-strategies>
- Voxtype configuration (streaming, OSD, hotkey modes): <https://voxtype.io/docs/CONFIGURATION>
- Superwhisper Realtime models: <https://superwhisper.com/docs/common-issues/realtime>
