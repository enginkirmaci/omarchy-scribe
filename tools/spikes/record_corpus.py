#!/usr/bin/env python3
"""Record and check the T01 Turkish WER corpus.

The corpus is 20 read utterances (10-25 s each) in 16 kHz mono s16le WAV,
plus one reference transcript per utterance. Both are personal data: the audio
and the references live under gitignored paths and are created mode 0600.

Typical session:

    tools/spikes/record_corpus.py --list     # what to read, in order
    tools/spikes/record_corpus.py            # record whatever is missing
    tools/spikes/record_corpus.py --check    # formats, durations and refs

Each take prints the sentence, records from the default PipeWire source until
Ctrl-C (or the 25 s cap) and writes corpus/<id>.wav and out/refs.jsonl. The
reference is the sentence from the sheet, written at record time, so the score
cannot be fitted to model output. `--free` records improvised speech and asks
for the reference afterwards; `--set-ref` fixes a reference without redoing
the take.

`--check` is the gate the runner uses: it fails on a missing take, a wrong
format, a duration outside 10-25 s, a silent take, or a reference that is
missing, empty or not on the sheet.

Only the Python standard library is used. The recording command can be
overridden with `--record-cmd` (raw s16le mono 16 kHz on stdout), which is how
the tests exercise the whole path without a microphone.
"""

from __future__ import annotations

import argparse
import array
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import textwrap
import wave
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_SHEET = HERE / "tr-utterances.tsv"
DEFAULT_CORPUS = HERE / "corpus"
DEFAULT_REFS = HERE / "out" / "refs.jsonl"

RATE = 16000
CHANNELS = 1
SAMPLE_WIDTH = 2
BYTES_PER_SECOND = RATE * CHANNELS * SAMPLE_WIDTH
MIN_SECONDS = 10.0
MAX_SECONDS = 25.0
# About -54 dBFS: below this a take is almost certainly a muted microphone.
SILENCE_PEAK = 64
EXPECTED_TAKES = 20
ID_PATTERN = re.compile(r"^\d{2}$")


class CaptureError(Exception):
    """A take that should be retried instead of saved."""


@dataclass(frozen=True)
class Utterance:
    id: str
    topic: str
    text: str


def load_sheet(path: Path) -> list[Utterance]:
    try:
        content = path.read_text(encoding="utf-8")
    except OSError as error:
        raise SystemExit(f"cannot read the sheet {path}: {error}") from error

    rows: list[Utterance] = []
    seen: set[str] = set()
    for number, line in enumerate(content.splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != 3:
            raise SystemExit(f"{path}:{number}: expected id<TAB>topic<TAB>text")
        ident, topic, text = (field.strip() for field in fields)
        if not ID_PATTERN.match(ident):
            raise SystemExit(f"{path}:{number}: id {ident!r} must be two digits")
        if ident in seen:
            raise SystemExit(f"{path}:{number}: duplicate id {ident}")
        if not text:
            raise SystemExit(f"{path}:{number}: empty text")
        seen.add(ident)
        rows.append(Utterance(ident, topic, text))
    if not rows:
        raise SystemExit(f"{path}: no utterances")
    if len(rows) != EXPECTED_TAKES:
        print(
            f"warning: the sheet has {len(rows)} utterances, the plan expects "
            f"{EXPECTED_TAKES}",
            file=sys.stderr,
        )
    return rows


def load_refs(path: Path) -> dict[str, str]:
    refs: dict[str, str] = {}
    if not path.exists():
        return refs
    try:
        content = path.read_text(encoding="utf-8")
    except OSError as error:
        raise SystemExit(f"cannot read {path}: {error}") from error
    for number, line in enumerate(content.splitlines(), start=1):
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError as error:
            raise SystemExit(f"{path}:{number}: invalid JSON: {error}") from error
        if not isinstance(row, dict) or "id" not in row or "text" not in row:
            raise SystemExit(f"{path}:{number}: expected an object with id and text")
        ident = str(row["id"])
        text = row["text"]
        if not isinstance(text, str):
            raise SystemExit(f"{path}:{number}: text must be a string")
        if ident in refs:
            raise SystemExit(f"{path}:{number}: duplicate id {ident!r}")
        refs[ident] = text
    return refs


def write_refs(path: Path, refs: dict[str, str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = "".join(
        json.dumps({"id": ident, "text": refs[ident]}, ensure_ascii=False) + "\n"
        for ident in sorted(refs)
    )
    temporary = path.with_name(path.name + ".part")
    temporary.write_text(payload, encoding="utf-8")
    os.chmod(temporary, 0o600)
    temporary.replace(path)


def wav_info(path: Path) -> dict[str, float | int]:
    with wave.open(str(path), "rb") as handle:
        return {
            "channels": handle.getnchannels(),
            "rate": handle.getframerate(),
            "width": handle.getsampwidth(),
            "frames": handle.getnframes(),
            "compression": handle.getcomptype(),
        }


def wav_duration(info: dict[str, float | int]) -> float:
    rate = int(info["rate"])
    return int(info["frames"]) / rate if rate else 0.0


def peak_amplitude(pcm: bytes) -> int:
    samples = array.array("h")
    samples.frombytes(pcm[: len(pcm) - (len(pcm) % SAMPLE_WIDTH)])
    if sys.byteorder == "big":
        samples.byteswap()
    return max((abs(value) for value in samples), default=0)


def format_problem(info: dict[str, float | int]) -> str | None:
    if info["compression"] != "NONE":
        return f"compressed WAV ({info['compression']})"
    if int(info["channels"]) != CHANNELS:
        return f"{info['channels']} channels, expected mono"
    if int(info["rate"]) != RATE:
        return f"{info['rate']} Hz, expected {RATE}"
    if int(info["width"]) != SAMPLE_WIDTH:
        return f"{int(info['width']) * 8} bits per sample, expected 16"
    return None


def duration_problem(seconds: float) -> str | None:
    if seconds < MIN_SECONDS - 0.05:
        return f"only {seconds:.1f} s, the corpus needs at least {MIN_SECONDS:.0f} s"
    if seconds > MAX_SECONDS + 0.05:
        return f"{seconds:.1f} s, the corpus allows at most {MAX_SECONDS:.0f} s"
    return None


def describe_info(info: dict[str, float | int]) -> str:
    return f"{int(info['rate']) // 1000}k mono s{int(info['width']) * 8}"


def selected_utterances(
    utterances: list[Utterance], refs: dict[str, str], corpus: Path, args: argparse.Namespace
) -> list[Utterance]:
    by_id = {utterance.id: utterance for utterance in utterances}
    if args.id:
        wanted = [part.strip() for part in args.id.split(",") if part.strip()]
        unknown = [ident for ident in wanted if ident not in by_id]
        if unknown:
            raise SystemExit("unknown id(s): " + ", ".join(unknown))
        return [by_id[ident] for ident in wanted]
    if args.all:
        return list(utterances)
    return [
        utterance
        for utterance in utterances
        if not (corpus / f"{utterance.id}.wav").exists()
        or not refs.get(utterance.id, "").strip()
    ]


def check(args: argparse.Namespace) -> int:
    utterances = load_sheet(args.sheet)
    refs = load_refs(args.refs)
    by_id = {utterance.id: utterance for utterance in utterances}

    rows: list[dict[str, object]] = []
    problems: list[str] = []
    for utterance in utterances:
        path = args.dir / f"{utterance.id}.wav"
        row: dict[str, object] = {
            "id": utterance.id,
            "topic": utterance.topic,
            "ref_words": len(utterance.text.split()),
            "audio": False,
            "duration": None,
            "silent": None,
            "problems": [],
        }
        row_problems: list[str] = []
        if not path.exists():
            row_problems.append("missing audio")
        else:
            try:
                info = wav_info(path)
            except (wave.Error, EOFError, OSError) as error:
                row_problems.append(f"unreadable WAV: {error}")
            else:
                row["audio"] = True
                row["duration"] = round(wav_duration(info), 2)
                row["format"] = describe_info(info)
                problem = format_problem(info)
                if problem:
                    row_problems.append(problem)
                problem = duration_problem(wav_duration(info))
                if problem:
                    row_problems.append(problem)
                if not problem:
                    try:
                        with wave.open(str(path), "rb") as handle:
                            peak = peak_amplitude(handle.readframes(int(info["frames"])))
                    except (wave.Error, EOFError, OSError) as error:
                        row_problems.append(f"unreadable audio: {error}")
                    else:
                        row["silent"] = peak < SILENCE_PEAK
                        if row["silent"]:
                            row_problems.append(
                                "silent: is the microphone muted or the wrong source selected?"
                            )

        reference = refs.get(utterance.id, "")
        if not reference.strip():
            row_problems.append("missing reference")
        row["ref_words_recorded"] = len(reference.split())

        row["problems"] = row_problems
        problems.extend(f"{utterance.id}: {problem}" for problem in row_problems)
        rows.append(row)

    extra_audio = (
        sorted(path.stem for path in args.dir.glob("*.wav") if path.stem not in by_id)
        if args.dir.is_dir()
        else []
    )
    extra_refs = sorted(set(refs) - set(by_id))
    if extra_audio:
        problems.append("audio without a sheet row: " + ", ".join(extra_audio))
    if extra_refs:
        problems.append("references without a sheet row: " + ", ".join(extra_refs))

    if args.json:
        print(
            json.dumps(
                {
                    "sheet": str(args.sheet),
                    "corpus": str(args.dir),
                    "refs": str(args.refs),
                    "complete": not problems,
                    "rows": rows,
                    "problems": problems,
                },
                ensure_ascii=False,
                indent=2,
            )
        )
    else:
        print(f"{'id':<4} {'take':<12} {'dur':>6} {'ref':>4}  {'topic':<14} status")
        print("-" * 72)
        for row in rows:
            status = "ok" if not row["problems"] else "; ".join(row["problems"])  # type: ignore[arg-type]
            take = str(row.get("format", "")) if row["audio"] else "missing"
            duration = f"{float(row['duration']):.1f}s" if row["duration"] else "—"
            print(
                f"{row['id']:<4} {take:<12} {duration:>6} "
                f"{int(row['ref_words_recorded']):>4}  {row['topic']:<14} {status}"
            )
        print("-" * 72)
        recorded = sum(1 for row in rows if row["audio"] and not row["problems"])
        print(
            f"corpus: {recorded}/{len(rows)} takes ready, "
            f"{sum(1 for row in rows if row['ref_words_recorded'])}/{len(rows)} references"
        )
        if problems:
            print(f"{len(problems)} problem(s); fix them before running the models")
        else:
            print("ready: tools/spikes/run_t01.sh --dry-run")
    return 0 if not problems else 1


def show_sheet(args: argparse.Namespace) -> int:
    utterances = load_sheet(args.sheet)
    refs = load_refs(args.refs)
    for utterance in utterances:
        path = args.dir / f"{utterance.id}.wav"
        state = "recorded"
        if not path.exists():
            state = "missing"
        elif not refs.get(utterance.id, "").strip():
            state = "recorded, no reference"
        words = len(utterance.text.split())
        print(f"{utterance.id}  {words:>3}w  ~{words / 2.5:4.1f}s  {utterance.topic:<14} {state}")
        print(textwrap.fill(utterance.text, width=78, initial_indent="      ", subsequent_indent="      "))
    return 0


def ask(prompt: str) -> str:
    try:
        return input(prompt)
    except EOFError as error:
        raise SystemExit(
            "stdin is closed: run in a terminal, or pass --yes (and --text for --free)"
        ) from error


def capture(args: argparse.Namespace) -> bytes:
    if args.record_cmd:
        command = shlex.split(args.record_cmd)
    else:
        command = [
            "pw-record",
            "--rate",
            str(RATE),
            "--channels",
            str(CHANNELS),
            "--raw",
            "--format",
            "s16",
            "--latency",
            "20ms",
            "-",
        ]
    seconds = min(args.seconds, MAX_SECONDS)
    max_bytes = int(seconds * BYTES_PER_SECOND) // 2 * 2
    stderr_file = tempfile.TemporaryFile()
    try:
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=stderr_file)
    except OSError as error:
        raise SystemExit(f"cannot run {command[0]}: {error}") from error

    chunks: list[bytes] = []
    total = 0
    last_shown = 0.0
    print("  recording; speak now, press Ctrl-C when you finish")
    try:
        while total < max_bytes:
            assert process.stdout is not None
            chunk = process.stdout.read(min(6400, max_bytes - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
            elapsed = total / BYTES_PER_SECOND
            if elapsed - last_shown >= 0.2:
                last_shown = elapsed
                print(f"\r  ● {elapsed:4.1f} s", end="", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        print("\r" + " " * 24 + "\r", end="", flush=True)
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()

    stderr = b""
    try:
        stderr_file.seek(0)
        stderr = stderr_file.read() or b""
    except OSError:
        pass
    finally:
        stderr_file.close()
    pcm = b"".join(chunks)
    if not pcm:
        detail = stderr.decode("utf-8", "replace").strip()
        raise SystemExit(
            "no audio captured"
            + (f": {detail}" if detail else "; is PipeWire running and the microphone available?")
        )
    return pcm


def validate(pcm: bytes, args: argparse.Namespace) -> float:
    duration = len(pcm) / BYTES_PER_SECOND
    problem = duration_problem(duration)
    if problem:
        raise CaptureError(problem)
    peak = peak_amplitude(pcm)
    if peak < SILENCE_PEAK and not args.allow_silent:
        raise CaptureError(
            "the take is silent; check the input source (wpctl status, pavucontrol) "
            "or pass --allow-silent"
        )
    return duration


def save_wav(path: Path, pcm: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".part")
    with wave.open(str(temporary), "wb") as handle:
        handle.setnchannels(CHANNELS)
        handle.setsampwidth(SAMPLE_WIDTH)
        handle.setframerate(RATE)
        handle.writeframes(pcm)
    os.chmod(temporary, 0o600)
    temporary.replace(path)


def reference_text(args: argparse.Namespace, utterance: Utterance) -> str:
    if args.text is not None:
        text = args.text
    elif args.free:
        if args.yes:
            raise SystemExit("--free needs a reference: pass --text or run interactively")
        print("  Type what you actually said, then a blank line:")
        lines: list[str] = []
        while True:
            line = ask("  > ")
            if not line.strip():
                break
            lines.append(line.strip())
        text = " ".join(lines)
    else:
        text = utterance.text
    text = " ".join(text.split())
    if not text:
        raise SystemExit("the reference is empty")
    return text


def record(args: argparse.Namespace) -> int:
    utterances = load_sheet(args.sheet)
    refs = load_refs(args.refs)
    chosen = selected_utterances(utterances, refs, args.dir, args)
    if not chosen:
        print("nothing to record: every take has audio and a reference")
        return 0
    if args.text is not None and len(chosen) != 1:
        raise SystemExit("--text applies to exactly one take; combine it with --id")
    if not args.yes and not sys.stdin.isatty():
        raise SystemExit("not a terminal: run interactively, or pass --yes")

    recorded = 0
    skipped = 0
    for utterance in chosen:
        path = args.dir / f"{utterance.id}.wav"
        if path.exists() and not args.force and not args.all:
            print(f"{utterance.id}: already recorded; pass --force to redo it")
            skipped += 1
            continue
        if path.exists() and not args.force:
            print(f"{utterance.id}: re-recording an existing take")
        print(f"\n{utterance.id}  {utterance.topic}")
        print(textwrap.fill(utterance.text, width=78, initial_indent="  ", subsequent_indent="  "))
        if not args.yes:
            answer = ask("\n  Enter to record, s to skip, q to quit: ").strip().lower()
            if answer == "q":
                break
            if answer == "s":
                skipped += 1
                continue

        while True:
            try:
                pcm = capture(args)
                duration = validate(pcm, args)
            except CaptureError as error:
                print(f"  rejected: {error}")
                if args.yes:
                    return 1
                again = ask("  Enter to retry, s to skip: ").strip().lower()
                if again in {"s", "q"}:
                    skipped += 1
                    break
                continue
            text = reference_text(args, utterance)
            save_wav(path, pcm)
            refs[utterance.id] = text
            write_refs(args.refs, refs)
            print(f"  saved {path} ({duration:.1f} s) and its reference")
            recorded += 1
            break

    print(f"\nrecorded {recorded}, skipped {skipped}, references {len(refs)}")
    if recorded:
        print("check with: tools/spikes/record_corpus.py --check")
    return 0


def set_reference(args: argparse.Namespace) -> int:
    utterances = {utterance.id: utterance for utterance in load_sheet(args.sheet)}
    ident, text = args.set_ref
    if ident not in utterances:
        raise SystemExit(f"unknown id: {ident}")
    text = " ".join(text.split())
    if not text:
        raise SystemExit("the reference is empty")
    refs = load_refs(args.refs)
    refs[ident] = text
    write_refs(args.refs, refs)
    print(f"{ident}: reference updated")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--sheet", type=Path, default=DEFAULT_SHEET)
    parser.add_argument("--dir", type=Path, default=DEFAULT_CORPUS, help="WAV directory")
    parser.add_argument("--refs", type=Path, default=DEFAULT_REFS, help="reference JSONL")
    parser.add_argument("--id", help="one id or a comma-separated list, e.g. 03,07")
    parser.add_argument("--all", action="store_true", help="select every take")
    parser.add_argument("--force", action="store_true", help="overwrite an existing take")
    parser.add_argument("--free", action="store_true", help="improvise and type the reference")
    parser.add_argument("--text", help="reference for a single take, instead of the sheet text")
    parser.add_argument("--yes", action="store_true", help="no prompts; for scripts and tests")
    parser.add_argument("--allow-silent", action="store_true", help="accept a silent take")
    parser.add_argument(
        "--seconds", type=float, default=MAX_SECONDS, help="hard cap per take (max 25)"
    )
    parser.add_argument(
        "--record-cmd",
        help="command that writes raw s16le mono 16 kHz to stdout (default: pw-record)",
    )
    parser.add_argument(
        "--set-ref", nargs=2, metavar=("ID", "TEXT"), help="replace a reference, keep the audio"
    )
    parser.add_argument("--check", action="store_true", help="validate the corpus and references")
    parser.add_argument("--list", action="store_true", dest="list_sheet", help="print the sheet")
    parser.add_argument("--json", action="store_true", help="machine-readable --check output")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.seconds <= 0:
        parser.error("--seconds must be positive")
    if args.set_ref:
        return set_reference(args)
    if args.check and args.list_sheet:
        parser.error("--check and --list are mutually exclusive")
    if args.check:
        return check(args)
    if args.list_sheet:
        return show_sheet(args)
    try:
        return record(args)
    except KeyboardInterrupt:
        print("\ninterrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
