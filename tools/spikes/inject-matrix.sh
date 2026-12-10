#!/bin/bash
# Throwaway spike: send one Turkish sample with one paste method into the
# focused window and report what the clipboard history did.
#
# Usage: inject-matrix.sh <helper|direct|wtype> <text>
#   helper  omarchy-clipboard-paste-text --universal
#   direct  wl-copy + hyprctl dispatch 'o.universal_paste'
#   wtype   wtype -- <text>   (negative control; not a product path)

set -euo pipefail

method=${1:-}
text=${2:-}

case "$method" in
    helper|direct|wtype) ;;
    *) echo "Usage: $0 <helper|direct|wtype> <text>" >&2; exit 2 ;;
esac
[[ -n $text ]] || { echo "text is empty" >&2; exit 2; }

export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
if [[ -z ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
    signature=$(find "${XDG_RUNTIME_DIR:-/run/user/$UID}/hypr" -maxdepth 1 -mindepth 1 -type d -printf '%f\n' 2>/dev/null | head -n1 || true)
    [[ -n $signature ]] && export HYPRLAND_INSTANCE_SIGNATURE=$signature
fi

history=${XDG_STATE_HOME:-$HOME/.local/state}/omarchy/clipboard-history.json
before=$(jq 'length' "$history" 2>/dev/null || echo 0)
chars=${#text}

case "$method" in
    helper)
        omarchy-clipboard-paste-text --universal "$text"
        ;;
    direct)
        printf '%s' "$text" | wl-copy
        sleep 0.15
        hyprctl dispatch 'o.universal_paste' >/dev/null
        ;;
    wtype)
        wtype -- "$text"
        ;;
esac

sleep 0.4
after=$(jq 'length' "$history" 2>/dev/null || echo 0)
newest=$(jq -r '.[0].text // ""' "$history" 2>/dev/null | head -c 80 || true)
if jq -e --arg t "$text" '.[0].text == $t' "$history" >/dev/null 2>&1; then
    newest_matches=yes
else
    newest_matches=no
fi
printf 'method=%s chars=%s history_before=%s history_after=%s newest_matches=%s newest=%q\n' \
    "$method" "$chars" "$before" "$after" "$newest_matches" "$newest"
