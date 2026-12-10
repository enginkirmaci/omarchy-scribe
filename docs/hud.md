# The dictation HUD

Scribe's shell plugin draws the recording card itself instead of asking
Omarchy's OSD for a static icon and a line of text. The card keeps the OSD's
footprint, colours and placement, and turns the microphone glyph into a strand
of pearls that follows the voice — the same idea as Hex's dot scope.

The stock OSD remains the fallback: the daemon only uses the HUD when the plugin
is installed, enabled, and answers its ping. A dictation therefore always has
one card, and a missing or disabled shell plugin never hides the state.

![The HUD in recording, partial, transcribing, done, error and listening states](hud-states.png)

## What it shows

| Phase | Braid | Line |
|---|---|---|
| `listening` / `recording` | A strand of pearls that opens into a wave with the voice; a glint travels out from the centre | `Listening…`, then the partial tail |
| `transcribing` | A resting braid with a band of light moving along it | `Transcribing…` |
| `done` / `no_speech` | Clears from the middle out over 300 ms | `Done` / `No speech` |
| `error` | Coral for 600 ms, then clears | `Error` |

The card hides itself after a final state (800 ms, 1,200 ms and 1,600 ms, as the
OSD cards do), and a recording card hides itself after five seconds without an
update, so a crashed daemon cannot leave a pearl braid on screen forever.

`Style.reduceMotion` (Omarchy's animation toggle) leaves one still frame; the
card still appears and disappears, but the braid does not move.

## When it is used

- The plugin is at `~/.config/omarchy/plugins/scribe.panel/hud/Hud.qml`.
  Installing the bar widget with `omarchy-install-dictation-scribe --panel`
  installs this file too; the `hud` directory keeps the panel entry point out
  of the directory the bar widget already imports.
- `scribe.panel` must not be in `disabledPlugins` in
  `~/.config/omarchy/shell.json`.
- At the start of every recording the daemon runs
  `omarchy-shell scribe.hud ping`. `ok` means the panel is mounted; anything
  else (plugin absent, disabled, shell still starting) falls back to
  `omarchy osd` for that recording. A successful ping is remembered for the
  life of the daemon; a failure is checked again next time.
- `osd = false` in the Scribe config turns both the HUD and the stock OSD off.
  There is no separate switch for the animated card: the installed plugin is
  the opt-in.

## The daemon contract

The panel is a normal Omarchy `panel` plugin, so the shell mounts it with
`keepLoaded: true` and hands it the `shell` object. Scribe never waits for it.

Open (or recover after a shell restart), once per phase:

```
omarchy-shell -q shell summon scribe.panel '{"phase":"listening","message":"Listening…","level":0.0}'
```

Update while recording, at most once per 80 ms:

```
omarchy-shell -q scribe.hud update '{"phase":"recording","message":"…tail","level":0.42}'
```

Final state, carrying the duration the panel uses to hide itself:

```
omarchy-shell -q scribe.hud update '{"phase":"done","message":"Done","level":0.0,"duration":800}'
```

`scribe.hud` is the panel's IPC target. The bar widget keeps `scribe.panel`, so
the two surfaces never share a method. The panel's methods are `show`,
`update`, `hide`, `state` and `ping`.

### The level

Each 100 ms capture chunk is folded into a recent-peak meter before it goes to
the shell:

- RMS in dBFS, floored at −60 dB.
- The recent peak releases at 8 dB/s (24 dB over three seconds) and rises
  instantly.
- The gate sits 24 dB under the peak and never closer than 16 dB above the
  floor, so room noise does not open a braid that speech just closed.
- The result is clamped to 0..1 and rounded to thousandths; QML interpolates
  the 10 Hz updates with a 110 ms ease so the pearls do not step.

No audio, transcript or microphone name crosses the IPC boundary: the panel
gets one number, the same line it is already showing, and the phase.

## Looking at it without a dictation

Summon the panel with a synthetic voice:

```
omarchy-shell shell summon scribe.panel '{"phase":"recording","message":"Listening…","level":0.5,"demo":true}'
```

`demo: true` keeps the card alive and drives the braid from a slow envelope.
Hide it with `omarchy-shell scribe.hud hide`.

Quickshell caches compiled QML by URL. `omarchy-shell shell reloadPlugins`
rebuilds the plugin but may keep the old component; restarting the shell (the
launcher restarts `quickshell`) is the reliable way to see a QML edit. The
`hud/` directory exists partly so a fresh install never has to recompile an
already-imported directory.
