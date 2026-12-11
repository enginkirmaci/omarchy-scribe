# Changelog

## 0.2.0 — 2026-12-11

Phase B, the surface: the shell plugin draws the dictation card and a bar card
that shows the history, changes the settings and re-pastes what was said.

- The dictation card can now be Scribe's own animated HUD: the shell plugin
  draws the stock OSD footprint with a pearl braid that follows the microphone
  level, in the spirit of Hex's dot scope. It is used when the plugin is
  installed and enabled, falls back to `omarchy osd` otherwise, and turns off
  with `osd = false`. See [docs/hud.md](docs/hud.md).
- The bar icon now opens a card with Start/Stop, Copy and Paste, the seven
  settings (injection, commit, model, language, silence threshold, on-screen
  card, tones) and the daemon's answer or error; choices cycle so the card is
  one surface.
- The card lists the dictation history under a search line: typing filters in
  memory with Turkish `İ/ı` folded both ways, Up/Down move the cursor, Return
  or a click pastes that entry, and Clear asks once ("This removes N entries.")
  before it empties the file. The card is a keyboard panel now, so the search
  line takes the keyboard when it opens and Escape closes it; the settings
  moved behind a Settings header. `copy-last` and `paste-last` take
  `--id <entry>` to act on a chosen history entry.
- Phase B settings: `scribe settings [--json]` and `settings set <key> <value>`
  over the daemon socket, validated against the documented values and written
  atomically with `toml_edit` so comments survive; a saved change restarts the
  daemon to apply it. `scribe copy-last` and `paste-last` act on the newest
  history entry.
- Phase B history: each finished dictation is appended to
  `~/.local/share/omarchy-scribe/history.json` (0600, atomic rename, 30 days or
  1,000 entries), with `scribe history [search|clear]` and a `doctor` check.
  `history = false` disables it. No SQLite dependency.
- `scribe usage [--json]` sums the stored durations for this month (UTC) and
  all time, and the card shows the month under the key line. It is a local
  sum, not an account call: ElevenLabs' account endpoint reports character
  credits (text-to-speech billing), which does not describe dictation hours.
- The upstream route is withdrawn: the `omarchy-pkgs` recipe, the menu patch
  and both public PRs were closed on 2026-12-11. The release tarball plus
  `bin/install` is the supported install, and the README documents it.
- Removed the corpus, feel-test and onboarding harnesses with their reports;
  no human validation study will be run, so accuracy is not measured against a
  corpus.

## 0.1.3 — 2026-12-11

- `--panel` now moves `scribe.panel` to the right section after enabling it.
  Enabling a plugin can add it to the default section, and `bar put` leaves an
  existing widget where it is; re-runs now end on the right too.

## 0.1.2 — 2026-12-11

- The `--panel` install now enables `scribe.panel` and puts it on the right of
  the bar. Before, it copied the plugin but left it disabled and off the bar,
  which looked like a missing microphone. A re-run with `--panel` repairs an
  already installed plugin.

## 0.1.1 — 2026-12-11

- Fix: stopping a realtime session commits with an empty `input_audio_chunk`
  carrying `commit: true`. A bare `{"message_type":"commit"}` did not finalize
  a segment that ended on speech, so the last words could be missing from a
  realtime transcript, and from the daemon when stop followed speech
  immediately. Verified against the live API with a clip that ends on its last
  word, in both `vad` and `manual` strategies.
- The realtime spikes commit the same way.

## 0.1.0 — 2026-12-10

Phase A, the invisible core:

- PipeWire capture at 16 kHz mono with a spooled WAV, 2 s pre-roll, bounded
  stop and a maximum session length.
- ElevenLabs Scribe Realtime streaming with partial and committed transcripts,
  plus batch transcription and the `scribe transcribe` debugging command.
- An MIT fcitx5 addon and a D-Bus commit client for live preedit and committed
  text, with a focus guard and a paste path through
  `omarchy-clipboard-paste-text --universal`.
- A daemon and a local JSON-lines control socket: `toggle`, `start`, `stop`,
  `status [--json]` and `quit`, with coordinated start/stop and failure paths.
- `scribe retry-last` and the recording spool: failed takes are kept, retry is
  batch, idempotent, and never loses text when the paste fails.
- OSD cards, generated tones and notifications, including a retry action.
- `scribe doctor` with stable `ok`/`warn`/`fail` checks and hints.
- A systemd user unit, the Omarchy adapter, local install/uninstall, key
  onboarding with cost and privacy disclosure, and backend restore on removal.
  The local adapter finds the `scribe` beside it when `~/.local/bin` is not on
  the session's `PATH`.
- A Phase B preview bar widget (`scribe.panel`) with a versioned daemon state
  push, an on-load/15 s status fallback, English/Danish/Arabic catalogs and
  plain-text last-transcript tooltip, with light/dark state renders and
  English/Danish/Arabic tooltip renders (`tools/look-panel`,
  `tools/look-panel-tooltip`, `tools/lint-panel`). Checked on the live bar; a
  toggle reached the widget in 23 ms in the isolated push test.
- CI for the Rust tests, clippy/rustfmt and the compile-only fcitx5 addon; the
  live API smoke test is opt-in.
- The T01 corpus harness: a guided recorder that rejects silent and
  out-of-range takes and writes each reference at record time, a checker that
  verifies every WAV and reference, and a resumable runner that scores batch
  and the three realtime configurations against the corpus.
- A preflight for the T03 feel prototype: Node, key, `pw-record`, the fcitx5
  addon and the default source, checked before a participant session without
  opening the microphone.
- `scribe doctor` recognizes the adapter forwarding the verb through its
  resolved binary (`"$scribe_bin" "$1"`), so a correct adapter no longer gets a
  false "collapsed verbs" warning.
- A reproducible release tarball (vendored crates, fixed per-release mtime), a
  `v*` release workflow that publishes it with a checksum, and an
  `omarchy-pkgs` recipe that builds offline, installs the fcitx5 addon and
  names the fcitx5 restart in its install message. The package was built and
  installed in a clean Arch container; publishing still needs a public tag.

The Phase B actions/settings/history and the published package are not in this
release.
