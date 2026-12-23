"""
ai_captcha/ocr_cli.py
=====================
Command line for the local RapidOCR CAPTCHA tier.

The solver calls :mod:`ai_captcha.ocr_engine` in-process; this entry point
exists for the two callers that cannot: the Rust engine, which shells out to an
OCR command rather than linking a C++ OCR library, and an operator checking
whether the tier works on this machine.

    python -m ai_captcha.ocr_cli captcha.png
    python -m ai_captcha.ocr_cli captcha.png --json --previous K7XQ2,a9Bd4
    python -m ai_captcha.ocr_cli captcha.png --json --no-panel
    python -m ai_captcha.ocr_cli --describe

Exit codes: ``0`` an answer was printed, ``1`` no answer cleared the gate,
``2`` the invocation itself was wrong (missing file, bad flag).
"""

from __future__ import annotations

import argparse
import json
import sys
from typing import Dict, List, Optional, Sequence

from .ocr_engine import (
    DEFAULT_EARLY_EXIT_SCORE,
    DEFAULT_MIN_CONFIDENCE,
    DEFAULT_MODE,
    LocalOcrEngine,
    PanelOutcome,
    describe,
    normalize_captcha_text,
    shipped_panel,
    shipped_verify,
)


def _split_previous(values: Optional[Sequence[str]]) -> List[str]:
    """Accept ``--previous a,b`` and repeated ``--previous a --previous b``."""
    answers: List[str] = []
    for value in values or ():
        answers.extend(part.strip() for part in str(value).split(",") if part.strip())
    return answers


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python -m ai_captcha.ocr_cli",
        description="Read an image CAPTCHA with the local RapidOCR CPU engine.",
    )
    parser.add_argument("image", nargs="?", help="path to the CAPTCHA image")
    parser.add_argument(
        "--stdin",
        action="store_true",
        help="read the image bytes from stdin instead of a path (the Rust tier's contract)",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="print a JSON object instead of the bare answer",
    )
    parser.add_argument(
        "--previous",
        action="append",
        metavar="ANSWER",
        help="an answer the form already rejected (repeatable, comma separated)",
    )
    parser.add_argument(
        "--mode",
        choices=("line", "detect"),
        default=None,
        help=f"line (default, {DEFAULT_MODE}) or detect for segmented images",
    )
    parser.add_argument(
        "--min-confidence",
        type=float,
        default=None,
        help=f"confidence gate (default {DEFAULT_MIN_CONFIDENCE})",
    )
    parser.add_argument(
        "--early-exit-score",
        type=float,
        default=None,
        help=f"stop the variant ladder at this score (default {DEFAULT_EARLY_EXIT_SCORE})",
    )
    parser.add_argument(
        "--panel",
        action=argparse.BooleanOptionalAction,
        default=None,
        help="vote the full judge panel when the ladder hesitates (default on)",
    )
    parser.add_argument(
        "--vote-share",
        type=float,
        default=None,
        help="confidence share the leading text must exceed (default 0.65)",
    )
    parser.add_argument(
        "--min-panel-votes",
        type=int,
        default=None,
        help="judges that must back the answer (default 2)",
    )
    parser.add_argument(
        "--verify",
        action=argparse.BooleanOptionalAction,
        default=None,
        help="confirm the answer with a second, differently rendered panel (default on)",
    )
    parser.add_argument(
        "--describe",
        action="store_true",
        help="print the tier's configuration and availability, then exit",
    )
    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.describe:
        print(json.dumps(describe(), indent=2))
        return 0

    if not args.image and not args.stdin:
        parser.error("an image path is required unless --stdin or --describe is used")

    if args.stdin:
        image_bytes = sys.stdin.buffer.read()
        if not image_bytes:
            print("no image bytes on stdin", file=sys.stderr)
            return 2
    else:
        try:
            with open(args.image, "rb") as handle:
                image_bytes = handle.read()
        except OSError as exc:
            print(f"cannot read {args.image}: {exc}", file=sys.stderr)
            return 2

    engine = LocalOcrEngine(
        mode=args.mode,
        min_confidence=args.min_confidence,
        early_exit_score=args.early_exit_score,
        panel=args.panel if args.panel is not None else shipped_panel(),
        verify=args.verify if args.verify is not None else shipped_verify(),
        vote_share=args.vote_share,
        min_panel_votes=args.min_panel_votes,
    )
    # The command line is the operator's and the Rust tier's view of the same
    # decision the solver makes, candidates included, so a refusal can say what
    # the panel nearly answered instead of only that it declined. An older or
    # stand-in engine without `decide` still answers through `read`.
    decide = getattr(engine, "decide", None)
    if callable(decide):
        outcome = decide(image_bytes)
        reading = outcome.reading
    else:
        reading = engine.read(image_bytes)
        outcome = PanelOutcome(reading=reading)
    previous = _split_previous(args.previous)

    if reading is not None and previous:
        rejected = {normalize_captcha_text(answer).lower() for answer in previous}
        if reading.text.lower() in rejected:
            reading = None

    if reading is None:
        if args.json:
            document: Dict[str, object] = {
                "text": None,
                "reason": engine.build_error or "below gate",
            }
            if outcome.candidates:
                document["share"] = round(outcome.share, 3)
                document["candidates"] = [candidate.as_dict() for candidate in outcome.candidates]
            print(json.dumps(document))
        return 1

    if args.json:
        print(json.dumps(reading.as_dict()))
    else:
        print(reading.text)
    return 0


if __name__ == "__main__":  # pragma: no cover - entry point
    raise SystemExit(main())
