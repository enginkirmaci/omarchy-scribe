# Spike: paste fallback safety matrix

Date: 2026-12-10
Machine: Omarchy 4.6.1, Hyprland (Lua config), PipeWire 1.6.12,
`wl-clipboard`, fcitx5 5.1.24.

This is T02: the paste path that the fcitx5 addon falls back to when its probe
finds no focused text input context. Live insertion itself is covered by
[fcitx5-commit.md](fcitx5-commit.md) (T02c).

## Method

`tools/spikes/inject-matrix.sh <helper|direct|wtype> <text>` sends one sample
into the focused window and prints the clipboard-history result.

- `helper` — `omarchy-clipboard-paste-text --universal <text>` (the product
  fallback; `wl-copy`, then `hyprctl dispatch 'o.universal_paste'`).
- `direct` — `printf … | wl-copy; hyprctl dispatch 'o.universal_paste'`
  (the same primitive without the helper's bash/sleep).
- `wtype` — `wtype -- <text>` (negative control; not a product path).

The clipboard history is Omarchy's
`~/.local/state/omarchy/clipboard-history.json`, capped at 500 entries. When it
is full, the count stays 500; the test therefore checks that the **newest**
entry is exactly the sample, not that the count grew.

## Results

Fixed sample (50 chars):
`İstanbul'da güzel bir gün; ığdır, şöyle, çalışıyor`

| App | helper | direct | wtype | Notes |
|---|---|---|---|---|
| GTK4 entry (Wayland) | exact | exact | exact (29-char sample) | wtype made no clipboard entry |
| Alacritty (Wayland) | exact | not run | not run | `Ctrl+Shift+V`; a child process read the line |
| Chromium (Wayland) | exact | not run | not run | read back from the textarea over CDP |
| GTK4 entry (XWayland) | exact | not run | not run | `Ctrl+V`; XWayland is not a blocker |

Additional checks:

- The 300-character Turkish sample pasted into the XWayland GTK entry intact
  (same sample repeated to 300 characters).
- After every helper/direct run, `jq -r '.[0].text'` was exactly the sample:
  one complete history entry, not fragments. At the 500-entry cap the length
  stays 500, as expected.
- `wtype` added no clipboard entry and did not corrupt the short GTK sample.
  It is still excluded from the product because it synthesizes keys, fails on
  XWayland and CJK, and cannot coexist cleanly with fcitx5 — not because this
  one short sample failed.
- No audio, API key, transcript or window title was recorded.

## Decision

The paste fallback passes for a GTK editor, a terminal, Chromium and an
XWayland window. `omarchy-clipboard-paste-text --universal` is the product
primitive; the direct `wl-copy` + compositor dispatch is equivalent but has no
terminal detection of its own, so it stays as the large-text/`-`-prefixed
escape hatch.

Gate 2's paste side is satisfied. No blocker for T10B.
