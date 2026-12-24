"""Coverage for the puzzle-type router and its answer verifiers.

Every puzzle kind has a route plan, a vendor task mapping, an extension
capability and a structural verifier. These tests pin each of those tables and
the router's fall-through behaviour, because a wrong verifier is worse than a
refusal: it would type, click, or inject an answer the page never asked for.
"""

from __future__ import annotations

import base64
import struct

import pytest

from ai_captcha import puzzle_router as router
from ai_captcha.puzzle_router import (
    ALL_KINDS,
    KIND_AUDIO,
    KIND_AUTO,
    KIND_CLICK_ORDER,
    KIND_FUNCAPTCHA,
    KIND_GEETEST,
    KIND_HCAPTCHA,
    KIND_IMAGE_GRID,
    KIND_IMAGE_POINT,
    KIND_MATH,
    KIND_NUMERIC,
    KIND_RECAPTCHA_V2,
    KIND_RECAPTCHA_V3,
    KIND_ROTATE,
    KIND_SLIDER,
    KIND_TEXT_IMAGE,
    KIND_TURNSTILE,
    ROUTE_DECLINE,
    ROUTE_EXTENSION,
    ROUTE_LOCAL_OCR,
    ROUTE_LOCAL_VISION,
    ROUTE_VENDOR,
    Puzzle,
    PuzzleRouter,
    evaluate_arithmetic,
    extract_arithmetic_expression,
    normalize_vision_answer,
    png_dimensions,
    puzzle_from_config,
    puzzle_kind,
    required_capability,
    route_plan,
    vendor_task,
    verify_answer,
    vision_prompt,
)

pytestmark = pytest.mark.filesystem


def _png(width: int = 150, height: int = 50) -> bytes:
    """A PNG prefix carrying only the IHDR chunk the geometry reader needs."""
    return (
        b"\x89PNG\r\n\x1a\n"
        + struct.pack(">I", 13)
        + b"IHDR"
        + struct.pack(">II", width, height)
        + b"\x08\x02\x00\x00\x00"
        + b"\x00\x00\x00\x00"
    )


# ── Kind resolution ─────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("raw", "expected"),
    [
        ("6char_alphanum", KIND_TEXT_IMAGE),
        ("text_variable", KIND_TEXT_IMAGE),
        ("image_select", KIND_TEXT_IMAGE),
        ("ImageToText", KIND_TEXT_IMAGE),
        ("math", KIND_MATH),
        ("numbers", KIND_NUMERIC),
        ("grid", KIND_IMAGE_GRID),
        ("recaptcha_grid", KIND_IMAGE_GRID),
        ("click", KIND_IMAGE_POINT),
        ("order", KIND_CLICK_ORDER),
        ("jigsaw", KIND_SLIDER),
        ("rotation", KIND_ROTATE),
        ("audio", KIND_AUDIO),
        ("recaptcha", KIND_RECAPTCHA_V2),
        ("recaptcha_v3", KIND_RECAPTCHA_V3),
        ("hcaptcha", KIND_HCAPTCHA),
        ("cloudflare_turnstile", KIND_TURNSTILE),
        ("geetest", KIND_GEETEST),
        ("arkose", KIND_FUNCAPTCHA),
        ("auto", KIND_AUTO),
    ],
)
def test_aliases_resolve_to_canonical_kinds(raw, expected):
    assert puzzle_kind(raw) == expected


@pytest.mark.unit
def test_unknown_and_empty_kinds_fall_back_to_auto():
    assert puzzle_kind("") == KIND_AUTO
    assert puzzle_kind(None) == KIND_AUTO
    assert puzzle_kind("something-new") == KIND_AUTO


@pytest.mark.unit
def test_every_canonical_kind_has_a_route_plan():
    for kind in ALL_KINDS:
        assert route_plan(kind), kind


# ── Route plans ─────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_text_puzzles_try_the_free_local_tiers_first():
    assert route_plan(KIND_TEXT_IMAGE) == (
        ROUTE_LOCAL_OCR,
        ROUTE_LOCAL_VISION,
        ROUTE_VENDOR,
        ROUTE_EXTENSION,
    )
    assert route_plan(KIND_MATH)[0] == ROUTE_LOCAL_OCR
    assert route_plan(KIND_NUMERIC)[0] == ROUTE_LOCAL_OCR


@pytest.mark.unit
def test_visual_puzzles_start_at_the_vision_model():
    for kind in (KIND_IMAGE_GRID, KIND_IMAGE_POINT, KIND_CLICK_ORDER, KIND_SLIDER, KIND_ROTATE):
        assert route_plan(kind)[0] == ROUTE_LOCAL_VISION, kind


@pytest.mark.unit
def test_token_widgets_start_at_the_vendor():
    for kind in (
        KIND_RECAPTCHA_V2,
        KIND_RECAPTCHA_V3,
        KIND_HCAPTCHA,
        KIND_TURNSTILE,
        KIND_GEETEST,
        KIND_FUNCAPTCHA,
    ):
        assert route_plan(kind)[0] == ROUTE_VENDOR, kind


# ── Extension capabilities ──────────────────────────────────────────────────


@pytest.mark.unit
def test_capabilities_match_the_solver_catalogue():
    assert required_capability(KIND_TEXT_IMAGE) == "image_text"
    assert required_capability(KIND_NUMERIC) == "numeric_text"
    assert required_capability(KIND_IMAGE_GRID) == "image_grid"
    assert required_capability(KIND_IMAGE_POINT) == "image_grid"
    assert required_capability(KIND_SLIDER) == "slider"
    assert required_capability(KIND_RECAPTCHA_V2) == "recaptcha"
    assert required_capability(KIND_HCAPTCHA) == "hcaptcha"
    assert required_capability(KIND_TURNSTILE) == "turnstile"
    assert required_capability(KIND_GEETEST) is None
    assert required_capability(KIND_FUNCAPTCHA) is None


# ── Vendor task mapping ─────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("vendor", "kind", "task_type"),
    [
        ("capsolver", KIND_TEXT_IMAGE, "ImageToTextTask"),
        ("capsolver", KIND_RECAPTCHA_V2, "ReCaptchaV2TaskProxyLess"),
        ("capsolver", KIND_RECAPTCHA_V3, "ReCaptchaV3TaskProxyLess"),
        ("capsolver", KIND_HCAPTCHA, "HCaptchaTaskProxyLess"),
        ("capsolver", KIND_TURNSTILE, "AntiTurnstileTaskProxyLess"),
        ("capsolver", KIND_GEETEST, "GeeTestTaskProxyLess"),
        ("capsolver", KIND_FUNCAPTCHA, "FunCaptchaTaskProxyLess"),
        ("2captcha", KIND_RECAPTCHA_V2, "RecaptchaV2TaskProxyless"),
        ("2captcha", KIND_RECAPTCHA_V3, "RecaptchaV3TaskProxyless"),
        ("2captcha", KIND_HCAPTCHA, "HCaptchaTaskProxyless"),
        ("2captcha", KIND_TURNSTILE, "TurnstileTaskProxyless"),
        ("2captcha", KIND_GEETEST, "GeeTestTaskProxyless"),
        ("2captcha", KIND_FUNCAPTCHA, "FunCaptchaTaskProxyless"),
        ("anticaptcha", KIND_RECAPTCHA_V2, "RecaptchaV2TaskProxyless"),
        ("anticaptcha", KIND_TURNSTILE, "TurnstileTaskProxyless"),
        ("anticaptcha", KIND_FUNCAPTCHA, "FunCaptchaTaskProxyless"),
    ],
)
def test_vendor_task_types(vendor, kind, task_type):
    images = (b"\x89PNG",) if kind in (KIND_TEXT_IMAGE, KIND_MATH, KIND_NUMERIC) else ()
    puzzle = Puzzle(
        kind=kind,
        images=images,
        site_key="site-key",
        page_url="https://example.com/login",
    )
    task = vendor_task(vendor, puzzle)
    assert task is not None
    assert task[0] == task_type


@pytest.mark.unit
def test_image_text_task_carries_the_base64_body():
    puzzle = Puzzle.from_image(b"\x89PNG-body", kind=KIND_TEXT_IMAGE)
    task_type, params = vendor_task("capsolver", puzzle)
    assert task_type == "ImageToTextTask"
    assert params == {"body": base64.b64encode(b"\x89PNG-body").decode("ascii")}


@pytest.mark.unit
def test_widget_tasks_carry_the_page_url_and_site_key():
    puzzle = Puzzle(kind=KIND_RECAPTCHA_V2, site_key="key-1", page_url="https://example.com")
    task_type, params = vendor_task("capsolver", puzzle)
    assert task_type == "ReCaptchaV2TaskProxyLess"
    assert params == {"websiteURL": "https://example.com", "websiteKey": "key-1"}


@pytest.mark.unit
def test_recaptcha_v3_carries_action_and_score():
    puzzle = Puzzle(
        kind=KIND_RECAPTCHA_V3,
        site_key="key-1",
        page_url="https://example.com",
        action="login",
        min_score=0.7,
    )
    _, params = vendor_task("2captcha", puzzle)
    assert params["pageAction"] == "login"
    assert params["minScore"] == 0.7


@pytest.mark.unit
def test_turnstile_carries_its_metadata():
    puzzle = Puzzle(
        kind=KIND_TURNSTILE,
        site_key="0x4AAA",
        page_url="https://example.com",
        action="login",
        metadata={"cdata": "abc"},
    )
    _, params = vendor_task("capsolver", puzzle)
    assert params["metadata"] == {"action": "login", "cdata": "abc"}


@pytest.mark.unit
def test_geetest_uses_gt_and_challenge_or_captcha_id():
    v3 = Puzzle(
        kind=KIND_GEETEST,
        site_key="gt",
        page_url="https://example.com",
        metadata={"gt": "gt-value", "challenge": "challenge-value"},
    )
    _, params = vendor_task("capsolver", v3)
    assert params["gt"] == "gt-value"
    assert params["challenge"] == "challenge-value"

    v4 = Puzzle(
        kind=KIND_GEETEST,
        site_key="gt",
        page_url="https://example.com",
        metadata={"captchaId": "captcha-id", "riskType": "slide"},
    )
    _, params = vendor_task("capsolver", v4)
    assert params["captchaId"] == "captcha-id"
    assert params["riskType"] == "slide"


@pytest.mark.unit
def test_funcaptcha_sends_website_public_key():
    puzzle = Puzzle(
        kind=KIND_FUNCAPTCHA,
        site_key="public-key",
        page_url="https://example.com",
        metadata={"data": "blob"},
    )
    _, params = vendor_task("anticaptcha", puzzle)
    assert params["websitePublicKey"] == "public-key"
    assert params["data"] == "blob"


@pytest.mark.unit
def test_a_widget_without_its_parameters_has_no_vendor_task():
    assert vendor_task("capsolver", Puzzle(kind=KIND_RECAPTCHA_V2)) is None
    assert vendor_task("capsolver", Puzzle(kind=KIND_RECAPTCHA_V2, site_key="k")) is None
    assert vendor_task("capsolver", Puzzle(kind=KIND_TEXT_IMAGE)) is None


@pytest.mark.unit
def test_a_standalone_visual_puzzle_has_no_vendor_task():
    for kind in (KIND_IMAGE_GRID, KIND_IMAGE_POINT, KIND_CLICK_ORDER, KIND_SLIDER, KIND_ROTATE):
        puzzle = Puzzle(kind=kind, site_key="k", page_url="https://example.com")
        assert vendor_task("capsolver", puzzle) is None, kind


@pytest.mark.unit
def test_a_grid_inside_a_widget_uses_the_widget_task():
    puzzle = Puzzle(
        kind=KIND_IMAGE_GRID,
        widget=KIND_RECAPTCHA_V2,
        site_key="site-key",
        page_url="https://example.com",
        grid_rows=3,
        grid_cols=3,
    )
    task = vendor_task("capsolver", puzzle)
    assert task is not None
    assert task[0] == "ReCaptchaV2TaskProxyLess"
    assert task[1]["websiteKey"] == "site-key"


@pytest.mark.unit
def test_an_unknown_vendor_has_no_task():
    puzzle = Puzzle(kind=KIND_RECAPTCHA_V2, site_key="k", page_url="https://example.com")
    assert vendor_task("mystery", puzzle) is None


# ── PNG geometry ────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_png_dimensions_reads_the_ihdr_chunk():
    assert png_dimensions(_png(150, 50)) == (150, 50)
    assert png_dimensions(_png(320, 240)) == (320, 240)


@pytest.mark.unit
def test_png_dimensions_rejects_non_png_data():
    assert png_dimensions(b"") == (0, 0)
    assert png_dimensions(b"not a png at all, really not") == (0, 0)
    assert png_dimensions(b"\x89PNG\r\n\x1a\n" + b"\x00" * 8) == (0, 0)


# ── Arithmetic ──────────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("expression", "expected"),
    [
        ("3 + 4", 7),
        ("10 - 3", 7),
        ("6 * 7", 42),
        ("8 / 2", 4),
        ("2 + 3 * 4", 14),
        ("(2 + 3) * 4", 20),
        ("7 - 2 - 1", 4),
        ("-5 + 9", 4),
        ("3 x 4", 12),
        ("12 ÷ 4", 3),
    ],
)
def test_evaluate_arithmetic(expression, expected):
    assert evaluate_arithmetic(expression) == expected


@pytest.mark.unit
@pytest.mark.parametrize("expression", ["", "7 / 2", "4 / 0", "2 +", "(2 + 3", "abc", "2 ^ 3"])
def test_evaluate_arithmetic_rejects_what_it_cannot_prove(expression):
    assert evaluate_arithmetic(expression) is None


@pytest.mark.unit
def test_extract_arithmetic_expression_finds_the_prompt_expression():
    assert extract_arithmetic_expression("3 + 4 = ?") == "3 + 4"
    assert extract_arithmetic_expression("What is 7 × 6?") == "7 * 6"
    assert extract_arithmetic_expression("12 - 5") == "12 - 5"
    assert extract_arithmetic_expression("Type the characters") is None
    assert extract_arithmetic_expression("") is None


# ── Verifiers ───────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_text_verifier_accepts_a_clean_reading():
    puzzle = Puzzle(kind=KIND_TEXT_IMAGE, expected_length=5)
    result = verify_answer(puzzle, " K7-XQ2 ")
    assert result.ok
    assert result.value == "K7XQ2"


@pytest.mark.unit
def test_text_verifier_rejects_wrong_length_charset_and_rejected_answers():
    puzzle = Puzzle(kind=KIND_TEXT_IMAGE, expected_length=5)
    assert not verify_answer(puzzle, "K7XQ").ok
    assert not verify_answer(puzzle, "").ok
    assert not verify_answer(puzzle, "K7XQ2EXTRA").ok

    digits = Puzzle(kind=KIND_TEXT_IMAGE, charset="0123456789")
    assert digits and verify_answer(digits, "12345").ok
    assert not verify_answer(digits, "12A45").ok

    rejected = Puzzle(kind=KIND_TEXT_IMAGE, previous=("k7xq2",))
    assert not verify_answer(rejected, "K7XQ2").ok


@pytest.mark.unit
def test_math_verifier_checks_the_arithmetic():
    puzzle = Puzzle(kind=KIND_MATH, prompt="3 + 4 = ?")
    assert verify_answer(puzzle, "7").ok
    assert not verify_answer(puzzle, "8").ok
    assert not verify_answer(puzzle, "seven").ok
    assert not verify_answer(puzzle, "").ok


@pytest.mark.unit
def test_math_verifier_evaluates_an_expression_reading():
    puzzle = Puzzle(kind=KIND_MATH, prompt="3 + 4 = ?")
    result = verify_answer(puzzle, "3 + 4 = ?")
    assert result.ok
    assert result.value == "7"
    assert not verify_answer(puzzle, "3 + 5 = ?").ok
    assert not verify_answer(puzzle, "3 +").ok


@pytest.mark.unit
def test_math_verifier_without_an_expression_accepts_digits_and_expressions():
    puzzle = Puzzle(kind=KIND_MATH, prompt="Enter the result")
    assert verify_answer(puzzle, "42").ok
    assert verify_answer(puzzle, "4x2").value == "8"
    assert not verify_answer(puzzle, "4x").ok


@pytest.mark.unit
def test_numeric_verifier_accepts_digits_only():
    puzzle = Puzzle(kind=KIND_NUMERIC, expected_length=4)
    assert verify_answer(puzzle, " 4821 ").ok
    assert not verify_answer(puzzle, "482").ok
    assert not verify_answer(puzzle, "48a1").ok


@pytest.mark.unit
def test_grid_verifier_accepts_indices_inside_the_grid():
    puzzle = Puzzle(kind=KIND_IMAGE_GRID, grid_rows=3, grid_cols=3, expected_count=3)
    result = verify_answer(puzzle, "[0, 4, 8]")
    assert result.ok
    assert result.value == [0, 4, 8]
    assert verify_answer(puzzle, "0, 4, 8").value == [0, 4, 8]
    assert verify_answer(puzzle, {"indices": [0, 4, 8]}).value == [0, 4, 8]


@pytest.mark.unit
def test_grid_verifier_rejects_out_of_range_duplicates_and_wrong_count():
    puzzle = Puzzle(kind=KIND_IMAGE_GRID, grid_rows=3, grid_cols=3, expected_count=3)
    assert not verify_answer(puzzle, "[0, 4, 9]").ok
    assert not verify_answer(puzzle, "[0, 4, 4]").ok
    assert not verify_answer(puzzle, "[0, 4]").ok
    assert not verify_answer(puzzle, "[]").ok
    assert not verify_answer(puzzle, "no idea").ok


@pytest.mark.unit
def test_grid_verifier_honours_a_one_based_prompt():
    puzzle = Puzzle(kind=KIND_IMAGE_GRID, grid_rows=2, grid_cols=2, grid_base=1, expected_count=2)
    result = verify_answer(puzzle, "[1, 4]")
    assert result.ok
    assert result.value == [0, 3]
    assert not verify_answer(puzzle, "[0, 3]").ok


@pytest.mark.unit
def test_grid_verifier_needs_a_grid_size():
    puzzle = Puzzle(kind=KIND_IMAGE_GRID)
    assert not verify_answer(puzzle, "[0]").ok


@pytest.mark.unit
def test_point_verifier_accepts_points_inside_the_image():
    puzzle = Puzzle(kind=KIND_IMAGE_POINT, images=(_png(150, 50),), expected_count=2)
    result = verify_answer(puzzle, "[[10, 20], [140, 49]]")
    assert result.ok
    assert result.value == [[10, 20], [140, 49]]
    single = Puzzle(kind=KIND_IMAGE_POINT, images=(_png(150, 50),), expected_count=1)
    assert verify_answer(single, {"points": [{"x": 5, "y": 6}]}).value == [[5, 6]]
    assert verify_answer(puzzle, "(10, 20), (30, 40)").value == [[10, 20], [30, 40]]


@pytest.mark.unit
def test_point_verifier_rejects_points_outside_the_image_and_duplicates():
    puzzle = Puzzle(kind=KIND_IMAGE_POINT, images=(_png(150, 50),), expected_count=2)
    assert not verify_answer(puzzle, "[[150, 20], [10, 10]]").ok
    assert not verify_answer(puzzle, "[[10, 20], [10, 21]]").ok
    assert not verify_answer(puzzle, "[[10, 20]]").ok
    assert not verify_answer(puzzle, "[]").ok


@pytest.mark.unit
def test_point_verifier_needs_the_image_size():
    puzzle = Puzzle(kind=KIND_IMAGE_POINT, expected_count=1)
    assert not verify_answer(puzzle, "[[10, 20]]").ok


@pytest.mark.unit
def test_click_order_verifier_preserves_the_order():
    puzzle = Puzzle(kind=KIND_CLICK_ORDER, grid_rows=2, grid_cols=3, expected_count=3)
    result = verify_answer(puzzle, "[4, 0, 2]")
    assert result.ok
    assert result.value == [4, 0, 2]
    assert not verify_answer(puzzle, "[4, 4, 0]").ok
    assert not verify_answer(puzzle, "[4, 0]").ok
    assert not verify_answer(puzzle, "[4, 0, 6]").ok


@pytest.mark.unit
def test_click_order_verifier_bounds_indices_without_a_grid():
    puzzle = Puzzle(kind=KIND_CLICK_ORDER, expected_count=3)
    assert verify_answer(puzzle, "[1, 0, 2]").ok
    assert not verify_answer(puzzle, "[1, 4, 0]").ok
    assert not verify_answer(puzzle, "[1, 4, 0, -1000]").ok
    assert not verify_answer(puzzle, "[-1, 0, 2]").ok


@pytest.mark.unit
def test_click_order_verifier_accepts_points():
    puzzle = Puzzle(kind=KIND_CLICK_ORDER, images=(_png(100, 100),), expected_count=2)
    result = verify_answer(puzzle, "[[10, 10], [90, 90]]")
    assert result.ok
    assert result.value == [[10, 10], [90, 90]]
    assert not verify_answer(puzzle, "[[10, 10], [10, 11]]").ok


@pytest.mark.unit
def test_slider_verifier_checks_the_offset():
    puzzle = Puzzle(kind=KIND_SLIDER, track_width=300)
    assert verify_answer(puzzle, '{"offset": 120}').value == 120
    assert verify_answer(puzzle, "120").value == 120
    assert not verify_answer(puzzle, '{"offset": 0}').ok
    assert not verify_answer(puzzle, '{"offset": -5}').ok
    assert not verify_answer(puzzle, '{"offset": 301}').ok
    assert not verify_answer(puzzle, '{"offset": 300}').ok
    assert not verify_answer(puzzle, "no offset").ok


@pytest.mark.unit
def test_slider_verifier_falls_back_to_the_image_width():
    puzzle = Puzzle(kind=KIND_SLIDER, images=(_png(200, 60),))
    assert verify_answer(puzzle, '{"offset": 150}').ok
    assert not verify_answer(puzzle, '{"offset": 250}').ok


@pytest.mark.unit
def test_rotate_verifier_normalizes_the_angle():
    puzzle = Puzzle(kind=KIND_ROTATE)
    assert verify_answer(puzzle, '{"angle": 90}').value == 90
    assert verify_answer(puzzle, '{"angle": -45}').value == -45
    assert verify_answer(puzzle, '{"angle": 370}').value == 10
    assert not verify_answer(puzzle, '{"angle": 0}').ok
    assert not verify_answer(puzzle, '{"angle": 360}').ok
    assert not verify_answer(puzzle, "upright").ok


@pytest.mark.unit
def test_audio_verifier_checks_the_transcript():
    puzzle = Puzzle(kind=KIND_AUDIO)
    assert verify_answer(puzzle, "hello world").value == "helloworld"
    assert not verify_answer(puzzle, "").ok
    assert not verify_answer(puzzle, "x" * 30).ok


@pytest.mark.unit
def test_token_verifiers_check_prefix_and_length():
    recaptcha = Puzzle(kind=KIND_RECAPTCHA_V2)
    assert verify_answer(recaptcha, "03A" + "x" * 100).ok
    assert not verify_answer(recaptcha, "short").ok
    assert not verify_answer(recaptcha, "zzz" + "x" * 100).ok
    assert verify_answer(recaptcha, {"gRecaptchaResponse": "03A" + "x" * 100}).ok

    hcaptcha = Puzzle(kind=KIND_HCAPTCHA)
    assert verify_answer(hcaptcha, "P1_" + "x" * 80).ok
    assert verify_answer(hcaptcha, "E0_" + "x" * 80).ok
    assert not verify_answer(hcaptcha, "03A" + "x" * 80).ok

    turnstile = Puzzle(kind=KIND_TURNSTILE)
    assert verify_answer(turnstile, "0." + "x" * 100).ok
    assert not verify_answer(turnstile, "03A" + "x" * 100).ok

    funcaptcha = Puzzle(kind=KIND_FUNCAPTCHA)
    assert verify_answer(funcaptcha, "x" * 30).ok
    assert not verify_answer(funcaptcha, "short").ok


@pytest.mark.unit
def test_geetest_verifier_accepts_v3_and_v4_solutions():
    puzzle = Puzzle(kind=KIND_GEETEST)
    v3 = {"geetest_challenge": "c", "geetest_validate": "v", "geetest_seccode": "s"}
    assert verify_answer(puzzle, v3).ok
    assert verify_answer(puzzle, v3).value == v3
    v4 = {"lot_number": "l", "captcha_output": "o", "pass_token": "t", "gen_time": "g"}
    assert verify_answer(puzzle, v4).ok
    assert not verify_answer(puzzle, {"geetest_challenge": "c"}).ok
    assert not verify_answer(puzzle, "not an object").ok


@pytest.mark.unit
def test_auto_accepts_any_text_like_answer():
    puzzle = Puzzle(kind=KIND_AUTO)
    assert verify_answer(puzzle, "K7XQ2").ok
    assert not verify_answer(puzzle, "").ok


# ── Vision prompts ──────────────────────────────────────────────────────────


@pytest.mark.unit
def test_vision_prompts_carry_the_instruction_and_the_shape():
    grid = Puzzle(kind=KIND_IMAGE_GRID, prompt="Select all buses", grid_rows=3, grid_cols=3)
    prompt = vision_prompt(grid)
    assert "Select all buses" in prompt
    assert "3x3" in prompt
    assert "JSON list" in prompt
    assert "for example" not in prompt

    point = Puzzle(kind=KIND_IMAGE_POINT, prompt="Click the cat")
    assert "Click the cat" in vision_prompt(point)
    assert "[x, y]" in vision_prompt(point)
    assert "0-1000" in vision_prompt(point)
    assert "for example" not in vision_prompt(point)

    order = Puzzle(kind=KIND_CLICK_ORDER, prompt="Click the circles in order from 1 to 3.")
    assert "0-1000" in vision_prompt(order)
    assert "click order" in vision_prompt(order)

    slider = Puzzle(kind=KIND_SLIDER)
    assert '"offset"' in vision_prompt(slider)
    assert "pixels" in vision_prompt(slider)
    assert "400 pixel wide" in vision_prompt(Puzzle(kind=KIND_SLIDER, track_width=400))
    assert "300 pixel wide" in vision_prompt(Puzzle(kind=KIND_SLIDER, images=(_png(300, 60),)))
    rotate = Puzzle(kind=KIND_ROTATE)
    assert '"tail"' in vision_prompt(rotate)
    assert '"tip"' in vision_prompt(rotate)
    assert "0-1000" in vision_prompt(rotate)
    assert "arithmetic" in vision_prompt(Puzzle(kind=KIND_MATH))
    assert "number" in vision_prompt(Puzzle(kind=KIND_NUMERIC))


@pytest.mark.unit
def test_normalize_vision_answer_scales_normalized_coordinates_to_pixels():
    point = Puzzle(kind=KIND_IMAGE_POINT, images=(_png(300, 200),))
    assert normalize_vision_answer(point, "[[500, 500]]") == [[150, 100]]
    assert normalize_vision_answer(point, '{"points": [[1000, 1000]]}') == [[300, 200]]
    assert normalize_vision_answer(point, "no points") == "no points"

    order = Puzzle(kind=KIND_CLICK_ORDER, images=(_png(400, 200),))
    assert normalize_vision_answer(order, "[[250, 250], [750, 750]]") == [[100, 50], [300, 150]]
    assert normalize_vision_answer(order, "[2, 0, 1]") == "[2, 0, 1]"

    slider = Puzzle(kind=KIND_SLIDER, images=(_png(300, 60),), track_width=300)
    assert normalize_vision_answer(slider, '{"offset": 87}') == '{"offset": 87}'

    rotate = Puzzle(kind=KIND_ROTATE, images=(_png(200, 200),))
    assert normalize_vision_answer(rotate, '{"tail": [500, 500], "tip": [1000, 500]}') == {
        "angle": 90.0
    }
    assert normalize_vision_answer(rotate, '{"tail": [500, 500], "tip": [500, 0]}') == {
        "angle": 0.0
    }
    assert normalize_vision_answer(rotate, '{"angle": -45}') == '{"angle": -45}'
    assert normalize_vision_answer(rotate, "upright") == "upright"

    grid = Puzzle(kind=KIND_IMAGE_GRID, images=(_png(300, 300),), grid_rows=3, grid_cols=3)
    assert normalize_vision_answer(grid, "[0, 4, 8]") == "[0, 4, 8]"


@pytest.mark.unit
def test_parse_points_accepts_pointing_objects_and_orders_by_label():
    raw = (
        '[{"point_2d": [300, 400], "label": "2"}, '
        '{"point_2d": [100, 200], "label": "1"}]'
    )
    assert router._parse_points(raw) == [(100, 200), (300, 400)]
    assert router._parse_points('[{"point": [10, 20]}]') == [(10, 20)]


# ── Router ──────────────────────────────────────────────────────────────────


class _Extension:
    """A minimal extension-solver stand-in with one capability."""

    def __init__(self, capability, answer=None):
        self.capability = capability
        self.answer = answer
        self.calls = 0

    def solve(self, puzzle):
        self.calls += 1
        return self.answer


@pytest.mark.unit
def test_the_router_returns_the_first_verified_route():
    calls = []
    router_ = PuzzleRouter(
        ocr_reader=lambda image: calls.append("ocr") or "K7XQ2",
        vision_reader=lambda puzzle, prompt: calls.append("vision") or "WRONG",
        vendor_solver=lambda task_type, params: calls.append("vendor") or "WRONG",
    )
    answer = router_.solve(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert answer.solved
    assert answer.route == ROUTE_LOCAL_OCR
    assert answer.answer == "K7XQ2"
    assert calls == ["ocr"]
    assert answer.attempts[0].ok


@pytest.mark.unit
def test_the_router_falls_through_to_the_vision_model():
    router_ = PuzzleRouter(
        ocr_reader=lambda image: None,
        vision_reader=lambda puzzle, prompt: "K7XQ2",
    )
    answer = router_.solve(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert answer.route == ROUTE_LOCAL_VISION
    assert answer.answer == "K7XQ2"
    assert [attempt.route for attempt in answer.attempts] == [ROUTE_LOCAL_OCR, ROUTE_LOCAL_VISION]
    assert not answer.attempts[0].ok


@pytest.mark.unit
def test_the_router_falls_through_to_the_vendor_with_the_right_task():
    seen = {}

    def vendor(task_type, params):
        seen["task_type"] = task_type
        seen["params"] = params
        return "03A" + "x" * 100

    router_ = PuzzleRouter(
        vision_reader=lambda puzzle, prompt: "not a token",
        vendor_solver=vendor,
        vendor_name="capsolver",
    )
    puzzle = Puzzle(kind=KIND_RECAPTCHA_V2, site_key="site-key", page_url="https://example.com")
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_VENDOR
    assert answer.answer.startswith("03A")
    assert seen["task_type"] == "ReCaptchaV2TaskProxyLess"
    assert seen["params"]["websiteKey"] == "site-key"


@pytest.mark.unit
def test_the_router_uses_the_extension_solver_when_its_capability_matches():
    extension = _Extension("image_grid", "[0, 4, 8]")
    router_ = PuzzleRouter(
        vision_reader=lambda puzzle, prompt: "no idea",
        extension_solver=extension,
    )
    puzzle = Puzzle(kind=KIND_IMAGE_GRID, grid_rows=3, grid_cols=3, expected_count=3)
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_EXTENSION
    assert answer.answer == [0, 4, 8]
    assert extension.calls == 1


@pytest.mark.unit
def test_the_router_skips_an_extension_with_the_wrong_capability():
    extension = _Extension("slider", "120")
    router_ = PuzzleRouter(
        vision_reader=lambda puzzle, prompt: None,
        extension_solver=extension,
    )
    puzzle = Puzzle(kind=KIND_IMAGE_GRID, grid_rows=3, grid_cols=3, expected_count=3)
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_DECLINE
    assert extension.calls == 0


@pytest.mark.unit
def test_a_raising_route_does_not_stop_the_next_one():
    def broken(image):
        raise RuntimeError("engine crashed")

    router_ = PuzzleRouter(ocr_reader=broken, vision_reader=lambda puzzle, prompt: "K7XQ2")
    answer = router_.solve(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert answer.route == ROUTE_LOCAL_VISION
    assert "raised" in answer.attempts[0].detail


@pytest.mark.unit
def test_every_route_declining_returns_a_decline():
    router_ = PuzzleRouter(
        ocr_reader=lambda image: None,
        vision_reader=lambda puzzle, prompt: None,
        vendor_solver=lambda task_type, params: None,
    )
    answer = router_.solve(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert not answer.solved
    assert answer.route == ROUTE_DECLINE
    assert answer.answer is None
    assert len(answer.attempts) == 3


@pytest.mark.unit
def test_model_confirmation_gates_the_ocr_route():
    puzzle = Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE)
    disagreeing = PuzzleRouter(
        ocr_reader=lambda image: "K7XQ2",
        vision_reader=lambda puzzle, prompt: "K7XQ2",
        confirmer=lambda image, expected: False,
        require_model=True,
    )
    answer = disagreeing.solve(puzzle)
    assert answer.route == ROUTE_LOCAL_VISION
    assert "model disagreed" in answer.attempts[0].detail

    agreeing = PuzzleRouter(
        ocr_reader=lambda image: "K7XQ2",
        confirmer=lambda image, expected: True,
        require_model=True,
    )
    assert agreeing.solve(puzzle).route == ROUTE_LOCAL_OCR

    unavailable = PuzzleRouter(
        ocr_reader=lambda image: "K7XQ2",
        confirmer=lambda image, expected: None,
        require_model=True,
    )
    assert unavailable.solve(puzzle).route == ROUTE_DECLINE


@pytest.mark.unit
def test_the_router_rejects_a_rejected_answer_and_takes_the_next_route():
    router_ = PuzzleRouter(
        ocr_reader=lambda image: "K7XQ2",
        vision_reader=lambda puzzle, prompt: "A9BD4",
    )
    puzzle = Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE, previous=("K7XQ2",))
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_LOCAL_VISION
    assert answer.answer == "A9BD4"


@pytest.mark.unit
def test_the_router_solves_a_grid_through_the_vision_model():
    router_ = PuzzleRouter(vision_reader=lambda puzzle, prompt: '{"indices": [0, 4, 8]}')
    puzzle = Puzzle(
        kind=KIND_IMAGE_GRID,
        images=(_png(300, 300),),
        prompt="Select all buses",
        grid_rows=3,
        grid_cols=3,
        expected_count=3,
    )
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_LOCAL_VISION
    assert answer.answer == [0, 4, 8]


@pytest.mark.unit
def test_the_router_declines_a_grid_the_model_got_wrong():
    router_ = PuzzleRouter(vision_reader=lambda puzzle, prompt: "[0, 4, 99]")
    puzzle = Puzzle(
        kind=KIND_IMAGE_GRID,
        images=(_png(300, 300),),
        grid_rows=3,
        grid_cols=3,
        expected_count=3,
    )
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_DECLINE
    assert "outside the grid" in answer.attempts[0].detail


@pytest.mark.unit
def test_the_router_solves_a_slider_and_a_rotate_puzzle():
    slider = PuzzleRouter(vision_reader=lambda puzzle, prompt: '{"offset": 87}')
    answer = slider.solve(
        Puzzle(kind=KIND_SLIDER, images=(_png(300, 60),), track_width=300)
    )
    assert answer.answer == 87

    rotate = PuzzleRouter(vision_reader=lambda puzzle, prompt: '{"angle": -90}')
    answer = rotate.solve(Puzzle(kind=KIND_ROTATE, images=(_png(200, 200),)))
    assert answer.answer == -90


@pytest.mark.unit
def test_the_router_scales_a_vision_point_answer_to_pixels():
    router_ = PuzzleRouter(vision_reader=lambda puzzle, prompt: "[[500, 500]]")
    puzzle = Puzzle(
        kind=KIND_IMAGE_POINT,
        images=(_png(300, 200),),
        prompt="Click the star.",
        expected_count=1,
    )
    answer = router_.solve(puzzle)
    assert answer.route == ROUTE_LOCAL_VISION
    assert answer.answer == [[150, 100]]


@pytest.mark.unit
def test_the_router_solves_a_math_puzzle_and_rejects_a_wrong_sum():
    good = PuzzleRouter(ocr_reader=lambda image: "7")
    answer = good.solve(Puzzle.from_image(b"png", kind=KIND_MATH, prompt="3 + 4 = ?"))
    assert answer.route == ROUTE_LOCAL_OCR
    assert answer.answer == "7"

    bad = PuzzleRouter(ocr_reader=lambda image: "8")
    answer = bad.solve(Puzzle.from_image(b"png", kind=KIND_MATH, prompt="3 + 4 = ?"))
    assert answer.route == ROUTE_DECLINE
    assert "8 != 7" in answer.attempts[0].detail


# ── Config bridge ───────────────────────────────────────────────────────────


@pytest.mark.unit
def test_puzzle_from_config_reads_the_converter_keys():
    puzzle = puzzle_from_config(
        {
            "captcha_type": "hcaptcha",
            "captcha_sitekey": "site-key",
            "captcha_pageurl": "https://example.com/login",
            "captcha_enterprise": "True",
            "captcha_grid_rows": 3,
            "captcha_grid_cols": 3,
            "captcha_expected_count": 2,
            "captcha_widget": "hcaptcha",
            "rqdata": "rq",
        }
    )
    assert puzzle.kind == KIND_HCAPTCHA
    assert puzzle.site_key == "site-key"
    assert puzzle.page_url == "https://example.com/login"
    assert puzzle.enterprise is True
    assert puzzle.grid_rows == 3
    assert puzzle.grid_cols == 3
    assert puzzle.expected_count == 2
    assert puzzle.widget == "hcaptcha"
    assert puzzle.metadata["rqdata"] == "rq"


@pytest.mark.unit
def test_puzzle_from_config_maps_image_select_to_text_image():
    puzzle = puzzle_from_config({"captcha_type": "image_select"})
    assert puzzle.kind == KIND_TEXT_IMAGE


# ── Dispatcher integration ──────────────────────────────────────────────────


class _VendorStub:
    """A vendor client stand-in that records the task it was asked to solve."""

    def __init__(self, answer):
        self.answer = answer
        self.calls = []

    def solve(self, task_type, **kwargs):
        self.calls.append((task_type, kwargs))
        return self.answer


@pytest.fixture()
def dispatcher_tiers(monkeypatch):
    from ai_captcha import claude_proxy_bridge, ocr_engine

    state = {"ocr": None, "vision": None, "confirm": None}
    log = {"vision": [], "confirm": []}
    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): state["ocr"])

    def fake_vision(image, prompt, **kwargs):
        log["vision"].append((prompt, kwargs))
        return state["vision"]

    def fake_confirm(image, expected, **kwargs):
        log["confirm"].append((expected, kwargs))
        return state["confirm"]

    monkeypatch.setattr(claude_proxy_bridge, "read_puzzle_with_model", fake_vision)
    monkeypatch.setattr(claude_proxy_bridge, "confirm_with_model", fake_confirm)
    return state, log


@pytest.mark.unit
def test_the_dispatcher_solves_a_text_puzzle_through_the_router(dispatcher_tiers):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    state, _log = dispatcher_tiers
    state["ocr"] = "K7XQ2"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    answer = dispatcher.solve_puzzle(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert answer.solved
    assert answer.route == ROUTE_LOCAL_OCR
    assert answer.answer == "K7XQ2"


@pytest.mark.unit
def test_the_dispatcher_solves_a_grid_puzzle_with_the_vision_model(dispatcher_tiers):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    state, log = dispatcher_tiers
    state["vision"] = '{"indices": [0, 4, 8]}'
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    puzzle = Puzzle(
        kind=KIND_IMAGE_GRID,
        images=(_png(300, 300),),
        prompt="Select all buses",
        grid_rows=3,
        grid_cols=3,
        expected_count=3,
    )
    answer = dispatcher.solve_puzzle(puzzle)
    assert answer.solved
    assert answer.route == ROUTE_LOCAL_VISION
    assert answer.answer == [0, 4, 8]
    assert "Select all buses" in log["vision"][0][0]


@pytest.mark.unit
def test_the_dispatcher_sends_a_token_widget_to_the_vendor(dispatcher_tiers):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    vendor = _VendorStub("03A" + "x" * 100)
    dispatcher.api = vendor
    puzzle = Puzzle(kind=KIND_RECAPTCHA_V2, site_key="site-key", page_url="https://example.com")
    answer = dispatcher.solve_puzzle(puzzle)
    assert answer.solved
    assert answer.route == ROUTE_VENDOR
    assert vendor.calls[0][0] == "ReCaptchaV2TaskProxyLess"
    assert vendor.calls[0][1]["websiteKey"] == "site-key"


@pytest.mark.unit
def test_the_dispatcher_confirms_a_text_puzzle_when_required(dispatcher_tiers):
    from ai_captcha.captcha_dispatcher import CaptchaDispatcher

    state, log = dispatcher_tiers
    state["ocr"] = "K7XQ2"
    state["confirm"] = False
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=True)
    answer = dispatcher.solve_puzzle(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert not answer.solved
    assert log["confirm"][0][0] == "K7XQ2"

    state["confirm"] = True
    answer = dispatcher.solve_puzzle(Puzzle.from_image(b"png", kind=KIND_TEXT_IMAGE))
    assert answer.solved
    assert answer.route == ROUTE_LOCAL_OCR
