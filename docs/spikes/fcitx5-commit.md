# Spike: fcitx5 commit addon on Omarchy

Date: 2026-12-10
Machine: Omarchy 4.6.1, Hyprland (Lua config), fcitx5 5.1.24,
Wayland native input method protocol 1.
Spike addon: `Vendetta1871/fcitx5-commit` at `b8909e8`, built from source and
installed temporarily as `/usr/lib/fcitx5/libcommit.so` +
`/usr/share/fcitx5/addon/commit.conf`; fcitx5 restarted with
`systemctl --user restart omarchy-fcitx5.service`.
The addon was removed and fcitx5 restarted again after the tests.

This is a GPL-3.0 spike used only to validate the fcitx5 D-Bus surface. The
shipped implementation will be Scribe's own MIT addon at `/scribe`.

## Why this spike exists

Omarchy ships and runs fcitx5, so a private `zwp_input_method_manager_v2`
client cannot hold the seat. The only path to real live typing is an addon
inside fcitx5 that commits text and sets preedit over D-Bus.

## Results

| App | Probe `CommitString("")` | Turkish commit | Preedit | Notes |
|---|---|---|---|---|
| GTK4 test window (Wayland) | true | exact, 60 chars | underlined; replaced by commit | No preedit text in the buffer; screenshot shows the underline |
| GTK4 test window (XWayland, `GDK_BACKEND=x11`) | true | exact | not tested | XWayland is not a reason to paste |
| Qt6 QML `TextInput` (`qml6`, Wayland) | true | exact visually | not tested | `console.log` was not flushed to the test file; verified on screen |
| Alacritty (Wayland) | true | exact, received by a stdin-reading child | not tested | Terminals are not automatically paste-only |
| Chromium (Wayland, isolated profile) | true | exact 60- and 300-char samples; `Hello, мир ✓ 日本語` intact | not tested | Read back from the textarea over CDP |
| Zen / Firefox (Wayland, private window) | true | exact, 60 chars | not tested | Screenshot; the user's normal tabs were not touched |
| Mission Center (no text field) | false | false | false | The expected no-focus path |

Additional checks:

- `SetPreedit("…")` returned true, rendered underlined in GTK4, and did not
  alter the entry's buffer (`get_text()` unchanged).
- `CommitString(final)` replaced the preedit atomically; the old preedit text
  disappeared and only the final text remained.
- After focus moved to a window with no text input, `SetPreedit` and
  `CommitString("")` both returned false, and the stale preedit was gone.
- A commit while Right Alt was held (via `dotool keydown rightalt`, then
  keyup) arrived intact; no menu or shortcut fired.
- With fcitx5 inactive (`fcitx5-remote -c`, state 1), `CommitString` still
  returned true and the text arrived. `fcitx5-remote -o` restored the state.
- `CommitString` round trip, measured through `busctl` (including process
  start), median **1.53 ms** over 20 calls (min 1.12, max 2.19).
- 20 `SetPreedit` updates at 50 ms intervals showed no visible flicker in
  GTK4; this was a smoke test, not a frame-level measurement.

## What this changes

- **Terminal and XWayland are not hardcoded paste classes.** The fcitx5 input
  context exists there on this desktop; `auto` must use the probe and the
  focus guard, not the window class.
- **Held Right Alt is safe on this path.** The addon sends no key events, and
  the held-modifier test passed. `hold_live` can default to true.
- **`live_preedit` can default to true.** GTK4 shows the underline and the
  atomic replacement works.
- **A no-focus probe is reliable.** `CommitString("")` is a clean “is there
  somewhere to type?” check and belongs at session start.
- **Both browser families passed.** Chromium and Zen/Firefox committed the
  Turkish sample; no paste fallback is needed for them.

## Decision

T02c passes. Implement Scribe's own MIT addon at `/scribe` with
`CommitString`/`SetPreedit`, default `live_preedit = true`,
`hold_live = true`, and a probe-based router. Paste remains for windows where
the probe is false, not for a window class.
