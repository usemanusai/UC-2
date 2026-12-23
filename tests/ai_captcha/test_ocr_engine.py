"""Coverage for ai_captcha.ocr_engine, the local RapidOCR CAPTCHA tier.

The engine itself is a third-party package that may not be installed, so the
tests drive :class:`LocalOcrEngine` through an injected stand-in that answers
the same ``engine(png_bytes) -> object with txts/scores`` contract. That keeps
the tier's own decisions — variant ladder, early exit, confidence gate,
rejected-answer filtering — under test without the model files.
"""

from __future__ import annotations

import io

import pytest
from PIL import Image

from ai_captcha import ocr_engine
from ai_captcha.ocr_engine import (
    LocalOcrEngine,
    OcrReading,
    describe,
    get_engine,
    is_available,
    normalize_captcha_text,
    ocr_enabled,
    read_captcha,
    reset_engine,
)


class _Result:
    def __init__(self, txts, scores):
        self.txts = txts
        self.scores = scores


class _FakeEngine:
    """Answers per call from a scripted list, recording the payloads it saw."""

    def __init__(self, answers):
        self.answers = list(answers)
        self.calls = []

    def __call__(self, payload):
        self.calls.append(payload)
        txts, scores = self.answers.pop(0) if self.answers else ((), ())
        return _Result(txts, scores)


def _png(width: int = 120, height: int = 40) -> bytes:
    buffer = io.BytesIO()
    Image.new("RGB", (width, height), (250, 250, 250)).save(buffer, format="PNG")
    return buffer.getvalue()


@pytest.fixture(autouse=True)
def _clean_singleton():
    original = ocr_engine._ENGINE
    yield
    reset_engine(original)


# ── Text normalisation ──────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    "raw, expected",
    [
        ("K7XQ2", "K7XQ2"),
        (" K7 XQ2 ", "K7XQ2"),
        ("a9-Bd.4", "a9Bd4"),
        ("58321\n", "58321"),
        ("", ""),
        (None, ""),
        ("• • •", ""),
    ],
)
def test_normalisation_keeps_alphanumerics_and_case(raw, expected):
    assert normalize_captcha_text(raw) == expected


# ── Engine parameters ───────────────────────────────────────────────────────


@pytest.mark.unit
def test_line_mode_disables_detection_and_the_classifier():
    params = LocalOcrEngine(mode="line").params()

    assert params["Global.use_det"] is False
    assert params["Global.use_cls"] is False


@pytest.mark.unit
def test_detect_mode_leaves_detection_on():
    params = LocalOcrEngine(mode="detect").params()

    assert "Global.use_det" not in params


@pytest.mark.unit
def test_unknown_mode_falls_back_to_line():
    assert LocalOcrEngine(mode="nonsense").mode == "line"


@pytest.mark.unit
def test_model_type_is_applied_to_both_models():
    params = LocalOcrEngine(model_type="lite").params()

    assert params["Det.model_type"] == "lite"
    assert params["Rec.model_type"] == "lite"


@pytest.mark.unit
def test_default_params_carry_no_model_type():
    params = LocalOcrEngine().params()

    assert "Det.model_type" not in params
    assert "Rec.model_type" not in params


# ── Reading ─────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_a_confident_first_variant_stops_the_ladder():
    engine = _FakeEngine([(("K7XQ2",), (0.95,))])
    reading = LocalOcrEngine(engine=engine).read(_png())

    assert reading is not None
    assert reading.text == "K7XQ2"
    assert reading.variant == "raw"
    assert reading.mode == "line"
    assert len(engine.calls) == 1


@pytest.mark.unit
def test_a_weak_first_variant_escalates_to_the_next():
    engine = _FakeEngine([(("K7XQ",), (0.70,)), (("K7XQ2",), (0.93,))])
    reading = LocalOcrEngine(engine=engine).read(_png())

    assert reading is not None
    assert reading.text == "K7XQ2"
    assert reading.variant == "gray"
    assert len(engine.calls) == 2


@pytest.mark.unit
def test_the_best_variant_wins_when_none_clears_the_early_exit():
    engine = _FakeEngine(
        [
            (("K7XQ",), (0.70,)),
            (("K7XQ2",), (0.80,)),
            (("K7XQ3",), (0.75,)),
            (("K7XQ4",), (0.72,)),
        ]
    )
    reading = LocalOcrEngine(engine=engine).read(_png())

    assert reading is not None
    assert reading.text == "K7XQ2"
    assert reading.variant == "gray"


@pytest.mark.unit
def test_a_reading_below_the_gate_is_reported_as_no_reading():
    engine = _FakeEngine([(("K7XQ2",), (0.40,))] * 4)

    assert LocalOcrEngine(engine=engine, min_confidence=0.62).read(_png()) is None


@pytest.mark.unit
def test_the_gate_is_configurable():
    engine = _FakeEngine([(("K7XQ2",), (0.40,))])

    reading = LocalOcrEngine(engine=engine, min_confidence=0.30).read(_png())

    assert reading is not None and reading.text == "K7XQ2"


@pytest.mark.unit
def test_empty_variants_are_skipped_and_the_ladder_continues():
    engine = _FakeEngine([((), ()), (("K7XQ2",), (0.95,))])
    reading = LocalOcrEngine(engine=engine).read(_png())

    assert reading is not None and reading.variant == "gray"


@pytest.mark.unit
def test_no_text_in_any_variant_is_no_reading():
    engine = _FakeEngine([((), ())] * 4)

    assert LocalOcrEngine(engine=engine).read(_png()) is None


@pytest.mark.unit
def test_empty_image_bytes_short_circuit():
    engine = _FakeEngine([(("K7XQ2",), (0.95,))])

    assert LocalOcrEngine(engine=engine).read(b"") is None
    assert engine.calls == []


@pytest.mark.unit
def test_undecodable_image_is_no_reading():
    engine = _FakeEngine([(("K7XQ2",), (0.95,))])

    assert LocalOcrEngine(engine=engine).read(b"not a png") is None


@pytest.mark.unit
def test_a_raising_engine_does_not_escape():
    class _Broken:
        def __call__(self, payload):
            raise RuntimeError("model exploded")

    assert LocalOcrEngine(engine=_Broken()).read(_png()) is None


@pytest.mark.unit
def test_multiple_boxes_are_joined_and_scores_averaged():
    engine = _FakeEngine([(("K7", "XQ2"), (0.9, 0.8))])
    reading = LocalOcrEngine(engine=engine).read(_png())

    assert reading is not None
    assert reading.text == "K7XQ2"
    assert reading.score == pytest.approx(0.85)


# ── Rejected answers ────────────────────────────────────────────────────────


@pytest.mark.unit
def test_a_rejected_answer_is_not_offered_again():
    engine = _FakeEngine([(("K7XQ2",), (0.95,))])

    assert LocalOcrEngine(engine=engine).read_text(_png(), ["k7xq2"]) is None


@pytest.mark.unit
def test_a_fresh_answer_survives_the_rejected_list():
    engine = _FakeEngine([(("K7XQ2",), (0.95,))])

    assert LocalOcrEngine(engine=engine).read_text(_png(), ["a9Bd4"]) == "K7XQ2"


# ── Preprocessing ───────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize("variant", ocr_engine.VARIANTS)
def test_every_variant_produces_a_decodable_png(variant):
    payload = ocr_engine._preprocess(_png(120, 40), variant)

    assert payload is not None
    with Image.open(io.BytesIO(payload)) as image:
        expected = (240, 80) if variant.endswith("x2") else (120, 40)
        assert image.size == expected


@pytest.mark.unit
def test_an_unknown_variant_is_refused():
    assert ocr_engine._preprocess(_png(), "sepia") is None


# ── Availability and configuration ──────────────────────────────────────────


@pytest.mark.unit
def test_availability_follows_the_installed_package(monkeypatch):
    monkeypatch.setattr(ocr_engine, "_module_present", lambda name: False)
    assert is_available() is False

    monkeypatch.setattr(ocr_engine, "_module_present", lambda name: True)
    assert is_available() is True


@pytest.mark.unit
def test_a_missing_package_is_reported_as_unavailable(monkeypatch):
    engine = LocalOcrEngine()

    def explode():
        raise RuntimeError("rapidocr is not installed (no module named rapidocr)")

    monkeypatch.setattr(engine, "engine", explode)
    assert engine.read(_png()) is None


@pytest.mark.unit
def test_the_tier_can_be_switched_off(monkeypatch):
    monkeypatch.setenv("UC_OCR_ENABLED", "0")
    assert ocr_enabled() is False
    assert read_captcha(_png()) is None


@pytest.mark.unit
@pytest.mark.parametrize("value", ["1", "true", "yes", "", "on"])
def test_the_tier_is_on_by_default(monkeypatch, value):
    monkeypatch.setenv("UC_OCR_ENABLED", value)
    assert ocr_enabled() is True


@pytest.mark.unit
def test_environment_overrides_are_read(monkeypatch):
    monkeypatch.setenv("UC_OCR_MODE", "detect")
    monkeypatch.setenv("UC_OCR_MIN_CONFIDENCE", "0.75")
    monkeypatch.setenv("UC_OCR_EARLY_EXIT_SCORE", "0.95")
    monkeypatch.setenv("UC_OCR_MODEL_TYPE", "lite")

    engine = LocalOcrEngine()

    assert engine.mode == "detect"
    assert engine.min_confidence == pytest.approx(0.75)
    assert engine.early_exit_score == pytest.approx(0.95)
    assert engine.model_type == "lite"


@pytest.mark.unit
def test_a_non_numeric_override_falls_back_to_the_default(monkeypatch):
    monkeypatch.setenv("UC_OCR_MIN_CONFIDENCE", "high")

    assert LocalOcrEngine().min_confidence == pytest.approx(ocr_engine.DEFAULT_MIN_CONFIDENCE)


@pytest.mark.unit
def test_read_captcha_uses_the_process_wide_engine(monkeypatch):
    engine = LocalOcrEngine(engine=_FakeEngine([(("K7XQ2",), (0.95,))]))
    reset_engine(engine)

    assert read_captcha(_png()) == "K7XQ2"
    assert get_engine() is engine


@pytest.mark.unit
def test_describe_reports_the_configuration():
    reset_engine(LocalOcrEngine(mode="line", min_confidence=0.7))

    report = describe()

    assert report["mode"] == "line"
    assert report["min_confidence"] == pytest.approx(0.7)
    assert report["variants"] == list(ocr_engine.VARIANTS)
    assert isinstance(report["available"], bool)


@pytest.mark.unit
def test_a_reading_serialises_for_the_cli():
    reading = OcrReading(text="K7XQ2", score=0.91234, variant="raw", mode="line", elapsed_ms=31.25)

    assert reading.as_dict() == {
        "text": "K7XQ2",
        "score": 0.9123,
        "variant": "raw",
        "mode": "line",
        "elapsed_ms": 31.2,
        "agreement": 1,
    }


# ── Consensus ───────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_consensus_accepts_two_variants_that_agree():
    engine = _FakeEngine([(("K7XQ2",), (0.80,)), (("k7xq2",), (0.95,))])
    reading = LocalOcrEngine(engine=engine, consensus=True).read(_png())

    assert reading is not None
    assert reading.text == "k7xq2"
    assert reading.agreement == 2
    # Consensus runs the whole ladder, so the two agreeing readings are the best
    # of every variant rather than the first two that happened to answer.
    assert len(engine.calls) == len(ocr_engine.VARIANTS)


@pytest.mark.unit
def test_consensus_declines_when_the_variants_disagree():
    engine = _FakeEngine([(("K7XQ2",), (0.94,)), (("Z4UQQ",), (0.93,))])

    assert LocalOcrEngine(engine=engine, consensus=True).read(_png()) is None


@pytest.mark.unit
def test_consensus_runs_the_whole_ladder():
    engine = _FakeEngine(
        [
            (("K7XQ2",), (0.99,)),
            (("K7XQ2",), (0.98,)),
            (("K7XQ2",), (0.97,)),
            (("K7XQ2",), (0.96,)),
        ]
    )
    reading = LocalOcrEngine(engine=engine, consensus=True).read(_png())

    assert reading is not None
    assert len(engine.calls) == len(ocr_engine.VARIANTS)


@pytest.mark.unit
def test_consensus_accepts_a_single_reading():
    engine = _FakeEngine([(("K7XQ2",), (0.95,)), ((), ()), ((), ()), ((), ())])
    reading = LocalOcrEngine(engine=engine, consensus=True).read(_png())

    assert reading is not None
    assert reading.agreement == 1


@pytest.mark.unit
def test_consensus_still_applies_the_confidence_gate():
    engine = _FakeEngine([(("K7XQ2",), (0.40,)), (("K7XQ2",), (0.41,))])

    assert LocalOcrEngine(engine=engine, consensus=True).read(_png()) is None


@pytest.mark.unit
def test_consensus_is_off_by_default():
    assert LocalOcrEngine().consensus is False


@pytest.mark.unit
def test_consensus_can_be_switched_on_from_the_environment(monkeypatch):
    monkeypatch.setenv("UC_OCR_CONSENSUS", "1")

    assert LocalOcrEngine().consensus is True


@pytest.mark.unit
def test_describe_reports_the_consensus_mode():
    reset_engine(LocalOcrEngine(consensus=True))

    assert describe()["consensus"] is True
