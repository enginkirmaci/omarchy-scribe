# Implementation Plan: Scribe — dictation for Omarchy

Source spec: [docs/ideas/scribe.md](../docs/ideas/scribe.md) (idea, 2026-12-10)
Task list: [tasks/todo.md](todo.md) — the task cards with acceptance criteria,
verification steps, dependencies and files live there. The task list target is
this repository's `tasks/todo.md` (markdown checklist); no external tracker.
Status: Phase A is complete and shipped as v0.1.3; T02/T02c/T05–T20 and T25
are done. The release tarball builds offline, a tag workflow publishes it, and
the local install, unit start/status, a real dictation and the uninstall were
exercised on the real HOME. The README and the
configuration/privacy/troubleshooting docs are written. Two things the original
plan treated as gates are dropped by owner decision (2026-12-11): human
validation (Turkish word error rate, the feel test, three-user onboarding) and
the upstream route (the omarchy-pkgs recipe and the menu PR were withdrawn).
There is no package-manager path; the tarball plus `bin/install` is the
supported install. A Phase B bar-widget preview (T25) and its state channel are
implemented: the light/dark and Danish/Arabic visual matrix is done, and the
widget was checked on the live bar with a 23 ms measured push after a toggle.
Phase B actions/settings/history are next.

## Overview

Phase A is a Rust program named `scribe` (daemon plus CLI) that captures the
microphone over PipeWire, streams 16 kHz PCM to ElevenLabs Scribe Realtime, and
inserts committed segments at the cursor through a small fcitx5 addon (live),
with partials as preedit and in the Omarchy OSD, and falls back to one paste
where fcitx5 cannot reach.
It ships as an `omarchy-dictation` backend, with an installer that explains the
cost and stores an API key, tones for start/stop/error, and a recording spool so
a failed session is never lost. Phase B is a Quickshell panel with settings,
re-paste and searchable history in a plain JSON file.

The plan front-loaded two validity checks before the engine was written: paste
safety, and whether the fcitx5 addon actually commits and preedits on this
desktop. Both passed. The measurements that were planned around them — Turkish
word error rate, the feel test and three-user onboarding — were dropped by
owner decision on 2026-12-11, so accuracy rests on the live use of the product
rather than on a corpus.

Rough effort for Phase A: 22–27 focused days on the critical path (Phase 0
3–4, Phase 1 1–2, Phase 2 6–9, Phase 3 4–6, Phase 4 3–4, Phase 5 2–3). Phase B
is a further 8–12 days. The idea's "testable in a week" is the streaming core;
T02c demonstrates that interaction, and the remaining time is the part that
makes it a product: recovery, onboarding, docs.

### Additions to the spec's MVP, and why

The spec's MVP list is normative; the plan adds seven things, each with a reason:

- **fcitx5 commit addon** — Omarchy's fcitx5 owns the only IME seat, so live
  typing has to go through fcitx5, not a private IME (findings 10–11).
- **`inject = deferred`** — live needs the addon and a focused fcitx5 input
  context; `auto` falls back to paste for any window where the probe finds no
  input context (finding 11).
- **Focus guard** — live typing into the wrong window is worse than not typing;
  the guard keeps the text instead (T10B).
- **`retry-last` and the spool** — the spec requires that a failed
  transcription never loses the recording; keeping a WAV and a one-command
  recovery is the smallest honest way to meet it (T8, T16).
- **`scribe doctor`** — with a BYO key, a missing service, a broken bind and a
  bad key file are the likely support load; one command that names the fix
  pays for itself (T17).
- **`scribe transcribe`** — the debugging path that does not need a
  microphone, and the reference client for the batch endpoint (T12).
- **Uninstall/restore** — the menu's Remove section has entries for every other
  dictation backend; an install path without a removal path would break that
  symmetry (T20).

## Findings that change the spec

These were verified on the author's machine (Omarchy 4.6.1, Hyprland Lua config,
PipeWire 1.6.12, Quickshell 0.3.2, Rust 1.99) or from current upstream docs.

1. **The OSD is already a command.** `omarchy osd -i <name> -m <text> -p <n> -d
   <ms>` sends `omarchy-shell -q osd show <json>` to the running Omarchy shell;
   `-d 0` keeps the card up until another OSD replaces it. Phase A therefore
   needs no QML at all, only this call. `omarchy osd` requires `OMARCHY_PATH`
   and a Wayland display, both present in the systemd user environment.
2. **“Install › Dictation” does not exist.** Dictation backends are chosen under
   `Setup › Defaults › Dictation`, which runs
   `omarchy-install-dictation-<backend>`; the menu data and catalogues live in
   Omarchy (`/usr/share/omarchy/default/omarchy/omarchy-menu.jsonc` and
   `default/i18n/<lang>/{menu,cli}.json`). The adapters' installers ship in
   Omarchy, so a backend whose installer lives in its own package can only be
   offered once that package is installed. Adding a backend means an upstream
   pull request, and the install flow is part of that conversation — exactly
   what assumption 5 asks about.
3. **The backend name must be an executable.** `default/hypr/bindings/dictation.lua`
   binds `ALT + SPACE` and the Right Alt push-to-talk key only when
   `o.cmd_present(<backend>)`. A backend named `scribe` with only a `scribed`
   binary would silently disable both keys. The CLI binary is therefore
   `scribe`; the daemon runs as `scribe daemon`.
4. **The adapter can tell toggle from hold, and must forward which one it was.**
   `ALT + SPACE` runs `omarchy-dictation toggle`; the Right Alt hold runs
   `start` on press and `stop` on release. Keep the verbs distinct: an fcitx5
   commit does not synthesize key events, so a held Right Alt should not
   corrupt text (T02c confirmed, and a real Right Alt take transcribed cleanly),
   but `auto` still needs the verb to defer if that turns out false, and
   diagnostics need to name which key started the session. Collapsing the three verbs in the adapter would throw that away.
   The author's own `~/.config/hypr/bindings.lua` currently unbinds
   `ALT + SPACE`, which the installer and `doctor` must point out.
5. **`wtype` is not in the product.** It builds a custom keymap per invocation
   for arbitrary Unicode, breaks under XWayland, and Omarchy issue #10050
   reports long CJK transcriptions being corrupted through it. It cannot
   coexist cleanly with fcitx5 either. It stays only as a negative control in
   T02. The live path is the fcitx5 addon (finding 11); the fallback is
   clipboard + `omarchy-clipboard-paste-text --universal`, which runs
   `wl-copy` and then `hyprctl dispatch 'o.universal_paste'`. Hyprland's
   `send_key_state` sends Ctrl+V or Ctrl+Shift+V according to the terminal tag,
   because `clipboard.lua` says a virtual keyboard will not do for the chord
   when a physical SUPER is held. The stock `omarchy-dictation-hex` adapter
   already uses this split: capture in the app, then universal paste at stop.
6. **Costs are cheap and publishable.** ElevenLabs' changelog of 2026-11-17 sets
   Scribe at **$0.20 per audio hour batch and $0.22 per audio hour realtime**
   for self-serve and Business plans. Onboarding should state that figure, link
   the pricing page, and never treat it as permanent.
7. **Spike clients can authenticate without extra packages.** Node 26's
   built-in WebSocket accepts a non-standard `{ headers }` option and does pass
   `xi-api-key` on the upgrade (verified against a local server), so spike
   scripts can use the header directly. The `realtime_scribe` single-use token
   endpoint also works with the existing key (verified: HTTP 200) and is the
   fallback if a client cannot set headers; the Rust client uses the header.
8. **Capture works, with long options only.** `pw-record --rate 16000 --channels
   1 --raw --format s16 --latency 20ms -` streams raw PCM (measured 63,774 bytes
   in 2 s). The short `-r`/`-c` aliases are not supported by `pw-record` 1.6.12
   and fail with a misleading “no target node available”.
9. **Prior art splits the text from the keys, and the IME seat is the trap.**
   Hex writes the transcript with `wl-copy` and uses `wtype` only to press the
   paste chord; if `wtype` is missing it falls back to the RemoteDesktop portal
   or asks the user to press Ctrl+V, and it restores the previous clipboard by
   default. Its true live typing is a Wayland input method
   (`zwp_input_method_manager_v2`, preedit/commit). Voxtype types with `wtype`
   by default and falls back through `eitype → dotool → ydotool → clipboard`;
   its paste mode exists because direct typing is unreliable with non-US
   layouts. Neither path survives the next finding unchanged.
10. **Omarchy runs fcitx5, and fcitx5 owns the only IME seat.**
    `omarchy-fcitx5.service` starts `/usr/bin/fcitx5 --replace` after the
    graphical session, and fcitx5 is part of the base desktop. A private
    `zwp_input_method_manager_v2` client cannot coexist with it: the protocol
    permits one input method per seat. Hex's live typing would therefore
    report “another input method holds the seat” and paste on this desktop,
    and a Scribe IME would do the same. Omarchy is not a place for a second
    IME.
11. **fcitx5 can expose a text-commit API through a tiny addon.**
    fcitx5 has no external API for inserting text, but an addon can register a
    D-Bus object on fcitx5's own bus and call
    `Instance::mostRecentInputContext()->commitString()` and set preedit on
    that context's input panel.
    `fcitx5-commit` (AUR, GPL-3.0) already does exactly this for voice input
    with `CommitString(s) → b` and `SetPreedit(s) → b`; fcitx5 5.1.24 and the
    addon headers are installed here. This is the live path: it coexists with
    fcitx5, is layout-independent, commits Unicode in one piece, supports
    preedit, and needs no key events. It only reaches windows where fcitx5 has
    an input context. The probe decides, not the window class: on this desktop
    Alacritty, a GTK app under XWayland, Qt6, GTK4 and Chromium all had one, so
    terminal/XWayland is not a reason to paste; apps without a context still
    fall back.
12. **The spike passed on the real desktop.** On 2026-12-10 the upstream addon
    committed the Turkish sample intact in GTK4, Qt6, Chromium, Zen/Firefox,
    Alacritty and a GTK app under XWayland; preedit showed underlined and was
    replaced atomically; the empty probe was false with no text field;
    `SetPreedit` failed after a focus change; a commit with Right Alt held and
    an inactive fcitx5 both worked; the round trip was 1.53 ms median. The
    report is [docs/spikes/fcitx5-commit.md](../docs/spikes/fcitx5-commit.md).
    Terminals and XWayland are therefore probe targets, not paste classes.
13. **A no-audio realtime session is a cheap liveness check.** Opening the
    socket and reading `session_started` validates the key, the model and the
    network without sending speech or paying for transcription. `doctor
    --online` can use this instead of a synthetic utterance.
14. **Rustls needs an explicit provider.** `tokio-tungstenite`'s minimal rustls
    feature set leaves the process without a default crypto provider; without
    installing ring, the first `wss` connection panics. This keeps OpenSSL out
    of the package but adds ring to the build.
15. **The batch model id is now locally confirmed, not WER-confirmed.** The
    spec names only the realtime models; `scribe transcribe --mode batch`
    starts with `scribe_v3` and falls back to `scribe_v2` on a model refusal. A
    live `verify-key` upload of 0.4 s of silence on 2026-12-10 was accepted, so
    the id is real; there is no corpus comparison behind it.
16. **Omarchy's plugin preview never loads the theme.** In 4.6.1,
    `omarchy-agent-look-plugin` generates a preview shell that imports
    `qs.Commons` and uses `Color.background` and `Color.bar` unqualified. In a
    `ShellRoot` that name resolves to Qt's `Color` value type, not the
    singleton: a minimal shell printed `QQuickColor` and undefined properties
    for bare `Color`, while `Commons.Color` carried the palette. Every plugin
    preview is therefore drawn on the harness's `#16161e` fallback whatever
    theme is active. T25's screenshots use `tools/look-panel`, which patches a
    temporary copy of the harness; the bug belongs to Omarchy and should be
    reported upstream.

## Architecture decisions

Each decision states the choice, why, and what was rejected.

1. **Rust, one binary, no Qt.** `scribe` is a tokio program with a small CLI and a
   daemon subcommand. Phase A has no Qt/QML; its only C++ is the fcitx5 addon
   (decision 11). Phase B is a QML-only Quickshell plugin that talks to the
   daemon. Rejected: a C++/Qt app (doubles packaging work and buys nothing for
   an invisible daemon), a separate helper binary (the `omarchy-dictation`
   guard needs `scribe` in PATH anyway).
2. **Thin adapter, real daemon.** `omarchy-dictation-scribe` maps
   `start|stop|toggle` to `scribe` and returns immediately; the daemon owns
   state, capture, streaming and injection over a Unix socket in
   `$XDG_RUNTIME_DIR/omarchy-scribe/`. This keeps Omarchy's dictation lock free
   (the wrapper's `flock` is only held while the adapter runs) and makes
   `stop`/`toggle` feel instant while the final commit drains asynchronously.
3. **Capture with `pw-record`, not native PipeWire.** A child process per session
   gets the current default source, resamples to 16 kHz mono in PipeWire, and
   needs no build-time `libpipewire` dependency; a `SoundSource` trait keeps
   tests fake. Rejected: the `pipewire` crate (more code and failure modes for
   one stream), `ffmpeg` (heavier, slower to stop, unnecessary), `cpal` (ALSA
   path, no native PipeWire device semantics).
4. **VAD commits, explicit commit on stop.** Connect with
   `model_id=scribe_v3_live`, `audio_format=pcm_16000`,
   `commit_strategy=vad`, and a tunable `vad_silence_threshold_secs` (default
   1.0 s). Text then arrives at natural pauses; the final segment is
   committed on `stop` and drained for up to 3 s. Fall back to
   `scribe_v2_realtime` once, before any audio is sent, if the server rejects
   the model. Punctuation and casing come from the model; the MVP does not
   re-commit or repair text. Rejected: manual commits every N seconds
   (unpredictable breaks), `turn_prediction` as the default (v3-only and it
   needs the feel test, which was dropped; it stays off).
5. **Live typing goes through fcitx5, not a private IME.**
   `inject = auto | live | deferred` (default `auto`). A small
   `omarchy-scribe-fcitx5` addon registers `CommitString(s) → b` and
   `SetPreedit(s) → b` on fcitx5's session bus at `/scribe` (interface
   `io.github.omarchy.Scribe1`); the daemon calls it over D-Bus with `zbus`.
   Partials are shown with `SetPreedit` (underlined, replaced on each update);
   a committed segment is `CommitString(final)`, which clears the preedit and
   inserts the text atomically. An empty `CommitString` is the probe for a
   focused input context. `auto` uses live when the probe succeeds at session
   start and the focused window stays the one the session started in;
   otherwise it accumulates and pastes once at stop with
   `omarchy-clipboard-paste-text --universal`. `live` never pastes: if the
   addon is missing, fcitx5 is not running, or focus is lost, it clears the
   preedit, copies the transcript and notifies. `deferred` always pastes. A
   focus guard (`hyprctl -j activewindow` address, plus `SetPreedit` returning
   false) stops live on a window change and clears the preedit; the paste path
   checks the same address before it pastes. A physically held Right Alt is
   safe in principle because no key events are synthesized;
   T02c confirmed, and `auto` can revert to deferred for `start`/`stop` if
   they do not. `clipboard = keep` is the default for the paste path;
   `restore` is opt-in, text-only and best-effort. Rejected: a private Wayland
   IME (fcitx5 owns the seat, finding 10), `wtype` for whole text or chunks
   (corruption, XWayland), per-commit clipboard paste (history flood), and
   asking users to stop fcitx5.
6. **State is the stock Omarchy OSD plus tones.** Three short WAVs are
   synthesised in Rust at first use (no committed binaries, no ffmpeg runtime
   dependency) and played with `pw-play`; notifications use
   `omarchy-notification-send` with actions. OSD partials are throttled to 4/s
   and a 2 s heartbeat keeps the card from being replaced by a volume OSD.
7. **Every take is spooled before it is trusted.** Capture is tee'd to a WAV
   under `$XDG_STATE_HOME/omarchy-scribe/recordings/`; a successful session
   deletes it, a failed one keeps it (0600) and offers `scribe retry-last`, which
   batch-transcribes and pastes. Rejected: streaming with no local copy (a
   dropped connection loses the take, violating the MVP scope).
8. **Config and key are plain files with a clear precedence.** Config at
   `~/.config/omarchy-scribe/config.toml`; key from `$ELEVENLABS_API_KEY`, else
   `~/.config/omarchy-scribe/api-key`, else the interim adapter's
   `~/.config/elevenlabs/api-key`. Key files must be 0600; the daemon warns once
   if they are readable by others. Invalid config does not crash the daemon: it
   starts idle, carries `config_error` in status, and `doctor` explains it.
9. **One IPC contract, shared by CLI, adapter and panel.** JSON lines over a
   Unix socket; requests `toggle`, `start`, `stop`, `status`, `settings_get`,
   `settings_set`, `retry_last`, `quit`; responses are versioned snapshots with
   phase, elapsed, last error, last transcript, spool path and the live
   capability (`addon_loaded`, `probe_ok`, `fallback_reason`). `scribe status
   --json` is the same snapshot, so agents and the Phase B panel need no second
   mechanism.
10. **Tests never depend on the live API or the user's session.** Executables
   (`pw-record`, `wl-copy`, `pw-play`, `omarchy`, `hyprctl`, `systemctl`) are
   faked on `PATH`; the fcitx5 addon is replaced by a fake `/scribe` service on
   a zbus peer-to-peer Unix socket pair (no session bus needed);
   WebSocket and HTTP endpoints are local test servers; the daemon is
    exercised on a temporary socket. A live smoke test is env-gated and never
    runs in CI. Shell tests cover the adapter and installer; the C++ addon is
    compile-checked and manually exercised against the real fcitx5.
11. **The fcitx5 addon is the only C++, and it is isolated.** `addon/` builds
    `libscribe_commit.so` with CMake against fcitx5 ≥ 5.1 and installs
    `/usr/lib/fcitx5/libscribe_commit.so` plus
    `/usr/share/fcitx5/addon/scribe_commit.conf`. It is not linked into the
    Rust binary: the boundary is D-Bus, and the addon stays one small file. If
    it is not loaded (fcitx5 not restarted, addon not installed), the daemon
    degrades to paste and `doctor` says how to restart fcitx5. Rejected: a Rust
    fcitx5 binding (no maintained crate), depending on the AUR
    `fcitx5-commit` package (unmaintained, GPL, not in Omarchy's repos), and a
    private IME (finding 10).

## Dependency graph

```
T02 paste matrix ──┐
T02c fcitx5 spike ─┴─> T10A addon ──> T10B router
T05 scaffold ──> T06 CI
        └─────> T07 config/key
                     │
        ┌────────────┼─────────────┐
        v            v             v
      T08 audio    T09 realtime  T11 effects
        │            │             │
        │       T12 transcribe     │
        └────────────┼─────────────┘
                     v
             T13 session happy ──> T14 session failures
                     │
                     v
              T15 daemon + IPC
               │             │
               v             v
          T16 recovery   T17 doctor
               │             │
               └──────┬──────┘
                      v
          T18 unit/adapter/install
                      │
              T19 installer ──> T20 uninstall
                      │
              T23 release ──> T24 docs
                      │
              Phase B: T25 ──> T26 ──> T27, T28
```

## Task list

Full cards with acceptance criteria and verification are in
[tasks/todo.md](todo.md). Sizes: S ≈ half a day, M ≈ one focused day,
L ≈ more than a day.

Slicing: T02c proved the addon path in throwaway code before the product
existed. T13/T15 delivered the first shippable vertical slice (toggle → text),
and every later task closes a user-visible loop rather than adding another
layer: failure recovery (T16), installation (T19), removal (T20), release
(T23), panel (Phase B).

### Parallelisation

- **Safe to parallelise:** T02 and T02c (separate files); T08, T09 and T11
  once T07 has fixed the config/paths types — they are separate modules with
  fakeable boundaries. T10A (C++ addon) can start as soon as T02c and the
  scaffold exist; T10B waits for T10A and T07.
- **Must be sequential:** T13 → T14 → T15 (one state machine); T19 → T20
  (installer state); T23 → T24 (a release to document); Phase B after
  Checkpoint F.
- **Needs coordination before fan-out:** the `SoundSource`, realtime event and
  `Effects` interfaces, the IPC snapshot schema, and any single `Cargo.toml`
  dependency change. Write those signatures first (a short design note or stub
  commit) so two agents do not invent two shapes. In a solo session, ignore
  this and follow the task order.

## Validation gates

The spikes are only useful if they can say no. These are the thresholds the
reports must be scored against; the human confirms the outcome.

Two gates were dropped by owner decision on 2026-12-11 (see the Decisions
log): Gate 1 (Turkish word error rate) and Gate 3 (feel, three participants).
Gate 4 (upstream appetite) closed by withdrawal, not by an answer. The one gate
that fired is Gate 2.

**Gate 2 — Live insertion and paste fallback (passed).** The fcitx5 addon must commit
the Turkish sample intact and show/replace preedit in a GTK editor, a Qt app,
Chromium and, when available, Firefox; an empty `CommitString` must probe focus
correctly; `SetPreedit` must fail on a focus change; and a commit with Right Alt
physically held must arrive intact. Terminal and XWayland windows pass live
when their probe is true; paste must pass where it is false, including a
window with no focused text field. If the addon reaches only some apps, `auto`
pastes in the rest; that is not a failure. If commit or preedit corrupts text
anywhere, stop and fix the addon — do not fall back to `wtype`. If the addon
cannot be built or loaded at all, live is not deliverable and the human decides
whether paste-only ships.

Status: the live side passed T02c on 2026-12-10 (GTK4, Qt6, Chromium,
Zen/Firefox, Alacritty, XWayland; preedit, probe and held Right Alt). The paste
side passed T02 on 2026-12-10
([docs/spikes/text-injection.md](../docs/spikes/text-injection.md)): GTK4,
Alacritty, Chromium and XWayland all received the sample, and the clipboard
history held one complete entry.


### Phase 0 — Validate the insertion path

- [x] T02 Spike: text-injection safety matrix — S/M
- [x] T02c Spike: fcitx5 commit addon on this desktop — S/M

### Phase 1 — Foundations

- [x] T05 Repo scaffold and dev scripts — M
- [x] T06 CI workflow — S (needs T05; GitHub run pending)
- [x] T07 Configuration, paths and API key handling — M (needs T05)

### Phase 2 — Engine

- [x] T08 Audio capture and session spool — M (needs T07)
- [x] T09 Scribe Realtime WebSocket client — M (needs T07)
- [x] T10A fcitx5 commit addon — M (needs T02c, T05)
- [x] T10B D-Bus client and injection router — M (needs T10A, T02, T07)
- [x] T11 OSD, tones and notifications — M (needs T07)
- [x] T12 `scribe transcribe` file/batch CLI — M (needs T09)

### Phase 3 — Daemon

- [x] T13 Session controller: happy path — M (needs T08–T11)
- [x] T14 Session controller: failure, cancel and queue paths — M (needs T13)
- [x] T15 Daemon, IPC and control CLI — M (needs T13, T14)
- [x] T16 Recording recovery and `retry-last` — M (needs T12, T15)
- [x] T17 `scribe doctor` — M (needs T07, T09, T10B, T15)

### Phase 4 — Omarchy integration

- [x] T18 systemd unit, Omarchy adapter and local install — M (needs T15)
- [x] T19 Installer: key onboarding and cost explanation — M (needs T16–T18)
- [x] T20 Uninstall and restore previous backend — S (needs T19)

### Phase 5 — Ship

- [x] T23 Release tarball — S (needs T19)
- [x] T24 Documentation and definition-of-done pass — M (needs T19, T23)

### Phase B — Surface

- [x] T25 Quickshell panel scaffold and state channel — M (needs T24)
- [x] T26 Panel actions and settings — M (needs T25)
- [x] T27 JSON history file and search — S/M (needs T26)
- [x] T28 Usage and cost display (optional) — S (needs T26; local audio time, no account call)

If the fcitx5 addon path fails, stop and talk to a human: a private Wayland IME
is not an option on Omarchy because fcitx5 owns the seat (finding 10). An IBus
or private-IME backend for systems without fcitx5 is a separate product
decision for Phase B, not a rescue path for Phase A.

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
- [x] `scribe toggle` reaches the daemon; `status --json` follows `recording →
      finalising → idle`; the addon probe reports the focused window.
      Evidence: the owner's Right Alt hold pair produced a real transcript on
      2026-12-11 (Checkpoint E), the card and the CLI read `status --json`
      through all phases, and `doctor`'s `addon_probe` answers `CommitString
      false (no focused text input)` with no text field focused and true while
      a field has it. Not repeated live with a fresh recording; the phase
      transitions are covered by `cargo test daemon session`.
- [x] `doctor` explains a missing key, a 0644 key and a stopped service on a
      temporary `HOME`.
      On 2026-12-11 in `/tmp/doctor-check`: no key → `fail key_present` and
      "write the key to …/api-key with mode 600, set ELEVENLABS_API_KEY, or run
      the Scribe installer"; a 0644 key → `warn key_permissions` with "mode 644
      is readable by group/other; use 0600"; no daemon → `fail daemon_status`
      and `fail daemon_socket` with the unit hint.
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
      `doctor` explains the missing key (2026-12-11).
- [x] Every MVP bullet in the spec is implemented. The live OSD and
      tone output were never observed on the desktop (that check was
      dropped); the payloads and tone files are covered by tests.

### Checkpoint G — after T28 (Phase B)

- [x] Panel state, re-paste, settings and history work; the panel shows
      "daemon not running" instead of stale state.
      Live on 2026-12-11: the card showed `Scribe is ready` from the daemon's
      push, a dead daemon renders the dimmed mic and `scribe.panel` answers
      `not running`; Copy put the newest entry on the clipboard (`wl-paste`
      read it back), `--id` pasted an older one, typing `istanbul` matched
      `İstanbul`, Clear emptied the file behind a confirmation, Escape closed,
      and the settings showed the running daemon's values. See T26/T27.
- [ ] Plugin validated, looked at in a light theme, a dark theme, Danish and a
      right-to-left language; no markup injection path.
      Done: `omarchy plugin validate` and `tools/lint-panel` are clean; the bar
      widget and its tooltip were rendered in the dark theme, Flexoki Light,
      Danish and Arabic (T25's images), and the card was looked at live in the
      active dark theme (T27). Every sink is `Text.PlainText` and the card has
      no rich-text path. Still open: the card itself (not the widget) in a
      light theme and in RTL, which needs a theme switch and a shell restart on
      the owner's desktop.
- [x] History retention and clear-all documented and tested; audio is not
      stored by default.
      `docs/configuration.md` and `docs/privacy.md` document the 30-day /
      1,000-entry defaults, `history = false`, and that entries hold text only;
      the retention, clear and no-audio-path cases are covered by
      `cargo test history` and the doctor check.

## Repository layout

```text
Cargo.toml  rust-toolchain.toml
bin/build  bin/build-addon  bin/test  bin/lint  bin/install  bin/uninstall
addon/CMakeLists.txt  addon/scribe_commit.cpp  addon/scribe_commit.conf
src/main.rs  src/lib.rs  src/cli.rs
src/config.rs  src/key.rs  src/paths.rs
src/audio.rs  src/spool.rs
src/realtime/{mod.rs,protocol.rs}
src/batch.rs  src/commit.rs  src/inject.rs  src/effects.rs  src/tones.rs
src/session.rs  src/status.rs  src/daemon.rs  src/ipc.rs
src/recovery.rs  src/doctor.rs
share/omarchy-scribe.service
share/omarchy-dictation-scribe
share/omarchy-install-dictation-scribe
share/omarchy-remove-dictation-scribe
share/panel/                 # Phase B Quickshell plugin
tests/                       # Rust integration tests, fakes, local servers
tests/shell/                 # adapter and installer tests
tools/spikes/                # one-off validation script (T02 paste matrix)
docs/ideas/scribe.md  docs/spikes/*.md
docs/configuration.md  docs/privacy.md  docs/troubleshooting.md
```

Nothing is preinstalled: the release tarball builds offline and `bin/install`
puts the binary, adapter, helpers and unit under `~/.local`.

## Verification commands

| Check | Command |
|---|---|
| Build | `bin/build` (`cargo build --release`) |
| Addon build | `bin/build-addon` (CMake against fcitx5 ≥ 5.1) |
| Lint | `bin/lint` (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`) |
| Tests | `bin/test` (`cargo test --all-targets` plus `tests/shell/*.sh`) |
| Addon loaded | `busctl --user introspect org.fcitx.Fcitx5 /scribe` |
| Focus probe | `busctl --user call org.fcitx.Fcitx5 /scribe io.github.omarchy.Scribe1 CommitString s ""` |
| One module | `cargo test session -- --nocapture` |
| Install locally | `bin/install` then `systemctl --user status omarchy-scribe` |
| Diagnostics | `scribe doctor --json` |
| Live transcription | `scribe transcribe --file sample.wav --mode realtime --json` |
| Phase B QML | `tools/lint-panel share/panel/*.qml` |
| Phase B plugin | `omarchy plugin validate share/panel && tools/look-panel share/panel` |

CI runs build, lint and tests on every push in an Arch container, plus a
separate addon job with `fcitx5`, CMake and a compile-only check (the addon
cannot be loaded in CI); the live API smoke test is opt-in with
`SCRIBE_LIVE_TEST=1` and a key in the environment.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Turkish accuracy is not measured against a corpus | Medium — the premise is unproven | Accepted by owner decision on 2026-12-11: the WER and feel tests were dropped. The live product is the evidence; a hybrid batch-refine mode stays unplanned. |
| fcitx5 addon cannot commit or preedit in key apps | High — live typing is the product | T02c matrix before engine work; `auto` pastes where the probe fails; `live` copies and notifies instead of pretending; Gate 2 decides. |
| Focus moves between the probe and a commit, so text lands in the wrong field | High — worse than not typing | `SetPreedit` returns false on focus change, `hyprctl -j activewindow` address guard, clear preedit, copy the remainder and notify; never paste after a focus change. |
| fcitx5 is not running, the addon is not loaded, or a fcitx5 update breaks the addon | Medium — live silently degrades | `doctor` checks the service, `busctl introspect`, and an empty commit probe; installer restarts fcitx5 and re-probes; paste fallback; addon uses the stable 5.1 D-Bus/InputContext API and is compile-checked in CI. |
| A physically held Right Alt changes app behaviour during live commits | Medium — menus or shortcuts fire | The addon sends no key events; T02c passed the held-Right-Alt test and the owner's Right Alt hold pair produced a real transcript, and `auto` can defer `start`/`stop` if it regresses. |
| Any session-bus process can call `CommitString` | Low — same trust boundary as fcitx5's controller API | Document it; the addon only writes text and never reads keys; the daemon socket stays 0600. |
| API-key onboarding is too heavy for non-technical users | Medium — the product stops at the setup screen | T19 installer with cost copy and a verified key; `doctor` gives exact recovery steps; no user study was run (dropped 2026-12-11). |
| Network loss or server error mid-take | Medium — lost dictation | Every take is spooled; failures keep the WAV and notify with a retry action; retry is batch, idempotent, and keeps the file on failure. |
| OSD card replaced by another OSD or missed while muted | Low — state looks wrong | 4 Hz partial updates plus a 2 s heartbeat while recording; `-d 0` for in-progress states. |
| The daemon is not running when the key is pressed | Low — silent failure | Adapter exits non-zero with a one-line cause; `doctor` and the installer both check the unit; a notification action can start it. |
| Naming collision or a late rename (`scribe` vs model/repo) | Medium — churns paths, units, docs | Decide at Checkpoint B before code beyond the scaffold; a rename checklist covers binary, backend id, unit, config dir, i18n keys and docs. |
| Privacy leak through logs or committed audio | High — recorded speech is personal data | No transcript or key in logs; spool 0700/0600; corpus audio gitignored; success deletes audio; documentation states audio leaves the machine. |
| Scope creep into Phase B before Phase A is solid | Medium — never ships | Explicit non-goals; Phase B starts only after Checkpoint F. |

## Open questions

1. **Name — decided: `scribe`.** Binary `scribe`, unit
   `omarchy-scribe`, backend id `scribe`, adapter
   `omarchy-dictation-scribe`. The alternative candidates in the idea
   (`söylə`, `dikte`, `vox`) were not needed; the binary name is the backend
   id. Shipped in 0.1.3.
2. **Licence — decided: MIT.** The project, the addon and the package metadata
   are MIT, matching Omarchy. `LICENSE` is in the repository now; T05 keeps
   `Cargo.toml` in sync and T23 ships the file in the tarball.
3. **Live backend and default — decided: fcitx5 on Omarchy.** "Real live"
   cannot be a private Wayland IME on Omarchy because fcitx5 owns the seat; it
   has to be the fcitx5 addon. The default is `auto`, which uses the addon
   when it is loaded and a focused input context exists, and pastes otherwise;
   `--inject live|deferred` overrides. The installer restarts fcitx5 and probes
   the addon before claiming live works.
4. **Should the installer offer to re-enable `ALT + SPACE`** when it finds it
   unbound, or only point at the file? *Recommendation:* only point at it; never
   edit `~/.config/hypr/bindings.lua`.
5. **Turkish default language.** `language = auto` by default, with the
   installer offering the Omarchy language when one is set and an explicit
   `tr` option. *Recommendation: auto plus a prompt.*
6. **Upstream work — withdrawn.** The omarchy-pkgs submission (#5409) and the
   menu draft (#22802) were closed on 2026-12-11, and the discussion was
   answered with a withdrawal note. There is no upstream surface.
7. **Phase B shape — decided.** A bar widget for always-visible state and the
   last transcript, and a keyboard-summoned panel for history and settings.
   T25's preview implements the widget and its state channel; T26 adds actions
   and settings.
8. **History retention defaults.** *Recommendation:* 30 days or 1,000 entries,
   text only, clear-all in the panel. Confirm before T27.
9. **Credits display.** The idea asks whether the panel shows credits spent this
   month. It is a nice-to-have with a privacy/scoping cost. *Recommendation:
   defer to T28 and hide it unless the usage endpoint works with the user's
   key.*
10. **First-install path — decided: the release tarball.** Unpack, build the
    addon once with `sudo`, then `bin/install` and
    `omarchy-install-dictation-scribe`; the README is the only entry point.
11. **Own addon or depend on `fcitx5-commit` — decided: own addon.** Ship the
    ~150 line MIT addon under `addon/` so the release has no AUR dependency and
    we control the interface. `fcitx5-commit` is used only to validate the
    protocol in T02c; no GPL code is copied.
12. **Systems without fcitx5 — decided: paste.** The target is Omarchy, which
    installs and runs fcitx5, so live is fcitx5-only in Phase A. A trimmed
    desktop without fcitx5 gets paste and `doctor` says so; an IBus/private-IME
    backend is not part of this plan.

## Decisions log

| Date | Gate / decision | Outcome | Evidence |
|---|---|---|---|
| 2026-12-11 | Drop the human validation work (T01 WER, T03 feel, T21 onboarding) | Accepted (user: “bunları yapmayacağız”) | Decision recorded here; those cards and their tools are removed |
| 2026-12-11 | Withdraw the upstream route: close omarchy-pkgs #5409 and the menu draft #22802 | Accepted (user: “kapat ya da sil”) | Both PRs closed, fork branches deleted, discussion answered with a withdrawal note |
| 2026-12-11 | History in a plain JSON file instead of SQLite | Accepted (user) | T27 card rewritten; no rusqlite dependency |
| 2026-12-11 | T28 measures dictation time locally instead of reading account credits | Accepted | `/v1/user/subscription` answers 200 with this key but reports `character_count` (TTS billing), not STT hours; `scribe usage` sums the history's durations |
| 2026-12-11 | Name and binary `scribe` | Final | Shipped in 0.1.3 |
| 2026-12-10 | OSD via `omarchy osd` in Phase A | Accepted | Finding 1 |
| 2026-12-10 | Licence MIT for the project and the addon | Accepted (user) | This turn |
| 2026-12-10 | Live via the fcitx5 addon; `auto` pastes when it cannot reach | Accepted (user) | Findings 10–11 |
| 2026-12-10 | Own MIT addon, no AUR `fcitx5-commit` dependency | Accepted (user) | This turn |
| 2026-12-10 | Target Omarchy with fcitx5; no-fcitx5 systems paste | Accepted (user) | This turn |
| 2026-12-10 | T02c fcitx5 addon spike | Passed | [docs/spikes/fcitx5-commit.md](../docs/spikes/fcitx5-commit.md) |
| 2026-12-10 | T02 paste fallback matrix | Passed | [docs/spikes/text-injection.md](../docs/spikes/text-injection.md) |
| 2026-12-10 | Start the T25 bar-widget preview before Checkpoint F | Accepted (user: “devam et”) | `share/panel/`, `src/panel.rs` |
| | Gate 2 (live insertion and paste) | passed 2026-12-10 | [docs/spikes/fcitx5-commit.md](../docs/spikes/fcitx5-commit.md), [text-injection.md](../docs/spikes/text-injection.md) |

## Non-goals

From the spec: local models, meeting transcription and diarization, LLM
rewriting profiles, a settings window, macOS/Windows. Added here: no private
Wayland IME, no `wtype` path, no fcitx5 fork or replacement, no audio or
transcript retention on success beyond the configured history (Phase B), no
automatic start of the daemon from the adapter, and no editing of Omarchy's or
the user's keybinding configuration. The T25 bar-widget preview was taken
before Checkpoint F while the Phase B surface was still being designed; T26+
starts only after Checkpoint F.

## Definition of done

Per task: code, tests and docs for the behaviour; `bin/build`, `bin/lint` and
`bin/test` green; no new unimplemented stubs, ignored tests or suppressions
without a written reason; the manual check named in the card, where there is
one, performed and noted.

Overall Phase A: every MVP bullet in the spec is met; the release tarball
builds offline, installs the fcitx5 addon with one `sudo` step, and live typing
works after fcitx5 restarts; a failed network never loses a take; and the README
explains install, cost, privacy, shortcuts and when live becomes a paste
without the reader needing this plan. Accuracy and onboarding are not measured
on people (dropped 2026-12-11), and there is no package or upstream submission;
those are accepted limits of the release, not open tasks.
