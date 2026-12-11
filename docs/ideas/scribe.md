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
re-paste, settings in the popup, JSON history with search. Installed by the
project's own installer, not by a package manager.

Why this ordering: Phase A is the only part that cannot be borrowed, and it is
testable on one machine in a week. Phase B is where the product lives, but it is
worthless if the streaming engine feels wrong.

Positioning: **the open, Omarchy-native client for Scribe.** Superwhisper already
supports Realtime with Scribe as a cloud model, but it is closed and needs a Pro
licence; Voxtype and Hex are open and local but weaker on Turkish and jargon.
The bet is that accuracy plus ownership matters to a slice of Omarchy users.

## Key Assumptions to Validate

- [x] **Text injection is safe in toggle mode.** T02/T02c: the fcitx5 addon
      commits and preedits, `auto` pastes where it cannot, and a physically
      held Right Alt does not corrupt the text.

Three assumptions from the original draft — realtime accuracy on Turkish
measured on twenty sentences, the committed-chunk feel test with three people,
and onboarding with three Omarchy users — were dropped by owner decision on
2026-12-11, together with the `omarchy-pkgs` route: the release is
user-installed and accuracy rests on real use, not on a corpus.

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

## Questions this idea left open, and where they landed

- **Name.** `scribe` (binary, adapter, panel) with `omarchy-scribe` as the
  package/unit name, not `söylə`/`dikte`/`vox`. Shipped in 0.1.0.
- **Where partials live.** Only on the OSD card: the volatile tail shows while
  you speak (`docs/hud.md`), and the bar card shows the last finished
  transcript. Partials in the bar were dropped because they change the bar
  every few hundred milliseconds.
- **Punctuation.** Trust the model; there is no re-commit after silence. The
  live streaming client only commits on VAD or on stop, and the card's Commit
  setting chooses between those two.
- **Credits spent this month.** Not shown from the account. ElevenLabs'
  subscription endpoint reports character credits (text-to-speech billing),
  which does not describe dictation hours, so `scribe usage` sums the durations
  in the local history and the card shows audio time instead. See T28 and the
  decisions log in `tasks/plan.md`.
- **Licence.** MIT for the project and the addon.

## References

- ElevenLabs Realtime events: <https://elevenlabs.io/docs/eleven-api/guides/how-to/speech-to-text/realtime/event-reference>
- Commit strategies: <https://elevenlabs.io/docs/eleven-api/guides/how-to/speech-to-text/realtime/transcripts-and-commit-strategies>
- Voxtype configuration (streaming, OSD, hotkey modes): <https://voxtype.io/docs/CONFIGURATION>
- Superwhisper Realtime models: <https://superwhisper.com/docs/common-issues/realtime>
