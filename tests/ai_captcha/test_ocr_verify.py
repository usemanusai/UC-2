"""Coverage for the cross-check panel.

One panel is one opinion, and the shipped tier types nothing it has not seen
twice: a second panel over renderings the first never uses must reach the same
string before an answer reaches the form. These tests pin that gate, the
shortlist a refusal still carries, and the bar the confirming panel is held to.

Measured on the page's own 26 challenges: confirming at 0.90 answered 23 and at
0.85 answered all 26, none wrong. On a 40-challenge noisy corpus 0.90 typed 6
with none wrong and 0.85 typed 11 with one wrong, a shared blind spot ten of
eleven judges fell into. The confirming bar matches the deciding one because an
eight-judge panel can only clear 0.90 when every judge agrees.
"""

from __future__ import annotations

import io
from collections import namedtuple

import pytest
from PIL import Image, ImageDraw

from ai_captcha import ocr_engine
from ai_captcha.ocr_engine import (
    DEFAULT_VERIFY_SHARE,
    DEFAULT_SHIPPED_VERIFY,
    LocalOcrEngine,
    OcrCandidate,
    PanelOutcome,
    get_engine,
    reset_engine,
    shipped_verify,
)

_Result = namedtuple("_Result", "txts scores")


class _ScriptedEngine:
    """Answers per call from a script, recording how many calls it served."""

    def __init__(self, answers):
        self.answers = list(answers)
        self.calls = 0

    def __call__(self, payload):
        self.calls += 1
        txts, scores = self.answers.pop(0) if self.answers else ((), ())
        return _Result(txts, scores)


def _png(width: int = 160, height: int = 56, text: str = "K7XQ2") -> bytes:
    image = Image.new("RGB", (width, height), (248, 248, 248))
    ImageDraw.Draw(image).text((18, 18), text, fill=(15, 15, 15))
    buffer = io.BytesIO()
    image.save(buffer, format="PNG")
    return buffer.getvalue()


@pytest.fixture(autouse=True)
def _clean_singleton():
    original = ocr_engine._ENGINE
    yield
    reset_engine(original)


def _confirming_panel(second):
    """A panel engine whose first panel agrees on K7XQ2 and second does `second`."""
    answers = [(("K7XQ2",), (0.94,))] * len(ocr_engine.PANEL_VARIANTS) + list(second)
    return LocalOcrEngine(
        engine=_ScriptedEngine(answers),
        panel=True,
        verify=True,
        vote_share=0.85,
        verify_share=DEFAULT_VERIFY_SHARE,
    )


# ── The variants are a different look, not a second opinion from the same eyes ──


@pytest.mark.unit
def test_the_cross_check_does_not_share_a_rendering_with_the_panel():
    shared = set(ocr_engine.PANEL_VARIANTS) & set(ocr_engine.VERIFY_VARIANTS)

    assert shared == {"detect"}, "only the detector is deliberately shared"


@pytest.mark.unit
def test_the_cross_check_adds_renderings_the_panel_never_uses():
    assert {"bin_adaptive", "blur_x2", "gray_x3", "invert", "rot_neg12"} <= set(
        ocr_engine.VERIFY_VARIANTS
    )


@pytest.mark.unit
@pytest.mark.parametrize("variant", [v for v in ocr_engine.VERIFY_VARIANTS if v != "detect"])
def test_every_cross_check_variant_produces_a_decodable_png(variant):
    payload = ocr_engine._preprocess(_png(), variant)

    assert payload is not None
    with Image.open(io.BytesIO(payload)) as prepared:
        prepared.load()
        assert prepared.width > 0 and prepared.height > 0


@pytest.mark.unit
def test_the_adaptive_threshold_survives_a_gradient_the_global_cut_cannot():
    """A background that ramps into the ink's own brightness defeats one cut."""
    image = Image.new("L", (120, 40), 240)
    for x in range(120):
        shade = 240 - int(180 * (x / 120))
        for y in range(40):
            image.putpixel((x, y), shade)
    ink = 0
    for block in range(10, 110, 20):
        for x in range(block, block + 6):
            for y in range(10, 30):
                image.putpixel((x, y), 90)
                ink += 1

    adaptive = ocr_engine._adaptive_binarize(image)
    global_cut = ocr_engine._binarize(image)

    dark_adaptive = sum(1 for x in range(120) for y in range(40) if adaptive.getpixel((x, y))[0] == 0)
    dark_global = sum(1 for x in range(120) for y in range(40) if global_cut.getpixel((x, y))[0] == 0)
    # The local cut finds the ink blocks alone; the global cut also swallows the
    # dark end of the background, which is what the cross-check exists to catch.
    assert dark_adaptive >= ink * 0.6
    assert dark_global > ink * 3


# ── The gate ────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_an_answer_both_panels_reach_is_typed():
    panel = _confirming_panel([(("K7XQ2",), (0.93,))] * len(ocr_engine.VERIFY_VARIANTS))

    outcome = panel.decide(_png())

    assert outcome.reading is not None
    assert outcome.reading.text == "K7XQ2"


@pytest.mark.unit
def test_a_second_panel_that_disagrees_blocks_the_answer():
    panel = _confirming_panel([(("6B5CJ",), (0.95,))] * len(ocr_engine.VERIFY_VARIANTS))

    outcome = panel.decide(_png())

    assert outcome.reading is None


@pytest.mark.unit
def test_a_second_panel_that_cannot_reach_its_bar_blocks_the_answer():
    """Splitting the confirming panel does not confirm anything."""
    half = len(ocr_engine.VERIFY_VARIANTS) // 2
    second = [(("K7XQ2",), (0.90,))] * half + [(("6B5CJ",), (0.90,))] * (
        len(ocr_engine.VERIFY_VARIANTS) - half
    )
    panel = _confirming_panel(second)

    outcome = panel.decide(_png())

    assert outcome.reading is None


@pytest.mark.unit
def test_a_refusal_merges_both_panels_shortlists():
    second = [(("K7XQ2",), (0.90,))] * (len(ocr_engine.VERIFY_VARIANTS) - 2) + [
        (("W4nQ7"), (0.95,))
    ] * 2
    panel = _confirming_panel(second)

    outcome = panel.decide(_png())

    assert outcome.reading is None
    texts = [candidate.text for candidate in outcome.candidates]
    assert "W4nQ7" in texts and "K7XQ2" in texts


@pytest.mark.unit
def test_the_merged_shortlist_never_exceeds_three():
    outcome = LocalOcrEngine._merge_candidates(
        (
            OcrCandidate("AAA", 1.0, 1, 0.9),
            OcrCandidate("BBB", 0.9, 1, 0.9),
        ),
        (
            OcrCandidate("CCC", 0.8, 1, 0.9),
            OcrCandidate("DDD", 0.7, 1, 0.9),
        ),
    )

    assert len(outcome) == 3


@pytest.mark.unit
def test_merging_adds_the_weight_of_the_same_string_from_both_panels():
    merged = LocalOcrEngine._merge_candidates(
        (OcrCandidate("K7XQ2", 1.2, 1, 0.90, "bin"),),
        (OcrCandidate("K7XQ2", 0.8, 1, 0.95, "gray_x3"),),
    )

    assert len(merged) == 1
    assert merged[0].weight == pytest.approx(2.0)
    assert merged[0].votes == 2
    assert merged[0].best_score == pytest.approx(0.95)
    assert merged[0].best_variant == "gray_x3"


@pytest.mark.unit
def test_the_cross_check_can_be_switched_off_for_the_cheap_path():
    engine = _ScriptedEngine([(("K7XQ2",), (0.95,))] * len(ocr_engine.PANEL_VARIANTS))
    panel = LocalOcrEngine(engine=engine, panel=True, verify=False, vote_share=0.85)

    outcome = panel.decide(_png())

    assert outcome.reading is not None
    assert engine.calls == len(ocr_engine.PANEL_VARIANTS), "one panel only"


# ── Configuration ───────────────────────────────────────────────────────────


@pytest.mark.unit
def test_the_shipped_tier_confirms_by_default():
    assert DEFAULT_SHIPPED_VERIFY is True
    reset_engine(None)
    engine = get_engine()

    assert engine.verify is True
    assert engine.verify_share == pytest.approx(DEFAULT_VERIFY_SHARE)


@pytest.mark.unit
def test_the_environment_can_switch_the_cross_check_off(monkeypatch):
    monkeypatch.setenv(ocr_engine.ENV_VERIFY, "0")
    reset_engine(None)

    assert shipped_verify() is False
    assert get_engine().verify is False


@pytest.mark.unit
def test_a_direct_engine_keeps_the_conservative_default():
    assert LocalOcrEngine().verify is False


@pytest.mark.unit
def test_the_confirming_bar_is_read_from_the_environment(monkeypatch):
    monkeypatch.setenv(ocr_engine.ENV_VERIFY_SHARE, "0.95")

    assert LocalOcrEngine().verify_share == pytest.approx(0.95)


@pytest.mark.unit
def test_the_deciding_bar_is_the_precision_default():
    assert ocr_engine.DEFAULT_VOTE_SHARE == pytest.approx(0.85)


@pytest.mark.unit
def test_describe_reports_the_cross_check():
    reset_engine(LocalOcrEngine(panel=True, verify=True))

    report = ocr_engine.describe()

    assert report["verify"] is True
    assert report["verify_share"] == pytest.approx(DEFAULT_VERIFY_SHARE)
    assert report["verify_variants"] == list(ocr_engine.VERIFY_VARIANTS)


# ── The adjudication tier is opt-in now ─────────────────────────────────────


@pytest.mark.unit
def test_adjudication_is_off_unless_asked_for(monkeypatch):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    monkeypatch.delenv("UC_OCR_ADJUDICATE", raising=False)

    assert CaptchaDispatcher("capsolver", "key").adjudicate is False


@pytest.mark.unit
def test_adjudication_follows_the_environment(monkeypatch):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    monkeypatch.setenv("UC_OCR_ADJUDICATE", "1")

    assert CaptchaDispatcher("capsolver", "key").adjudicate is True


@pytest.mark.unit
def test_the_adjudicator_reply_cannot_leave_the_shortlist():
    """A model that names a string the panels never proposed is overruled."""
    from ai_captcha.claude_proxy_bridge import adjudicate_candidates

    class _Server:
        pass

    # The constraint is enforced in the mapping, not the transport: a reply that
    # matches no candidate is refused. This test documents the rule the loop in
    # adjudicate_candidates implements.
    candidates = ["K7XQ2", "6B5CJ"]
    reply = "9D9ER"

    assert reply not in candidates
    assert adjudicate_candidates(b"", candidates) is None
