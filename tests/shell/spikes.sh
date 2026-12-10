#!/usr/bin/env bash
# Checks for the T01/T03 spike tooling. Everything here runs without a
# microphone, an API key or the network: the corpus is synthesised, the
# transcription commands are fakes, and preflight gets a fake PATH.
#
# The fake run is the important one: it proves that run_t01.sh assembles one
# hypothesis per take per configuration, drops duplicated committed segments,
# resumes without paying twice, and scores to 0% when the fake transcript is
# the reference.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
python=${PYTHON:-python3}
command -v "$python" >/dev/null || {
    printf 'FAIL: python3 is required for the spike tests\n' >&2
    exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

pass() {
    printf 'ok - %s\n' "$*"
}

assert_contains() {
    local needle=$1 haystack=$2 label=$3
    grep -qF -- "$needle" <<<"$haystack" || fail "$label: [$needle] not in output"
}

# --- syntax and self-tests --------------------------------------------------
if ! "$python" - "$root/tools/spikes/record_corpus.py" "$root/tools/spikes/wer.py" <<'PY'
import ast
import sys

for path in sys.argv[1:]:
    ast.parse(open(path, encoding="utf-8").read(), path)
PY
then
    fail "a spike script does not parse"
fi
pass "the Python spike scripts parse"

self_test=$("$python" "$root/tools/spikes/wer.py" --self-test)
assert_contains "ok" "$self_test" "wer.py --self-test"
pass "wer.py --self-test passes"

node_ok=0
if command -v node >/dev/null; then
    if node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
        node_ok=1
    else
        printf 'skip - node is older than 22, so the Node checks did not run\n'
    fi
fi

if [[ $node_ok -eq 1 ]]; then
    node --check "$root/tools/spikes/realtime_wav.mjs" || fail "realtime_wav.mjs does not parse"
    node --check "$root/tools/spikes/feel_test.mjs" || fail "feel_test.mjs does not parse"
    pass "the Node spike scripts parse"
fi

# --- a synthetic, complete corpus ------------------------------------------
corpus="$work/corpus"
out="$work/out"
mkdir -p "$corpus" "$out"
sheet="$root/tools/spikes/tr-utterances.tsv"

"$python" - "$sheet" "$corpus" "$out/refs.jsonl" <<'PY'
import array
import json
import math
import sys
import wave
from pathlib import Path

sheet, corpus, refs_path = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
samples = array.array(
    "h", (int(8000 * math.sin(2 * math.pi * 220 * i / 16000)) for i in range(16000 * 10 + 8000))
)
pcm = samples.tobytes()
refs = []
for line in sheet.read_text(encoding="utf-8").splitlines():
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    ident, _topic, text = line.split("\t")
    with wave.open(str(corpus / f"{ident}.wav"), "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(16000)
        handle.writeframes(pcm)
    refs.append({"id": ident, "text": text})
refs_path.write_text(
    "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in refs), encoding="utf-8"
)
PY

cp -a "$corpus" "$work/pristine"

check_corpus() {
    "$python" "$root/tools/spikes/record_corpus.py" \
        --check --sheet "$sheet" --dir "$corpus" --refs "$out/refs.jsonl"
}

if ! output=$(check_corpus 2>&1); then
    fail "the synthetic corpus should pass --check: $output"
fi
assert_contains "20/20 takes ready" "$output" "--check summary"
pass "record_corpus.py --check accepts a complete corpus"

# --- --check rejects every way a take can be wrong --------------------------
restore_corpus() {
    rm -rf "$corpus"
    cp -a "$work/pristine" "$corpus"
}

rm "$corpus/04.wav"
if output=$(check_corpus 2>&1); then fail "missing audio must fail --check"; fi
assert_contains "missing audio" "$output" "missing audio"
pass "--check rejects a missing take"
restore_corpus

"$python" - "$corpus/02.wav" <<'PY'
import array
import sys
import wave

samples = array.array("h", (0 for _ in range(8000 * 10)))
with wave.open(sys.argv[1], "wb") as handle:
    handle.setnchannels(1)
    handle.setsampwidth(2)
    handle.setframerate(8000)
    handle.writeframes(samples.tobytes())
PY
if output=$(check_corpus 2>&1); then fail "an 8 kHz take must fail --check"; fi
assert_contains "expected 16000" "$output" "sample rate"
pass "--check rejects the wrong sample rate"
restore_corpus

"$python" - "$corpus/03.wav" <<'PY'
import sys
import wave

with wave.open(sys.argv[1], "wb") as handle:
    handle.setnchannels(1)
    handle.setsampwidth(2)
    handle.setframerate(16000)
    handle.writeframes(b"\x00" * (16000 * 2 * 10 + 16000 * 2))
PY
if output=$(check_corpus 2>&1); then fail "a silent take must fail --check"; fi
assert_contains "silent" "$output" "silent take"
pass "--check rejects a silent take"
restore_corpus

"$python" - "$corpus/05.wav" <<'PY'
import array
import sys
import wave

samples = array.array("h", (4000 for _ in range(16000 * 5)))
with wave.open(sys.argv[1], "wb") as handle:
    handle.setnchannels(1)
    handle.setsampwidth(2)
    handle.setframerate(16000)
    handle.writeframes(samples.tobytes())
PY
if output=$(check_corpus 2>&1); then fail "a 5 s take must fail --check"; fi
assert_contains "at least 10 s" "$output" "short take"
pass "--check rejects a short take"
restore_corpus

# --- the recorder writes a valid take and its reference ---------------------
"$python" - "$work/fixture.raw" "$work/silent.raw" "$work/short.raw" <<'PY'
import array
import sys

fixture, silent, short = sys.argv[1:4]
open(fixture, "wb").write(array.array("h", (6000 for _ in range(16000 * 10 + 8000))).tobytes())
open(silent, "wb").write(b"\x00" * (16000 * 2 * 10 + 8000))
open(short, "wb").write(array.array("h", (6000 for _ in range(16000 * 5))).tobytes())
PY

rec="$work/rec"
if ! output=$("$python" "$root/tools/spikes/record_corpus.py" --id 01 --yes \
    --sheet "$sheet" --dir "$rec/corpus" --refs "$rec/refs.jsonl" \
    --record-cmd "cat $work/fixture.raw" 2>&1); then
    fail "the fake take should be recorded: $output"
fi
[[ -f "$rec/corpus/01.wav" ]] || fail "the recorder did not write 01.wav"
[[ -f "$rec/refs.jsonl" ]] || fail "the recorder did not write refs.jsonl"
"$python" - "$rec/corpus/01.wav" "$rec/refs.jsonl" "$sheet" <<'PY' || fail "the fake take is malformed"
import json
import sys
import wave

path, refs_path, sheet = sys.argv[1:]
with wave.open(path) as handle:
    assert handle.getnchannels() == 1
    assert handle.getframerate() == 16000
    assert handle.getsampwidth() == 2
    assert abs(handle.getnframes() / 16000 - 10.5) < 0.1
row = json.loads(open(refs_path, encoding="utf-8").read().strip())
assert row["id"] == "01"
expected = [
    line.rstrip("\n").split("\t")[2]
    for line in open(sheet, encoding="utf-8")
    if line.startswith("01\t")
]
assert row["text"] == expected[0], (row["text"][:30], expected[0][:30])
PY
[[ $(stat -c '%a' "$rec/corpus/01.wav") == 600 ]] || fail "01.wav should be mode 0600"
[[ $(stat -c '%a' "$rec/refs.jsonl") == 600 ]] || fail "refs.jsonl should be mode 0600"
pass "the recorder writes 16 kHz mono s16le WAV and a mode-0600 reference"

output=$("$python" "$root/tools/spikes/record_corpus.py" --id 01 --yes \
    --sheet "$sheet" --dir "$rec/corpus" --refs "$rec/refs.jsonl" \
    --record-cmd "cat $work/fixture.raw" 2>&1)
assert_contains "already recorded" "$output" "recorder skip"
pass "the recorder refuses to overwrite a take without --force"

if output=$("$python" "$root/tools/spikes/record_corpus.py" --id 02 --yes \
    --sheet "$sheet" --dir "$rec/corpus" --refs "$rec/refs.jsonl" \
    --record-cmd "cat $work/silent.raw" 2>&1); then
    fail "a silent take must be rejected"
fi
assert_contains "silent" "$output" "recorder silence check"
[[ ! -f "$rec/corpus/02.wav" ]] || fail "a rejected take must not be saved"
pass "the recorder rejects a silent take"

if output=$("$python" "$root/tools/spikes/record_corpus.py" --id 03 --yes \
    --sheet "$sheet" --dir "$rec/corpus" --refs "$rec/refs.jsonl" \
    --record-cmd "cat $work/short.raw" 2>&1); then
    fail "a 5 s take must be rejected"
fi
assert_contains "at least 10 s" "$output" "recorder duration check"
pass "the recorder rejects a short take"

# --- run_t01.sh: dry run, fake run, resume, failure -------------------------
cat >"$work/fake_transcript.sh" <<'SCRIPT'
#!/bin/bash
# Prints the reference sentence, so the fake run must score 0% WER.
set -euo pipefail
python3 - "$SHEET" "$(basename "$1" .wav)" <<'PY'
import sys
from pathlib import Path

sheet, ident = sys.argv[1:3]
for line in Path(sheet).read_text(encoding="utf-8").splitlines():
    if line.strip() and not line.lstrip().startswith("#"):
        row_id, _topic, text = line.split("\t")
        if row_id == ident:
            print(text)
            break
PY
SCRIPT

cat >"$work/fake_realtime.sh" <<'SCRIPT'
#!/bin/bash
# The same text twice as committed, like a server that repeats a segment, plus
# a final event: run_t01.sh must keep one copy and ignore the fallback.
set -euo pipefail
text=$(SHEET="$SHEET" bash "$(dirname "$0")/fake_transcript.sh" "$1")
echo "partial 1ms hello"
echo "committed 10ms $text"
echo "committed 20ms $text"
echo "final 30ms $text"
echo "closed 40ms last=x"
SCRIPT

cat >"$work/fail.sh" <<'SCRIPT'
#!/bin/bash
printf 'boom: no key\n' >&2
exit 1
SCRIPT
chmod +x "$work/fake_transcript.sh" "$work/fake_realtime.sh" "$work/fail.sh"

run_t01="$root/tools/spikes/run_t01.sh"
export SHEET="$sheet"

output=$(SCRIBE_CORPUS="$corpus" SCRIBE_OUT="$out" "$run_t01" --dry-run 2>&1) ||
    fail "the dry run over a complete corpus should succeed"
for config in batch realtime-v3-vad realtime-v2-vad realtime-v3-turn; do
    assert_contains "==> $config" "$output" "dry-run plan"
done
[[ $(grep -c -- '--model' <<<"$output") -eq 60 ]] ||
    fail "the dry run should list 20 takes running through 3 realtime legs"
pass "run_t01.sh --dry-run lists all four configurations"

if ! output=$(SCRIBE_CORPUS="$corpus" SCRIBE_OUT="$out" \
    SCRIBE_BATCH_CMD="bash $work/fake_transcript.sh" \
    SCRIBE_REALTIME_CMD="bash $work/fake_realtime.sh" \
    "$run_t01" --sleep 0 2>&1); then
    fail "the fake run should succeed: $output"
fi

"$python" - "$out" <<'PY' || fail "the fake run produced the wrong hypotheses"
import json
import sys
from pathlib import Path

out = Path(sys.argv[1])
refs = {
    json.loads(line)["id"]: json.loads(line)["text"]
    for line in (out / "refs.jsonl").read_text(encoding="utf-8").splitlines()
    if line.strip()
}
for config in ("batch", "realtime-v3-vad", "realtime-v2-vad", "realtime-v3-turn"):
    rows = [
        json.loads(line)
        for line in (out / f"hyps-{config}.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    assert len(rows) == 20, (config, len(rows))
    for row in rows:
        assert row["text"] == refs[row["id"]], (config, row["id"], row["text"][:40])
    report = (out / f"wer-{config}.txt").read_text(encoding="utf-8")
    assert "normalized aggregate: 0/" in report, (config, report[-200:])
PY
pass "a fake run writes one hypothesis per take and scores 0% WER"

if ! output=$(SCRIBE_CORPUS="$corpus" SCRIBE_OUT="$out" \
    SCRIBE_BATCH_CMD="bash $work/fake_transcript.sh" \
    SCRIBE_REALTIME_CMD="bash $work/fake_realtime.sh" \
    "$run_t01" --sleep 0 2>&1); then
    fail "the resumed run should succeed: $output"
fi
[[ $(grep -c 'already scored' <<<"$output") -eq 80 ]] ||
    fail "a resumed run should skip all 4 x 20 finished takes"
[[ $(wc -l <"$out/hyps-batch.jsonl") -eq 20 ]] ||
    fail "a resumed run must not add duplicate rows"
pass "a resumed run skips every finished take"

if output=$(SCRIBE_CORPUS="$corpus" SCRIBE_OUT="$out" \
    SCRIBE_BATCH_CMD="bash $work/fail.sh" "$run_t01" --only batch --force --sleep 0 2>&1); then
    fail "a failing transcription command must stop the run"
fi
assert_contains "transcription failed" "$output" "failure message"
assert_contains "boom: no key" "$output" "child stderr"
pass "run_t01.sh stops loudly when a transcription fails"

# --- feel_test.mjs --preflight --------------------------------------------
if [[ $node_ok -eq 1 ]]; then
    fake_bin="$work/fakebin"
    mkdir -p "$fake_bin"
    printf '#!/bin/bash\nexit 0\n' >"$fake_bin/pw-record"
    printf '#!/bin/bash\nprintf "fake_source\\n"\n' >"$fake_bin/pactl"
    printf '#!/bin/bash\nexit 0\n' >"$fake_bin/omarchy"
    cat >"$fake_bin/busctl" <<'SCRIPT'
#!/bin/bash
for arg in "$@"; do
    if [[ $arg == /scribe ]]; then
        echo "METHOD CommitString s s"
        exit 0
    fi
done
exit 1
SCRIPT
    chmod +x "$fake_bin"/*
    bad_bin="$work/badbin"
    mkdir -p "$bad_bin"
    printf '#!/bin/bash\nexit 1\n' >"$bad_bin/busctl"
    chmod +x "$bad_bin/busctl"

    if ! output=$(PATH="$fake_bin:$PATH" ELEVENLABS_API_KEY=dummy \
        XDG_CONFIG_HOME="$work/no-config" \
        node "$root/tools/spikes/feel_test.mjs" --preflight 2>&1); then
        fail "preflight should pass on a fake, complete setup: $output"
    fi
    assert_contains "All required checks passed" "$output" "preflight summary"
    pass "feel_test.mjs --preflight accepts a complete setup"

    if output=$(PATH="$fake_bin:$PATH" ELEVENLABS_API_KEY= \
        XDG_CONFIG_HOME="$work/no-config" \
        node "$root/tools/spikes/feel_test.mjs" --preflight 2>&1); then
        fail "preflight must fail without a key"
    fi
    assert_contains "FAIL  ElevenLabs key" "$output" "preflight key check"
    pass "feel_test.mjs --preflight fails without a key"

    if output=$(PATH="$bad_bin:$fake_bin:$PATH" ELEVENLABS_API_KEY=dummy \
        XDG_CONFIG_HOME="$work/no-config" \
        node "$root/tools/spikes/feel_test.mjs" --preflight 2>&1); then
        fail "preflight must fail when the /scribe addon is not reachable"
    fi
    assert_contains "FAIL  fcitx5 /scribe addon" "$output" "preflight addon check"
    pass "feel_test.mjs --preflight fails without the fcitx5 addon"
fi

printf 'all spike tests passed\n'
