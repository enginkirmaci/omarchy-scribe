# Task List — Scribe (Phase A) and Phase B outline

Implementation plan: [plan.md](plan.md)
Source spec: [docs/ideas/scribe.md](../docs/ideas/scribe.md)

This file is the task list target: every task is a checklist item with
acceptance criteria and a verification step. There is no external tracker.
Check a box only when the evidence named beside it exists (a test, a command
output, a report, a link).

## Working agreements

- One task, one focused commit (or a small series); `bin/test` and `bin/lint`
  pass before the task is checked off.
- Tests never call the live API, the user's microphone, or the running desktop;
  fakes on `PATH`, local servers and temporary directories only. The single
  opt-in live smoke test is `SCRIBE_LIVE_TEST=1`.
- Never commit a key, audio, or a transcript. Logs must not contain transcript
  text, keys, or window titles beyond what a bug report needs.
- Never edit Omarchy's configuration or the user's keybindings. The installer
  writes only `~/.config/omarchy-scribe/`, a systemd user unit, and (Phase B)
  an opt-in plugin directory; backend selection goes through
  `omarchy-dictation-use`.
- If a task grows past its card, split it and update both this file and
  `plan.md`; do not silently widen scope.
- When a gate closes or a decision changes, record it in the plan's Decisions
  log.

## Checkpoints

### Checkpoint A — after T02/T02c
- [x] Paste matrix and fcitx5 addon report exist and Gate 2 is recorded.
- [x] The router matches the reports: `auto` probes the focused window, `live`
      commits through the addon, and paste is used where the probe is false.

### Checkpoint B — after T07
- [x] `bin/build`, `bin/lint`, `bin/test` pass from a clean shell.
      Re-run on 2026-12-11 under `env -i` with only HOME/PATH: 183 Rust tests
      and 51 shell assertions, 0 failed, 0 ignored.
- [x] CI green on a pushed branch; clippy failures fail the build.
      `cargo clippy --all-targets -- -D warnings` runs in the Rust job.
- [x] Config/key tests cover precedence, permissions, legacy fallback and
      language mapping.
      Precedence gaps closed on 2026-12-11: env over an existing key file, and
      a configured key file over the default.
- [x] Naming decided (binary `scribe` unless renamed first).
      Final: binary `scribe`, package/unit `omarchy-scribe`.

### Checkpoint C — after T12
- [x] All engine tests pass without the live API.
      183 tests, none ignored, no live key in the environment.
- [x] No transcript text at info level.
      There is no logging framework; transcript text is only written by the
      explicit `transcribe` output and `status`.

### Checkpoint D — after T17
- [ ] `scribe toggle` reaches the daemon; `status --json` follows `recording →
      finalising → idle`; the addon probe reports the focused window.
- [ ] `doctor` explains a missing key, a 0644 key and a stopped service on a
      temporary `HOME`.
- [x] A killed network keeps the WAV; `retry-last` is covered by the recovery
      suite (`cargo test recovery`, 25 integration tests).

### Checkpoint E — after T19/T20
- [x] The adapter forwards `toggle`/`start`/`stop` unchanged
      (`tests/shell/adapter.sh`), and the owner's Right Alt hold pair produced a
      real transcript through the daemon on 2026-12-11.
- [x] Unit starts at login, restarts on failure, stops cleanly.
      On 2026-12-11 a real-HOME install was enabled with
      `systemctl --user enable --now omarchy-scribe`; the enable symlink lands
      in `graphical-session.target.wants`, `status --json` answered `idle`,
      `kill -9` of the main PID was followed by a new PID within the 2 s
      restart delay, and stop/disable/`bin/uninstall` left no unit, no binary
      and no daemon. An actual logout/login was not performed.
- [x] Installer works from a clean `~/.local` install, records the
      injection mode (`auto` by default), restarts fcitx5 and probes the addon,
      and is idempotent (T19: fresh temp `HOME` run, and a re-run with no churn).
- [x] Uninstall restores the previous backend and stops the service (T20).

### Checkpoint F — after T24
- [x] The release tarball builds and installs into a temporary `HOME`, and
      `doctor` explains the missing key (2026-12-11; the uninstaller was
      exercised on the real `HOME` in T18/T20).
- [x] Every MVP bullet in the spec is implemented. The live OSD and
      tone output were never observed on the desktop (that check was
      dropped); the payloads and tone files are covered by tests.

### Checkpoint G — after T28 (Phase B)
- [ ] Panel state, re-paste, settings and history work; stale state impossible.
- [ ] Plugin validated and looked at in light/dark/Danish/Arabic.
- [ ] History retention, clear-all and no-audio-by-default documented and tested.

---

## Phase 0 — Validate the premise

### T02 — Spike: text-injection safety matrix

**Phase:** 0 · **Size:** S/M · **Depends on:** none · **Timebox:** half a day

**Description:** Prove the fallback: clipboard + universal paste must reach
every app that the fcitx5 addon cannot (apps with no focused text input
context). Test whole-text `wtype` only as a negative control, so the report
documents why it is not the product. Live insertion is T02c.

**Acceptance criteria:**
- [x] `tools/spikes/inject-matrix.sh` types a fixed Turkish string
      (`İstanbul'da güzel bir gün; ığdır, şöyle, çalışıyor — 60 chars`) and a
      300-character variant into the focused window, with one method per run.
- [x] Methods covered: `omarchy-clipboard-paste-text --universal <text>`; a
      direct `wl-copy` + `hyprctl dispatch 'o.universal_paste'` run to
      separate clipboard-settle time from the chord; and `wtype -- <text>` as
      one burst (expected to fail or corrupt, and not a candidate).
- [x] Applications covered: a terminal (alacritty or foot/ghostty), a native
      GTK editor, Chromium or an Electron app, and at least one XWayland
      window (check `hyprctl -j activewindow` for `xwayland: true`).
- [x] Clipboard history: after a universal paste,
      `jq '.[0]' ~/.local/state/omarchy/clipboard-history.json` holds the whole
      sample as one entry; after a `wtype` run no entry is added. Record this
      in the report, because it rules out per-commit paste as a live design.
- [x] Right Alt held was tested on the real fcitx5 path in T02c and passed;
      `wtype` is excluded by design and is not a product candidate.
- [x] `docs/spikes/text-injection.md` has a pass/fail table (app × method ×
      length), the first failing character when there is one, reproduction
      steps, and a recommendation for the paste fallback: it must pass in a
      terminal and an XWayland window; if it does not, stop before T10B. Live
      eligibility is T02c's decision, not this report's.

**Verification:**
- [x] `bash tools/spikes/inject-matrix.sh helper "İstanbul'da güzel bir gün; ığdır, şöyle, çalışıyor"`
- [x] The same for each method and app; results copied into the report.
- [x] `jq '.[0]' ~/.local/state/omarchy/clipboard-history.json` after the
      universal-paste run shows one complete entry, not fragments.
- [x] Read `/usr/bin/omarchy-dictation-hex` and
      `/usr/bin/omarchy-clipboard-paste-text` to confirm the stock split
      (capture in the app, `--universal` at stop); cite both in the report.

**Files likely touched:** `tools/spikes/inject-matrix.sh`,
`docs/spikes/text-injection.md`

**Notes:** Passed 2026-12-10; see
[`docs/spikes/text-injection.md`](../docs/spikes/text-injection.md). Physical-modifier tests are manual and must not be automated with
`wtype -M` (that changes the virtual keyboard, not the physical state).
Voxtype's docs describe the `wtype` failover chain and paste mode; link them as
prior art, not as a recommendation. Hex's whole-text path is `wl-copy` plus a
`wtype`-sent chord; its live path is an input method, which cannot coexist with
Omarchy's fcitx5 (T02c).

---

### T02c — Spike: fcitx5 commit addon on this desktop

**Phase:** 0 · **Size:** S/M · **Depends on:** none · **Timebox:** 1 day

**Description:** Prove the only viable live path on Omarchy: an fcitx5 addon
that exposes text commit and preedit over D-Bus. Build the upstream
`fcitx5-commit` addon from a scratch checkout (or install the AUR package),
restart fcitx5, and test the real protocol before writing Scribe's own addon.
This is the go/no-go for live typing.

**Acceptance criteria:**
- [x] Build and install `fcitx5-commit` against fcitx5 5.1.24; restart
      `omarchy-fcitx5.service`; `busctl --user introspect org.fcitx.Fcitx5
      /commit` lists `CommitString` and `SetPreedit`.
- [x] A 60-character Turkish sample sent through `CommitString` arrives intact
      in a GTK4 editor, a Qt6 app, Chromium, Zen/Firefox, Alacritty and a GTK
      app under XWayland; a 300-character sample arrives intact in Chromium.
      Electron was not available.
- [x] `SetPreedit("...")` shows underlined text, replaces the previous preedit,
      and `CommitString(final)` replaces it atomically. After a focus change,
      `SetPreedit` returns false and the stale preedit is gone.
- [x] An empty `CommitString("")` returns true only when a text field has
      focus; record the result with no focused field, a terminal, and an
      XWayland app (do not assume false for the last two).
- [x] A commit while Right Alt is physically held arrives intact and does not
      trigger menus or shortcuts.
- [x] `fcitx5-remote -c` (inactive) and `fcitx5-remote -o` both still accept
      commits, or the report says live requires the active state.
- [x] A terminal (alacritty, foot or ghostty) and an XWayland app are tested:
      record whether fcitx5 has an input context there and whether commit
      arrives; on this desktop Alacritty and a GTK app under XWayland both
      worked, so the probe decides, not the window class.
- [x] Latency of `CommitString`/`SetPreedit` (median of 20 calls) and whether
      rapid preedit updates flicker are recorded.
- [x] `docs/spikes/fcitx5-commit.md` has the app × method table, the restart
      procedure, focus and held-modifier results, and records the decided
      implementation (own MIT addon, no AUR dependency), default
      `live_preedit`, and whether hold-to-talk can live.
- [x] The spike addon is uninstalled and fcitx5 is restarted back to its
      previous state.

**Verification:**
- [x] `busctl --user call org.fcitx.Fcitx5 /commit io.github.vendetta1871.Commit1 SetPreedit s "test"`
- [x] `busctl --user call org.fcitx.Fcitx5 /commit io.github.vendetta1871.Commit1 CommitString s "İstanbul'da güzel bir gün; ığdır, şöyle, çalışıyor"`
- [x] `journalctl --user -u omarchy-fcitx5 -n 50 --no-pager` shows the addon
      loaded and no commit errors.

**Files likely touched:** `docs/spikes/fcitx5-commit.md` (no product code)

**Notes:** Passed 2026-12-10; see
[`docs/spikes/fcitx5-commit.md`](../docs/spikes/fcitx5-commit.md). The upstream
GPL addon was installed only for the spike and removed afterwards. This touches
the real fcitx5 seat and needs a restart of the user's input method. If commit
or preedit fails in GTK or Chromium on another machine, stop before T10A and
revisit the product with the human.

---

## Phase 1 — Foundations

### T05 — Repo scaffold and dev scripts

**Phase:** 1 · **Size:** M · **Depends on:** none

**Description:** Turn the idea-only repository into a Rust project whose
binary is named `scribe` (required by Omarchy's binding guard), with the same
`bin/build`, `bin/test`, `bin/lint` rhythm Omarchy's apps use.

**Acceptance criteria:**
- [x] `cargo` project: package `omarchy-scribe`, library `scribe`, binary
      `scribe`; `Cargo.lock` committed; MSRV recorded in `Cargo.toml`.
- [x] `rust-toolchain.toml` pins `stable` with `rustfmt` and `clippy` (no
      download surprise on Arch, where `rust` is a plain package).
- [x] `LICENSE` is the MIT text and `Cargo.toml` declares
      `license = "MIT"`; the addon's source carries the same SPDX header.
- [x] `bin/build` builds release; `bin/test` runs `cargo test --all-targets`
      (at least one real test exists); `bin/lint` runs
      `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`.
- [x] Scripts work when `cargo` is only in `~/.cargo/bin` (prepend it when
      missing), and `bin/*` are executable.
- [x] `scribe --version` prints the package version; `git status` is clean
      after a build (target ignored).

**Verification:**
- [x] `bin/build && bin/test && bin/lint`
- [x] Add a deliberately unused `let` to a function: `bin/lint` fails; remove
      it.
- [x] `./target/debug/scribe --version`

**Files likely touched:** `Cargo.toml`, `rust-toolchain.toml`, `src/main.rs`,
`src/lib.rs`, `bin/build`, `bin/test`, `bin/lint`, `LICENSE`

**Notes:** Implemented 2026-12-10; `bin/build`, `bin/test` and `bin/lint` pass,
and the deliberate unused-variable check was run. Do not install the binary
yet; `bin/install` arrives in T18. Before naming, confirm `command -v scribe`
and `pacman -Qo /usr/bin/scribe` find nothing.

---

### T06 — CI workflow

**Phase:** 1 · **Size:** S · **Depends on:** T05

**Description:** Build, lint and test every push in an Arch container, the
target platform, without the live API or a desktop.

**Acceptance criteria:**
- [x] `.github/workflows/test.yml` runs on push and pull request in
      `archlinux:latest` (or equivalent), installs the Rust toolchain plus
      `git` and `base-devel` (the latter for the linker and, later, the bundled
      SQLite), and runs `cargo fmt --check`,
      `cargo clippy --all-targets -- -D warnings`,
      `cargo test --all-targets`.
- [x] Dependencies are cached; a second run is clearly faster.
- [x] A failing clippy warning fails the workflow; no step is `continue-on-error`.
- [x] A separate `addon` job installs `fcitx5` and `cmake`, builds
      `addon/` with `bin/build-addon`, and checks the shared library's
      dependencies; it does not try to load the addon.

**Verification:**
- [x] Push a branch with the workflow and open the run; all jobs green:
      run 48594569695 on `main` (Rust and fcitx5 addon).
- [x] A deliberate lint error fails the local equivalent (`-D warnings` failed
      on a real `await_holding_lock` finding during development).

**Files likely touched:** `.github/workflows/test.yml`

**Notes:** Implemented 2026-12-10. The latest real GitHub run (48594569695) is
green for both jobs. Validated with actionlint 1.7.12 and by reproducing both jobs in an
`archlinux:latest` container: the addon build linked `libFcitx5Core.so.7` and
`libFcitx5Utils.so.2` with no unresolved libraries. The Rust job installs
`git` before checkout because the base image has none. Caches: registry keyed
by `Cargo.lock`, target keyed by rustc version plus the lock. The unit tests
use fakes, so `pipewire`, `fcitx5` and `qmllint` are not needed in the Rust
test job.

---

### T07 — Configuration, paths and API key handling

**Phase:** 1 · **Size:** M · **Depends on:** T05

**Description:** One module that answers "where are my files, what are my
settings, and which key do I use", with no process-global environment reads
that tests cannot control.

**Acceptance criteria:**
- [x] `~/.config/omarchy-scribe/config.toml` parsed into a typed struct with
      defaults for: `model` (`scribe_v3_live`), `language` (`auto`), `commit`
      (`vad`), `vad_silence_threshold_secs` (1.0), `inject` (`auto`),
      `live_preedit` (true), `hold_live` (true, confirmed by T02c), `commit_timeout_ms`
      (500), `clipboard` (`keep`), `paste_settle_ms` (250), `osd`, `tones`,
      `max_session_secs` (600), `keep_audio` (false), `key_file`.
- [x] `inject` accepts only `auto|live|deferred`, `clipboard` only
      `keep|restore`; `commit_timeout_ms` is clamped to 100–5000; any other
      value is rejected with the key name.
- [x] Unknown keys and malformed TOML produce a one-line actionable error;
      the daemon can start with defaults and expose `config_error` (tested in
      T14/T15, typed here).
- [x] Key precedence: `$ELEVENLABS_API_KEY`, then
      `~/.config/omarchy-scribe/api-key`, then
      `~/.config/elevenlabs/api-key`; CR and surrounding whitespace stripped;
      empty means "no key".
- [x] Key file or config readable by group/other logs one warning (never the
      value); the key type's `Debug`/`Display` never prints it.
- [x] `language = auto` maps an Omarchy language file (`tr-TR` → `tr`) or is
      omitted; explicit ISO codes pass through.
- [x] `scribe config path` prints the resolved config, key and state paths;
      `scribe config check` exits 1 with the parse error when invalid.

**Verification:**
- [x] `cargo test config key`
- [x] Temp XDG dirs test: env override, legacy fallback, missing key, 0644
      warning, bad TOML, `tr-TR` mapping, invalid `inject`/`clipboard`, and a
      `commit_timeout_ms` below the floor.
- [x] `scribe config path` and `scribe config check` on the real machine.

**Files likely touched:** `src/config.rs`, `src/key.rs`, `src/paths.rs`,
`src/main.rs`

**Notes:** Implemented 2026-12-10; 13 tests pass and `scribe config path` /
`config check` work on the real machine. Tests inject an `Env` value; never
mutate the process environment.

---

## Phase 2 — Engine

### T08 — Audio capture and session spool

**Phase:** 2 · **Size:** M · **Depends on:** T07

**Description:** A testable microphone source that yields 16 kHz mono s16
chunks and, at the same time, writes the take to a WAV that survives failure.

**Acceptance criteria:**
- [x] `SoundSource` trait with a `PwRecord` implementation and a fake; chunks
      are `Vec<i16>` of exactly 100 ms (1,600 samples) except the last.
- [x] Spawns `pw-record --rate 16000 --channels 1 --raw --format s16
      --latency 20ms -` (long options only) with stderr captured; a child that
      exits early produces a typed error carrying its last stderr line.
- [x] Stop sends SIGINT, waits up to 300 ms for the child, then SIGKILLs; no
      orphan survives a dropped session.
- [x] Spool WAV is 16 kHz, mono, 16-bit, in
      `$XDG_STATE_HOME/omarchy-scribe/recordings/` with 0700 dir and 0600 file,
      valid after finalisation and readable by `hound`.
- [x] `max_session_secs` ends the source cleanly (used by T14).
- [x] Missing `pw-record` yields "pw-record not found" with no panic.

**Verification:**
- [x] `cargo test` (46 library tests, including `audio` and `spool`)
- [x] Fake `pw-record` script emits known frames; assert chunk sizes, byte
      order, WAV header and file modes.
- [x] `ffprobe` the spooled WAV from a manual 2 s run: `pcm_s16le`, 16000 Hz,
      mono.

**Files likely touched:** `src/audio.rs`, `src/spool.rs`, `tests/audio.rs`,
`tests/spool.rs`

**Notes:** Implemented 2026-12-10. Do not use `-r`/`-c`; those short aliases
are not supported by `pw-record` 1.6.12 and produce a misleading "no target
node available". The WAV header is written by hand and asserted byte for byte;
the 2 s manual run was `pcm_s16le`, 16000 Hz, mono with 0700/0600 modes.
`Spool::drop` patches the header, so even a cancelled session leaves a readable
file. `ScriptedSource` is the fake the daemon tests will use.

---

### T09 — Scribe Realtime WebSocket client

**Phase:** 2 · **Size:** M · **Depends on:** T07

**Description:** The protocol, minimal and typed: connect with the API key,
send PCM chunks, surface partials and committed segments, commit on stop, and
turn server errors into sentences a user can act on.

**Acceptance criteria:**
- [x] URL built from config: `model_id`, `audio_format=pcm_16000`,
      `commit_strategy=vad`, `vad_silence_threshold_secs`,
      `language_code` (omitted for auto), `include_timestamps=false`; auth via
      `xi-api-key` header and a `User-Agent` naming the project.
- [x] Typed events for `session_started`, `partial_transcript`,
      `final_transcript`, `committed_transcript`,
      `committed_transcript_with_timestamps`, `error`; unknown message types
      are ignored, not fatal.
- [x] `stop_and_drain` sends the final chunk/commit message and waits up to
      3 s for the last `committed_transcript` before closing.
- [x] Connect timeout 5 s; bounded channels (no unbounded buffering); every
      error code maps to a user sentence (auth, quota, rate limit, invalid
      request, session time limit, insufficient audio).
- [x] If the model is rejected before any audio is sent, retry once with
      `scribe_v2_realtime`; never after audio has been sent.
- [x] No transcript text or key at info level.

**Verification:**
- [x] `cargo test realtime` against a local `tokio-tungstenite` server that
      asserts query/header and scripted events, including a rejected handshake
      and an `auth_error` event.
- [x] Assert order: committed segments arrive in order; commit precedes close.

**Files likely touched:** `src/realtime/mod.rs`, `src/realtime/protocol.rs`,
`tests/realtime.rs`

**Notes:** Implemented 2026-12-10 with `tokio-tungstenite` + rustls (ring).
The 5 s connect timeout and the 3 s drain are real timers; after the first
committed segment the drain waits 200 ms of quiet so a second segment is not
lost. A handshake rejection with 400/404/422 is the only retry, and only
before any audio. The real endpoint accepted `scribe_v3_live` in a no-audio
smoke test (`examples/realtime_probe.rs`). Protocol facts are in the plan's findings; the event reference is
<https://elevenlabs.io/docs/eleven-api/guides/how-to/speech-to-text/realtime/event-reference>.
`keyterms` (jargon bias) and `no_verbatim` (drop filler words) are candidate
follow-ups only if Turkish accuracy shows jargon or filler problems; they are not MVP
scope and must not creep into this task.

---

### T10A — fcitx5 commit addon

**Phase:** 2 · **Size:** M · **Depends on:** T02c, T05 · **Timebox:** 2 days

**Description:** The only C++ in the project: a small fcitx5 addon that exposes
text commit and preedit over D-Bus on fcitx5's own session-bus connection.
It is what makes live typing possible next to Omarchy's fcitx5.

**Acceptance criteria:**
- [x] `addon/` builds with CMake against fcitx5 ≥ 5.1; `bin/build-addon`
      builds it, and `bin/build` keeps building only the Rust binary.
- [x] Registers object `/scribe`, interface `io.github.omarchy.Scribe1`, with
      `CommitString(s) → b` and `SetPreedit(s) → b`; introspection from
      `busctl --user introspect org.fcitx.Fcitx5 /scribe` lists both.
- [x] `CommitString` uses `Instance::mostRecentInputContext()`; it returns
      false and commits nothing when there is no focused context; otherwise it
      clears any voice preedit on that context, commits the UTF-8 string, and
      returns true.
- [x] `SetPreedit` shows/replaces the underlined preedit atomically; an empty
      string clears it; it returns false when there is no focus or when the
      voice preedit belongs to a different input context, and clears the stale
      preedit. A focus-out handler clears it too.
- [x] No keyboard grab, no key-event handling, no reading or logging of
      surrounding text; the addon only writes text and preedit.
- [x] Installs `/usr/lib/fcitx5/libscribe_commit.so` and
      `/usr/share/fcitx5/addon/scribe_commit.conf`; fcitx5 loads it after a
      restart, and `busctl` calls work in a GTK editor and Chromium. Qt and
      Firefox use the same D-Bus path validated upstream in T02c.
- [x] Terminal and XWayland probes are recorded, not assumed: the spike found
      input contexts in Alacritty and an XWayland GTK app; an
      `fcitx5-remote -c` inactive fcitx5 still accepts commits, or the plan
      documents the required state.
- [x] The addon is MIT, standalone, and does not copy code from the GPL
      `fcitx5-commit`; only its behaviour is mirrored.

**Verification:**
- [x] `bin/build-addon && systemctl --user restart omarchy-fcitx5`
- [x] `busctl --user call org.fcitx.Fcitx5 /scribe io.github.omarchy.Scribe1 SetPreedit s "merhaba"`
- [x] `busctl --user call org.fcitx.Fcitx5 /scribe io.github.omarchy.Scribe1 CommitString s "İstanbul'da güzel bir gün"`
- [x] `journalctl --user -u omarchy-fcitx5 -n 50 --no-pager` is clean.

**Files likely touched:** `addon/CMakeLists.txt`, `addon/scribe_commit.cpp`,
`addon/scribe_commit.conf`, `bin/build-addon`

**Notes:** Implemented 2026-12-10; the addon is installed and loaded on the
development machine. It talks to fcitx5's DBus module (`IDBusModule::bus`) and
must run on fcitx5's main thread, which `ObjectVTable` already does. The
`.conf` needs `[Addon/Dependencies]` with `dbus`, or the module loads before
the bus exists and exports nothing. Keep it one file; restarting fcitx5 is
required after install and is the installer's job.

---

### T10B — D-Bus client and injection router

**Phase:** 2 · **Size:** M · **Depends on:** T10A, T02, T07

**Description:** Put committed text where the user is typing: preedit the
volatile tail and commit the finals through the fcitx5 addon, with paste as the
honest fallback. This is the live path; no `wtype` and no private IME.

**Acceptance criteria:**
- [x] `CommitClient` trait with `probe()`, `set_preedit(text)`,
      `commit(text)` and a typed error per failure; implementation uses `zbus`
      against `/scribe`, with a 500 ms timeout and no blocking of the tokio
      runtime.
- [x] Partials call `SetPreedit` (when `live_preedit = true`, the default);
      commits call `CommitString`; stop/cancel/focus-loss clears the preedit;
      exactly one space between committed segments and none at the end; a
      commit is applied once, in order.
- [x] `auto`: probe at session start; live when it returns true and the
      target window stays the one the session started in. If the probe is
      false, the addon is missing, fcitx5 is down, or focus changes, stop live
      and accumulate for one paste at stop. A focus change after live has
      started clears the preedit, copies the remainder and notifies; it never
      pastes into the new window.
- [x] The deferred paste path has the same guard: before pasting, compare the
      start window address; if it changed, copy the transcript and notify
      instead of pasting into the new window.
- [x] `live` never pastes: an unavailable addon or a lost focus leaves the
      transcript on the clipboard with one notification. `deferred` always
      pastes.
- [x] A held Right Alt is allowed because T02c passed the held-modifier test on
      this desktop. If it regresses, `auto` defers
      `start`/`stop` sessions and `doctor` explains why. The adapter's
      `toggle`/`start`/`stop` verbs are preserved.
- [x] Paste fallback: accumulates and calls
      `omarchy-clipboard-paste-text --universal <text>` once (direct
      `wl-copy` + `hyprctl dispatch 'o.universal_paste'` over 32 KiB, for text
      starting with `-`, or when the helper is absent); `clipboard = keep` by
      default, `restore` text-only and best-effort.
- [x] Status/errors name `addon_missing`, `fcitx_down`, `focus_lost`,
      `commit_failed`; no transcript or surrounding text in logs.
- [x] Tests use a fake `CommitClient` and a fake D-Bus service: assert probe,
      preedit/commit order, clearing, spacing, verb policy, focus change,
      clipboard restore skip, and fallback; no real fcitx5 in CI.

**Verification:**
- [x] `cargo test` (32 library tests plus 3 `tests/commit.rs` tests)
- [x] Manual: live in a GTK4 editor, Alacritty and Zen/Firefox with the product
      client; Chromium, Qt6 and XWayland passed T02c with the same addon API.
**Files likely touched:** `src/commit.rs`, `src/inject.rs`, `tests/commit.rs`,
`tests/inject.rs`

**Notes:** Code and automated tests complete 2026-12-10: the `zbus` client,
the router, the `hyprctl` window probe, the Omarchy paste sink, text-only
clipboard restore, the stable status names, and a fake `/scribe` service over a
zbus peer-to-peer Unix socket pair (no session bus in CI). The real client was
verified in GTK4, Alacritty and Zen/Firefox. Restore is best-effort and adds the
old text back to the clipboard history, which is why `keep` stays the default.
The focus-switch and live-app checks were dropped with the desktop pass on
2026-12-11; the router's probe, clearing, focus change and fallback paths are
covered by the fake-D-Bus tests. The clipboard watcher makes per-commit paste
unacceptable; live must be D-Bus.
`SetPreedit` false is the earliest focus-change signal, so treat it as a stop
condition, not a retry.

---

### T11 — OSD, tones and notifications

**Phase:** 2 · **Size:** M · **Depends on:** T07

**Description:** Make the recording obviously running: stock Omarchy OSD
states, two tones plus an error tone, and notifications with actions where a
notification is the right surface.

**Acceptance criteria:**
- [x] OSD calls: `omarchy osd -i microphone -m "Listening…" -d 0`; partial
      tail (last 40 characters, leading ellipsis) throttled to 4/s with `-d 0`;
      "Transcribing…" with `-d 0`; "Done" 800 ms; "No speech" 1,200 ms; error
      1,600 ms plus a notification.
- [x] A 2 s heartbeat re-sends the current in-progress card when nothing else
      changed, so a volume OSD does not permanently replace it.
- [x] Tones generated in Rust on first use in
      `$XDG_STATE_HOME/omarchy-scribe/cues/` (0600): start 880 Hz/80 ms, stop
      587 Hz/100 ms, error 311 Hz/180 ms, 48 kHz mono 16-bit with short fades;
      played with `pw-play`, detached, no blocking.
- [x] Notifications use `omarchy-notification-send` with a glyph and, where
      useful, one action (`scribe retry-last`, or the installer).
- [x] Missing `omarchy`/`pw-play` logs once and never fails a session.
- [x] Tests with fakes assert payloads, throttle, heartbeat and WAV format;
      generated files are not committed.

**Verification:**
- [x] `cargo test effects` (3 library + 9 integration tests)

**Files likely touched:** `src/effects.rs`, `src/tones.rs`, `tests/effects.rs`

**Notes:** Implemented 2026-12-10. `-d 0` keeps the card open; the shell
replaces it with the next OSD, hence the heartbeat. `Effects` methods take
`&self`, spawn helpers without awaiting, and reap them in the background;
`with_bin_dir`/`with_clock` are test seams. The error notification deliberately
has no action until `scribe doctor` or `retry-last` exists (T14/T17). Real OSD
and audio were not exercised on the desktop; the helper syntax was checked
against the installed commands. The live-shell check was dropped with the
desktop pass on 2026-12-11, so the payloads and tone files are verified by the
fakes only.

---

### T12 — `scribe transcribe` file/batch CLI

**Phase:** 2 · **Size:** M · **Depends on:** T09

**Description:** A command that transcribes a WAV through either pipeline,
prints text or JSON, and doubles as the measurement and debugging tool for the
Rust client. This is also the batch client T16 reuses.

**Acceptance criteria:**
- [x] `scribe transcribe --file <wav> [--mode batch|realtime] [--json]
      [--events] [--pace realtime|none]`; default `realtime`.
- [x] Batch: multipart POST to `/v1/speech-to-text` with `file`, `model_id`,
      `tag_audio_events=false`, optional `language_code`; 120 s timeout; parse
      `.text`; one retry on a model refusal with `scribe_v2`; clear errors for
      401/402/429/5xx and timeouts.
- [x] Realtime mode reuses T09, paces 100 ms chunks unless `--pace none`, and
      exits 0 with the full committed text only after the drain.
- [x] `--json` prints `{text, segments, model, duration_s, error?}`; no key or
      transcript in stderr.
- [x] Tests use a local HTTP server for batch and the local WS server for
      realtime; the live call is opt-in.

**Verification:**
- [x] `cargo test transcribe` (19 integration tests; full suite green)
- [x] Manual: `scribe transcribe --file <clip>.wav --mode realtime --json`
      against the live API on a 3 s public Turkish clip; it returned the full
      transcript, including the 0.1.1 fix for a clip that ends on speech.

**Files likely touched:** `src/batch.rs`, `src/cli.rs`,
`tests/transcribe.rs`

**Notes:** Implemented 2026-12-10. HTTP is `reqwest` 0.13 with
`rustls-no-provider` plus the process-wide ring provider; no curl/jq. A live
request with a deliberately invalid key proved HTTPS/TLS and the 401 mapping
without cost. On 2026-12-11 a paid live batch and realtime call transcribed a
3 s public Turkish clip correctly. The WAV parser accepts plain 16-bit PCM mono
and rejects float/stereo/other rates.

---

## Phase 3 — Daemon

### T13 — Session controller: happy path

**Phase:** 3 · **Size:** M · **Depends on:** T08–T11

**Description:** The state machine that turns "start" into a session: capture,
connect, stream, inject committed segments in order, finalise, report. No
socket yet; fully testable with fakes.

**Acceptance criteria:**
- [x] Phases `Idle`, `Connecting`, `Recording`, `Finalising`, `Error` with
      timestamps; `status()` returns a snapshot (phase, elapsed, model, last
      error, last transcript, spool path).
- [x] Capture starts before the WebSocket is connected; up to 2 s of pre-roll
      is flushed as soon as `session_started` arrives, so the first word is not
      lost.
- [x] Committed segments are injected exactly once, in order, before the
      session is reported finished; partials update preedit and the OSD, never
      committed text.
- [x] `stop` stops capture, commits, drains up to 3 s, injects the tail, sets
      the final OSD state, clears any preedit, and deletes the spool on
      success.
- [x] Tests drive fake source, client, injector and effects; assert ordering,
      pre-roll, single injection, spool lifecycle and phase transitions.

**Verification:**
- [x] `cargo test session` (5 integration tests)

**Files likely touched:** `src/session.rs`, `src/status.rs`,
`tests/session.rs`

**Notes:** Implemented 2026-12-10 with traits `SourceFactory`, `Connector`,
`Transcriber`, `SessionInjector` and `SessionEffects`; the real `Effects`
implements the last one. `pump()` is one recording step; T15's daemon loop
drives it until `Pump::Finished` or a stop request. No IPC here. The manual
foreground run was dropped with the desktop pass on 2026-12-11; the state
machine is covered by the integration tests.

---

### T14 — Session controller: failure, cancel and queue paths

**Phase:** 3 · **Size:** M · **Depends on:** T13

**Description:** Every way a dictation can go wrong must end in a known state,
a readable message, and a recording that is not lost.

**Acceptance criteria:**
- [x] Handled and tested: no key; WebSocket connect failure; `auth_error`,
      `quota_exceeded`, `rate_limited`; `pw-record` exits early; addon/focus
      failure; empty transcript; `max_session_secs`; `stop` during
      `Connecting`; double `stop`; `start` during `Finalising` (queued, begins
      within 250 ms after finalise); repeated `start` while recording
      (idempotent).
- [x] Failures keep the spool WAV, set `Error` with a sentence, fire the error
      tone and one notification, and leave the daemon ready for the next
      `start`.
- [x] A focus loss or addon failure mid-session leaves no preedit behind,
      copies the remaining transcript, and does not paste into the new window.
- [x] Empty/silent sessions delete nothing needed and show "No speech"; a
      session with text deletes the spool when `keep_audio = false`.
- [x] No path panics; a dropped session always stops the child process.

**Verification:**
- [x] `cargo test session_failures` (11 tests; session tests still green)

**Files likely touched:** `src/session.rs`, `tests/session_failures.rs`

**Notes:** Implemented 2026-12-10. `Router::abort` clears the preedit and copies
the remainder without pasting or a second notification; `Session::fail` uses it
and fires the single error effect. A failed session keeps a finalised WAV and
returns to `Error`; `start` is allowed again from `Error`/`Idle`. Empty takes
are deleted and report `No speech`. The `start`-during-finalise queue is
implemented at the daemon layer (T15) because the daemon owns the command
channel; its test asserts a queued start runs immediately after the stop
completes. Stop during connect is tested by dropping the start future and
calling `abort_connecting`; a daemon that is mid-connect cannot answer a new
command until the 5 s connect attempt returns. This is where the spec's
"failing transcription never loses the recording" is actually true or false.

---

### T15 — Daemon, IPC and control CLI

**Phase:** 3 · **Size:** M · **Depends on:** T13, T14

**Description:** Run the session controller as a long-lived process behind a
Unix socket, with the commands the adapter, the CLI and (later) the panel use.

**Acceptance criteria:**
- [x] Socket at `$XDG_RUNTIME_DIR/omarchy-scribe/daemon.sock`, 0700 directory;
      single instance enforced; stale socket cleaned only after a refused
      connection; socket 0600.
- [x] JSON-lines request/response with `toggle`, `start`, `stop`, `status`,
      `quit`; a second instance refuses to start with a clear message.
- [x] `scribe toggle|start|stop|status [--json]|quit`; missing daemon exits 1
      with "The scribe daemon is not running. Start it with:
      systemctl --user start omarchy-scribe"; `status --json` is the snapshot
      from T13.
- [x] The status snapshot carries `live`: `addon_loaded`, `probe_ok` and
      `fallback_reason`, so `doctor` and the Phase B panel can explain why text
      was pasted instead of committed.
- [x] Responses are fast: local `status` under 20 ms, adapter round trip under
      100 ms.
- [x] SIGTERM/SIGINT stop cleanly, remove the socket and leave no child; logs
      go to stderr (journal), no transcript, key or window title.
- [x] Tests start the daemon on a temporary socket in-process, exercise two
      clients, a stale socket, a duplicate daemon and shutdown.

**Verification:**
- [x] `cargo test daemon` (9 tests, including protocol version and latency)
- [x] Manual: on 2026-12-11 the installed daemon answered `status --json`
      (`idle`), `toggle` moved it to `recording` and a second `toggle` back to
      `idle`; `quit`/SIGTERM was exercised earlier on the real daemon.

**Files likely touched:** `src/daemon.rs`, `src/ipc.rs`, `src/cli.rs`,
`tests/daemon.rs`

**Notes:** Implemented 2026-12-10. Protocol version 1 is in every request and
response; a wrong version is refused without dropping the connection.
`status --json` prints the snapshot alone, while the wire response adds
`version`/`ok`. The socket is created 0600 in a 0700 directory; a stale socket
is removed only when connecting to it is refused. SIGTERM was exercised on the
real daemon: the socket disappeared and the process exited 0. `live` is a
startup probe snapshot; T17 will refresh it on demand. The daemon handles
`start`/`stop` synchronously, so a command sent while `start` is still
connecting waits for the 5 s connect attempt. The manual toggle-twice check is
done; it records whatever the microphone hears, so do not run it while the
desktop is in use.

---

### T16 — Recording recovery and `retry-last`

**Phase:** 3 · **Size:** M · **Depends on:** T12, T15

**Description:** Complete the failure story: keep failed takes, let the user
recover them with one command or a notification action, and never lose the
transcript if the paste does not land.

**Acceptance criteria:**
- [x] Spool lifecycle matrix implemented and tested: success + `keep_audio`
      false → delete; success + true → keep; failure → keep; empty → delete;
      retried success → delete (unless `keep_audio`).
- [x] `scribe retry-last` picks the newest failed WAV, batch-transcribes it,
      pastes with universal paste, writes `recordings/<take>.txt` (0600) as a
      copy, and is idempotent (a second run does not duplicate or re-paste a
      finished take).
- [x] The failure notification offers an action that runs `scribe retry-last`.
- [x] `scribe verify-key` proves a key can transcribe using 0.4 s of silence
      (about $0.00002) and prints one line: valid, or the server's reason.
- [x] Prune recordings older than 7 days or beyond 200 MB, never touching the
      newest failed take.
- [x] Batch tests against a local HTTP server cover 200, 401, 400-with-model,
      timeout and 500; no key or transcript in logs.

**Verification:**
- [x] `cargo test recovery` (25 integration tests)
- [x] `ls -l ~/.local/state/omarchy-scribe/recordings/` shows 0600 files in a
      0700 directory.
      On 2026-12-11 a live take showed `take-*.wav` as `-rw-------` inside a
      `drwx------` directory, and the file was removed after the successful
      stop.

**Files likely touched:** `src/recovery.rs`, `tests/recovery.rs`

**Notes:** Implemented 2026-12-10. `retry-last` selects the newest finalised WAV
without a `.txt` sidecar (a zero data size means the spool is still active),
writes the `.txt` 0600 before pasting, and falls back to clipboard copy when the
paste fails. A kept successful take now also gets a `.txt` sidecar from the
session, so it cannot be retried as a failure. `verify-key` uploads 0.4 s of
silence in memory; no live API call was made in tests. The daemon prunes at
startup; there is no periodic timer. Do not auto-retry on stop; retrying costs
money and should be the user's choice.

---

### T17 — `scribe doctor`

**Phase:** 3 · **Size:** M · **Depends on:** T07, T09, T10B, T15

**Description:** One command that turns "dictation does nothing" into an
actionable list, for users and for support.

**Acceptance criteria:**
- [x] Checks with `ok`/`warn`/`fail` and a hint each: config parse; key
      presence and permissions; key validity (`--online` only); `pw-record`,
      `pw-play`, `wl-copy`, `omarchy-clipboard-paste-text`, `omarchy` and
      `hyprctl` present; `omarchy-fcitx5.service` active; the addon loaded
      (`busctl --user introspect org.fcitx.Fcitx5 /scribe`); an empty
      `CommitString` probe; daemon socket and service state; whether the
      daemon answered `status`; the backend in
      `~/.config/omarchy/defaults/dictation`; whether a dictation toggle bind
      exists in `hyprctl -j binds`; resolved language; spool size.
- [x] Warn when `inject = live` and the addon or fcitx5 is unavailable (auto
      would paste), and when `hold_live = false` and a Right Alt hold bind
      exists.
- [x] `--json` prints the same as an array of checks; exit 1 if any hard check
      fails.
- [x] The key value is never printed; a broken `~/.config/hypr/bindings.lua`
      unbind of `ALT + SPACE` is reported as a warning with the fix, not edited.
- [x] Tests build a fake `PATH` for each failure and assert check/hint pairs.

**Verification:**
- [x] `cargo test doctor` (7 unit + 26 integration tests)
- [x] Manual on a temporary `HOME` (2026-12-11): no key → `fail` with the key
      hint and exit 1; a 0644 key → `warn` with the `chmod 600` fix; a 0600 key
      → `ok`. The live desktop checks (`fcitx5`, addon, daemon socket, status)
      answered against the running session.
- [x] The remaining matrix — service stopped, fcitx5 down, `wl-copy` hidden
      from `PATH`, addon object absent — is covered by the fake-`PATH` unit
      tests rather than a live run.

**Files likely touched:** `src/doctor.rs`, `tests/doctor.rs`

**Notes:** Implemented 2026-12-10; `doctor::run(&Env, &Options)` is synchronous
(builds its own runtime) and `check` is the async variant for a caller that owns
one. The addon check is `busctl introspect` plus an empty `CommitString`, not a
process grep. The adapter check is a read-only text heuristic: a correct adapter
that hardcodes verbs instead of forwarding `"$1"` warns. Bind checking prefers
`hyprctl -j binds` and records `source:` when it falls back to
`~/.config/hypr/bindings.lua`; an unbind is a warning, never an edit. The real
desktop matrix above was run once; every other failure case is a unit test.

---

## Phase 4 — Omarchy integration

### T18 — systemd unit, Omarchy adapter and local install

**Phase:** 4 · **Size:** M · **Depends on:** T15

**Description:** Make it run like an Omarchy backend: a user unit that starts
at login, a fast adapter that maps the dictation verbs, and a local installer
for trying it before packaging.

**Acceptance criteria:**
- [x] `share/omarchy-scribe.service`: `PartOf`/`After`/`WantedBy=
      graphical-session.target`, `Restart=on-failure`, `RestartSec=2`,
      `UMask=0077`, `Environment=OMARCHY_PATH=/usr/share/omarchy` as a
      fallback, `ExecStart=/usr/bin/scribe daemon` for the package, and a
      session bus the daemon can reach (`DBUS_SESSION_BUS_ADDRESS` is imported
      by uwsm; set `unix:path=%t/bus` as the fallback if it is not).
- [x] `share/omarchy-dictation-scribe`: bash with the Omarchy metadata
      comments, validates `start|stop|toggle`, forwards to `scribe "$1"`
      without replacing the shell (so it can notify), and exits with a
      one-line cause when `scribe` is absent; when the daemon is not running
      it also sends one desktop notification, because a keybind's stderr is
      invisible. It finds `scribe` on `PATH`, or beside itself when
      `bin/install` put both in `~/.local/bin` and that directory is not on
      the session's `PATH`. It forwards the verb unchanged: `toggle` and
      `start`/`stop` must stay distinguishable so `auto` can defer the hold
      path.
- [x] `bin/install` builds release and installs to `~/.local/bin` (binary,
      adapter, installer, remove) and `~/.config/systemd/user`
      (unit rendered with `ExecStart=%h/.local/bin/scribe daemon`), then
      `systemctl --user daemon-reload`; it does not enable the unit or select
      the backend (T19 does). It cannot install the system-wide fcitx5 addon;
      it probes `busctl` and prints that local installs paste until the package
      (or a manually built addon) provides live.
- [x] `bin/uninstall` stops and disables the unit, removes installed files,
      keeps config and key.
- [x] `tests/shell/adapter.sh` asserts mapping and exit codes with a fake
      `scribe`, including that `toggle` arrives as `toggle` and the hold pair
      as `start` then `stop`; `bin/test` runs `tests/shell/*.sh` after the
      Rust tests; `bash -n` passes on both scripts.

**Verification:**
- [x] `bin/install` / `bin/uninstall` exercised with a throwaway `HOME`;
      `systemd-analyze verify --user` passed on the rendered unit.
- [x] `bin/install && systemctl --user start omarchy-scribe && scribe status`
      on the real HOME: active unit, JSON status, then `bin/uninstall`.
- [x] `omarchy-dictation-scribe` on the local `PATH` reaches the daemon: the
      `start`/`stop` pair ran on the real install through the Right Alt bind,
      and `toggle` is forwarded unchanged (`tests/shell/adapter.sh`).
- [x] `bin/uninstall` leaves no unit and no installed files on the real HOME.

**Files likely touched:** `share/omarchy-scribe.service`,
`share/omarchy-dictation-scribe`, `bin/install`, `bin/uninstall`,
`tests/shell/adapter.sh`

**Notes:** Implemented 2026-12-10. The adapter does not shell-`exec` because it
must send the one daemon-down notification after a failed verb; the verb and
exit status still pass through unchanged. The unit is installed twice with
different `ExecStart` paths: the package uses `/usr/bin/scribe`, the local
install renders `%h/.local/bin/scribe`. `Environment=DBUS_SESSION_BUS_ADDRESS`
wins over the imported environment in systemd, so a non-default bus needs a
drop-in; Omarchy's `unix:path=%t/bus` is the same value. The addon is a system
file by fcitx5's design, so the local install is a paste-only preview; it never
copies it into `/usr`. `bin/test` now runs `tests/shell/*.sh` after the Rust
tests. The Omarchy installer/remove helpers are T19/T20; `bin/install` installs
them when present and currently notes their absence. On 2026-12-10 the local
install was exercised on the real HOME: release build, unit start, `status
--json`, adapter `stop`, then `bin/uninstall`; the unit and all installed files
were gone afterwards. The first real adapter run exposed that a full-path
adapter could not find `scribe` when `~/.local/bin` was not on `PATH`; it now
falls back to the binary beside itself, with a shell test.
On 2026-12-11 the unit lifecycle was verified once more on the real HOME:
`enable --now` created the `graphical-session.target.wants` symlink, `status
--json` answered `idle`, `kill -9` of the main PID was replaced by a new PID
within the 2 s restart delay, and stop/disable/`bin/uninstall` left no unit,
binary or daemon. A real logout/login was not performed.

---

### T19 — Installer: key onboarding and cost explanation

**Phase:** 4 · **Size:** M · **Depends on:** T16, T17, T18

**Description:** The only screen most users will see. It explains that audio
leaves the machine and what it costs, takes a key, proves it works, and makes
the backend the default — without sudo, without editing keybindings, and
idempotently.

**Acceptance criteria:**
- [x] `share/omarchy-install-dictation-scribe` checks `scribe`, `pw-record`,
      `wl-copy`, `omarchy-clipboard-paste-text`, `omarchy-dictation-use`,
      `omarchy-fcitx5.service`, and the `/scribe` D-Bus object; prints cost
      with the current figure ($0.22 per audio hour realtime, $0.20 batch,
      checked 2026-11-17), links <https://elevenlabs.io/pricing>, and says
      audio leaves the machine.
- [x] Key resolution: `$ELEVENLABS_API_KEY`, existing key file, or a hidden
      `read -rsp` prompt; verified with `scribe verify-key`; a bad key prints
      the server's reason once and changes nothing.
- [x] Writes the key with `install -m600` (or umask 077) to
      `~/.config/omarchy-scribe/api-key`; creates the config only when missing
      (never clobbers); records the previous backend in
      `~/.config/omarchy-scribe/installed-state`.
- [x] Reads `hyprctl -j binds`, explains the three modes in one paragraph, and
      defaults to `auto`: live through fcitx5 when it can reach the field, and
      paste for any window where the probe finds no input context. It does not
      ask a question; `--inject live|deferred` overrides, and
      explicit `live` refuses (or warns and writes `auto`) when the addon is
      absent. A non-interactive `--yes` run writes `auto`.
- [x] After the addon is installed, if the addon object is absent, restarts
      `omarchy-fcitx5.service` once and re-probes; if it is still absent,
      leaves `auto` in place and prints that live needs the addon, rather than
      pretending live works.
- [x] Enables and starts the unit, calls `omarchy-dictation-use scribe`, then
      `omarchy-restart-hyprctl`, then a notification with the existing
      `omarchy-i18n dictation.hint` (reuse the key; no new catalogue entries).
- [x] Re-run is safe: no duplicate unit, no key echo, no backend churn.
- [x] `tests/shell/installer.sh` with fake commands asserts key mode, config
      preservation, backend selection, service enable, the default `auto`, the
      explicit `live` + missing-addon refusal, the fcitx5 restart path, and the
      invalid-key no-change path.

**Verification:**
- [x] `tests/shell/installer.sh`
- [x] Manual fresh run with a temp `HOME`: no key → prompt → verify → service →
      backend selected; `scribe doctor` clean.
      Run twice on 2026-12-10 with `bin/install` and the installed helper: once
      with `$ELEVENLABS_API_KEY`, once by piping the key into the hidden prompt.
      Both verified against the live API, selected `scribe`, enabled the unit,
      and wrote `inject = "auto"`. `doctor` reported 0 failures with the daemon
      running after the adapter-check fix; the one remaining failure was
      `toggle_bind`, because this desktop deliberately unbinds `ALT + SPACE`
      (the Right Alt push-to-talk pair is present). That is the doctor telling
      the truth about a local choice, not an installer defect.
- [x] `stat -c '%a' ~/.config/omarchy-scribe/api-key` is `600`.
      Checked in the temp `HOME` after both runs: key, config and install
      record are all `600`.

**Files likely touched:** `share/omarchy-install-dictation-scribe`,
`tests/shell/installer.sh`

**Notes:** Implemented 2026-12-10. The script is user-level, not
`--requires-sudo`; the binary is assumed already installed by `bin/install`
(the README covers that step), and this script only configures the user's key
and backend. Never print the key back. It verifies through
`ELEVENLABS_API_KEY` before creating anything, so a rejected key leaves no
config, key or state. Explicit `live` re-probes after one fcitx5 restart and
still refuses if `/scribe` is absent. An existing `config.toml` wins over
`--inject`; the script says so rather than editing it. `tests/shell/installer.sh`
has 13 checks. A temp-HOME run with the real binary and a real `verify-key`
(local systemd/backend fakes) passed; the real-service, real-HOME run is still
manual.

---

### T20 — Uninstall and restore previous backend

**Phase:** 4 · **Size:** S · **Depends on:** T19

**Description:** Leave the machine as it was, or as close as possible, when the
user removes the backend.

**Acceptance criteria:**
- [x] `share/omarchy-remove-dictation-scribe` stops and disables the unit,
      restores the backend recorded in `installed-state` if its installer still
      exists, otherwise leaves the selection unchanged and says so.
- [x] `--purge` also removes key and config after a confirmation; default keeps
      both and prints where they are.
- [x] `omarchy-restart-hyprctl` is called after a backend change; no key is
      printed.
- [x] `tests/shell/remove.sh` covers restore, missing previous installer and
      purge.

**Verification:**
- [x] `tests/shell/remove.sh`
- [x] Manual: install, remove, confirm `cat ~/.config/omarchy/defaults/dictation`
      shows the previous backend and the unit is gone.
      Temp `HOME`, previous backend `elevenlabs`: `remove --yes` stopped and
      disabled the unit (fake `systemctl` log), restored `elevenlabs`, removed
      `installed-state`, and kept the key and config.

**Files likely touched:** `share/omarchy-remove-dictation-scribe`,
`tests/shell/remove.sh`

**Notes:** Implemented 2026-12-10. This script ships in the tarball and is what
`bin/uninstall` and the README call. It
only restores when the recorded backend still has its installer and is still
the selected backend, so a backend chosen after install is never overwritten.
The install record is removed even when the config is kept, which prevents a
stale restore later. `--purge` asks; `--yes` skips only that question.
`tests/shell/remove.sh` has 7 checks.

---

## Phase 5 — Ship

### T23 — Release tarball

**Phase:** 5 · **Size:** S · **Depends on:** T19

**Description:** A tagged release a user can download, unpack and install
without a package manager and without a network at build time.

**Acceptance criteria:**
- [x] `.github/workflows/release.yml`: tag `v*` → build release, package binary,
      adapter, installer, remove script, unit, the fcitx5 addon, LICENSE and
      README as a tarball, print a checksum, upload the GitHub release.
      It refuses a tag that does not match `Cargo.toml`, uses
      `tools/package-release`, and uploads the tarball plus `SHA256SUMS`.
- [x] `tools/package-release` builds from `git archive` plus `cargo vendor`,
      pins `SOURCE_DATE_EPOCH`, normalizes modes, and leaves docs, tasks and
      tools out, so a documentation edit does not change the checksum.
- [x] Release page shows the tarball and checksum.
      v0.1.3 is public with `omarchy-scribe-0.1.3.tar.gz` and a `SHA256SUMS`
      that verifies from the download directory; v0.1.0 is marked superseded
      because its realtime stop could lose the last segment. v0.2.0 is public
      with `omarchy-scribe-0.2.0.tar.gz` (29.5 MB) and `SHA256SUMS`
      (`0867fa73ecb78c342668d0b08947ff82cb45efff09950aa96a92b47a35eeced5`),
      published by the `v0.2.0` tag's workflow run in 55 s.
- [x] Rebuilding from the tag reproduces the published checksum.
      On 2026-12-11 a `git clone --depth 1 --branch v0.1.3` followed by
      `tools/package-release 0.1.3` produced
      `8a73963ea5bc24519452d35ee343ae2ae8eead1d584b480fa4b143c0b00b636b`,
      byte-identical to the published `SHA256SUMS`. The same check on
      `v0.2.0` produced
      `0867fa73ecb78c342668d0b08947ff82cb45efff09950aa96a92b47a35eeced5`,
      byte-identical again.

**Verification:**
- [x] `tools/package-release` from a clean checkout of `v0.1.3`; `sha256sum`
      matches the published `SHA256SUMS` (same hash as above).
- [x] `gh release view v0.1.3 --json assets` lists the tarball and `SHA256SUMS`.
- [x] The same two checks on `v0.2.0`: the tag rebuild matched, and
      `gh release view v0.2.0 --json assets` lists the tarball and
      `SHA256SUMS`.

**Files likely touched:** `.github/workflows/release.yml`,
`tools/package-release`

**Notes:** The tarball is the supported install: unpack it and run
`share/omarchy-install-dictation-scribe`; `share/omarchy-remove-dictation-scribe`
undoes it. There is no package-manager recipe and no upstream repository
submission.

---

### T24 — Documentation and definition-of-done pass

**Phase:** 5 · **Size:** M · **Depends on:** T19, T23

**Description:** The README is the product page for a thing with no window.
Write it so a new user can install, understand the cost and privacy, dictate,
and recover from the common failures without asking anyone.

**Acceptance criteria:**
- [x] README: what it does, requirements, install from the release tarball, key
      setup, the stock keys, that live typing needs the fcitx5 addon and which
      apps it reaches, when it falls back to paste, cost, privacy,
      troubleshooting table, uninstall, and a two-line "what gets pasted and
      when live text is used" explanation.
- [x] `docs/configuration.md` documents every key, default, accepted values and
      effect.
- [x] `docs/privacy.md` states exactly what leaves the machine, what is stored
      locally and for how long, what the key can access, and that the addon
      writes text/preedit over the session bus but never reads keystrokes or
      surrounding text.
- [x] `docs/troubleshooting.md` mirrors `scribe doctor` checks with fixes,
      including fcitx5 not running, the addon not loaded, and restarting
      fcitx5 after an upgrade.
- [x] `CHANGELOG.md` has 0.1.0–0.2.0; README links to the plan and points at
      the v0.2.0 release.
- [x] The README's build, addon and diagnostics commands run as written on a
      temporary `HOME`.
      On 2026-12-11 the v0.1.3 tarball was unpacked into `/tmp`, built with
      `CARGO_NET_OFFLINE=true`, and `bin/install` laid out the binary, adapter,
      helpers, unit and panel under that `HOME`; `scribe --version` printed
      0.1.3, `scribe doctor` reported only the expected missing-key `fail`, and
      `scribe status --json` answered. The addon commands were checked with
      `DESTDIR`: they install exactly `/usr/lib/fcitx5/libscribe_commit.so` and
      `/usr/share/fcitx5/addon/scribe_commit.conf`. Repeated on the published
      0.2.0 tarball the same day: checksum verified, offline build, temp `HOME`
      install, `scribe 0.2.0`, a `doctor` that reports only the expected
      warnings of a bare environment, and the same two addon files under
      `DESTDIR`.

**Verification:**
- [x] README walk-through on a temp `HOME` for unpack, build, install, doctor
      and status. The installer's service step and the uninstaller were not
      re-run there because they act on the live user unit; T18/T19 cover them.
- [x] Link check on the docs; no personal paths, keys or machine names.
      Every relative link resolves; the only absolute paths are the documented
      `/usr` and `~/.config` locations, and no key or machine name appears.
- [ ] Phase A DoD checklist in `plan.md` all checked.

**Files likely touched:** `README.md`, `docs/configuration.md`,
`docs/privacy.md`, `docs/troubleshooting.md`, `CHANGELOG.md`

**Notes:** Documentation drafted 2026-12-10. On 2026-12-11 the install section
was rewritten around the release tarball and the package/menu/upstream text was
removed. The temp-`HOME` walk-through and the Phase A DoD are the only open
items.

---

## Phase B — Surface

### T25 — Quickshell panel scaffold and state channel

**Phase:** B · **Size:** M · **Depends on:** T24

**Description:** A panel that shows what dictation is doing and what it last
heard, without turning into a settings window.

**Acceptance criteria:**
- [x] Plugin folder `share/panel/` with a validated manifest
      (`omarchy plugin validate`), an entry point, and `i18n/en.json`.
- [x] The daemon pushes state after every phase/transcript change via
      `omarchy-shell -q <target> update <json>`; the panel's `ShellIpc` method
      applies it; the panel also requests state on load, so it is correct after
      a shell restart.
- [x] Widget shows idle/recording/finalising/error with a Nerd Font glyph and
      accent color from the theme; tooltip shows the last transcript (plain
      text, no markup sink).
- [x] Daemon absent or stale protocol → "not running" state, never stale text.
- [x] Installer copies the plugin into `~/.config/omarchy/plugins/` only after
      a prompt; uninstall removes it.
- [x] Validated and looked at in a light theme, a dark theme, Danish and a
      right-to-left language; screenshots attached to the task.

**Verification:**
- [x] `omarchy plugin validate share/panel`
- [x] `tools/lint-panel share/panel/*.qml`
- [x] `tools/look-panel share/panel` (the system `omarchy agent look plugin`
      has the `Color` bug described in the notes; the tool runs a patched
      copy) and once more with `--set phase=recording`
- [x] Manual: state changes within 100 ms of a real toggle: 23.06 ms from
      `scribe toggle` to the live widget's `update`, 24.85 ms to the error
      that followed. The daemon used a fake `pw-record` and no key, so this
      covers the state/push path, not a real recording; the live-bar render
      is below.

**Files likely touched:** `share/panel/manifest.json`,
`share/panel/BarWidget.qml`, `share/panel/i18n/en.json`,
`share/omarchy-install-dictation-scribe`, `bin/install`, `bin/uninstall`,
`src/panel.rs`, `src/effects.rs`, `src/session.rs`, `docs/panel/` and
`tools/look-panel*`, `tools/lint-panel`

**Notes:** Dynamic text uses `Text.PlainText`; the shell is unsandboxed.
Implemented 2026-12-10 as a Phase B preview before Checkpoint F:
`share/panel/` (`scribe.panel`), a versioned `PanelState` push from the
session/`Effects`, a 15 s status fallback, English/Danish/Arabic catalogs,
installer `--panel`/prompt and removal. Unit/integration coverage:
`panel::tests`, `tests/effects.rs::effects_panel_pushes…`,
`tests/session.rs` panel calls, installer/removal shell tests. Screenshots of
all five states in both themes are in `docs/panel/`, with Danish and Arabic
tooltip renders. The widget is a glyph, so the tooltip is its
only translated surface; `tools/look-panel-tooltip` renders the real
`tooltip` property in each language, and the Arabic image shows shaped,
right-aligned RTL text. The state images use `tools/look-panel` because
Omarchy 4.6.1's `omarchy agent look plugin` refers to the `Color` singleton
unqualified, which resolves to Qt's `Color` value type and stops the preview
loading any theme (which is why the first renders sat on the harness's
`#16161e` strip). On 2026-12-10 the plugin was also put on the live bar with
`omarchy bar put scribe.panel --section right`, all three states were
rendered, and the installed copy timestamped its `update` calls: a toggle
reached the live widget in 23.06 ms. The plugin was removed and
`~/.config/omarchy/shell.json` restored byte-for-byte afterwards. The
remaining gap is a real recording through the live bar; the state-path check
is done.

![Dark states](../docs/panel/states-dark.png)

![Light states](../docs/panel/states-light.png)

![Live bar: idle, recording, error](../docs/panel/live-bar-states.png)

![Arabic tooltip](../docs/panel/tooltip-ar.png)

---

### T26 — Panel actions and settings

**Phase:** B · **Size:** M · **Depends on:** T25

**Description:** The panel earns its place: re-paste the last transcript,
start/stop dictation, and change the handful of settings that matter without a
text editor.

**Acceptance criteria:**
- [x] Panel actions: toggle recording, copy last transcript, re-paste it
      (deferred injection), open settings. The card behind the bar icon calls
      `scribe toggle`, `copy-last` and `paste-last`; every session is deferred
      by construction because the paste is a single explicit action.
- [x] Settings: model, language, commit strategy, VAD threshold, injection
      mode, OSD, tones; read via IPC `settings_get`, written via `settings_set`
      with validation and an atomic `toml_edit` write that keeps comments.
      A saved change restarts the user unit so it applies; `settings_set` is
      refused while a dictation is running.
- [x] Invalid values are rejected with a visible message; a failed write does
      not change the running config. The daemon returns one sentence naming the
      accepted values, and its in-memory config is only replaced after a
      successful write.
- [x] The key is never displayed; the settings payload carries only
      `key_present` and the card renders "present"/"missing".
- [x] The card follows the theme and the desktop text scale; animations under
      300 ms and disabled with Omarchy's animation toggle. It is built from
      `qs.Ui` (`KeyboardPanel`, `Button`, `Toggle`, `PanelSeparator`,
      `TextField`) and adds no motion of its own, so the shell's tokens, scale
      and reduce-motion apply.
- [x] Tests cover settings round-trip, invalid values, atomic write and comment
      preservation.

**Verification:**
- [x] `cargo test settings ipc`: 6 integration tests in `tests/settings.rs`,
      4 unit tests in `src/settings.rs`, and a daemon-socket test that writes
      through `settings_set` and reads the file back.
- [x] `omarchy plugin validate share/panel` and `tools/lint-panel` are clean
      (warnings only, from `bar.run` and the `Color` singleton the harness
      cannot resolve).
- [x] The card was opened and closed on the live bar on 2026-12-11: it showed
      `Scribe is ready`, `API key: present`, the actions, and the values read
      from the running daemon, with both toggles on (matching the file). The
      preview harness renders only the bar icon, so this check needs the shell.
      A value was not clicked on the live card (it would restart the daemon
      mid-session); `settings_set` is covered by the socket test.

**Files likely touched:** `share/panel/BarWidget.qml`,
`share/panel/i18n/en.json`, `src/ipc.rs`, `src/settings.rs`, `src/daemon.rs`

**Notes:** No settings window, per the spec; the popup is the settings.
Implemented 2026-12-11: `src/settings.rs` owns the seven editable keys and the
only validation rules; `settings_get`/`settings_set` are protocol commands with
a `settings` payload and an optional human `note`; `scribe settings` and
`scribe settings set key value` are the CLI; `copy-last`/`paste-last` read the
newest history entry. The daemon's restart is opt-in on the
`SettingsSource` so tests never touch the machine's unit.

The card is a `KeyboardPanel` in `BarWidget.qml`: state and key line,
Start/Stop, Copy, Paste, the history list, and — behind a Settings header —
cycling buttons for injection/commit/model/language, −/+ for the VAD
threshold, toggles for the on-screen card and tones, and the daemon's answer or
error as one line. Choices cycle instead of opening nested menus so the card
stays one surface; a saved value refreshes the card and the bar. Start, paste
and row clicks close the card first and run 200 ms later, because the card owns
the keyboard while it is open. It has been opened, expanded and clicked on a
live bar (T27's manual pass); changing a value from the card is not exercised
live because it restarts the daemon, which the socket test covers.

---

### T27 — JSON history file and search

**Phase:** B · **Size:** S/M · **Depends on:** T26

**Description:** Searchable history of what was dictated, text only, in one
plain JSON file the user can read, back up or delete, with a retention policy
they can see and clear.

**Acceptance criteria:**
- [x] `~/.local/share/omarchy-scribe/history.json` (0600 in a 0700 dir) holding
      `{"version":1,"entries":[…]}`; an entry has id, started_at, ended_at
      (epoch ms, UTC), model, language, text, duration_ms and an optional
      error. No database and no migrations: an unknown `version` or corrupt
      JSON is copied aside to `history.json.bak` and a fresh file starts, with
      a warning on stderr and a `doctor` check.
- [x] Written once per session after the final transcript, atomically (a temp
      file in the same directory, then `rename`), so a crash never leaves a
      truncated file; empty takes write nothing and no audio path ever appears
      in the file.
- [x] Panel search filters the in-memory list case-insensitively with Turkish
      `İ/ı` folded both ways, newest first, with date and a re-paste action;
      clear-all sits behind a confirmation. The card is a keyboard panel: its
      search line takes focus, Up/Down move the cursor, Return or a click
      pastes that entry through `paste-last --id`, Escape closes. Clear arms on
      the first press and shows "This removes N entries." before the second.
- [x] Retention defaults (30 days or 1,000 entries) enforced on every write and
      clamped from the config; `scribe history [--json] [--limit N]`,
      `scribe history search <text> [--json]` and `scribe history clear --yes`
      for users and agents.
- [x] Tests cover the round trip, atomic replace, a corrupt file (kept aside,
      no crash), search folding, retention trim, clear-all, the file mode and
      that no audio path appears in the file.

**Verification:**
- [x] `cargo test history` (5 unit tests in `src/history.rs`, 9 in
      `tests/history.rs`), plus the effects, session and doctor tests that
      assert one entry per finished dictation and none for `No speech`.
- [x] Manual (2026-12-11): the card listed two seeded entries with date and
      model, typing `istanbul` matched `İstanbul` (Turkish fold), Down moved the
      cursor, Copy put the newest entry on the clipboard (read back with
      `wl-paste`), Clear armed and then emptied the file, and Escape closed the
      card. The seeded file was removed afterwards; the write path is covered
      by tests and still wants a real dictation.

**Files likely touched:** `src/history.rs`, `share/panel/History.qml`,
`tests/history.rs`, `src/config.rs`

**Notes:** One writer (the daemon) plus read-only CLI and panel readers, so no
lock file: a write goes to a temp file in the same directory and is renamed
over the old one. A thousand short entries is a few megabytes, which is why a
plain file beats a database here; revisit if retention ever grows past that.
Search folds `İ`, `I`, `ı` and `i` to `i` and drops combining marks, so
`istanbul` finds `İstanbul`. Timestamps are epoch milliseconds because the
shell renders them with `new Date(ms)` and `jq` compares them without parsing.

---

### T28 — Usage and cost display (optional)

**Phase:** B · **Size:** S · **Depends on:** T26

**Description:** Answer the idea's open question about showing credits spent
this month, only if the account endpoint works with a transcription-scoped key.

**Acceptance criteria:**
- [x] `scribe usage [--json]` sums the `duration_ms` of this UTC month and of
      all time from `history.json`; no network call, no key, no cache, and a
      missing or empty file is "no dictations yet" rather than an error.
- [x] The panel shows `This month: 2 min 14 s` under the key line and hides the
      line when the month has no dictations. There is no 401/403 case because
      no account endpoint is called (see the decision).
- [x] `--json` output exists for agents; README says what the number is and is
      not (audio time, not ElevenLabs character credits).
- [x] Decision recorded in the plan's Decisions log: measure locally instead of
      reading the account, because the account endpoint reports character
      credits (TTS billing) while dictation is billed per audio hour.

**Verification:**
- [x] `cargo test usage`: 6 unit tests in `src/usage.rs` (month window, spans,
      takes, JSON) and 5 in `tests/usage.rs` (this month and all time, JSON,
      empty file, missing file, bad argument).
- [x] Manual on 2026-12-11: `scribe usage` printed `this month (UTC): 2 min 14 s
      in 1 take` for a seeded entry, and the live card showed
      `This month: 2 min 14 s`. The seeded file was removed afterwards.
- [x] The account endpoint was probed with the real key: `/v1/user/subscription`
      answers 200 and returns only `character_count`/`character_limit` (301 of
      10,000 on this account), which is character billing, so it is not shown
      as dictation usage.

**Files likely touched:** `src/usage.rs`, `share/panel/Usage.qml`,
`tests/usage.rs`

**Notes:** Scoped keys may refuse account endpoints; hiding is the correct
outcome, not an error — and it turned out no account call is wanted at all.
Implemented as `src/usage.rs` (`Window`, `Report`, `span`), `scribe usage` in
`src/main.rs`, `history::month_start` for the UTC month boundary, and a line in
the card computed from `scribe usage --json`. The panel component this card
expected (`Usage.qml`) was not needed: the card already loads the history, so
one more small read is enough.

---

## Progress log

| Task | Date | Commit | Notes |
|---|---|---|---|
| T25 | 2026-12-11 | `34086c7` and the panel scaffold commits | Bar widget, state channel and the animated HUD |
| T26 | 2026-12-11 | `3441115`, `1c3c307` | Settings over the socket and the card behind the bar icon |
| T27 | 2026-12-11 | `3b9e49c`, `577c642` | JSON history, search, then the card's list and re-paste |
| T28 | 2026-12-11 | `9095cf5` | Usage measured from the history, not from account credits |
| T23/T24 | 2026-12-11 | `bef935f`, tag `v0.2.0` | Release 0.2.0: tarball and checksum published, tag rebuild matched, tarball walk-through on a temp `HOME` |

## Gate records

| Gate | Question | Decision | Evidence |
|---|---|---|---|
| 2 | Is text injection safe for Turkish, live and deferred? | passed 2026-12-10: `live` commits through the addon after a focus probe, `auto` pastes where the probe is false | [fcitx5-commit.md](../docs/spikes/fcitx5-commit.md), [text-injection.md](../docs/spikes/text-injection.md) |

---

### T29 — Animated dictation HUD

**Phase:** B · **Size:** M · **Depends on:** T11, T25

**Description:** Give the dictation card the life of Hex's dot scope: the
microphone glyph becomes a pearl braid that opens with the voice, while the
stock Omarchy OSD stays the fallback for a machine without the shell plugin.

**Acceptance criteria:**
- [x] The shell plugin gains a `panel` entry point (`share/panel/hud/Hud.qml`)
      with the OSD card's footprint, colours and placement; the bar widget and
      its `scribe.panel` IPC target are untouched.
- [x] The card shows listening/recording with the partial tail, transcribing,
      done, no speech and error; it clears from the middle out, shows a failure
      in the theme's urgent colour for 600 ms, and hides itself after the final
      durations or five seconds without an update.
- [x] `scribe.hud` carries phase, message, level and duration; the daemon asks
      `ping` once per recording and falls back to `omarchy osd` when the plugin
      is absent, disabled or not mounted.
- [x] The voice level is RMS dBFS with a three-second peak release and a gate
      24 dB under the peak (at least 16 dB over the floor), pushed at most every
      80 ms; no audio or transcript crosses the boundary.
- [x] `Style.reduceMotion` leaves a still braid; the card still appears.
- [x] Tests cover the meter, payload, summon/update commands, the disabled
      plugin and a shell that never answers.

**Verification:**
- [x] `bin/lint`, `bin/test` (195 Rust tests, 13 of them effects tests with
      three HUD cases, plus the adapter, installer and remove suites)
- [x] Live probe of the real `Effects` against the running shell: listening,
      level, partial, transcribing and done rendered on the bar's card.
- [ ] A real dictation end to end (microphone and API), still pending.

**Files likely touched:** `src/hud.rs`, `src/effects.rs`, `src/session.rs`,
`share/panel/hud/Hud.qml`, `share/panel/hud/Braid.qml`,
`share/panel/manifest.json`, `tests/effects.rs`, `docs/hud.md`

**Notes:** Implemented 2026-12-11. The panel lives in a `hud/` subdirectory so
an upgrade never adds a file to a directory the QML engine already imported
(Quickshell then reports "File name case mismatch" and the panel does not
load). A real dictation was not run; the probe drove the same daemon code with
a synthetic voice, which is not the microphone path.
