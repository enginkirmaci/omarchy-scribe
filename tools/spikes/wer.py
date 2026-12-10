#!/usr/bin/env python3
"""Score Turkish dictation output against reference transcripts.

Reads two JSON-lines files. Each line is one utterance:

    {"id": "01", "text": "Bugün hava çok güzel."}

The report prints a per-utterance word error rate (WER) and two aggregates:

* normalized: Turkish casing (İ/i, I/ı), punctuation removed, whitespace
  collapsed, then word-level Levenshtein distance;
* raw: whitespace tokenization of the strings exactly as written, so casing
  and punctuation count as errors.

Aggregates are weighted by the number of reference words, which is the
standard corpus WER, not the mean of the sentence WERs.

Only the Python standard library is used. `--self-test` runs the checks used
while writing it.
"""

from __future__ import annotations

import argparse
import json
import sys
import unicodedata
from pathlib import Path


def turkish_lower(text: str) -> str:
    """Lowercase without breaking the Turkish dotted/dotless i."""
    return text.replace("İ", "i").replace("I", "ı").lower()


def normalize(text: str) -> list[str]:
    text = turkish_lower(text)
    kept = [
        "" if ch in "'’" else (" " if unicodedata.category(ch).startswith("P") else ch)
        for ch in text
    ]
    return "".join(kept).split()


def raw_tokens(text: str) -> list[str]:
    return text.split()


def edit_distance(reference: list[str], hypothesis: list[str]) -> int:
    """Word-level Levenshtein distance, two rows of memory."""
    if len(reference) < len(hypothesis):
        reference, hypothesis = hypothesis, reference
    previous = list(range(len(hypothesis) + 1))
    for i, ref_word in enumerate(reference, start=1):
        current = [i]
        for j, hyp_word in enumerate(hypothesis, start=1):
            current.append(
                min(
                    current[j - 1] + 1,
                    previous[j] + 1,
                    previous[j - 1] + (ref_word != hyp_word),
                )
            )
        previous = current
    return previous[-1]


def word_error_rate(reference: list[str], hypothesis: list[str]) -> float:
    if not reference:
        return 0.0 if not hypothesis else 1.0
    return edit_distance(reference, hypothesis) / len(reference)


def read_jsonl(path: Path) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    seen: set[str] = set()
    with path.open(encoding="utf-8") as handle:
        for number, line in enumerate(handle, start=1):
            line = line.strip()
            if not line:
                continue
            try:
                value = json.loads(line)
            except json.JSONDecodeError as error:
                raise SystemExit(f"{path}:{number}: invalid JSON: {error}") from error
            if not isinstance(value, dict):
                raise SystemExit(f"{path}:{number}: each line must be a JSON object")
            identifier = str(value.get("id", "")).strip()
            if not identifier:
                raise SystemExit(f"{path}:{number}: missing id")
            if identifier in seen:
                raise SystemExit(f"{path}:{number}: duplicate id {identifier!r}")
            seen.add(identifier)
            text = value.get("text", "")
            if not isinstance(text, str):
                raise SystemExit(f"{path}:{number}: text must be a string")
            rows.append({"id": identifier, "text": text})
    return rows


def score(
    references: list[dict[str, str]], hypotheses: list[dict[str, str]]
) -> list[dict[str, object]]:
    by_id = {row["id"]: row["text"] for row in hypotheses}
    reference_ids = {row["id"] for row in references}
    missing = sorted(reference_ids - set(by_id))
    extra = sorted(set(by_id) - reference_ids)
    if missing:
        raise SystemExit("missing hypotheses for: " + ", ".join(missing))
    if extra:
        raise SystemExit("hypotheses without a reference: " + ", ".join(extra))

    rows: list[dict[str, object]] = []
    for reference in references:
        reference_text = reference["text"]
        hypothesis_text = by_id[reference["id"]]
        ref_normalized = normalize(reference_text)
        hyp_normalized = normalize(hypothesis_text)
        ref_raw = raw_tokens(reference_text)
        hyp_raw = raw_tokens(hypothesis_text)
        rows.append(
            {
                "id": reference["id"],
                "reference": reference_text,
                "hypothesis": hypothesis_text,
                "ref_words": len(ref_normalized),
                "raw_ref_words": len(ref_raw),
                "normalized_errors": edit_distance(ref_normalized, hyp_normalized),
                "normalized_wer": word_error_rate(ref_normalized, hyp_normalized),
                "raw_errors": edit_distance(ref_raw, hyp_raw),
                "raw_wer": word_error_rate(ref_raw, hyp_raw),
            }
        )
    return rows


def aggregate(rows: list[dict[str, object]], prefix: str) -> dict[str, float | int]:
    key = "ref_words" if prefix == "normalized" else "raw_ref_words"
    words = sum(int(row[key]) for row in rows)
    errors = sum(int(row[f"{prefix}_errors"]) for row in rows)
    return {
        "words": words,
        "errors": errors,
        "wer": (errors / words) if words else 0.0,
    }


def render(rows: list[dict[str, object]], normalized: dict, raw: dict) -> str:
    lines = [
        f"{'id':<8} {'ref':>6} {'norm err':>9} {'norm WER':>9} {'raw err':>8} {'raw WER':>8}",
        "-" * 58,
    ]
    for row in rows:
        lines.append(
            f"{str(row['id']):<8} {int(row['ref_words']):>6} "
            f"{int(row['normalized_errors']):>9} {float(row['normalized_wer']):>8.1%} "
            f"{int(row['raw_errors']):>8} {float(row['raw_wer']):>8.1%}"
        )
    lines.extend(
        [
            "-" * 58,
            f"normalized aggregate: {normalized['errors']}/{normalized['words']} "
            f"= {normalized['wer']:.2%}",
            f"raw aggregate:        {raw['errors']}/{raw['words']} = {raw['wer']:.2%}",
        ]
    )
    return "\n".join(lines)


def self_test() -> None:
    assert normalize("İstanbul'da güzel bir gün.") == [
        "istanbulda",
        "güzel",
        "bir",
        "gün",
    ]
    assert normalize("IŞIK") == ["ışık"]
    assert raw_tokens("Bir  iki") == ["Bir", "iki"]
    assert edit_distance(["a", "b"], ["a", "c"]) == 1
    assert word_error_rate([], []) == 0.0
    assert word_error_rate([], ["x"]) == 1.0
    references = [{"id": "01", "text": "İstanbul'da güzel bir gün."}]
    hypotheses = [{"id": "01", "text": "istanbulda guzel bir gun"}]
    rows = score(references, hypotheses)
    assert rows[0]["normalized_errors"] == 2
    assert aggregate(rows, "normalized")["wer"] == 0.5
    assert aggregate(rows, "raw")["wer"] == 0.75
    print("wer self-test: ok")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("references", nargs="?", type=Path, help="reference JSONL")
    parser.add_argument("hypotheses", nargs="?", type=Path, help="hypothesis JSONL")
    parser.add_argument("--json", action="store_true", help="print the rows as JSON")
    parser.add_argument("--self-test", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    if args.self_test:
        self_test()
        return 0
    if args.references is None or args.hypotheses is None:
        parser.error("references and hypotheses are required")
    references = read_jsonl(args.references)
    hypotheses = read_jsonl(args.hypotheses)
    rows = score(references, hypotheses)
    normalized = aggregate(rows, "normalized")
    raw = aggregate(rows, "raw")
    if args.json:
        print(
            json.dumps(
                {"utterances": rows, "normalized": normalized, "raw": raw},
                ensure_ascii=False,
                indent=2,
            )
        )
    else:
        print(render(rows, normalized, raw))
    return 0


if __name__ == "__main__":
    sys.exit(main())
