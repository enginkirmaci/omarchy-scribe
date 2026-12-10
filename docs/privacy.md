# Privacy

Scribe is a thin client for ElevenLabs Scribe. It does not transcribe locally,
and it cannot work without sending audio to ElevenLabs.

## What leaves the machine

- **While recording:** 16 kHz mono PCM audio, in 100 ms chunks, over TLS to
  `api.elevenlabs.io` (`wss://…/v1/speech-to-text/realtime`). The same
  connection returns partial and committed text.
- **On a retry or `scribe transcribe --mode batch`:** the WAV file, over HTTPS,
  to `api.elevenlabs.io/v1/speech-to-text`.
- **On `scribe verify-key` and during onboarding:** 0.4 seconds of generated
  silence, to check that the key and model work. This is the cheapest request
  ElevenLabs bills, not a sample of the user's voice.
- **No telemetry, analytics, crash reporting or update check.** Those are the
  only network requests Scribe makes; the endpoint is fixed in this version.

ElevenLabs' handling of that audio is governed by the account's agreement with
ElevenLabs. Scribe cannot promise deletion on the remote side.

## What is stored locally

Under `${XDG_CONFIG_HOME:-~/.config}/omarchy-scribe/`:

- `config.toml` — settings, mode `0600` when the installer writes it.
- `api-key` — the ElevenLabs key in plaintext, mode `0600`, in a `0700`
  directory.
- `installed-state` — the backend selected before Scribe, used by removal.

Under `${XDG_STATE_HOME:-~/.local/state}/omarchy-scribe/`:

- `recordings/` — `0700`; each take is a `0600` 16 kHz mono WAV while it is
  being recorded.
- After a **successful live take**, the WAV is deleted by default.
- After a **failed take**, the WAV is kept so `scribe retry-last` can recover
  it.
- With `keep_audio = true`, a successful WAV is kept and a `<take>.txt`
  transcript sidecar is written (`0600`).
- `retry-last` writes a `<take>.txt` sidecar before pasting. It deletes the WAV
  unless `keep_audio = true`. **Transcript sidecars are never removed by the
  automatic pruner.**
- The daemon prunes recordings at startup: WAVs older than 7 days, then the
  oldest WAVs until the directory is at most 200 MB. It never prunes the newest
  failed take and never prunes `.txt` files. Pruning does not run periodically
  while the daemon stays up; restart the service or remove files manually.

Under `${XDG_DATA_HOME:-~/.local/share}/omarchy-scribe/`:

- `history.json` — one entry per successful dictation: the text, model,
  language, start/end time and duration. `0600` in a `0700` directory, written
  atomically. Retention is 30 days or 1,000 entries by default
  (`history_retention_days`, `history_retention_entries`); older entries are
  dropped on the next write. `scribe history clear --yes` empties it, and
  `history = false` stops new entries. Audio is never stored here.
- If the file cannot be read (hand-edited, truncated), it is copied to
  `history.json.bak` and a fresh file starts; the backup is only removed when
  the user deletes it.

The transcript text also exists in memory in the daemon (the `last_transcript`
field of `scribe status`), on screen in the OSD and in the target application.
It is not written to the journal. The daemon's stderr and systemd journal
contain state and error sentences, not transcript text or the key.

The control socket is `${XDG_RUNTIME_DIR}/omarchy-scribe/daemon.sock`, a
`0600` Unix socket in a `0700` directory. Any process running as the same user
can connect and issue `toggle`, `start`, `stop`, `status` or `quit`; this is
the same trust boundary as the rest of the user's session.

If the optional bar widget is installed, the daemon sends its phase, the last
transcript and the last error to the Omarchy shell with
`omarchy-shell -q scribe.panel update <json>`. The widget keeps that in shell
memory and shows the last transcript in its tooltip; it is not written to a
file. With the widget installed, the daemon also runs `scribe status --json`
from the widget on load and every 15 seconds as a fallback. Removing the widget
stops both paths.

## Clipboard

The paste path necessarily puts the transcript on the clipboard. With
`clipboard = "keep"` (the default) it stays there, so Omarchy's clipboard
history will record it. With `clipboard = "restore"` Scribe reads the previous
text and puts it back after the paste; this is best effort, text only, and the
clipboard manager may still have recorded the transcript while it was there.
Images and other clipboard types are not saved or restored.

Live typing does not use the clipboard. If live typing stops after it started,
the remaining text is copied so it is not lost; a notification says so. If the
context was already unavailable at start, the text is copied at stop without a
separate notification.

## The API key

The key is stored in plaintext with mode `0600`. It can be read by the user,
root, a compromised process running as the user, and anything the user gives
that access to. Treat it like a password.

The key can make requests that ElevenLabs bills to the account and, depending
on the key's permissions, may access more than speech-to-text. Create a
restricted key if the ElevenLabs account supports one. Revoke it at
ElevenLabs if it is exposed; removing the local file is not enough.

The key is never printed by `scribe doctor`, `scribe status`, the installer or
the tests. The tests use fake keys. The live smoke test is opt-in with
`SCRIBE_LIVE_TEST=1`.

## The fcitx5 addon

The addon exports `/scribe` on the user's session bus with
`io.github.omarchy.Scribe1`:

- `CommitString(text)` and `SetPreedit(text)` write text into the currently
  focused fcitx5 input context.
- It does not read keystrokes, surrounding text, the clipboard or the focused
  window. It only writes the string it is given.

Any process running as the same user can call those methods, just as it can
talk to fcitx5's own controller interface. There is no authentication beyond
the session bus's same-user boundary.

## Deleting local data

```bash
omarchy-remove-dictation-scribe          # stop, disable, restore the backend
omarchy-remove-dictation-scribe --purge  # also remove key and config, after a prompt
bin/uninstall                            # local files; keeps key/config
```

Recording WAVs and transcript sidecars are deliberately kept by removal. Delete
them with:

```bash
rm -rf "${XDG_STATE_HOME:-$HOME/.local/state}/omarchy-scribe/recordings"
```

To remove a legacy key too, delete `~/.config/elevenlabs/api-key` after
checking that no other tool uses it.
