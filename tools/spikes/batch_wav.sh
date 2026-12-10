#!/bin/bash
# Batch-transcribe one WAV with ElevenLabs Scribe for the T01 WER corpus.
#
# Usage: tools/spikes/batch_wav.sh <file.wav>
#
# Prints the transcript to stdout. Diagnostics (and the server's error body)
# go to stderr. The key is read from ELEVENLABS_API_KEY, then
# ~/.config/omarchy-scribe/api-key, then ~/.config/elevenlabs/api-key; it is
# passed to curl through a mode-0600 header file, never on the command line.
#
# This is a throwaway measurement tool, not the product client.
set -euo pipefail

usage() {
    printf 'Usage: %s <file.wav>\n' "${0##*/}" >&2
}

if [[ $# -ne 1 || $1 == -h || $1 == --help ]]; then
    usage
    exit 2
fi
wav=$1
[[ -f $wav ]] || {
    printf 'batch_wav: no such file: %s\n' "$wav" >&2
    exit 1
}

read_key_file() {
    local path=$1 value
    [[ -f $path ]] || return 1
    value=$(tr -d '\r\n' <"$path")
    value=${value#"${value%%[![:space:]]*}"}
    value=${value%"${value##*[![:space:]]}"}
    [[ -n $value ]] || return 1
    printf '%s' "$value"
}

key=${ELEVENLABS_API_KEY:-}
if [[ -z $key ]]; then
    for candidate in \
        "${XDG_CONFIG_HOME:-$HOME/.config}/omarchy-scribe/api-key" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/elevenlabs/api-key"; do
        if key=$(read_key_file "$candidate"); then
            break
        fi
        key=
    done
fi
if [[ -z $key ]]; then
    printf 'batch_wav: no ElevenLabs API key in ELEVENLABS_API_KEY, ~/.config/omarchy-scribe/api-key or ~/.config/elevenlabs/api-key\n' >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
header=$work/header
body=$work/body
printf 'xi-api-key: %s\n' "$key" >"$header"
chmod 600 "$header"

url=${SCRIBE_STT_URL:-https://api.elevenlabs.io/v1/speech-to-text}
status=$(
    curl --silent --show-error \
        --output "$body" \
        --write-out '%{http_code}' \
        --header "@$header" \
        --form "file=@$wav;type=audio/wav" \
        --form model_id=scribe_v3 \
        --form tag_audio_events=false \
        --form language_code=tr \
        "$url"
) || {
    printf 'batch_wav: curl failed\n' >&2
    exit 1
}

if [[ $status != 200 ]]; then
    printf 'batch_wav: HTTP %s\n' "$status" >&2
    head -c 2000 "$body" >&2
    printf '\n' >&2
    exit 1
fi

python3 - "$body" <<'PY'
import json
import sys

try:
    payload = json.load(open(sys.argv[1], encoding="utf-8"))
except (OSError, json.JSONDecodeError) as error:
    raise SystemExit(f"batch_wav: cannot read the response: {error}")
text = payload.get("text") if isinstance(payload, dict) else None
if not isinstance(text, str):
    raise SystemExit("batch_wav: the response has no text field")
print(text)
PY
