# Troubleshooting

Start with:

```bash
scribe doctor
scribe status
```

`scribe doctor` prints one line per check with `ok`, `warn` or `fail` and a
suggestion. `--json` gives the same checks as an array for a bug report;
`--online` adds a key check that spends about $0.00002. Neither command prints
the key or the transcript.

## The common failures

| Symptom | What it means | Fix |
|---|---|---|
| `No ElevenLabs API key` | Neither the environment, `key_file`, the default key file nor the legacy path has a key. | Run `omarchy-install-dictation-scribe`, or put the key in `~/.config/omarchy-scribe/api-key` with mode `0600`. |
| `ElevenLabs rejected the key` | The key, the account, or the model is not accepted. The reason is on the line. | Check the key and its permissions in the ElevenLabs dashboard. `scribe verify-key` repeats the reason. |
| Key file is group/other readable | The key still works, but other users can read it. | `chmod 600 ~/.config/omarchy-scribe/api-key` |
| No text appears, no OSD | The daemon is not running, or the key was not accepted. | `systemctl --user status omarchy-scribe`; `scribe status`; `journalctl --user -u omarchy-scribe -n 50`. |
| `The scribe daemon is not running` on the key | The adapter is installed but the user unit is stopped. | `systemctl --user start omarchy-scribe`; enable it with `systemctl --user enable omarchy-scribe`. |
| Alt + Space does nothing | The selected backend is not `scribe`, the keybind is missing, or Hyprland was not reloaded. | `cat ~/.config/omarchy/defaults/dictation`; `omarchy-dictation-use scribe`; `omarchy-restart-hyprctl`. |
| `ALT + SPACE` is unbound | A personal `~/.config/hypr/bindings.lua` unbinds it. Scribe never edits that file. | Remove the unbind, or use the Right Alt hold binding. `scribe doctor` warns and names the source. |
| “The selected dictation backend is not scribe” | Another backend owns the key. | `omarchy-dictation-use scribe` then reload Hyprland. |
| Right Alt records but does not stream live | `hold_live = false`, or the focused window has no input context. | Set `hold_live = true` and restart the daemon for live typing; otherwise the text pastes at release. |
| Live text is missing, paste works | fcitx5 is not running, the addon is not loaded, or the focused field has no input context. | `systemctl --user restart omarchy-fcitx5.service`; `busctl --user introspect org.fcitx.Fcitx5 /scribe`; check that the package provides both addon files. |
| `addon_missing` | fcitx5 is up but `/scribe` is not exported. | Install/upgrade the package that ships `libscribe_commit.so` and `scribe_commit.conf`, then restart fcitx5. A local `bin/install` cannot install system addons. |
| `fcitx_down` | No usable fcitx5 service or session bus. | `systemctl --user status omarchy-fcitx5`; `echo "$DBUS_SESSION_BUS_ADDRESS"`. |
| `focus_lost` | The active window or input context changed before a commit. | The remaining text was copied. Paste it manually; keep the target window focused while dictating. |
| `commit_failed` | fcitx5 did not answer the commit in time. | Check `journalctl --user -u omarchy-fcitx5`; restart fcitx5. The transcript is not lost: check `scribe status` and the clipboard. |
| `paste_failed` | The universal paste dispatch failed. | The text is on the clipboard; paste manually. Check `omarchy-clipboard-paste-text`, `wl-copy` and `hyprctl`. |
| `clipboard_failed` | `wl-copy` could not copy the transcript. | Check that a clipboard manager/Wayland session is available. The WAV is kept on failure. |
| `live_disabled` | `inject = "live"` was used with the Right Alt hold pair and `hold_live = false`. | Use `inject = "auto"`, set `hold_live = true`, or use Alt + Space. |
| Text is typed into the wrong window | A focus change happened outside the guard's view. | Scribe refuses to paste after a detected window change, but no client can see every app-level focus change. The remainder is copied; report the app. |
| Recording is silent or `pw-record` fails | PipeWire or the default source is unavailable. | `pw-record --rate 16000 --channels 1 --raw --format s16 --latency 20ms - >/dev/null`; check `wpctl status`. |
| `No speech` | The take completed but the model returned no words. | The empty WAV is deleted by design. Check that the source is not muted, then try again. |
| Network error mid-take | The realtime connection dropped. | The WAV is kept. Run `scribe retry-last` when the network is back; it uploads once and will not paste twice. |
| The retry says the text is already finished | A `<take>.txt` sidecar marks that take as delivered. | Nothing to do. Use `scribe transcribe --file <take>.wav` to inspect it without pasting. |
| `scribe` is not found | The package is not installed, or `~/.local/bin` is not on the graphical session's PATH. | Install the package; for the local preview, add `~/.local/bin` to PATH and re-login. |
| The unit exits immediately after login | It was started without a Wayland session (`ConditionEnvironment`), or `/usr/bin/scribe` is missing. | Start it inside the graphical session; check `systemctl --user cat omarchy-scribe` and the unit's `ConditionPathExists`. |
| fcitx5 was upgraded and live stopped | The addon was unloaded or the ABI changed. | Restart fcitx5, then `scribe doctor`. Reinstall the matching addon package if the object is still absent. |
| The bar widget is absent | The plugin was not copied, or it is not on the bar. | `ls ~/.config/omarchy/plugins/scribe.panel`; re-run `omarchy-install-dictation-scribe --panel`; `omarchy bar put scribe.panel --section right`. |
| The bar widget says "not running" while the daemon works | The plugin and daemon are using different config homes, or the shell cannot reach the control socket. | Compare `HOME`/`XDG_CONFIG_HOME` in `systemctl --user show-environment` and the shell; check `scribe status` in that environment. |

## Logs and evidence

```bash
journalctl --user -u omarchy-scribe -n 100 --no-pager
journalctl --user -u omarchy-fcitx5 -n 100 --no-pager
scribe status --json
scribe doctor --json
busctl --user introspect org.fcitx.Fcitx5 /scribe
hyprctl -j binds | grep -i dictation
```

Do not paste a transcript, a key or a personal path into a public issue. The
status and doctor output are designed not to contain the key or the text; the
journal is the place to check for a state error, not for content.

## Reset without losing the key

```bash
systemctl --user restart omarchy-scribe
scribe doctor
```

If the config is the suspect, move it aside and restart; the daemon falls back
to defaults:

```bash
mv ~/.config/omarchy-scribe/config.toml ~/.config/omarchy-scribe/config.toml.bak
systemctl --user restart omarchy-scribe
```
