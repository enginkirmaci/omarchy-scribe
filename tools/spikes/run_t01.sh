#!/bin/bash
# Transcribe the T01 corpus with batch and with the three realtime
# configurations, then score each leg against the references.
#
# Usage: tools/spikes/run_t01.sh [--dry-run] [--force] [--id 03,07]
#             [--only batch,realtime-v3-vad] [--sleep 1] [--no-check]
#
# Every run is resumable: an utterance that already has a line in
# out/hyps-<config>.jsonl is skipped, so a failed or interrupted run can be
# restarted without paying for the same call twice. `--force` deletes the
# hypotheses for the selected configurations first.
#
# Outputs (gitignored):
#   out/hyps-batch.jsonl, out/hyps-realtime-*.jsonl   one line per take
#   out/wer-<config>.txt                              per-utterance and aggregate WER
#
# The corpus is checked with record_corpus.py --check before anything is sent:
# 20 takes in 16 kHz mono s16le, 10-25 s, one reference each. The keys are read
# by batch_wav.sh and realtime_wav.mjs; this script never sees or prints them.
#
# Test seams: SCRIBE_BATCH_CMD and SCRIBE_REALTIME_CMD replace the two
# transcription commands (a shell command line), SCRIBE_CORPUS and SCRIBE_OUT
# replace the directories.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
corpus=${SCRIBE_CORPUS:-"$root/tools/spikes/corpus"}
out=${SCRIBE_OUT:-"$root/tools/spikes/out"}
refs=$out/refs.jsonl
sheet=$root/tools/spikes/tr-utterances.tsv
python=${PYTHON:-python3}

configs=(batch realtime-v3-vad realtime-v2-vad realtime-v3-turn)
selected_configs=()
selected_ids=()
dry_run=0
force=0
check=1
sleep_s=1

usage() {
    sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//' >&2
}

die() {
    printf 'run_t01: %s\n' "$*" >&2
    exit 1
}

warn() {
    printf 'run_t01: %s\n' "$*" >&2
}

while [[ $# -gt 0 ]]; do
    case $1 in
        --dry-run) dry_run=1 ;;
        --force) force=1 ;;
        --no-check) check=0 ;;
        --only) selected_configs+=("$2"); shift ;;
        --id) selected_ids+=("$2"); shift ;;
        --sleep) sleep_s=$2; shift ;;
        -h | --help)
            usage
            exit 0
            ;;
        *) die "unknown argument: $1 (try --help)" ;;
    esac
    shift
done

[[ $sleep_s =~ ^[0-9]+([.][0-9]+)?$ ]] || die "--sleep wants seconds, got $sleep_s"

# Resolve the configuration selection, keeping the documented order.
if [[ ${#selected_configs[@]} -eq 0 ]]; then
    selected_configs=("${configs[@]}")
else
    resolved=()
    for wanted in "${selected_configs[@]}"; do
        IFS=, read -r -a parts <<<"$wanted"
        for part in "${parts[@]}"; do
            found=0
            for known in "${configs[@]}"; do
                if [[ $part == "$known" ]]; then
                    found=1
                    resolved+=("$known")
                fi
            done
            [[ $found -eq 1 ]] || die "unknown configuration: $part (want ${configs[*]})"
        done
    done
    selected_configs=("${resolved[@]}")
fi

batch_cmd=("$root/tools/spikes/batch_wav.sh")
if [[ -n ${SCRIBE_BATCH_CMD:-} ]]; then
    read -r -a batch_cmd <<<"$SCRIBE_BATCH_CMD"
fi
realtime_cmd=(node "$root/tools/spikes/realtime_wav.mjs")
if [[ -n ${SCRIBE_REALTIME_CMD:-} ]]; then
    read -r -a realtime_cmd <<<"$SCRIBE_REALTIME_CMD"
fi
command -v "${batch_cmd[0]}" >/dev/null || die "cannot find ${batch_cmd[0]}"
command -v "${realtime_cmd[0]}" >/dev/null || die "cannot find ${realtime_cmd[0]}"

mapfile -t all_ids < <(
    "$python" - "$sheet" <<'PY'
import sys

for line in open(sys.argv[1], encoding="utf-8"):
    line = line.rstrip("\n")
    if line.strip() and not line.lstrip().startswith("#"):
        print(line.split("\t")[0])
PY
)
[[ ${#all_ids[@]} -gt 0 ]] || die "no utterances in $sheet"

ids=("${all_ids[@]}")
if [[ ${#selected_ids[@]} -gt 0 ]]; then
    ids=()
    for wanted in "${selected_ids[@]}"; do
        IFS=, read -r -a parts <<<"$wanted"
        for part in "${parts[@]}"; do
            found=0
            for known in "${all_ids[@]}"; do
                [[ $part == "$known" ]] && found=1
            done
            [[ $found -eq 1 ]] || die "unknown id: $part"
            ids+=("$part")
        done
    done
fi

if [[ -z ${ELEVENLABS_API_KEY:-} && -z ${ELEVENLABS_TOKEN:-} ]]; then
    config_home=${XDG_CONFIG_HOME:-"$HOME/.config"}
    if [[ ! -f $config_home/omarchy-scribe/api-key && ! -f $config_home/elevenlabs/api-key ]]; then
        warn "no ElevenLabs key found; the transcription calls will fail"
        warn "set ELEVENLABS_API_KEY, or write $config_home/omarchy-scribe/api-key"
    fi
fi

if [[ $check -eq 1 ]]; then
    if ! "$python" "$root/tools/spikes/record_corpus.py" \
        --check --sheet "$sheet" --dir "$corpus" --refs "$refs"; then
        if [[ $dry_run -eq 1 ]]; then
            warn "the corpus is not complete; the plan below is what would run"
        else
            die "the corpus is not ready: record with tools/spikes/record_corpus.py"
        fi
    fi
fi

if [[ $dry_run -eq 0 && $force -eq 1 ]]; then
    for config in "${selected_configs[@]}"; do
        rm -f "$out/hyps-$config.jsonl"
    done
fi

mkdir -p "$out"

config_label() {
    case $1 in
        batch) printf 'scribe_v3 batch' ;;
        realtime-v3-vad) printf 'scribe_v3_live · vad · 1.0 s' ;;
        realtime-v2-vad) printf 'scribe_v2_realtime · vad · 1.0 s' ;;
        realtime-v3-turn) printf 'scribe_v3_live · turn_prediction' ;;
    esac
}

realtime_args() {
    case $1 in
        realtime-v3-vad) printf '%s\n' --model scribe_v3_live --threshold 1.0 --strategy vad ;;
        realtime-v2-vad) printf '%s\n' --model scribe_v2_realtime --threshold 1.0 --strategy vad ;;
        realtime-v3-turn) printf '%s\n' --model scribe_v3_live --threshold 1.0 --strategy turn_prediction ;;
    esac
}

trim_stdout() {
    "$python" - "$1" <<'PY'
import sys

text = open(sys.argv[1], encoding="utf-8").read().strip()
sys.stdout.write(text)
PY
}

# The committed segments are the hypothesis. Some servers send the same
# segment as committed more than once; consecutive duplicates are dropped.
extract_realtime() {
    awk '
        /^committed / {
            line = $0
            sub(/^committed [0-9]+ms ?/, "", line)
            if (line == last) next
            last = line
            if (length(line) == 0) next
            out = out (out == "" ? "" : " ") line
        }
        END { printf "%s", out }
    ' "$1"
}

# Only a fallback: the final event carries one segment, not the whole take.
extract_final() {
    awk '
        /^final / {
            line = $0
            sub(/^final [0-9]+ms ?/, "", line)
            last = line
        }
        END { printf "%s", last }
    ' "$1"
}

append_row() {
    "$python" - "$1" "$2" "$3" <<'PY'
import json
import sys

path, ident, text = sys.argv[1:4]
with open(path, "a", encoding="utf-8") as handle:
    handle.write(json.dumps({"id": ident, "text": text}, ensure_ascii=False) + "\n")
PY
}

# Sort by id and drop duplicate lines, so a resumed run leaves one row per take.
finalize_rows() {
    "$python" - "$1" <<'PY'
import json
import sys
from pathlib import Path

path = Path(sys.argv[1])
if not path.exists():
    raise SystemExit(0)
rows = {}
for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
    if not line.strip():
        continue
    try:
        row = json.loads(line)
    except json.JSONDecodeError as error:
        raise SystemExit(f"{path}:{number}: invalid JSON: {error}")
    rows[str(row["id"])] = row
temporary = path.with_name(path.name + ".part")
temporary.write_text(
    "".join(json.dumps(rows[ident], ensure_ascii=False) + "\n" for ident in sorted(rows)),
    encoding="utf-8",
)
temporary.replace(path)
PY
}

completed_ids() {
    "$python" - "$1" <<'PY'
import json
import sys
from pathlib import Path

path = Path(sys.argv[1])
if not path.exists():
    raise SystemExit(0)
for line in path.read_text(encoding="utf-8").splitlines():
    line = line.strip()
    if not line:
        continue
    try:
        row = json.loads(line)
    except json.JSONDecodeError:
        continue
    print(str(row.get("id", "")))
PY
}

hypothesis_file() {
    printf '%s/hyps-%s.jsonl' "$out" "$1"
}

run_take() { # config, id, raw stdout, raw stderr
    local config=$1 id=$2 stdout_file=$3 stderr_file=$4
    local wav="$corpus/$id.wav"
    local -a extra=()
    if [[ $config == batch ]]; then
        if ! "${batch_cmd[@]}" "$wav" >"$stdout_file" 2>"$stderr_file"; then
            return 1
        fi
        trim_stdout "$stdout_file"
        return
    fi
    mapfile -t extra < <(realtime_args "$config")
    if ! "${realtime_cmd[@]}" "$wav" "${extra[@]}" >"$stdout_file" 2>"$stderr_file"; then
        return 1
    fi
    local text
    text=$(extract_realtime "$stdout_file")
    if [[ -z $text ]]; then
        local fallback
        fallback=$(extract_final "$stdout_file")
        if [[ -n $fallback ]]; then
            warn "$id ($config): no committed text, using the last final segment"
            text=$fallback
        else
            warn "$id ($config): the server returned no transcript; recording an empty hypothesis"
        fi
    fi
    printf '%s' "$text"
}

if [[ $dry_run -eq 1 ]]; then
    printf 'run_t01 dry run: %d take(s) per configuration\n' "${#ids[@]}"
fi

failures=0
for config in "${selected_configs[@]}"; do
    hyp=$(hypothesis_file "$config")
    mapfile -t completed < <(completed_ids "$hyp")
    declare -A scored=()
    for done_id in "${completed[@]}"; do
        [[ -n $done_id ]] && scored[$done_id]=1
    done
    printf '\n==> %s (%s)\n' "$config" "$(config_label "$config")"
    printf '    hypotheses: %s\n' "$hyp"

    index=0
    for id in "${ids[@]}"; do
        index=$((index + 1))
        wav="$corpus/$id.wav"
        if [[ -n ${scored[$id]:-} ]]; then
            printf '  %s  already scored, skipping\n' "$id"
            continue
        fi
        if [[ $dry_run -eq 1 ]]; then
            if [[ $config == batch ]]; then
                printf '  %s  %q %q\n' "$id" "${batch_cmd[0]}" "$wav"
            else
                mapfile -t extra < <(realtime_args "$config")
                printf '  %s  %q %q' "$id" "${realtime_cmd[0]}" "$wav"
                printf ' %q' "${extra[@]}"
                printf '\n'
            fi
            continue
        fi
        work=$(mktemp -d)
        stdout_file=$work/stdout
        stderr_file=$work/stderr
        printf '  %s  %s ... ' "$id" "$(basename "$wav")"
        if ! text=$(run_take "$config" "$id" "$stdout_file" "$stderr_file"); then
            printf 'failed\n'
            tail -n 15 "$stderr_file" >&2 || true
            rm -rf "$work"
            die "transcription failed; fix the cause and re-run (finished takes are skipped)"
        fi
        append_row "$hyp" "$id" "$text"
        printf 'ok (%d chars)\n' "${#text}"
        rm -rf "$work"
        if [[ $sleep_s != 0 && $index -lt ${#ids[@]} ]]; then
            sleep "$sleep_s"
        fi
    done
done

if [[ $dry_run -eq 1 ]]; then
    printf '\nDry run only: nothing was sent. Remove --dry-run to run it.\n'
    exit 0
fi

printf '\n==> WER\n'
# Scoring a subset needs a subset reference file; wer.py rejects hypotheses
# without a reference and references without a hypothesis.
scoring_refs=$refs
if [[ ${#selected_ids[@]} -gt 0 && -f $refs ]]; then
    scoring_refs=$out/refs-selected.jsonl
    "$python" - "$refs" "$scoring_refs" "${ids[@]}" <<'PY'
import json
import sys

source, target, *wanted = sys.argv[1:]
keep = set(wanted)
rows = []
for line in open(source, encoding="utf-8"):
    if not line.strip():
        continue
    row = json.loads(line)
    if str(row["id"]) in keep:
        rows.append(row)
open(target, "w", encoding="utf-8").write(
    "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows)
)
PY
fi
for config in "${selected_configs[@]}"; do
    hyp=$(hypothesis_file "$config")
    finalize_rows "$hyp"
    report="$out/wer-$config.txt"
    if [[ ! -s $hyp ]]; then
        warn "$config: no hypotheses, no WER"
        continue
    fi
    if ! "$python" "$root/tools/spikes/wer.py" "$scoring_refs" "$hyp" >"$report"; then
        warn "$config: wer.py failed; see $report"
        failures=$((failures + 1))
        continue
    fi
    printf '\n--- %s\n' "$config"
    grep 'aggregate' "$report" || true
    printf '    full table: %s\n' "$report"
done

if [[ $failures -gt 0 ]]; then
    exit 1
fi
printf '\nDone. Put the two aggregate lines per run into docs/spikes/realtime-vs-batch.md.\n'
