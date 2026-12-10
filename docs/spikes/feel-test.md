# Committed-chunk feel — T03 / Gate 3

Status: **protocol ready; prototype script and three sessions pending.**
No participant data is committed. Gate 3 is not decided.

## Question

Do 1–2 s committed chunks read as "text appears as I speak" or as "text
arrives in bursts"? The answer chooses the default commit strategy and VAD
threshold; it can also change the interaction before the product engine is
considered done.

## Prototype

`tools/spikes/feel_test.mjs` is still to be written. It must:

- capture with `pw-record --rate 16000 --channels 1 --raw --format s16
  --latency 20ms -` (long options only);
- stream to Realtime with `pcm_16000`, `language_code=tr` and the chosen
  commit strategy;
- type committed segments through the fcitx5 `/scribe` D-Bus addon (the T02c
  path); show the partial tail with `SetPreedit`, or OSD-only if preedit
  fails;
- drive `omarchy osd` for partials/state;
- never paste; never use `wtype`.

## Sessions

Three participants, counterbalanced configuration order, each dictating three
minutes of Turkish into a real editor. They do not need to be Omarchy users,
but they must be comfortable speaking Turkish and typing into the target app.

Configurations:

1. `vad`, 0.8 s threshold, `scribe_v3_live`.
2. `vad`, 1.2 s threshold.
3. `vad`, 1.5 s threshold.
4. `turn_prediction` on `scribe_v3_live`.

For each configuration record:

- liveness 1–5 ("did it feel like the words appeared as you spoke?");
- awkward breaks (count and examples);
- lost first words or duplicated text;
- preedit readability (if shown);
- OSD readability;
- anything that changes while Right Alt is physically held.

## Results

| Participant | Order | Liveness 0.8 | Liveness 1.2 | Liveness 1.5 | Liveness turn | Preferred |
|---|---|---|---:|---:|---:|---:|---|
| P1 | | | | | | |
| P2 | | | | | | |
| P3 | | | | | | |

Raw notes go below; no names, no transcripts, no audio.

## Gate 3

At least two of three participants rate liveness 4/5 or better and prefer the
live build over a single paste at the end; awkward breaks are occasional
rather than constant.

Decision: **pending.** Record the chosen threshold/strategy and the exact
command line that reproduces it. If the gate fails, say whether the
interaction changes (commit length, preedit, OSD) or the product stops.
