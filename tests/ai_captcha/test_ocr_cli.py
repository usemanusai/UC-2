"""Coverage for ai_captcha.ocr_cli, the stdin/stdout contract the Rust tier uses.

The CLI builds its own engine, so the tests replace the engine class with a
stand-in that answers from a scripted reading. What is under test is the
contract around it: exit codes, the JSON shape, rejected-answer filtering, and
the ``--stdin`` path the Rust engine drives.
"""

from __future__ import annotations

import io
import json

import pytest

from ai_captcha import ocr_cli
from ai_captcha.ocr_engine import OcrReading


class _StubEngine:
    reading = OcrReading(text="K7XQ2", score=0.93, variant="raw", mode="line", elapsed_ms=31.0)
    build_error = None
    seen = []

    def __init__(self, **_kwargs):
        pass

    def read(self, image_bytes):
        _StubEngine.seen.append(image_bytes)
        return _StubEngine.reading


@pytest.fixture(autouse=True)
def _stub_engine(monkeypatch):
    _StubEngine.reading = OcrReading(
        text="K7XQ2", score=0.93, variant="raw", mode="line", elapsed_ms=31.0
    )
    _StubEngine.seen = []
    monkeypatch.setattr(ocr_cli, "LocalOcrEngine", _StubEngine)
    return _StubEngine


@pytest.fixture()
def image(tmp_path):
    path = tmp_path / "captcha.png"
    path.write_bytes(b"\x89PNG\r\n\x1a\n")
    return path


@pytest.mark.filesystem
def test_an_answer_is_printed_plainly(image, capsys):
    assert ocr_cli.main([str(image)]) == 0
    assert capsys.readouterr().out.strip() == "K7XQ2"


@pytest.mark.filesystem
def test_json_mode_reports_the_reading(image, capsys):
    assert ocr_cli.main([str(image), "--json"]) == 0

    document = json.loads(capsys.readouterr().out)
    assert document["text"] == "K7XQ2"
    assert document["score"] == 0.93
    assert document["variant"] == "raw"


@pytest.mark.filesystem
def test_a_reading_below_the_gate_exits_one(image, capsys):
    _StubEngine.reading = None

    assert ocr_cli.main([str(image)]) == 1
    assert capsys.readouterr().out == ""


@pytest.mark.filesystem
def test_a_declined_reading_reports_json_with_a_null_text(image, capsys):
    _StubEngine.reading = None

    assert ocr_cli.main([str(image), "--json"]) == 1
    assert json.loads(capsys.readouterr().out)["text"] is None


@pytest.mark.filesystem
def test_a_rejected_answer_exits_one(image, capsys):
    assert ocr_cli.main([str(image), "--previous", "k7xq2"]) == 1
    assert capsys.readouterr().out == ""


@pytest.mark.filesystem
def test_previous_answers_accept_comma_separated_values(image):
    assert ocr_cli.main([str(image), "--previous", "a9Bd4,K7XQ2"]) == 1


@pytest.mark.filesystem
def test_a_fresh_answer_survives_the_rejected_list(image, capsys):
    assert ocr_cli.main([str(image), "--previous", "a9Bd4"]) == 0
    assert capsys.readouterr().out.strip() == "K7XQ2"


@pytest.mark.filesystem
def test_stdin_supplies_the_image_bytes(monkeypatch, capsys):
    monkeypatch.setattr("sys.stdin", io.TextIOWrapper(io.BytesIO(b"\x89PNG-stdin")))

    assert ocr_cli.main(["--stdin"]) == 0
    assert capsys.readouterr().out.strip() == "K7XQ2"
    assert _StubEngine.seen == [b"\x89PNG-stdin"]


@pytest.mark.filesystem
def test_empty_stdin_is_a_usage_error(monkeypatch, capsys):
    monkeypatch.setattr("sys.stdin", io.TextIOWrapper(io.BytesIO(b"")))

    assert ocr_cli.main(["--stdin"]) == 2
    assert "no image bytes" in capsys.readouterr().err


@pytest.mark.filesystem
def test_a_missing_path_is_a_usage_error(tmp_path, capsys):
    assert ocr_cli.main([str(tmp_path / "absent.png")]) == 2
    assert "cannot read" in capsys.readouterr().err


@pytest.mark.unit
def test_no_image_and_no_stdin_is_a_usage_error():
    with pytest.raises(SystemExit) as raised:
        ocr_cli.main([])
    assert raised.value.code == 2


@pytest.mark.unit
def test_describe_prints_the_configuration(monkeypatch, capsys):
    monkeypatch.setattr(ocr_cli, "describe", lambda: {"mode": "line", "available": True})

    assert ocr_cli.main(["--describe"]) == 0
    assert json.loads(capsys.readouterr().out) == {"mode": "line", "available": True}


@pytest.mark.filesystem
def test_mode_and_gate_flags_reach_the_engine(monkeypatch, image):
    captured = {}

    class _Recorder(_StubEngine):
        def __init__(self, **kwargs):
            captured.update(kwargs)

    monkeypatch.setattr(ocr_cli, "LocalOcrEngine", _Recorder)

    ocr_cli.main([str(image), "--mode", "detect", "--min-confidence", "0.8"])

    assert captured["mode"] == "detect"
    assert captured["min_confidence"] == pytest.approx(0.8)
