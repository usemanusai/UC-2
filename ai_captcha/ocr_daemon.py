"""
ai_captcha/ocr_daemon.py
========================
Persistent OCR process for the solver, so the model loads once per run.

The one-shot contract in :mod:`ai_captcha.ocr_cli` costs a process start and a
model load per image — 1-2.5 s with RapidOCR, against ~20 ms once the engine is
warm. A check run that meets three CAPTCHAs therefore spends most of its CAPTCHA
budget on interpreter startup. This module keeps one process alive and answers
many images over a framed stdin/stdout protocol:

    request  = 4-byte big-endian length N, then N bytes of image
    response = 4-byte big-endian length M, then M bytes of UTF-8 JSON

A zero-length request is a ping and answers ``{"ok": true}``. The daemon exits
when stdin closes, which is what happens when the parent process dies, so a
crashed solver cannot leave an orphan behind. Nothing is written to stdout except
frames; diagnostics go to stderr.

    python -m ai_captcha.ocr_daemon --stdio

The response document is the reading from :class:`ai_captcha.ocr_engine.OcrReading`
(``text``, ``score``, ``variant``, ``mode``, ``elapsed_ms``), or
``{"text": null, "reason": ...}`` when no variant cleared the gate.
"""

from __future__ import annotations

import argparse
import io
import json
import logging
import struct
import sys
from typing import Any, BinaryIO, Dict, Optional

from .ocr_engine import LocalOcrEngine, describe

logger = logging.getLogger(__name__)

#: Frame header: one big-endian unsigned 32-bit length.
HEADER = struct.Struct(">I")
#: Refuse frames larger than this; a CAPTCHA image is orders of magnitude smaller.
MAX_FRAME_BYTES = 16 * 1024 * 1024


def _read_exactly(stream: BinaryIO, count: int) -> Optional[bytes]:
    """Read exactly ``count`` bytes, or ``None`` at a clean end of stream."""
    chunks = []
    remaining = count
    while remaining:
        chunk = stream.read(remaining)
        if not chunk:
            return None
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)


def _write_frame(stream: BinaryIO, payload: bytes) -> None:
    stream.write(HEADER.pack(len(payload)))
    stream.write(payload)
    stream.flush()


def _warmup_png() -> bytes:
    """A small grey PNG, enough to compile the engine's graph on first use."""
    from PIL import Image

    buffer = io.BytesIO()
    Image.new("RGB", (120, 40), (240, 240, 240)).save(buffer, format="PNG")
    return buffer.getvalue()


def warmup(engine: LocalOcrEngine) -> bool:
    """Run one throwaway inference so the first real request is fast."""
    try:
        engine.read(_warmup_png())
    except Exception as exc:  # a failed warmup is not fatal; the read path reports it
        logger.warning("[OCRDaemon] warmup failed: %s", exc)
        return False
    return True


def handle_request(engine: LocalOcrEngine, image: bytes) -> Dict[str, Any]:
    """
    Answer one frame: a ping for an empty image, otherwise a reading.

    A refusal is not an empty answer: it carries the panel's shortlist, so the
    parent can hand those strings to a model instead of asking it to read the
    image blind.
    """
    if not image:
        return {"ok": True}
    # An engine without `decide` is a stand-in, not a tier: it still answers
    # through `read`, and the refusal simply carries no candidates.
    decide = getattr(engine, "decide", None)
    if callable(decide):
        outcome = decide(image)
        reading = outcome.reading
        candidates = outcome.candidates
        share = outcome.share
    else:
        reading = engine.read(image)
        candidates = ()
        share = 0.0
    if reading is None:
        document: Dict[str, Any] = {
            "text": None,
            "reason": engine.build_error or "below gate or no text",
        }
        if candidates:
            document["share"] = round(share, 3)
            document["candidates"] = [candidate.as_dict() for candidate in candidates]
        return document
    return reading.as_dict()


def serve(
    engine: LocalOcrEngine,
    stream_in: BinaryIO,
    stream_out: BinaryIO,
    *,
    do_warmup: bool = True,
) -> int:
    """
    Answer frames until stdin closes.

    Returns the process exit code: ``0`` for a clean end of stream, ``2`` when a
    frame is malformed or oversized (the stream can no longer be trusted).
    """
    if do_warmup:
        warmup(engine)
        logger.info("[OCRDaemon] ready (%s)", describe())

    while True:
        header = _read_exactly(stream_in, HEADER.size)
        if header is None:
            logger.info("[OCRDaemon] stdin closed; exiting")
            return 0
        (length,) = HEADER.unpack(header)
        if length > MAX_FRAME_BYTES:
            logger.error("[OCRDaemon] frame of %d bytes exceeds the limit", length)
            return 2
        image = _read_exactly(stream_in, length) if length else b""
        if image is None:
            logger.info("[OCRDaemon] stdin closed mid-frame; exiting")
            return 0
        try:
            response = handle_request(engine, image)
        except Exception as exc:
            logger.error("[OCRDaemon] request failed: %s", exc)
            response = {"text": None, "reason": f"engine error: {exc}"}
        _write_frame(stream_out, json.dumps(response).encode("utf-8"))


def main(argv: Optional[list] = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m ai_captcha.ocr_daemon",
        description="Persistent local OCR process for the CAPTCHA solver.",
    )
    parser.add_argument(
        "--stdio",
        action="store_true",
        help="serve frames on stdin/stdout (the only transport; the default)",
    )
    parser.add_argument(
        "--no-warmup",
        action="store_true",
        help="skip the throwaway inference at startup",
    )
    parser.add_argument(
        "--describe",
        action="store_true",
        help="print the tier configuration and exit",
    )
    args = parser.parse_args(argv)

    logging.basicConfig(
        level=logging.INFO,
        stream=sys.stderr,
        format="%(levelname)s %(name)s: %(message)s",
    )

    if args.describe:
        print(json.dumps(describe(), indent=2))
        return 0

    engine = LocalOcrEngine()
    return serve(
        engine,
        sys.stdin.buffer,
        sys.stdout.buffer,
        do_warmup=not args.no_warmup,
    )


if __name__ == "__main__":  # pragma: no cover - entry point
    raise SystemExit(main())
