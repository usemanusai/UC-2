"""Coverage for ai_captcha.ocr_daemon, the persistent OCR transport.

The daemon is what keeps the model warm between images, so the tests pin the
protocol the Rust tier speaks: a 4-byte big-endian length, the image, and the
same framing back with a JSON reading. A stub engine stands in for RapidOCR.
"""

from __future__ import annotations

import io
import json
import struct

import pytest

from ai_captcha import ocr_daemon
from ai_captcha.ocr_engine import OcrReading


class _StubEngine:
    build_error = None

    def __init__(self, reading=None, raises=None):
        self.reading = reading
        self.raises = raises
        self.seen = []

    def read(self, image_bytes):
        self.seen.append(image_bytes)
        if self.raises is not None:
            raise self.raises
        return self.reading


def _frame(payload: bytes) -> bytes:
    return struct.pack(">I", len(payload)) + payload


def _decode(stream: io.BytesIO):
    """Read one response frame from `stream`."""
    stream.seek(0)
    header = stream.read(4)
    assert len(header) == 4, "no response frame was written"
    (length,) = struct.unpack(">I", header)
    return json.loads(stream.read(length))


def _reading(text="K7XQ2", score=0.93):
    return OcrReading(text=text, score=score, variant="raw", mode="line", elapsed_ms=18.0)


class _PanelStub:
    """An engine that decides with the panel, so a refusal carries candidates."""

    build_error = None

    def __init__(self, outcome):
        self.outcome = outcome

    def decide(self, image_bytes):
        return self.outcome


@pytest.mark.unit
def test_a_refusal_carries_the_panels_candidates():
    from ai_captcha.ocr_engine import OcrCandidate, PanelOutcome

    outcome = PanelOutcome(
        reading=None,
        candidates=(
            OcrCandidate(text="K7XQ2", weight=1.8, votes=2, best_score=0.71, best_variant="bin"),
            OcrCandidate(text="6B5CJ", weight=0.9, votes=1, best_score=0.66, best_variant="band"),
        ),
        share=0.66,
    )
    out = io.BytesIO()

    code = ocr_daemon.serve(
        _PanelStub(outcome), io.BytesIO(_frame(b"png")), out, do_warmup=False
    )

    document = _decode(out)
    assert code == 0
    assert document["text"] is None
    assert [candidate["text"] for candidate in document["candidates"]] == ["K7XQ2", "6B5CJ"]
    assert document["share"] == pytest.approx(0.66)


@pytest.mark.unit
def test_a_refusal_without_candidates_stays_a_bare_refusal():
    from ai_captcha.ocr_engine import PanelOutcome

    out = io.BytesIO()

    ocr_daemon.serve(
        _PanelStub(PanelOutcome(reading=None)),
        io.BytesIO(_frame(b"png")),
        out,
        do_warmup=False,
    )

    assert "candidates" not in _decode(out)


@pytest.mark.unit
def test_a_frame_is_answered_with_the_reading():
    engine = _StubEngine(_reading())
    out = io.BytesIO()

    code = ocr_daemon.serve(engine, io.BytesIO(_frame(b"png")), out, do_warmup=False)

    assert code == 0
    assert _decode(out) == {
        "text": "K7XQ2",
        "score": 0.93,
        "variant": "raw",
        "mode": "line",
        "elapsed_ms": 18.0,
        "agreement": 1,
    }
    assert engine.seen == [b"png"]


@pytest.mark.unit
def test_many_frames_share_one_engine():
    engine = _StubEngine(_reading())
    out = io.BytesIO()
    stream = io.BytesIO(_frame(b"one") + _frame(b"two") + _frame(b"three"))

    assert ocr_daemon.serve(engine, stream, out, do_warmup=False) == 0
    assert engine.seen == [b"one", b"two", b"three"]


@pytest.mark.unit
def test_a_zero_length_frame_is_a_ping():
    engine = _StubEngine(_reading())
    out = io.BytesIO()

    ocr_daemon.serve(engine, io.BytesIO(_frame(b"")), out, do_warmup=False)

    assert _decode(out) == {"ok": True}
    assert engine.seen == []


@pytest.mark.unit
def test_a_declined_reading_reports_a_null_text():
    engine = _StubEngine(None)
    out = io.BytesIO()

    ocr_daemon.serve(engine, io.BytesIO(_frame(b"png")), out, do_warmup=False)

    document = _decode(out)
    assert document["text"] is None
    assert "below gate" in document["reason"]


@pytest.mark.unit
def test_a_build_error_is_reported_as_the_reason():
    engine = _StubEngine(None)
    engine.build_error = "rapidocr is not installed"
    out = io.BytesIO()

    ocr_daemon.serve(engine, io.BytesIO(_frame(b"png")), out, do_warmup=False)

    assert _decode(out)["reason"] == "rapidocr is not installed"


@pytest.mark.unit
def test_an_engine_error_does_not_kill_the_daemon():
    engine = _StubEngine(raises=RuntimeError("model exploded"))
    out = io.BytesIO()

    code = ocr_daemon.serve(engine, io.BytesIO(_frame(b"png")), out, do_warmup=False)

    assert code == 0
    assert "model exploded" in _decode(out)["reason"]


@pytest.mark.unit
def test_an_oversized_frame_stops_the_daemon():
    engine = _StubEngine(_reading())
    header = struct.pack(">I", ocr_daemon.MAX_FRAME_BYTES + 1)

    assert ocr_daemon.serve(engine, io.BytesIO(header), io.BytesIO(), do_warmup=False) == 2


@pytest.mark.unit
def test_a_truncated_frame_ends_cleanly():
    engine = _StubEngine(_reading())
    stream = io.BytesIO(struct.pack(">I", 100) + b"short")

    assert ocr_daemon.serve(engine, stream, io.BytesIO(), do_warmup=False) == 0
    assert engine.seen == []


@pytest.mark.unit
def test_warmup_runs_one_throwaway_read():
    engine = _StubEngine(_reading())

    assert ocr_daemon.warmup(engine) is True
    assert len(engine.seen) == 1


@pytest.mark.unit
def test_a_failing_warmup_is_not_fatal():
    engine = _StubEngine(raises=RuntimeError("no model"))

    assert ocr_daemon.warmup(engine) is False


@pytest.mark.unit
def test_the_warmup_image_is_a_png():
    payload = ocr_daemon._warmup_png()

    assert payload.startswith(b"\x89PNG")


@pytest.mark.unit
def test_describe_prints_the_configuration(monkeypatch, capsys):
    monkeypatch.setattr(ocr_daemon, "describe", lambda: {"mode": "line", "available": True})

    assert ocr_daemon.main(["--describe"]) == 0
    assert json.loads(capsys.readouterr().out) == {"mode": "line", "available": True}
