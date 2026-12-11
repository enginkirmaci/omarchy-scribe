# Configuration

Scribe reads one TOML file:

```text
${XDG_CONFIG_HOME:-~/.config}/omarchy-scribe/config.toml
```

A missing file is valid and means every default below. Unknown keys, invalid
enum values and malformed TOML fail `scribe config check`, `scribe doctor` and
the daemon's setup; the daemon keeps running with defaults and reports the
error in `scribe status` instead of dying at login.

The daemon reads the file when it starts. After an edit:

```bash
systemctl --user restart omarchy-scribe
scribe doctor
```

Keep the file private (`chmod 600`). It contains no secret, but it can point at
one through `key_file`.

## Example

```toml
# All values are optional; these are the defaults except language and inject,
# shown with their shipped values.
model = "scribe_v3_live"
language = "auto"
commit = "vad"
vad_silence_threshold_secs = 1.0
inject = "auto"
live_preedit = true
hold_live = true
commit_timeout_ms = 500
clipboard = "keep"
paste_settle_ms = 250
osd = true
tones = true
max_session_secs = 600
keep_audio = false
history = true
history_retention_days = 30
history_retention_entries = 1000
```

## Keys

| Key | Default | Accepted values | Effect |
|---|---|---|---|
| `model` | `"scribe_v3_live"` | an ElevenLabs Realtime model id | Model requested for live dictation. If the server rejects it as an unknown model, the client retries once with `scribe_v2_realtime`. Batch retries use `scribe_v3`, then `scribe_v2`. |
| `language` | `"auto"` | `"auto"` or an ISO 639-1 code such as `"tr"`, `"de"` | Language sent to the API. `auto` reads the first line of `~/.config/omarchy/language`; English means "omit the field and let the API detect". The installer does not overwrite this. |
| `commit` | `"vad"` | server value: normally `"vad"` or `"manual"` | Sent as `commit_strategy`. Scribe always sends an explicit commit when recording stops, so `manual` also produces a final segment. |
| `vad_silence_threshold_secs` | `1.0` | finite number `>= 0` | Silence, in seconds, that makes the server commit a segment under `vad`. Smaller values commit more often; larger values produce longer bursts. |
| `inject` | `"auto"` | `"auto"`, `"live"`, `"deferred"` | How text reaches the focused app. See below. |
| `live_preedit` | `true` | boolean | Show the volatile partial transcript as fcitx5 preedit (underlined) while speaking. `false` still commits final segments live, but shows no preedit. |
| `hold_live` | `true` | boolean | Allow live typing for the Right Alt push-to-talk pair (`start`/`stop`). `false` makes that pair wait and paste at release; `toggle` is always live-capable. Set `false` if a held Right Alt ever interferes with an app. |
| `commit_timeout_ms` | `500` | integer; clamped to `100..=5000` with a warning | How long one fcitx5 D-Bus call may take before it is reported as `commit_failed`. |
| `clipboard` | `"keep"` | `"keep"`, `"restore"` | Paste-path clipboard policy. `keep` leaves the transcript on the clipboard (and in Omarchy's clipboard history). `restore` puts the previous text back after the paste, text only, best effort. |
| `paste_settle_ms` | `250` | integer milliseconds | Delay before and after the universal paste so the target app can read the clipboard. |
| `osd` | `true` | boolean | Show the dictation card for listening, transcribing, done, empty and error states: the animated HUD when the shell plugin is installed and enabled, the Omarchy OSD otherwise. `false` turns both off. |
| `tones` | `true` | boolean | Play the generated start/stop/error tones. |
| `max_session_secs` | `600` | positive integer seconds | Stop recording at this limit even if the key was not pressed again. The take is still transcribed. |
| `keep_audio` | `false` | boolean | Keep successful WAVs and write their `<take>.txt` transcript copy. Failed WAVs are always kept so they can be retried; empty takes are always deleted. |
| `history` | `true` | boolean | Write each finished dictation to `~/.local/share/omarchy-scribe/history.json` so the panel and `scribe history` can show and re-paste it. `false` stops writing; the file is left alone until `scribe history clear --yes`. |
| `history_retention_days` | `30` | integer `1..=3650`; outside is clamped with a warning | Entries older than this are dropped when the file is written. |
| `history_retention_entries` | `1000` | integer `1..=100000`; outside is clamped with a warning | At most this many entries are kept, newest first. |
| `key_file` | unset | path, absolute or relative to `~/.config/omarchy-scribe/` | Use a different key file. Precedence is described below. |

## Changing values without an editor

The bar panel (and `scribe settings set <key> <value>`) edits the seven values
that matter day to day: `model`, `language`, `commit`,
`vad_silence_threshold_secs`, `inject`, `osd` and `tones`. The daemon validates
the change, rewrites this file in place with `toml_edit` (comments, ordering and
keys it does not manage are kept), writes it `0600` through a temporary file and
restarts itself so the new values apply. A rejected value changes nothing: the
file and the running config stay as they were, and the caller gets a sentence
saying what was wrong. The key is never shown; the panel only reports whether
one is present.

## Injection modes

- **`auto`** probes fcitx5 for a focused input context. If the addon is loaded
  and returns a context, committed segments and preedit go through it. If the
  probe fails, or the mode cannot reach the field, the whole transcript is
  delivered as one clipboard paste when the session stops. This is the default
  because it gives live text where it works and never leaves a take untyped.
- **`live`** never falls back to a paste. If the addon or a focused context is
  missing, the text is copied to the clipboard at stop; if live typing stops
  after it started, a focus change copies the remainder and a notification
  says so. This is for users who would rather fix the window than receive a
  delayed paste.
- **`deferred`** always waits and pastes once at stop, even where live is
  available. Useful for apps where live commits are distracting, or for
  comparing against another dictation backend.

`auto` and `live` still obey the focus guard: if the active Hyprland window
changes during a session, Scribe never pastes into the new window. It clears
the preedit, copies the remaining text and notifies.

## Key precedence

The daemon looks for the ElevenLabs key in this order:

1. `$ELEVENLABS_API_KEY` in its environment (and therefore in the systemd
   user manager's environment, if imported there);
2. `key_file` from the config, if set;
3. `~/.config/omarchy-scribe/api-key`;
4. `~/.config/elevenlabs/api-key` (legacy, kept for an existing setup).

The file is read as one line; surrounding whitespace and a trailing CR are
trimmed. A key file readable by group or other users produces a warning but is
still used. `scribe config check` names the source without printing the key.

The onboarding installer writes the verified key to
`~/.config/omarchy-scribe/api-key` with mode `0600`. If `key_file` points
somewhere else in an existing config, that config wins for the daemon; either
point `key_file` back at the default or put the key at that path.

## Validation and recovery

- `scribe config check` parses the file and reports whether a key is present.
- `scribe doctor` adds permissions, the key source, fcitx5, the addon, the
  daemon, the backend, the keybindings, the language and the spool.
- A broken config never takes down the daemon at login: `scribe status` shows
  the setup error and the daemon uses defaults. `scribe doctor` fails the
  config check with the parser's line.
- Changing `inject` or `language` requires a daemon restart. The installer
  restarts it for you after writing a new config.
