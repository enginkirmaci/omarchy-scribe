# omarchy-scribe

Omarchy-native dictation on top of ElevenLabs Scribe: toggle to record, words
land at the cursor while you speak, state shown in the Omarchy shell.

**Status:** v0.2.0 is the current release. Phase A — the Rust daemon, PipeWire
capture, the ElevenLabs Realtime client, the MIT fcitx5 addon, the injection
router, the recording spool and `retry-last`, `scribe doctor`, the systemd
unit, the Omarchy adapter, key onboarding and backend removal/restore — and
Phase B — the animated HUD, the bar card with its actions, the seven settings,
the JSON history with search and re-paste, and `scribe usage` — are implemented
and tested. There is no package-manager recipe and no upstream submission: the
release tarball plus `bin/install` is the supported path. The direction and MVP
are in
[docs/ideas/scribe.md](docs/ideas/scribe.md); the implementation plan and task
list are in [tasks/plan.md](tasks/plan.md) and [tasks/todo.md](tasks/todo.md);
[CHANGELOG.md](CHANGELOG.md) records what has shipped.

## What it does

- **Live dictation.** Audio goes to ElevenLabs Scribe Realtime; committed
  segments are written into the focused field through a small fcitx5 addon,
  with the volatile partial shown as preedit.
- **A safe fallback.** Where fcitx5 has no input context, `auto` delivers the
  finished transcript as one paste at stop. The focus guard never pastes into a
  window that changed mid-session.
- **Nothing lost.** Every take is spooled to a private WAV. A failed
  transcription keeps it; `scribe retry-last` uploads it once, saves the text
  and pastes it without pasting twice.
- **Omarchy integration.** It is an `omarchy-dictation` backend, so the stock
  Alt + Space and Right Alt bindings work, and it has a user systemd unit,
  OSD states, tones and a `doctor`.
- **A bar widget and its card.** A small microphone/loading/error mark shows
  the current phase and the last transcript in its tooltip. Click it for a
  card with Start/Stop, Copy and Paste, the dictation history and, behind a
  Settings header, the seven settings (injection, commit, model, language,
  silence threshold, on-screen card, tones); each change goes through the
  daemon, which validates it, rewrites the config and restarts to apply it.
  The daemon pushes state; the widget falls back to one status read on load
  and every 15 s so a dead daemon becomes "not running" instead of stale text.
- **An animated HUD.** The same plugin draws the dictation card itself: the
  microphone becomes a pearl braid that follows the voice, with the partial
  tail, transcribing, done and error states in the stock OSD's colours and
  footprint. Without the plugin Scribe keeps the stock Omarchy OSD card. See
  [docs/hud.md](docs/hud.md).
- **Cloud, with the cost and privacy in front.** The installer says that audio
  leaves the machine, what ElevenLabs charges, and verifies the key before
  writing anything.

Two lines that matter:

> **Live text** is committed through fcitx5 while you speak. **`auto`** uses it
> only when the focused field has an input context, and otherwise pastes the
> finished transcript once at stop. **`deferred`** always pastes once;
> **`live`** never pastes.

## Requirements

- Omarchy with Hyprland, PipeWire, fcitx5 and its `omarchy-fcitx5.service`,
  `wl-clipboard`, `omarchy-clipboard-paste-text`, and the Omarchy dictation
  helpers.
- An ElevenLabs account and API key.
- For live typing: the fcitx5 addon under `/usr/lib/fcitx5/` and
  `/usr/share/fcitx5/addon/` (the install below builds and installs it; it is a
  system file, so that one step needs `sudo`).
- To build: Rust 1.99 (see `rust-toolchain.toml`) and CMake plus the fcitx5
  headers for the addon.

## Install

### Release tarball

The [v0.2.0 tarball](https://github.com/enginkirmaci/omarchy-scribe/releases/tag/v0.2.0)
builds offline: the crates are vendored, so `cargo` needs no network. You need
the Rust toolchain named in `rust-toolchain.toml`, CMake and the fcitx5 headers.

```bash
tar xf omarchy-scribe-0.2.0.tar.gz
cd omarchy-scribe-0.2.0

# Live typing: the addon is a system file, so this step needs sudo.
cmake -S addon -B build/addon -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/usr
cmake --build build/addon
sudo cmake --install build/addon
systemctl --user restart omarchy-fcitx5.service

bin/install                       # binary, adapter, helpers and unit
omarchy-install-dictation-scribe  # key, config, backend
scribe doctor
```

Skipping the addon step is supported: `auto` and `deferred` then paste once at
the end of a take, and `live` refuses instead of pretending.

The tarball is a source release; `SHA256SUMS` on the same page verifies it.

### From a checkout

`bin/install` builds the release binary and installs it, the Omarchy adapter,
the onboarding and removal helpers and the systemd user unit under
`~/.local/bin` and `~/.config/systemd/user`. It does not enable the unit or
choose the backend:

```bash
bin/install
omarchy-install-dictation-scribe
scribe doctor
```

Make sure `~/.local/bin` is on the graphical session's PATH. `bin/install`
never copies anything into `/usr`; without the addon above, a local install
pastes at stop.

## First run: key, cost, privacy

`omarchy-install-dictation-scribe` checks the prerequisites, explains that the
audio is transcribed in the cloud, states the current price and links the
pricing page, then takes the key from `$ELEVENLABS_API_KEY`, an existing
`~/.config/omarchy-scribe/api-key`, or a hidden prompt. It verifies the key
against ElevenLabs **before** writing anything:

```bash
omarchy-install-dictation-scribe
```

A rejected key prints the server's reason once and leaves the key, config,
backend and unit untouched. A successful run:

- writes the key with mode `0600` to `~/.config/omarchy-scribe/api-key`;
- creates `config.toml` only if it is missing, with `inject = "auto"` by
  default (`--inject live|deferred` overrides that for a new config);
- records the previous dictation backend in `installed-state`;
- enables and restarts `omarchy-scribe.service`, selects `scribe` with
  `omarchy-dictation-use`, reloads Hyprland and sends a ready notification;
- re-runs safely: the same key, config and backend are not churned.

`--yes` runs without a prompt. If the addon object is absent, the installer
restarts fcitx5 once and re-probes; if it is still absent, it leaves `auto` in
place and says that live needs the addon.

At the end, an interactive run asks whether to install the bar widget. Pass
`--panel` to install it without asking, or `--no-panel` to skip it. The widget
is copied to `~/.config/omarchy/plugins/scribe.panel/`, enabled, and placed on
the right side of the bar. If the shell is not running, those last two steps
fail; run them when it is:

```bash
omarchy plugin enable scribe.panel
omarchy bar put scribe.panel --section right
```

The widget shows a microphone when Scribe is ready (dim when the daemon is not
running), the urgent microphone while recording, a loading glyph while
finalising and an alert glyph on error. Its tooltip is the last transcript,
bounded and plain text (the bar's tooltip sink is `Text.PlainText`).

The card is a keyboard panel: its search line takes the keyboard when it opens,
so typing filters the history, Up and Down move the cursor, Return pastes the
cursored entry and Escape closes the card. A row pastes that entry into the
window you were in; the card closes first so the text lands in the right place.
Clear asks once ("This removes N entries.") before it empties the file. The
settings sit behind a Settings header because the history is what the card is
opened for.

The same plugin carries the animated dictation card, so `--panel` installs both
surfaces. While recording, the card shows a pearl braid that opens with the
microphone level instead of a static microphone glyph; partial text,
`Transcribing…`, `Done` and `Error` follow on the same card. It is only used
when the shell plugin is installed, enabled and running; otherwise Scribe falls
back to `omarchy osd`. `osd = false` turns both off.

![The dictation HUD in recording, partial, transcribing, done, error and listening states](docs/hud-states.png)

![Scribe bar widget in the dark theme: idle, recording, finalising, error, not running](docs/panel/states-dark.png)
![Scribe bar widget in a light theme: idle, recording, finalising, error, not running](docs/panel/states-light.png)
![Scribe on the live bar: idle, recording, error](docs/panel/live-bar-states.png)

The tooltip strings ship in English, Danish and Arabic; see
[the Arabic tooltip](docs/panel/tooltip-ar.png) for the RTL rendering. The
images and how they were rendered are described in
[docs/panel/README.md](docs/panel/README.md).

**Cost:** $0.22 per audio hour for realtime and $0.20 per audio hour for batch
as of 2026-11-17, linked from <https://elevenlabs.io/pricing>. The key check
uploads 0.4 seconds of silence (about $0.00002). Prices are ElevenLabs', not
this project's, and can change.

**Privacy:** audio leaves the machine and is transcribed by ElevenLabs. The
local key is plaintext at mode `0600`, failed WAVs are kept for recovery, and
`keep_audio`/`retry-last` can leave transcript sidecars. See
[docs/privacy.md](docs/privacy.md) before installing.

## Keys and commands

The stock Omarchy bindings are Alt + Space (toggle) and Right Alt hold
(push-to-talk). Omarchy only loads them while the selected backend is present,
and a personal `~/.config/hypr/bindings.lua` can unbind them; `scribe doctor`
reports that without editing it.

| Command | Purpose |
|---|---|
| `scribe toggle` | Start or stop a session. The normal Alt + Space path. |
| `scribe start` / `scribe stop` | The Right Alt hold pair; verbs stay distinct. |
| `scribe status [--json]` | Phase, elapsed time, model, last error, last transcript and spool path. |
| `scribe doctor [--json] [--online]` | Read-only checks with hints; `--online` spends about $0.00002. |
| `scribe retry-last` | Batch-transcribe the newest failed take, save the text, paste once. |
| `scribe verify-key` | Upload 0.4 s of silence to prove the key works. |
| `scribe config path` / `check` | Print resolved paths / parse the config and show key presence. |
| `scribe transcribe --file <wav>` | Batch or realtime file transcription for debugging and measurement. |
| `scribe history [--json] [--limit N]` | The last dictations from `history.json`, newest first (`--limit 0` for all). |
| `scribe history search <text> [--json]` | Search the history text; `İ/ı` and `I/i` are folded together. |
| `scribe history clear --yes` | Empty the history file. |
| `scribe usage [--json]` | Audio dictated this month (UTC) and all time, summed from the history — no network call. |
| `scribe settings [--json]` | The settings the panel edits, read from the running daemon. |
| `scribe settings set <key> <value>` | Validate and save one or more settings; the daemon restarts to apply them. |
| `scribe copy-last` / `paste-last [--id <entry>]` | Copy or paste one history entry once; without `--id`, the newest. |
| `scribe quit` | Ask the running daemon to exit. |

Each finished dictation is appended to
`~/.local/share/omarchy-scribe/history.json` (0600 in a 0700 directory) with its
text, model, language and timestamps. It keeps 30 days or 1,000 entries by
default (`history`, `history_retention_days`, `history_retention_entries` in
[docs/configuration.md](docs/configuration.md)); `scribe history clear --yes`
removes it, and no audio path is ever written there.

**How much have I dictated?** `scribe usage` sums the stored durations for
this month (UTC) and all time, and the card shows the month under the key
line. It makes no network call: ElevenLabs' account endpoint reports
character credits, which is text-to-speech billing, while dictation is billed
per audio hour, so a credits figure would not describe what you dictated.

## How text reaches the app

- **`auto` (default):** probe fcitx5. Live preedit and committed segments when
  the addon can reach the focused field; one paste at stop otherwise. The
  choice is per session, not per app setting.
- **`live`:** live only. If the addon or context is missing, the session still
  records and then copies the text at stop instead of pasting. If live stops
  after it started, the remainder is copied with a notification.
- **`deferred`:** always one paste at stop, even where live is available.
- **Focus guard:** if the active Hyprland window changes, the preedit is
  cleared, the remaining text is copied and Scribe does not paste. A change
  inside one window cannot always be detected; the guard is a safety net, not
  a guarantee.
- **Paste:** `omarchy-clipboard-paste-text --universal`, or a direct
  `wl-copy` + `hyprctl dispatch 'o.universal_paste'` for very long text, a
  leading `-`, or a missing helper.
- **Clipboard:** `keep` leaves the transcript on the clipboard (and in
  Omarchy's history); `restore` puts the previous text back, text only, best
  effort.

The T02 paste matrix and the T02c fcitx5 spike covered GTK4, Qt, Chromium,
Zen/Firefox, Alacritty, an XWayland app, Turkish diacritics and a physically
held modifier. Live depends on the app exposing an fcitx5 input context; `auto`
is the mode that admits that.

## Configuration

The file is `~/.config/omarchy-scribe/config.toml`. Every key, default,
accepted value and effect is in [docs/configuration.md](docs/configuration.md).
The short version:

```toml
language = "auto"     # or "tr", "de", ...
inject = "auto"       # auto | live | deferred
clipboard = "keep"    # keep | restore
keep_audio = false
```

The daemon reads the file at startup; restart the service after an edit.
`scribe config check` and `scribe doctor` name a parse error with its line.

## Recovery

Failed takes are kept in `~/.local/state/omarchy-scribe/recordings/` (mode
`0700`, WAVs `0600`). A daemon notification offers **Retry**, which runs:

```bash
scribe retry-last
```

It transcribes the newest failed take with the batch model, writes the
transcript sidecar before pasting, and never pastes the same take twice. If the
paste fails, the text stays on the clipboard and the sidecar stays on disk. The
daemon prunes WAVs older than 7 days or beyond 200 MB at startup, always
keeping the newest failed take.

## Troubleshooting

Run `scribe doctor` first. The table of common failures and exact commands is
in [docs/troubleshooting.md](docs/troubleshooting.md); the most common cases
are a missing key, the wrong selected backend, fcitx5 not running, the addon
not loaded, and the daemon not started.

| Symptom | First step |
|---|---|
| “No ElevenLabs API key” | Run `omarchy-install-dictation-scribe`; check the key file mode. |
| Alt + Space does nothing | `cat ~/.config/omarchy/defaults/dictation`; select `scribe`; reload Hyprland. |
| Text arrives as one paste | That is `auto` working without an fcitx5 context. Check `doctor`, then restart fcitx5 if live is expected. |
| “The scribe daemon is not running” | `systemctl --user start omarchy-scribe`; read the journal. |
| Network died mid-take | The WAV is kept; run `scribe retry-last` when the network is back. |

```bash
systemctl --user status omarchy-scribe
journalctl --user -u omarchy-scribe -n 100 --no-pager
scribe status --json
```

## Uninstall

```bash
omarchy-remove-dictation-scribe
```

Stops and disables the unit, restores the backend recorded before Scribe when
that backend's installer still exists, and keeps the key and config. `--purge`
asks before removing them; `--purge --yes` skips the question. `bin/uninstall`
does the same for the local files and keeps the user data. Both remove the bar
widget from `~/.config/omarchy/plugins/scribe.panel/` and rescan the shell.

The system-wide fcitx5 addon is a package file and is removed by the package
manager, not by these scripts.

## Development

```bash
bin/build           # release binary
bin/build-addon     # addon against the installed fcitx5 headers
bin/test            # Rust tests, then tests/shell/*.sh
bin/lint            # rustfmt --check and clippy -D warnings
omarchy plugin validate share/panel
tools/look-panel share/panel
tools/look-panel-tooltip ar /tmp/tooltip-ar.png
tools/lint-panel share/panel/*.qml
```

CI runs the Rust tests, lint, the shell tests and the compile-only addon job in
Arch containers; live API calls stay manual. The tests never touch the
live API, the microphone or the running desktop.

### Debugging in VS Code

The repository ships `.vscode/launch.json` with CodeLLDB configurations for:

- the daemon, `scribe doctor`, and a WAV through `scribe transcribe` (it asks
  for the path and realtime/batch);
- the library tests and the `doctor` integration tests;
- attaching to a daemon that is already running.

Install the recommended extensions when VS Code asks; debugging needs
CodeLLDB. The daemon configuration uses the same socket as the product, so
stop the installed unit first (`systemctl --user stop omarchy-scribe`) or give
the debug session a private `XDG_RUNTIME_DIR`. The key is read exactly like
the product's: `ELEVENLABS_API_KEY`, then
`~/.config/omarchy-scribe/api-key`, then the legacy file.

`tools/look-panel` runs Omarchy's plugin preview with a known `Color`-name bug
patched, so the widget is drawn with the active theme; `tools/look-panel-tooltip`
renders its translated tooltip; `tools/lint-panel` gives `qmllint` the shell's
import path. All are development tools.

Repository map: `src/` for the daemon and CLI, `addon/` for the fcitx5 addon,
`share/` for the unit and Omarchy scripts, `bin/` for the developer entry
points, `tests/` for integration and shell tests, `tools/` for preview helpers, and
`tasks/` for the plan.

## Shape (provisional)

- **`scribe`** — Rust daemon: PipeWire capture → Scribe Realtime → committed
  text at the cursor. OSD card and tones for state, toggle key for control.
- **fcitx5 addon** — a small MIT C++ addon that commits text and shows preedit
  over D-Bus; Omarchy runs fcitx5, so this is the live path.
- **Quickshell bar widget (Phase B preview)** — state, last transcript; the
  keyboard panel with actions, settings and history follows.
- **Distribution** — a reproducible release tarball that builds offline, with
  no package-manager recipe and no upstream submission.

## License

MIT.

## Non-goals

Local models, meeting transcription, LLM rewriting profiles, a private Wayland
IME, a `wtype` path, macOS/Windows.
