# Realtime vs batch on Turkish — T01 / Gate 1

Status: **method, corpus harness and tools ready; corpus and runs pending
(0/20 utterances).** No numbers below are filled in, and Gate 1 is not
decided. This file is the place for the measurements; do not put invented
values in it.

## Question

Is ElevenLabs Scribe Realtime materially worse than batch on Turkish? The
product is only worth building if the streaming model is close enough to the
batch baseline for everyday dictation.

## Corpus

- 20 utterances by the author, 10–25 s each, 16 kHz mono WAV, s16le.
- Everyday speech plus technical jargon (the words a dictation user would
  actually say), not read newspaper prose.
- Stored under `tools/spikes/corpus/`, which is gitignored. Never commit the
  audio or a full transcript.
- One reference transcript per utterance in `tools/spikes/out/refs.jsonl`:
  `{"id":"01","text":"..."}`. References are written before listening to model
  output, so the score is not fitted to the hypothesis.

The sentences live in `tools/spikes/tr-utterances.tsv` (id, topic, sentence).
`tools/spikes/record_corpus.py` shows one sentence at a time, records from the
default PipeWire source until Ctrl-C, and writes the take and its reference
together. It rejects a take shorter than 10 s or silent (a muted microphone),
stops at the 25 s cap, and `--check` re-verifies every format, duration and
reference. Because the reference is the sheet sentence, it is fixed before any
model output exists; `--free` is there for improvised speech, where the
reference has to be typed after the take.

## Tools

Record the corpus once:

```bash
tools/spikes/record_corpus.py --list     # read the sheet before starting
tools/spikes/record_corpus.py            # record whatever is missing
tools/spikes/record_corpus.py --check    # formats, durations, references
```

Then one resumable command runs every take through all four configurations and
writes the per-utterance and aggregate WER:

```bash
tools/spikes/run_t01.sh --dry-run        # the exact plan, sends nothing
tools/spikes/run_t01.sh
```

`run_t01.sh` keeps `out/hyps-<config>.jsonl` and `out/wer-<config>.txt`,
skips a take that already has a hypothesis, and never prints the key. The
individual calls it makes are below, for reproducing one row by hand.

The same realtime client is in the product: `scribe transcribe --file <wav>
--mode realtime --json` prints `{text, segments, model, duration_s}` for one
file. Its `text` can be written into an `out/hyps-*.jsonl` row, so the WER can
be re-measured with the Rust client as well as with the Node spike.

Batch, one file at a time (`scribe_v3`, `language_code=tr`,
`tag_audio_events=false`):

```bash
tools/spikes/batch_wav.sh tools/spikes/corpus/01.wav
```

Realtime, streamed at real-time pace with `pcm_16000`, `commit_strategy=vad`,
`vad_silence_threshold_secs=1.0`:

```bash
tools/spikes/realtime_wav.mjs tools/spikes/corpus/01.wav \
    --model scribe_v3_live --threshold 1.0 --strategy vad
```

Repeat at least once with `--model scribe_v2_realtime` and once with
`--strategy turn_prediction` to show the difference. The script prints
partial/committed/final events with millisecond timings; the hypothesis JSONL
uses the concatenated committed text, not the partials.

Score both legs:

```bash
python3 tools/spikes/wer.py tools/spikes/out/refs.jsonl tools/spikes/out/batch.jsonl
python3 tools/spikes/wer.py tools/spikes/out/refs.jsonl tools/spikes/out/realtime.jsonl
```

`wer.py` reports normalized and raw WER. Normalized applies Turkish casing
(İ/i, I/ı), drops apostrophes and punctuation and collapses whitespace; raw
keeps case and punctuation. Aggregates are weighted by reference words.

## Results

Fill one row per configuration. `WER` is the normalized aggregate; raw is in
the per-utterance table produced by the script.

| Run | Model | Strategy | Threshold | Utterances | WER | Raw WER |
|---|---|---|---|---:|---:|---:|
| Batch | `scribe_v3` | — | — | 0 | — | — |
| Realtime | `scribe_v3_live` | `vad` | 1.0 s | 0 | — | — |
| Realtime | `scribe_v2_realtime` | `vad` | 1.0 s | 0 | — | — |
| Realtime | `scribe_v3_live` | `turn_prediction` | — | 0 | — | — |

Per-utterance normalized/raw tables go below each run once the corpus exists.

## Failure modes to record

- dropped first/last words at a VAD boundary;
- a committed segment that differs from the final transcript;
- Turkish diacritics or proper nouns that batch gets and realtime does not;
- latency between speech and commit (the feel test owns the subjective side);
- HTTP/WS errors, rate limits and any model refusal.

## Gate 1

Proceed if aggregate realtime WER is within **2 percentage points absolute and
1.35× relative** of batch on the same corpus. Consider a hybrid at 2–5 points.
Stop and rethink the premise above +5 points or 1.5×.

Decision: **pending.** The human reviews the table and writes the outcome here,
with the date and the command lines used.
