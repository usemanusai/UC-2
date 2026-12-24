"""Coverage for the OCR judge panel: orthogonal variants, weighted vote, policy.

The panel is where the tier stops being one recogniser and becomes a small
electorate. These tests pin the two things that decide whether that helps: the
variants have to change the evidence (so their failures are not shared), and the
vote policy has to decline rather than guess when the panel is split —
a flat vote is far more often a shared misread than a coin worth calling.

The recogniser itself is still a third-party package, so an injected stand-in
answers the same ``engine(png_bytes)`` contract and the panel's own decisions are
what is under test.
"""

from __future__ import annotations

import io
from collections import namedtuple

import pytest
from PIL import Image, ImageDraw

from ai_captcha import ocr_engine
from ai_captcha.ocr_engine import (
    DEFAULT_SHIPPED_PANEL,
    JudgeVote,
    LocalOcrEngine,
    OcrCandidate,
    PanelOutcome,
    analyse_captcha,
    describe,
    get_engine,
    reset_engine,
    shipped_panel,
)

_Result = namedtuple("_Result", "txts scores")


class _ScriptedEngine:
    """Answers per call from a script, recording how many times it was asked."""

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


# ── The variants have to be different looks at the same pixels ───────────────


@pytest.mark.unit
def test_the_panel_is_orthogonal_families_not_repeats():
    """Every panel name is a distinct family, and the ladder is a subset."""
    assert len(set(ocr_engine.PANEL_VARIANTS)) == len(ocr_engine.PANEL_VARIANTS)
    assert set(ocr_engine.VARIANTS) <= set(ocr_engine.PANEL_VARIANTS)
    # The four families that exist for one reason only: a different evidence base.
    assert {"bin", "bin_inv", "band", "detect"} <= set(ocr_engine.PANEL_VARIANTS)


@pytest.mark.unit
@pytest.mark.parametrize("variant", ocr_engine.PANEL_VARIANTS)
def test_every_panel_variant_produces_a_decodable_png(variant):
    if variant == "detect":
        pytest.skip("the detector judge feeds the same bytes to a different pipeline")

    payload = ocr_engine._preprocess(_png(), variant)

    assert payload is not None
    with Image.open(io.BytesIO(payload)) as prepared:
        prepared.load()
        assert prepared.width > 0 and prepared.height > 0


@pytest.mark.unit
def test_binarisation_splits_ink_from_paper_at_otsus_threshold():
    grey = Image.new("L", (10, 10), 240)
    for x in range(5):
        grey.putpixel((x, 0), 10)
    threshold = ocr_engine._otsu_threshold(grey)
    binary = ocr_engine._binarize(grey)

    assert 10 <= threshold < 240
    assert binary.getpixel((0, 0)) == (0, 0, 0)
    assert binary.getpixel((9, 9)) == (255, 255, 255)


@pytest.mark.unit
def test_the_inverted_binarisation_swaps_ink_and_paper():
    grey = Image.new("L", (10, 10), 240)
    grey.putpixel((0, 0), 10)

    inverted = ocr_engine._binarize(grey, invert=True)

    assert inverted.getpixel((0, 0)) == (255, 255, 255)
    assert inverted.getpixel((9, 9)) == (0, 0, 0)


@pytest.mark.unit
def test_the_ink_band_crops_to_the_glyphs_and_scales_them_up():
    image = Image.new("RGB", (200, 80), (248, 248, 248))
    ImageDraw.Draw(image).text((60, 30), "K7XQ2", fill=(15, 15, 15))

    band = ocr_engine._ink_band(image)

    assert band.width < image.width
    assert band.height < image.height
    # Cropping to ~35 px wide then doubling lands well above the crop itself.
    assert band.width > 30


@pytest.mark.unit
def test_a_blank_image_falls_back_to_the_whole_frame():
    image = Image.new("RGB", (200, 80), (250, 250, 250))

    assert ocr_engine._ink_band(image) is image


# ── The vote ────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_confidence_weighting_lets_a_sure_judge_outvote_a_hesitant_plurality():
    votes = [
        JudgeVote("raw", "K7XQ2", 0.95),
        JudgeVote("gray", "K7XQ3", 0.41),
        JudgeVote("bin", "K7XQ4", 0.40),
        JudgeVote("band", "K7XQ5", 0.42),
    ]

    candidates, total = LocalOcrEngine._tally(votes)

    assert candidates[0].text == "K7XQ2"
    assert candidates[0].votes == 1
    assert total == pytest.approx(2.18)


@pytest.mark.unit
def test_candidates_are_ranked_by_weight_then_backing():
    votes = [
        JudgeVote("raw", "AAA", 0.80),
        JudgeVote("gray", "AAA", 0.80),
        JudgeVote("bin", "BBB", 0.90),
        JudgeVote("band", "CCC", 0.30),
    ]

    candidates, _total = LocalOcrEngine._tally(votes)

    assert [candidate.text for candidate in candidates] == ["AAA", "BBB", "CCC"]
    assert candidates[0].weight == pytest.approx(1.6)
    assert candidates[0].votes == 2


@pytest.mark.unit
def test_the_strongest_judge_names_the_winning_variant():
    votes = [JudgeVote("raw", "AAA", 0.70), JudgeVote("sharp", "AAA", 0.94)]

    candidates, _total = LocalOcrEngine._tally(votes)

    assert candidates[0].best_variant == "sharp"
    assert candidates[0].best_score == pytest.approx(0.94)


@pytest.mark.unit
def test_judges_that_differ_only_in_case_are_one_candidate():
    votes = [
        JudgeVote("raw", "A7j5G", 0.95),
        JudgeVote("gray", "A7j5G", 0.95),
        JudgeVote("sharp", "A7j5G", 0.95),
        JudgeVote("bin", "A7J5G", 0.99),
    ]

    candidates, total = LocalOcrEngine._tally(votes)

    assert len(candidates) == 1
    assert candidates[0].votes == 4
    assert candidates[0].weight == pytest.approx(total)
    assert candidates[0].text == "A7j5G", "the spelling the panel's weight preferred"


@pytest.mark.unit
def test_an_empty_panel_tally_is_no_candidates():
    assert LocalOcrEngine._tally([]) == ((), 0)


# ── The policy ──────────────────────────────────────────────────────────────


def _panel(answers, variants=("raw", "gray", "bin", "band"), ladder=ocr_engine.VARIANTS, **kwargs):
    """A panel engine whose judge list is ``variants`` and whose ladder is ``ladder``."""
    engine = _ScriptedEngine(answers)
    return LocalOcrEngine(
        engine=engine, panel=True, panel_variants=variants, variants=ladder, **kwargs
    )


@pytest.mark.unit
def test_a_clear_majority_is_accepted():
    panel = _panel([(("K7XQ2",), (0.91,)), (("K7XQ2",), (0.88,)), (("K7XQ2",), (0.94,)), ((), ())])

    outcome = panel.analyse(_png())

    assert outcome.reading is not None
    assert outcome.reading.text == "K7XQ2"
    assert outcome.reading.votes == 3
    assert outcome.reading.share == pytest.approx(1.0)


@pytest.mark.unit
def test_a_split_vote_declines_and_keeps_its_candidates():
    panel = _panel(
        [
            (("K7XQ2",), (0.80,)),
            (("K7XQ2",), (0.80,)),
            (("6B5CJ",), (0.80,)),
            (("6B5CJ",), (0.80,)),
        ]
    )

    outcome = panel.analyse(_png())

    assert outcome.reading is None
    assert outcome.share == pytest.approx(0.5)
    assert {candidate.text for candidate in outcome.candidates} == {"K7XQ2", "6B5CJ"}


@pytest.mark.unit
def test_one_judge_alone_never_carries_the_answer():
    panel = _panel([(("K7XQ2",), (0.99,)), ((), ()), ((), ()), ((), ())])

    outcome = panel.analyse(_png())

    assert outcome.reading is None
    assert outcome.candidates[0].votes == 1


@pytest.mark.unit
def test_the_quorum_is_configurable():
    answers = [((("K7XQ2",), (0.99,))), ((), ()), ((), ()), ((), ())]

    assert LocalOcrEngine(
        engine=_ScriptedEngine(list(answers)), panel=True, min_panel_votes=1
    ).analyse(_png()).reading is not None


@pytest.mark.unit
def test_a_winning_text_below_the_gate_declines():
    panel = _panel([(("K7XQ2",), (0.40,)), (("K7XQ2",), (0.40,)), ((), ()), ((), ())])

    outcome = panel.analyse(_png())

    assert outcome.reading is None
    assert outcome.candidates[0].text == "K7XQ2"


@pytest.mark.unit
def test_the_vote_share_threshold_is_configurable():
    panel = _panel(
        [
            (("K7XQ2",), (0.90,)),
            (("K7XQ3",), (0.50,)),
            (("K7XQ4",), (0.50,)),
            (("K7XQ5",), (0.50,)),
        ],
        vote_share=0.35,
        min_panel_votes=1,
    )

    outcome = panel.analyse(_png())

    assert outcome.reading is not None
    assert outcome.reading.text == "K7XQ2"


@pytest.mark.unit
def test_the_panel_reports_at_most_three_candidates():
    panel = _panel(
        [
            (("AAA",), (0.64,)),
            (("BBB",), (0.64,)),
            (("CCC",), (0.64,)),
            (("DDD",), (0.64,)),
        ],
        variants=("raw", "gray", "bin", "band"),
    )

    outcome = panel.analyse(_png())

    assert len(outcome.candidates) == 3


@pytest.mark.unit
def test_a_reading_serialises_its_votes_and_candidates():
    panel = _panel(
        [
            (("K7XQ2",), (0.93,)),
            (("K7XQ2",), (0.93,)),
            (("K7XQ2",), (0.93,)),
            (("6B5CJ",), (0.30,)),
        ]
    )

    document = panel.analyse(_png()).reading.as_dict()

    assert document["votes"] == 3
    assert document["share"] == pytest.approx(0.903, abs=0.01)
    assert document["candidates"][0]["text"] == "K7XQ2"
    assert document["candidates"][1]["text"] == "6B5CJ"


# ── Ladder first, panel second ──────────────────────────────────────────────


@pytest.mark.unit
def test_the_panel_decides_even_a_confident_ladder_reading():
    """A 0.95 single read is not evidence: wrong readings score just as high."""
    engine = _ScriptedEngine(
        [
            (("K7XQ2",), (0.95,)),  # the ladder alone would have answered
            (("6B5CJ",), (0.94,)),
            (("6B5CJ",), (0.94,)),
            (("6B5CJ",), (0.94,)),
        ]
    )
    panel = LocalOcrEngine(
        engine=engine,
        panel=True,
        variants=("raw",),
        panel_variants=("raw", "gray", "bin"),
        vote_share=0.5,  # pinning the ordering, not the shipped bar
    )

    reading = panel.read(_png())

    assert reading is not None
    assert reading.text == "6B5CJ", "the vote outranks the confident single read"
    assert reading.votes == 2
    assert engine.calls == 3, "three judges, and the ladder never runs on its own"


@pytest.mark.unit
def test_a_hesitant_ladder_read_is_settled_by_the_panel():
    engine = _ScriptedEngine(
        [
            (("K7XQ2",), (0.70,)),  # ladder: above the gate, below confidence
            (("K7XQ2",), (0.91,)),
            (("K7XQ2",), (0.91,)),
            (("K7XQ2",), (0.91,)),
        ]
    )
    panel = LocalOcrEngine(
        engine=engine,
        panel=True,
        variants=("raw",),
        panel_variants=("raw", "gray", "bin"),
    )

    reading = panel.read(_png())

    assert reading is not None
    assert reading.votes == 3
    assert engine.calls == 3, "three judges; the panel replaces the ladder"


@pytest.mark.unit
def test_the_panel_overrules_a_hesitant_ladder_read_it_disagrees_with():
    engine = _ScriptedEngine(
        [
            (("K7XQ2",), (0.70,)),  # ladder
            (("6B5CJ",), (0.95,)),
            (("6B5CJ",), (0.95,)),
            (("6B5CJ",), (0.95,)),
        ]
    )
    panel = LocalOcrEngine(
        engine=engine,
        panel=True,
        variants=("raw",),
        panel_variants=("raw", "gray", "bin"),
        vote_share=0.5,
    )

    reading = panel.read(_png())

    assert reading is not None
    assert reading.text == "6B5CJ"


@pytest.mark.unit
def test_with_the_panel_off_the_ladder_still_answers_alone():
    engine = _ScriptedEngine([(("K7XQ2",), (0.70,))])
    panel = LocalOcrEngine(engine=engine, panel=False, variants=("raw",))

    reading = panel.read(_png())

    assert reading is not None and reading.text == "K7XQ2"
    assert engine.calls == 1


@pytest.mark.unit
def test_the_shipped_bar_refuses_a_unanimous_panel_with_one_confident_dissenter():
    """The precision default: 4 judges at 0.94 against one at 0.95 is 0.80."""
    engine = _ScriptedEngine(
        [
            (("K7XQ2",), (0.95,)),
            (("6B5CJ",), (0.94,)),
            (("6B5CJ",), (0.94,)),
            (("6B5CJ",), (0.94,)),
            (("6B5CJ",), (0.94,)),
        ]
    )
    panel = LocalOcrEngine(
        engine=engine,
        panel=True,
        variants=("raw",),
        panel_variants=("raw", "gray", "bin", "band", "sharp"),
    )

    outcome = panel.analyse(_png())

    assert ocr_engine.DEFAULT_VOTE_SHARE == pytest.approx(0.85)
    assert outcome.reading is None
    assert outcome.candidates[0].text == "6B5CJ"


@pytest.mark.unit
def test_a_empty_image_is_no_reading_and_no_inference():
    engine = _ScriptedEngine([(("K7XQ2",), (0.95,))])
    panel = LocalOcrEngine(engine=engine, panel=True)

    assert panel.analyse(b"").reading is None
    assert engine.calls == 0


@pytest.mark.unit
def test_the_detector_judge_runs_the_detecting_pipeline():
    """A reading named by the ``detect`` judge proves the second engine was used."""
    engine = _ScriptedEngine([((), ()), (("K7XQ2",), (0.95,)), (("K7XQ2",), (0.95,))])
    panel = LocalOcrEngine(
        engine=engine,
        panel=True,
        panel_variants=("raw", "gray", "detect"),
    )

    reading = panel.read(_png())

    assert reading is not None
    assert reading.variant == "detect"


# ── The module-level entry point ────────────────────────────────────────────


@pytest.mark.unit
def test_analyse_captcha_withholds_an_answer_the_form_already_rejected(monkeypatch):
    panel = _panel(
        [
            (("K7XQ2",), (0.95,)),
            (("K7XQ2",), (0.95,)),
            (("K7XQ2",), (0.95,)),
            ((), ()),
        ]
    )
    reset_engine(panel)
    monkeypatch.setattr(ocr_engine, "ocr_enabled", lambda: True)

    outcome = analyse_captcha(_png(), ["K7XQ2"])

    assert outcome.reading is None
    assert all(candidate.text != "K7XQ2" for candidate in outcome.candidates)


@pytest.mark.unit
def test_analyse_captcha_drops_rejected_candidates_from_the_shortlist(monkeypatch):
    panel = _panel(
        [
            (("K7XQ2",), (0.80,)),
            (("6B5CJ",), (0.80,)),
            (("6B5CJ",), (0.80,)),
            (("W4nQ7",), (0.80,)),
        ],
        ladder=(),
    )
    reset_engine(panel)
    monkeypatch.setattr(ocr_engine, "ocr_enabled", lambda: True)

    outcome = analyse_captcha(_png(), ["K7XQ2"])

    assert {candidate.text for candidate in outcome.candidates} == {"6B5CJ", "W4nQ7"}


@pytest.mark.unit
def test_analyse_captcha_is_silent_when_the_tier_is_off(monkeypatch):
    monkeypatch.setattr(ocr_engine, "ocr_enabled", lambda: False)

    outcome = analyse_captcha(_png(), [])

    assert outcome.reading is None and outcome.candidates == ()


# ── Configuration ───────────────────────────────────────────────────────────


@pytest.mark.unit
def test_the_shipped_tier_votes_by_default():
    assert DEFAULT_SHIPPED_PANEL is True
    reset_engine(None)
    assert get_engine().panel is True


@pytest.mark.unit
def test_the_environment_can_switch_the_shipped_panel_off(monkeypatch):
    monkeypatch.setenv(ocr_engine.ENV_PANEL, "0")
    reset_engine(None)

    assert shipped_panel() is False
    assert get_engine().panel is False


@pytest.mark.unit
def test_a_direct_engine_keeps_the_conservative_default():
    """Eleven inferences per image must never be a library caller's surprise."""
    assert LocalOcrEngine().panel is False


@pytest.mark.unit
def test_the_policy_is_read_from_the_environment(monkeypatch):
    monkeypatch.setenv(ocr_engine.ENV_PANEL, "1")
    monkeypatch.setenv(ocr_engine.ENV_VOTE_SHARE, "0.7")
    monkeypatch.setenv(ocr_engine.ENV_MIN_PANEL_VOTES, "3")

    engine = LocalOcrEngine()

    assert engine.panel is True
    assert engine.vote_share == pytest.approx(0.7)
    assert engine.min_panel_votes == 3


@pytest.mark.unit
def test_a_non_numeric_share_falls_back(monkeypatch):
    monkeypatch.setenv(ocr_engine.ENV_VOTE_SHARE, "high")

    assert LocalOcrEngine().vote_share == pytest.approx(ocr_engine.DEFAULT_VOTE_SHARE)


@pytest.mark.unit
def test_describe_reports_the_panel_configuration():
    reset_engine(LocalOcrEngine(panel=True))

    report = describe()

    assert report["panel"] is True
    assert report["vote_share"] == pytest.approx(ocr_engine.DEFAULT_VOTE_SHARE)
    assert report["min_panel_votes"] == ocr_engine.DEFAULT_MIN_PANEL_VOTES
    assert report["panel_variants"] == list(ocr_engine.PANEL_VARIANTS)


@pytest.mark.unit
def test_an_outcome_carries_its_votes():
    panel = _panel([(("K7XQ2",), (0.9,)), ((), ()), ((), ()), ((), ())])

    outcome = panel.analyse(_png())

    assert isinstance(outcome, PanelOutcome)
    assert len(outcome.votes) == 1
    assert outcome.votes[0] == JudgeVote("raw", "K7XQ2", 0.9)


@pytest.mark.unit
def test_a_candidate_serialises_its_evidence():
    candidate = OcrCandidate(text="K7XQ2", weight=1.8, votes=2, best_score=0.93, best_variant="bin")

    assert candidate.as_dict() == {
        "text": "K7XQ2",
        "votes": 2,
        "weight": 1.8,
        "best_score": 0.93,
        "variant": "bin",
    }
