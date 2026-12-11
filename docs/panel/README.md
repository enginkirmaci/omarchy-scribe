# Bar widget previews

These images are rendered from the real `share/panel/BarWidget.qml`, not drawn
by hand.

- `states-dark.png` and `states-light.png`: the five states the widget shows —
  idle, recording, finalising, error and not running — in the active dark theme
  and in Flexoki Light.
- `live-bar-states.png`: the widget with its real neighbours on a running
  Omarchy bar, in idle, recording and error.
- `dark-*.png` and `light-*.png`: the same states one file at a time.
- `tooltip-en.png`, `tooltip-da.png`, `tooltip-ar.png`: the widget's tooltip,
  read from the `tooltip` property of the real component. The bar itself is a
  glyph; the tooltip and the card behind it carry the translated text, and the
  Arabic image also shows right-aligned, shaped RTL text.

The card (the keyboard panel the icon opens) has no image here: it is checked
on a live shell because it is a keyboard panel rather than a bar cell. On
2026-12-11 it was opened with `omarchy-shell scribe.panel open`, its search
line typed into with `wtype` (after `scribe.panel focused` answered `yes`), and
the history list, the two-step Clear and the Settings header were clicked and
photographed on the running desktop.

## How they were rendered

`omarchy agent look plugin` (Omarchy 4.6.1) builds a preview shell that refers
to the `Color` singleton as plain `Color`. In a `ShellRoot`, that name resolves
to Qt's `Color` value type, so the harness never loads the theme and every
plugin is drawn on its `#16161e` fallback with default text colors. The state
images therefore come from `tools/look-panel`, which runs a temporary copy of
the harness with `import qs.Commons as Commons` added and the two `Color`
references qualified. Once the system harness is fixed, the tool runs it
unchanged.

The light images use Flexoki Light's palette and bar values in a temporary
`HOME`, with the user's font scale; the dark images use the active Flexoki Dark
theme. The theme is read from `~/.local/state/omarchy/current/theme` and the
language from `~/.config/omarchy/language`, the same paths the shell uses.

The live-bar image was taken after `omarchy bar put scribe.panel --section
right` put a copy of the plugin on the running bar. The three states were
produced with `omarchy-shell -q scribe.panel update` while the daemon was not
installed, then the plugin was removed and `~/.config/omarchy/shell.json` was
restored byte-for-byte. It is the real bar and the real shell, not a mock.

For the latency check, the installed copy was given a temporary
`Commons.Util.execDetached("date +%s%N >> /tmp/scribe-panel-updates")` inside
its `update` method. A temporary daemon (a fake `pw-record`, no API key) was
started with its own config, state and runtime directory and a wrapper that
pointed `omarchy-shell` at the live session socket. `scribe toggle` reached the
live widget's `update` in 23.06 ms for connecting and 24.85 ms for the error
that followed. That measures the daemon-to-widget path, not a rendered pixel;
the plugin, the temporary daemon and the instrumentation are gone now.

`omarchy agent look plugin` cannot show a tooltip, so
`tools/look-panel-tooltip` builds a small offscreen preview around the real
widget and draws its `tooltip` property in the theme's tooltip colors. This is
a preview of the tooltip content and direction, not of the bar's tooltip
placement.

## Regenerate

A state image (repeat with `idle`, `recording`, `finalising`, `error`, and
`daemonRunning=false` for not running):

```bash
tools/look-panel share/panel \
    --set daemonRunning=true --set phase=recording --out docs/panel/dark-recording.png
```

A tooltip image:

```bash
tools/look-panel-tooltip da docs/panel/tooltip-da.png
tools/look-panel-tooltip ar docs/panel/tooltip-ar.png
```

The real 100 ms toggle check and adding the widget to a live bar are still
manual checks for T25; these images do not stand in for them.
