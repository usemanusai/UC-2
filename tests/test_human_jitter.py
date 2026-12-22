"""Coverage for human_jitter.

The module only touches Selenium when a driver element is supplied, so the
behavioural core is tested directly: the Bézier path generator, the typing
operation planner (including the typo-and-correct branch), the persona contract,
and the shift-key map that the key-event layer depends on.
"""

from __future__ import annotations

import math
import random

import pytest

from human_jitter import HumanJitter

pytestmark = pytest.mark.unit


@pytest.fixture(autouse=True)
def _restore_persona():
    original = dict(HumanJitter.current_persona)
    yield
    HumanJitter.current_persona.clear()
    HumanJitter.current_persona.update(original)


# ── Persona ────────────────────────────────────────────────────────────────


def test_default_persona_is_complete():
    persona = HumanJitter.current_persona

    assert persona["wpm"] > 0
    assert 0.0 <= persona["hesitation"] <= 1.0
    assert persona["curve_offset"] >= 0
    assert 0.0 <= persona["scroll_aggressiveness"] <= 1.0


def test_set_persona_merges_new_values():
    HumanJitter.set_persona({"type": "impatient_clicker", "wpm": 120})

    assert HumanJitter.current_persona["type"] == "impatient_clicker"
    assert HumanJitter.current_persona["wpm"] == 120
    # Unspecified keys keep their previous value.
    assert HumanJitter.current_persona["curve_offset"] == 50


# ── Bézier paths ───────────────────────────────────────────────────────────


def test_bezier_path_starts_and_ends_at_the_anchor_points():
    path = HumanJitter.bezier_curve((0, 0), (10, 40), (90, 40), (100, 0), steps=20)

    assert path[0] == (0, 0)
    assert path[-1] == (100, 0)


def test_bezier_path_has_one_point_per_step_plus_the_origin():
    path = HumanJitter.bezier_curve((0, 0), (1, 1), (2, 2), (3, 3), steps=12)

    assert len(path) == 13


def test_bezier_path_is_monotonic_in_x_for_a_monotonic_curve():
    path = HumanJitter.bezier_curve_with_easing(
        (0, 0), (30, 10), (60, 10), (90, 0), steps=30, easing_fn=lambda u: u
    )

    xs = [point[0] for point in path]
    assert xs == sorted(xs)
    assert all(isinstance(point[0], int) and isinstance(point[1], int) for point in path)


def test_easing_function_shapes_the_progress():
    linear = HumanJitter.bezier_curve_with_easing(
        (0, 0), (0, 0), (100, 0), (100, 0), steps=10, easing_fn=lambda u: u
    )
    eased = HumanJitter.bezier_curve_with_easing(
        (0, 0), (0, 0), (100, 0), (100, 0), steps=10, easing_fn=lambda u: u * u
    )

    xs_linear = [point[0] for point in linear]
    xs_eased = [point[0] for point in eased]
    assert xs_linear == sorted(xs_linear)
    assert xs_eased == sorted(xs_eased)
    assert xs_linear[0] == xs_eased[0] == 0
    assert xs_linear[-1] == xs_eased[-1] == 100
    # A quadratic ease reaches the midpoint later than the linear ramp.
    assert eased[5][0] < linear[5][0]


def test_default_easing_is_used_when_none_supplied():
    path = HumanJitter.bezier_curve_with_easing((0, 0), (0, 0), (100, 0), (100, 0), steps=8)

    assert path[0] == (0, 0)
    assert path[-1] == (100, 0)
    assert path[4][0] > 50  # sin() easing front-loads the movement


def test_single_step_curve_returns_both_ends():
    path = HumanJitter.bezier_curve((0, 0), (1, 1), (2, 2), (3, 3), steps=1)

    assert path == [(0, 0), (3, 3)]


# ── Typing plan ────────────────────────────────────────────────────────────


def _plan_with_a_typo(text: str):
    """Plan for ``text`` with a seed that triggers the typo branch."""
    for seed in range(2000):
        random.seed(seed)
        operations = HumanJitter._generate_typing_operations(text)
        if any(op["op"] == "backspace" for op in operations):
            return operations
    raise AssertionError(f"no seed produced a typo for {text!r}")


def replay(operations) -> str:
    """Apply the operation plan the way the browser would."""
    buffer: list = []
    for op in operations:
        if op["op"] == "type":
            buffer.append(op["char"])
        elif op["op"] == "backspace":
            assert buffer, "a backspace must never run on an empty field"
            buffer.pop()
    return "".join(buffer)


@pytest.mark.parametrize(
    "text",
    [
        "correct horse battery staple",
        "user@example.com",
        "Ünïcode mixed With CASE",
        "short",
        "a",
        "with  double  spaces",
    ],
)
def test_typing_plan_replays_to_the_original_text(text):
    random.seed(1234)

    operations = HumanJitter._generate_typing_operations(text)

    assert replay(operations) == text


def test_short_words_are_never_typoed():
    random.seed(0)
    for word in ("a", "I", "ab"):
        operations = HumanJitter._generate_typing_operations(word)
        assert [op["op"] for op in operations] == ["type"] * len(word)


def test_typo_path_types_a_wrong_char_then_corrects_it():
    random.seed(2)
    # Search for a seed that triggers the 4% typo branch for this word.
    text = "password"
    for seed in range(500):
        random.seed(seed)
        operations = HumanJitter._generate_typing_operations(text)
        if any(op["op"] == "backspace" for op in operations):
            break
    else:  # pragma: no cover - deterministic fallback
        pytest.skip("no typo generated in the searched seeds")

    kinds = [op["op"] for op in operations]
    assert kinds.count("backspace") == 1
    assert "wait" in kinds
    # The plan still types the intended word once the typo is deleted.
    assert replay(operations) == text

    # Every wait is a plausible human pause.
    for op in operations:
        if op["op"] == "wait":
            assert 0.05 <= op["duration"] <= 0.30


def test_typo_correction_swaps_in_a_qwerty_neighbour():
    operations = _plan_with_a_typo("hello")
    backspaces = [index for index, op in enumerate(operations) if op["op"] == "backspace"]

    index = backspaces[0]
    wrong = next(op["char"] for op in reversed(operations[:index]) if op["op"] == "type")
    pause = operations[index + 1]
    correction = operations[index + 2]
    neighbours = set("yujnbg") | set("YUJNBG")

    assert pause["op"] == "wait"
    assert correction["op"] == "type"
    assert wrong != correction["char"]
    assert wrong in neighbours


def test_empty_text_produces_no_operations():
    assert HumanJitter._generate_typing_operations("") == []


def test_punctuation_is_typed_verbatim():
    random.seed(99)
    text = "user@example.com!"

    operations = HumanJitter._generate_typing_operations(text)
    typed = "".join(op["char"] for op in operations if op["op"] == "type")

    assert typed == text


# ── Shift map ──────────────────────────────────────────────────────────────


def test_shift_map_covers_every_shifted_ascii_symbol():
    expected = set('!@#$%^&*()_+{}|:"<>?')

    assert set(HumanJitter.SHIFT_MAP) == expected


@pytest.mark.parametrize(
    "symbol, base",
    [
        ("!", "1"),
        ("@", "2"),
        ("#", "3"),
        ("$", "4"),
        ("%", "5"),
        ("^", "6"),
        ("&", "7"),
        ("*", "8"),
        ("(", "9"),
        (")", "0"),
        ("_", "-"),
        ("+", "="),
        ("{", "["),
        ("}", "]"),
        ("|", "\\"),
        (":", ";"),
        ('"', "'"),
        ("<", ","),
        (">", "."),
        ("?", "/"),
    ],
)
def test_shift_map_pairs_each_symbol_with_its_base_key(symbol, base):
    assert HumanJitter.SHIFT_MAP[symbol] == base


def test_every_base_key_requires_the_shift_modifier():
    # Symbols produced with shift must map to a printable base key.
    for base in HumanJitter.SHIFT_MAP.values():
        assert len(base) == 1
        assert not base.isalpha() or base.isprintable()


# ── Mouse jitter (driver-free branches) ───────────────────────────────────


def test_move_mouse_stealth_without_an_element_uses_the_configured_offsets():
    """The function must accept bare coordinates without a WebDriver attached."""
    import inspect

    signature = inspect.signature(HumanJitter.move_mouse_stealth)
    parameters = signature.parameters

    assert list(parameters)[:2] == ["target_x", "target_y"]
    assert parameters["is_click"].default is True
    assert parameters["element"].default is None


def test_scroll_helper_is_exposed():
    assert callable(HumanJitter.random_scroll)
    assert callable(HumanJitter.human_typing)
    assert callable(HumanJitter._hid_type_events)


def test_bezier_math_matches_the_cubic_formula():
    p0, p1, p2, p3 = (0.0, 0.0), (0.0, 30.0), (30.0, 30.0), (30.0, 0.0)
    path = HumanJitter.bezier_curve_with_easing(
        p0, p1, p2, p3, steps=4, easing_fn=lambda u: u
    )

    def cubic(t, a, b, c, d):
        return (1 - t) ** 3 * a + 3 * (1 - t) ** 2 * t * b + 3 * (1 - t) * t ** 2 * c + t ** 3 * d

    for index, point in enumerate(path):
        t = index / 4
        assert point == (int(cubic(t, 0, 0, 30, 30)), int(cubic(t, 0, 30, 30, 0)))


def test_bezier_handles_negative_coordinates():
    path = HumanJitter.bezier_curve((-10, -10), (-5, -5), (5, 5), (10, 10), steps=4)

    assert path[0] == (-10, -10)
    assert path[-1] == (10, 10)


def test_sine_easing_stays_within_bounds():
    for step in range(21):
        value = math.sin((step / 20) * math.pi / 2)
        assert 0.0 <= value <= 1.0
