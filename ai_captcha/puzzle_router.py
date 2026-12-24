"""
ai_captcha/puzzle_router.py
===========================
Puzzle-type routing and answer verification for the CAPTCHA stack.

The image dispatcher in :mod:`ai_captcha.captcha_dispatcher` answers one
question: "what text is in this picture?". Real pages ask more than that. A
reCAPTCHA grid wants the indices of the tiles that contain a bus; a click
challenge wants pixel coordinates; a slide-to-verify widget wants a drag
distance; a rotate challenge wants an angle; a token widget wants a signed
token from the vendor. Each of those has its own routes (local OCR, the local
vision model, a vendor task, a browser-extension solver) and its own notion of
what a *valid* answer looks like.

This module is the single place that knows both:

* :data:`KIND_*` — the canonical puzzle kinds, with aliases for the vocabulary
  the config converter and the dispatcher already use.
* :func:`route_plan` — the ordered routes a kind may take, cheapest first.
* :func:`vendor_task` — the exact task type and parameter names each vendor
  expects for a kind (CapSolver, 2Captcha, AntiCaptcha).
* :func:`required_capability` — the browser-extension capability a kind needs.
* :func:`verify_answer` — the structural check every route's answer must pass
  before it is typed, clicked, or injected.
* :class:`PuzzleRouter` — executes the plan, verifies each answer, and returns
  a :class:`PuzzleAnswer` that records the route and the evidence.

Nothing here performs I/O on its own: readers, the vendor client and the
extension solver are injected, so the router is deterministic and testable.
"""
from __future__ import annotations

import base64
import json
import logging
import math
import re
import struct
from dataclasses import dataclass, field
from typing import Any, Callable, Iterable, Mapping, Optional, Sequence

from .ocr_engine import normalize_captcha_text

logger = logging.getLogger(__name__)

# ── Puzzle kinds ─────────────────────────────────────────────────────────────

KIND_TEXT_IMAGE = "text_image"
KIND_MATH = "math_captcha"
KIND_NUMERIC = "numeric_text"
KIND_IMAGE_GRID = "image_grid"
KIND_IMAGE_POINT = "image_point"
KIND_CLICK_ORDER = "click_order"
KIND_SLIDER = "slider"
KIND_ROTATE = "rotate"
KIND_AUDIO = "audio_captcha"
KIND_RECAPTCHA_V2 = "recaptcha_v2"
KIND_RECAPTCHA_V3 = "recaptcha_v3"
KIND_HCAPTCHA = "hcaptcha"
KIND_TURNSTILE = "turnstile"
KIND_GEETEST = "geetest"
KIND_FUNCAPTCHA = "funcaptcha"
KIND_AUTO = "auto"

#: Every canonical kind, in the order the documentation lists them.
ALL_KINDS: tuple[str, ...] = (
    KIND_TEXT_IMAGE,
    KIND_MATH,
    KIND_NUMERIC,
    KIND_IMAGE_GRID,
    KIND_IMAGE_POINT,
    KIND_CLICK_ORDER,
    KIND_SLIDER,
    KIND_ROTATE,
    KIND_AUDIO,
    KIND_RECAPTCHA_V2,
    KIND_RECAPTCHA_V3,
    KIND_HCAPTCHA,
    KIND_TURNSTILE,
    KIND_GEETEST,
    KIND_FUNCAPTCHA,
    KIND_AUTO,
)

#: Aliases accepted by :func:`puzzle_kind`. The config converter and the
#: dispatcher use older names (`image_select`, `6char_alphanum`, ...); they all
#: resolve to one canonical kind so routing never depends on the caller's
#: vocabulary.
_KIND_ALIASES: dict[str, str] = {
    "text": KIND_TEXT_IMAGE,
    "text_image": KIND_TEXT_IMAGE,
    "image_text": KIND_TEXT_IMAGE,
    "image_select": KIND_TEXT_IMAGE,
    "imagetotext": KIND_TEXT_IMAGE,
    "6char_alphanum": KIND_TEXT_IMAGE,
    "text_variable": KIND_TEXT_IMAGE,
    "ocr": KIND_TEXT_IMAGE,
    "math": KIND_MATH,
    "math_captcha": KIND_MATH,
    "arithmetic": KIND_MATH,
    "numeric": KIND_NUMERIC,
    "numeric_text": KIND_NUMERIC,
    "numbers": KIND_NUMERIC,
    "grid": KIND_IMAGE_GRID,
    "image_grid": KIND_IMAGE_GRID,
    "recaptcha_grid": KIND_IMAGE_GRID,
    "grid_select": KIND_IMAGE_GRID,
    "point": KIND_IMAGE_POINT,
    "image_point": KIND_IMAGE_POINT,
    "click": KIND_IMAGE_POINT,
    "click_point": KIND_IMAGE_POINT,
    "click_order": KIND_CLICK_ORDER,
    "order": KIND_CLICK_ORDER,
    "sequence": KIND_CLICK_ORDER,
    "slider": KIND_SLIDER,
    "puzzle": KIND_SLIDER,
    "jigsaw": KIND_SLIDER,
    "slide": KIND_SLIDER,
    "rotate": KIND_ROTATE,
    "rotation": KIND_ROTATE,
    "audio": KIND_AUDIO,
    "audio_captcha": KIND_AUDIO,
    "recaptcha": KIND_RECAPTCHA_V2,
    "recaptcha_v2": KIND_RECAPTCHA_V2,
    "recaptchav2": KIND_RECAPTCHA_V2,
    "recaptcha_v3": KIND_RECAPTCHA_V3,
    "recaptchav3": KIND_RECAPTCHA_V3,
    "hcaptcha": KIND_HCAPTCHA,
    "turnstile": KIND_TURNSTILE,
    "cloudflare_turnstile": KIND_TURNSTILE,
    "geetest": KIND_GEETEST,
    "funcaptcha": KIND_FUNCAPTCHA,
    "arkose": KIND_FUNCAPTCHA,
    "auto": KIND_AUTO,
}

# ── Routes ───────────────────────────────────────────────────────────────────

ROUTE_LOCAL_OCR = "local-ocr"
ROUTE_LOCAL_VISION = "local-vision"
ROUTE_VENDOR = "vendor"
ROUTE_EXTENSION = "extension"
ROUTE_DECLINE = "decline"

#: Ordered routes per canonical kind, cheapest and most private first. The
#: vendor route is only taken when the vendor has a task for the kind (see
#: :func:`vendor_task`); the extension route only when a solver advertising the
#: kind's capability is installed.
_ROUTE_PLANS: dict[str, tuple[str, ...]] = {
    KIND_TEXT_IMAGE: (ROUTE_LOCAL_OCR, ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_MATH: (ROUTE_LOCAL_OCR, ROUTE_LOCAL_VISION, ROUTE_VENDOR),
    KIND_NUMERIC: (ROUTE_LOCAL_OCR, ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_IMAGE_GRID: (ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_IMAGE_POINT: (ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_CLICK_ORDER: (ROUTE_LOCAL_VISION, ROUTE_VENDOR),
    KIND_SLIDER: (ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_ROTATE: (ROUTE_LOCAL_VISION, ROUTE_VENDOR),
    KIND_AUDIO: (ROUTE_LOCAL_VISION, ROUTE_VENDOR),
    KIND_RECAPTCHA_V2: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_RECAPTCHA_V3: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_HCAPTCHA: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_TURNSTILE: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_GEETEST: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_FUNCAPTCHA: (ROUTE_VENDOR, ROUTE_EXTENSION),
    KIND_AUTO: (ROUTE_LOCAL_OCR, ROUTE_LOCAL_VISION, ROUTE_VENDOR, ROUTE_EXTENSION),
}

#: Browser-extension capability a kind needs, matching the solver catalogue's
#: `CaptchaKind` names (`image_text`, `image_grid`, `numeric_text`, `slider`,
#: `recaptcha`, `hcaptcha`, `turnstile`). Kinds with no extension capability
#: return ``None`` and skip the extension route.
_CAPABILITIES: dict[str, str] = {
    KIND_TEXT_IMAGE: "image_text",
    KIND_MATH: "image_text",
    KIND_NUMERIC: "numeric_text",
    KIND_IMAGE_GRID: "image_grid",
    KIND_IMAGE_POINT: "image_grid",
    KIND_SLIDER: "slider",
    KIND_ROTATE: "slider",
    KIND_RECAPTCHA_V2: "recaptcha",
    KIND_RECAPTCHA_V3: "recaptcha",
    KIND_HCAPTCHA: "hcaptcha",
    KIND_TURNSTILE: "turnstile",
    KIND_GEETEST: "",
    KIND_FUNCAPTCHA: "",
    KIND_AUDIO: "",
    KIND_CLICK_ORDER: "",
    KIND_AUTO: "",
}

# ── Vendor task catalogue ────────────────────────────────────────────────────

VENDOR_CAPSOLVER = "capsolver"
VENDOR_2CAPTCHA = "2captcha"
VENDOR_ANTICAPTCHA = "anticaptcha"

#: Task type per vendor and canonical kind. The names come from each vendor's
#: `createTask` contract: CapSolver uses `...TaskProxyLess` with a capital P,
#: 2Captcha and AntiCaptcha use `...TaskProxyless`. Kinds a vendor has no task
#: for are absent, and :func:`vendor_task` returns ``None`` for them.
_VENDOR_TASKS: dict[str, dict[str, str]] = {
    VENDOR_CAPSOLVER: {
        KIND_TEXT_IMAGE: "ImageToTextTask",
        KIND_MATH: "ImageToTextTask",
        KIND_NUMERIC: "ImageToTextTask",
        KIND_RECAPTCHA_V2: "ReCaptchaV2TaskProxyLess",
        KIND_RECAPTCHA_V3: "ReCaptchaV3TaskProxyLess",
        KIND_HCAPTCHA: "HCaptchaTaskProxyLess",
        KIND_TURNSTILE: "AntiTurnstileTaskProxyLess",
        KIND_GEETEST: "GeeTestTaskProxyLess",
        KIND_FUNCAPTCHA: "FunCaptchaTaskProxyLess",
    },
    VENDOR_2CAPTCHA: {
        KIND_TEXT_IMAGE: "ImageToTextTask",
        KIND_MATH: "ImageToTextTask",
        KIND_NUMERIC: "ImageToTextTask",
        KIND_RECAPTCHA_V2: "RecaptchaV2TaskProxyless",
        KIND_RECAPTCHA_V3: "RecaptchaV3TaskProxyless",
        KIND_HCAPTCHA: "HCaptchaTaskProxyless",
        KIND_TURNSTILE: "TurnstileTaskProxyless",
        KIND_GEETEST: "GeeTestTaskProxyless",
        KIND_FUNCAPTCHA: "FunCaptchaTaskProxyless",
    },
    VENDOR_ANTICAPTCHA: {
        KIND_TEXT_IMAGE: "ImageToTextTask",
        KIND_MATH: "ImageToTextTask",
        KIND_NUMERIC: "ImageToTextTask",
        KIND_RECAPTCHA_V2: "RecaptchaV2TaskProxyless",
        KIND_RECAPTCHA_V3: "RecaptchaV3TaskProxyless",
        KIND_HCAPTCHA: "HCaptchaTaskProxyless",
        KIND_TURNSTILE: "TurnstileTaskProxyless",
        KIND_GEETEST: "GeeTestTaskProxyless",
        KIND_FUNCAPTCHA: "FunCaptchaTaskProxyless",
    },
}

#: Token-widget kinds whose grid/point variant is part of a widget: a reCAPTCHA
#: grid is solved by the reCAPTCHA task, not by a generic image task.
_WIDGET_KINDS: frozenset[str] = frozenset(
    {
        KIND_RECAPTCHA_V2,
        KIND_RECAPTCHA_V3,
        KIND_HCAPTCHA,
        KIND_TURNSTILE,
        KIND_GEETEST,
        KIND_FUNCAPTCHA,
    }
)

# ── Verification limits ──────────────────────────────────────────────────────

#: Longest text reading accepted for a text CAPTCHA.
MAX_TEXT_LENGTH = 16
#: Longest numeric reading accepted for a numeric CAPTCHA.
MAX_NUMERIC_DIGITS = 10
#: Longest audio transcript accepted.
MAX_AUDIO_LENGTH = 24
#: Token shape rules per token kind: accepted prefixes and minimum length.
_TOKEN_RULES: dict[str, tuple[tuple[str, ...], int]] = {
    KIND_RECAPTCHA_V2: (("03A",), 80),
    KIND_RECAPTCHA_V3: (("03A",), 80),
    KIND_HCAPTCHA: (("P1_", "P0_", "E0_"), 60),
    KIND_TURNSTILE: (("0.",), 80),
    KIND_FUNCAPTCHA: ((), 20),
}
#: GeeTest v3 solution fields.
_GEETEST_V3_FIELDS: tuple[str, ...] = ("geetest_challenge", "geetest_validate", "geetest_seccode")
#: GeeTest v4 solution fields.
_GEETEST_V4_FIELDS: tuple[str, ...] = ("lot_number", "captcha_output", "pass_token", "gen_time")

#: Arithmetic operators accepted in a math CAPTCHA prompt.
_OPERATOR_MAP = {"x": "*", "X": "*", "×": "*", "÷": "/", "−": "-", "–": "-"}
_ARITHMETIC_EXPRESSION = re.compile(r"((?:\d+\s*[+\-*xX×÷−–/]\s*)+\d+)")
_ARITHMETIC_TOKEN = re.compile(r"\d+|[()+\-*/]")


def puzzle_kind(raw: Optional[str]) -> str:
    """Resolve a caller's puzzle name to its canonical kind.

    Unknown names fall back to :data:`KIND_AUTO`, which routes through every
    tier in cost order rather than guessing a kind that would pick the wrong
    verifier.
    """
    if not raw:
        return KIND_AUTO
    key = str(raw).strip().lower().replace("-", "_").replace(" ", "_")
    return _KIND_ALIASES.get(key, KIND_AUTO)


def route_plan(kind: str) -> tuple[str, ...]:
    """Ordered routes for a canonical kind, ending implicitly in a decline."""
    return _ROUTE_PLANS.get(puzzle_kind(kind), _ROUTE_PLANS[KIND_AUTO])


def required_capability(kind: str) -> Optional[str]:
    """Extension capability a kind needs, or ``None`` when none can serve it."""
    capability = _CAPABILITIES.get(puzzle_kind(kind), "")
    return capability or None


# ── Puzzle descriptor ────────────────────────────────────────────────────────


@dataclass(frozen=True)
class Puzzle:
    """One CAPTCHA challenge, independent of the route that will solve it.

    Attributes
    ----------
    kind:
        Canonical kind (see :func:`puzzle_kind`).
    images:
        PNG bytes for the challenge. A grid puzzle carries one image of the
        whole grid; a point puzzle carries the image to click.
    prompt:
        The instruction shown to the user ("Select all images with buses",
        "3 + 4 = ?", ...). Used to build the vision prompt and, for math, to
        verify the arithmetic.
    site_key, page_url, action, min_score, enterprise:
        Widget parameters for the token vendors.
    grid_rows, grid_cols, grid_base:
        Grid geometry. ``grid_base`` is the index of the top-left tile (0 for
        zero-based prompts, 1 for one-based prompts).
    expected_count:
        How many tiles/points/clicks the puzzle expects; 0 means unknown.
    track_width:
        Slider track width in pixels; 0 falls back to the image width.
    image_size:
        ``(width, height)`` of the challenge image; ``(0, 0)`` reads it from
        the PNG header.
    widget:
        For grid/point puzzles that are part of a token widget, the widget's
        kind (for example ``recaptcha_v2``) so the vendor route uses the
        widget task.
    metadata:
        Extra vendor parameters (``gt``/``challenge`` for GeeTest v3,
        ``captchaId`` for GeeTest v4, ``data`` for FunCaptcha, ...).
    previous:
        Answers the form already rejected; a route may not return them again.
    expected_length, charset:
        Optional text constraints (a six-character code, a digits-only code).
    audio:
        Audio bytes for an audio CAPTCHA.
    """

    kind: str = KIND_AUTO
    images: tuple[bytes, ...] = ()
    prompt: str = ""
    site_key: str = ""
    page_url: str = ""
    action: str = ""
    min_score: float = 0.0
    enterprise: bool = False
    grid_rows: int = 0
    grid_cols: int = 0
    grid_base: int = 0
    expected_count: int = 0
    track_width: int = 0
    image_size: tuple[int, int] = (0, 0)
    widget: str = ""
    metadata: Mapping[str, Any] = field(default_factory=dict)
    previous: tuple[str, ...] = ()
    expected_length: int = 0
    charset: str = ""
    audio: bytes = b""

    def __post_init__(self) -> None:
        object.__setattr__(self, "kind", puzzle_kind(self.kind))
        object.__setattr__(self, "images", tuple(self.images))
        object.__setattr__(self, "previous", tuple(str(item) for item in self.previous))
        object.__setattr__(self, "metadata", dict(self.metadata))
        if self.grid_rows < 0 or self.grid_cols < 0:
            raise ValueError("grid dimensions must not be negative")
        if self.grid_base < 0:
            raise ValueError("grid_base must not be negative")
        if self.expected_count < 0:
            raise ValueError("expected_count must not be negative")
        if self.track_width < 0:
            raise ValueError("track_width must not be negative")
        if self.expected_length < 0:
            raise ValueError("expected_length must not be negative")

    @classmethod
    def from_image(cls, image: bytes, kind: str = KIND_TEXT_IMAGE, **kwargs: Any) -> "Puzzle":
        """Build a single-image puzzle (text, math, grid, point, slider, ...)."""
        return cls(kind=kind, images=(image,), **kwargs)

    @property
    def canonical_kind(self) -> str:
        """The canonical kind, after alias resolution."""
        return puzzle_kind(self.kind)

    @property
    def is_token_widget(self) -> bool:
        """Whether the puzzle is a token widget (reCAPTCHA, hCaptcha, ...)."""
        return self.canonical_kind in _WIDGET_KINDS

    def image_size_or_png(self) -> tuple[int, int]:
        """Image dimensions, reading the PNG header when not supplied."""
        if self.image_size[0] > 0 and self.image_size[1] > 0:
            return self.image_size
        if self.images:
            return png_dimensions(self.images[0])
        return (0, 0)


@dataclass(frozen=True)
class RouteAttempt:
    """One route's outcome inside a :class:`PuzzleAnswer`."""

    route: str
    ok: bool
    detail: str = ""
    elapsed_ms: float = 0.0


@dataclass(frozen=True)
class PuzzleAnswer:
    """The router's verdict: the verified answer, the route that produced it,
    and every attempt made on the way."""

    answer: Any = None
    route: str = ROUTE_DECLINE
    verified: bool = False
    reason: str = ""
    attempts: tuple[RouteAttempt, ...] = ()

    @property
    def solved(self) -> bool:
        """Whether a verified answer was produced."""
        return self.verified and self.answer is not None


@dataclass(frozen=True)
class Verification:
    """Result of checking one raw answer against a puzzle's constraints."""

    ok: bool
    value: Any = None
    reason: str = ""


# ── PNG geometry ─────────────────────────────────────────────────────────────


def png_dimensions(data: bytes) -> tuple[int, int]:
    """Return ``(width, height)`` from a PNG's IHDR chunk, or ``(0, 0)``.

    Only the fixed 24-byte prefix is inspected, so this works on any PNG
    without decoding the pixels.
    """
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        return (0, 0)
    width, height = struct.unpack(">II", data[16:24])
    return (int(width), int(height))


# ── Arithmetic verification ──────────────────────────────────────────────────


def extract_arithmetic_expression(prompt: str) -> Optional[str]:
    """Pull the arithmetic expression out of a math CAPTCHA prompt.

    ``"3 + 4 = ?"``, ``"What is 7 × 6?"`` and ``"12 - 5"`` all yield their
    expression; a prompt with no operator yields ``None`` and the verifier
    falls back to a digits-only check.
    """
    if not prompt:
        return None
    match = _ARITHMETIC_EXPRESSION.search(prompt)
    if not match:
        return None
    expression = match.group(1)
    for source, target in _OPERATOR_MAP.items():
        expression = expression.replace(source, target)
    return expression.strip()


def evaluate_arithmetic(expression: str) -> Optional[int]:
    """Evaluate an integer arithmetic expression, or return ``None``.

    Supports ``+ - * /`` and parentheses with exact integer division; a
    division with a remainder, a zero divisor, or malformed input returns
    ``None`` rather than guessing. No ``eval`` is used.
    """
    if not expression:
        return None
    normalized = expression
    for source, target in _OPERATOR_MAP.items():
        normalized = normalized.replace(source, target)
    tokens = _ARITHMETIC_TOKEN.findall(normalized)
    if not tokens or "".join(tokens) != re.sub(r"\s+", "", normalized):
        return None
    parser = _ArithmeticParser(tokens)
    try:
        value = parser.parse()
    except ValueError:
        return None
    return value


class _ArithmeticParser:
    """Recursive-descent parser for integer arithmetic."""

    def __init__(self, tokens: Sequence[str]) -> None:
        self._tokens = list(tokens)
        self._pos = 0

    def _peek(self) -> Optional[str]:
        return self._tokens[self._pos] if self._pos < len(self._tokens) else None

    def _take(self) -> str:
        token = self._peek()
        if token is None:
            raise ValueError("unexpected end of expression")
        self._pos += 1
        return token

    def parse(self) -> int:
        value = self._expression()
        if self._pos != len(self._tokens):
            raise ValueError("trailing tokens")
        return value

    def _expression(self) -> int:
        value = self._term()
        while self._peek() in ("+", "-"):
            operator = self._take()
            right = self._term()
            value = value + right if operator == "+" else value - right
        return value

    def _term(self) -> int:
        value = self._factor()
        while self._peek() in ("*", "/"):
            operator = self._take()
            right = self._factor()
            if operator == "*":
                value *= right
            else:
                if right == 0 or value % right != 0:
                    raise ValueError("non-exact division")
                value //= right
        return value

    def _factor(self) -> int:
        token = self._take()
        if token == "(":
            value = self._expression()
            if self._take() != ")":
                raise ValueError("unbalanced parentheses")
            return value
        if token == "-":
            return -self._factor()
        if token.isdigit():
            return int(token)
        raise ValueError(f"unexpected token {token!r}")


# ── Parsing helpers ──────────────────────────────────────────────────────────


def _as_text(raw: Any) -> str:
    """Reduce any route's raw answer to text."""
    if raw is None:
        return ""
    if isinstance(raw, bytes):
        return raw.decode("utf-8", errors="ignore")
    if isinstance(raw, str):
        return raw
    if isinstance(raw, dict):
        for key in ("text", "answer", "value", "code", "content"):
            value = raw.get(key)
            if isinstance(value, str):
                return value
        return ""
    if isinstance(raw, (list, tuple)):
        return " ".join(str(item) for item in raw)
    return str(raw)


def _extract_json(raw: Any) -> Any:
    """Decode a JSON payload from a model reply or a vendor solution.

    Accepts already-decoded values, bare JSON, JSON inside a markdown fence,
    and the first JSON object or array embedded in prose. Returns ``None`` when
    nothing decodes.
    """
    if raw is None:
        return None
    if isinstance(raw, (dict, list, tuple)):
        return raw
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8", errors="ignore")
    if not isinstance(raw, str):
        return None
    text = raw.strip()
    if not text:
        return None
    if text.startswith("```"):
        text = text.strip("`")
        if "\n" in text:
            text = text.split("\n", 1)[1]
        text = text.strip()
    try:
        return json.loads(text)
    except ValueError:
        pass
    for opener, closer in (("[", "]"), ("{", "}")):
        start = text.find(opener)
        end = text.rfind(closer)
        if start != -1 and end > start:
            try:
                return json.loads(text[start : end + 1])
            except ValueError:
                continue
    return None


def _parse_index_list(raw: Any) -> Optional[list[int]]:
    """Parse a list of tile indices from a model reply or vendor solution."""
    data = _extract_json(raw)
    if isinstance(data, dict):
        for key in ("indices", "tiles", "indexes", "selected", "answer", "value"):
            if key in data:
                data = data[key]
                break
    if isinstance(data, list):
        indices: list[int] = []
        for item in data:
            if isinstance(item, bool):
                return None
            if isinstance(item, int):
                indices.append(item)
            elif isinstance(item, float) and item.is_integer():
                indices.append(int(item))
            elif isinstance(item, str) and item.strip().lstrip("-").isdigit():
                indices.append(int(item.strip()))
            else:
                return None
        return indices
    if isinstance(raw, str):
        numbers = re.findall(r"-?\d+", raw)
        if numbers:
            return [int(number) for number in numbers]
    return None


def _parse_points(raw: Any) -> Optional[list[tuple[int, int]]]:
    """Parse click coordinates from a model reply or vendor solution.

    Accepts ``[x, y]`` pairs, ``{"x": .., "y": ..}`` objects, and the
    ``{"point_2d": [x, y], "label": "1"}`` objects vision-language models emit
    for pointing tasks. When every object carries a numeric label the points
    are ordered by it, which is the click order a numbered puzzle asks for.
    """
    data = _extract_json(raw)
    if isinstance(data, dict):
        for key in ("points", "clicks", "coordinates", "coords", "answer", "value"):
            if key in data:
                data = data[key]
                break
    points: list[tuple[int, int]] = []
    labels: list[float] = []
    if isinstance(data, list):
        for item in data:
            if isinstance(item, dict):
                pair = item.get("point_2d") or item.get("point")
                if isinstance(pair, (list, tuple)) and len(pair) == 2:
                    x, y = pair
                else:
                    x = item.get("x")
                    y = item.get("y")
                if not (isinstance(x, (int, float)) and isinstance(y, (int, float))):
                    return None
                points.append((int(round(x)), int(round(y))))
                label = item.get("label")
                if isinstance(label, (int, float)) and not isinstance(label, bool):
                    labels.append(float(label))
                elif isinstance(label, str) and label.strip().lstrip("-").isdigit():
                    labels.append(float(label.strip()))
            elif isinstance(item, (list, tuple)) and len(item) == 2:
                x, y = item
                if isinstance(x, (int, float)) and isinstance(y, (int, float)):
                    points.append((int(round(x)), int(round(y))))
                else:
                    return None
            else:
                return None
        if len(labels) == len(points) and len(points) > 1:
            order = sorted(range(len(points)), key=lambda index: labels[index])
            points = [points[index] for index in order]
        return points
    if isinstance(raw, str):
        pairs = re.findall(r"\(?\s*(-?\d+)\s*[,;]\s*(-?\d+)\s*\)?", raw)
        if pairs:
            return [(int(x), int(y)) for x, y in pairs]
    return None


def _parse_number(raw: Any, keys: Sequence[str]) -> Optional[float]:
    """Parse a single number from a JSON object, a bare number, or prose."""
    data = _extract_json(raw)
    if isinstance(data, dict):
        for key in keys:
            value = data.get(key)
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                return float(value)
            if isinstance(value, str):
                match = re.search(r"-?\d+(?:\.\d+)?", value)
                if match:
                    return float(match.group(0))
        return None
    if isinstance(data, (int, float)) and not isinstance(data, bool):
        return float(data)
    if isinstance(raw, str):
        match = re.search(r"-?\d+(?:\.\d+)?", raw)
        if match:
            return float(match.group(0))
    return None


def _extract_token(raw: Any) -> Optional[str]:
    """Pull the token string out of a vendor solution or a model reply."""
    if isinstance(raw, dict):
        for key in ("gRecaptchaResponse", "token", "code", "captcha", "value", "answer"):
            value = raw.get(key)
            if isinstance(value, str) and value.strip():
                return value.strip()
        return None
    if isinstance(raw, str):
        text = raw.strip()
        if text.startswith("{"):
            try:
                return _extract_token(json.loads(text))
            except ValueError:
                return None
        return text or None
    return None


# ── Verification ─────────────────────────────────────────────────────────────


def _verify_text(puzzle: Puzzle, raw: Any) -> Verification:
    text = normalize_captcha_text(_as_text(raw))
    if not text:
        return Verification(False, None, "empty reading")
    if len(text) > MAX_TEXT_LENGTH:
        return Verification(False, None, "reading too long")
    if puzzle.expected_length and len(text) != puzzle.expected_length:
        return Verification(False, None, f"length {len(text)} != {puzzle.expected_length}")
    if puzzle.charset and any(character not in puzzle.charset for character in text):
        return Verification(False, None, "character outside the puzzle charset")
    rejected = {normalize_captcha_text(item).lower() for item in puzzle.previous}
    if text.lower() in rejected:
        return Verification(False, None, "answer was already rejected")
    return Verification(True, text, "text")


def _verify_math(puzzle: Puzzle, raw: Any) -> Verification:
    text = _as_text(raw).strip()
    if not text:
        return Verification(False, None, "empty reading")
    compact = "".join(character for character in text if not character.isspace())
    if compact.isdigit():
        value = int(compact)
    else:
        expression = extract_arithmetic_expression(text)
        if expression is None:
            return Verification(False, None, "math answer is not a number")
        evaluated = evaluate_arithmetic(expression)
        if evaluated is None:
            return Verification(False, None, "math expression cannot be evaluated")
        value = evaluated
    answer = str(value)
    if len(answer) > MAX_NUMERIC_DIGITS:
        return Verification(False, None, "math answer too long")
    expression = extract_arithmetic_expression(puzzle.prompt)
    if expression is not None:
        expected = evaluate_arithmetic(expression)
        if expected is not None and value != expected:
            return Verification(False, None, f"{value} != {expected}")
    return Verification(True, answer, "math")


def _verify_numeric(puzzle: Puzzle, raw: Any) -> Verification:
    text = normalize_captcha_text(_as_text(raw))
    if not text:
        return Verification(False, None, "empty reading")
    if not text.isdigit():
        return Verification(False, None, "numeric answer is not a number")
    if len(text) > MAX_NUMERIC_DIGITS:
        return Verification(False, None, "numeric answer too long")
    if puzzle.expected_length and len(text) != puzzle.expected_length:
        return Verification(False, None, f"length {len(text)} != {puzzle.expected_length}")
    rejected = {normalize_captcha_text(item).lower() for item in puzzle.previous}
    if text.lower() in rejected:
        return Verification(False, None, "answer was already rejected")
    return Verification(True, text, "numeric")


def _verify_grid(puzzle: Puzzle, raw: Any) -> Verification:
    indices = _parse_index_list(raw)
    if indices is None:
        return Verification(False, None, "no tile indices")
    total = puzzle.grid_rows * puzzle.grid_cols
    if total <= 0:
        return Verification(False, None, "grid size unknown")
    base = puzzle.grid_base
    if any(index < base or index >= base + total for index in indices):
        return Verification(False, None, "tile index outside the grid")
    if len(set(indices)) != len(indices):
        return Verification(False, None, "duplicate tile")
    if not indices:
        return Verification(False, None, "no tiles selected")
    if puzzle.expected_count and len(indices) != puzzle.expected_count:
        return Verification(False, None, f"{len(indices)} tiles != {puzzle.expected_count}")
    return Verification(True, [index - base for index in indices], "grid")


def _verify_points(puzzle: Puzzle, raw: Any) -> Verification:
    points = _parse_points(raw)
    if points is None:
        return Verification(False, None, "no click points")
    width, height = puzzle.image_size_or_png()
    if width <= 0 or height <= 0:
        return Verification(False, None, "image size unknown")
    for x, y in points:
        if not (0 <= x < width and 0 <= y < height):
            return Verification(False, None, "point outside the image")
    if not points:
        return Verification(False, None, "no points")
    if puzzle.expected_count and len(points) != puzzle.expected_count:
        return Verification(False, None, f"{len(points)} points != {puzzle.expected_count}")
    for index, (x, y) in enumerate(points):
        for other_x, other_y in points[index + 1 :]:
            if abs(x - other_x) <= 2 and abs(y - other_y) <= 2:
                return Verification(False, None, "duplicate point")
    return Verification(True, [[x, y] for x, y in points], "points")


def _verify_click_order(puzzle: Puzzle, raw: Any) -> Verification:
    indices = _parse_index_list(raw)
    if indices is not None:
        if not indices:
            return Verification(False, None, "no clicks")
        if len(set(indices)) != len(indices):
            return Verification(False, None, "duplicate click")
        if puzzle.expected_count and len(indices) != puzzle.expected_count:
            return Verification(False, None, f"{len(indices)} clicks != {puzzle.expected_count}")
        if puzzle.grid_rows > 0 and puzzle.grid_cols > 0:
            total = puzzle.grid_rows * puzzle.grid_cols
            base = puzzle.grid_base
            if any(index < base or index >= base + total for index in indices):
                return Verification(False, None, "click index outside the grid")
            return Verification(True, [index - base for index in indices], "click-order")
        if puzzle.expected_count:
            if any(index < 0 or index >= puzzle.expected_count for index in indices):
                return Verification(False, None, "click index outside the order")
        elif any(index < 0 for index in indices):
            return Verification(False, None, "click index outside the order")
        return Verification(True, indices, "click-order")
    points = _parse_points(raw)
    if points is None:
        return Verification(False, None, "no click order")
    width, height = puzzle.image_size_or_png()
    if width <= 0 or height <= 0:
        return Verification(False, None, "image size unknown")
    if any(not (0 <= x < width and 0 <= y < height) for x, y in points):
        return Verification(False, None, "click outside the image")
    if puzzle.expected_count and len(points) != puzzle.expected_count:
        return Verification(False, None, f"{len(points)} clicks != {puzzle.expected_count}")
    for index, (x, y) in enumerate(points):
        for other_x, other_y in points[index + 1 :]:
            if abs(x - other_x) <= 2 and abs(y - other_y) <= 2:
                return Verification(False, None, "duplicate click")
    return Verification(True, [[x, y] for x, y in points], "click-order")


def _verify_slider(puzzle: Puzzle, raw: Any) -> Verification:
    offset = _parse_number(raw, ("offset", "x", "distance", "value", "answer"))
    if offset is None:
        return Verification(False, None, "no slider offset")
    offset = int(round(offset))
    if offset <= 0:
        return Verification(False, None, "offset must be positive")
    width = puzzle.track_width
    if width <= 0:
        width = puzzle.image_size_or_png()[0]
    if width > 0 and offset >= width:
        return Verification(False, None, "offset beyond the track")
    return Verification(True, offset, "slider")


def _verify_rotate(puzzle: Puzzle, raw: Any) -> Verification:
    angle = _parse_number(raw, ("angle", "degrees", "rotation", "value", "answer"))
    if angle is None:
        return Verification(False, None, "no rotation angle")
    normalized = ((angle + 180.0) % 360.0) - 180.0
    if abs(normalized) < 0.5:
        return Verification(False, None, "zero rotation")
    return Verification(True, round(normalized, 2), "rotate")


def _verify_audio(puzzle: Puzzle, raw: Any) -> Verification:
    text = normalize_captcha_text(_as_text(raw))
    if not text:
        return Verification(False, None, "empty transcript")
    if len(text) > MAX_AUDIO_LENGTH:
        return Verification(False, None, "transcript too long")
    rejected = {normalize_captcha_text(item).lower() for item in puzzle.previous}
    if text.lower() in rejected:
        return Verification(False, None, "answer was already rejected")
    return Verification(True, text, "audio")


def _verify_geetest(raw: Any) -> Verification:
    data = _extract_json(raw)
    if not isinstance(data, dict):
        return Verification(False, None, "geetest solution is not an object")
    if all(isinstance(data.get(field), str) and data.get(field) for field in _GEETEST_V3_FIELDS):
        return Verification(True, {field: data[field] for field in _GEETEST_V3_FIELDS}, "geetest-v3")
    if all(isinstance(data.get(field), str) and data.get(field) for field in _GEETEST_V4_FIELDS):
        return Verification(True, {field: data[field] for field in _GEETEST_V4_FIELDS}, "geetest-v4")
    return Verification(False, None, "geetest solution is missing its fields")


def _verify_token(puzzle: Puzzle, raw: Any) -> Verification:
    kind = puzzle.canonical_kind
    if kind == KIND_GEETEST:
        return _verify_geetest(raw)
    token = _extract_token(raw)
    if not token:
        return Verification(False, None, "no token")
    prefixes, min_length = _TOKEN_RULES.get(kind, ((), 1))
    if len(token) < min_length:
        return Verification(False, None, f"token shorter than {min_length} characters")
    if prefixes and not token.startswith(prefixes):
        return Verification(False, None, "token prefix does not match the widget")
    return Verification(True, token, "token")


_VERIFIERS: dict[str, Callable[[Puzzle, Any], Verification]] = {
    KIND_TEXT_IMAGE: _verify_text,
    KIND_MATH: _verify_math,
    KIND_NUMERIC: _verify_numeric,
    KIND_IMAGE_GRID: _verify_grid,
    KIND_IMAGE_POINT: _verify_points,
    KIND_CLICK_ORDER: _verify_click_order,
    KIND_SLIDER: _verify_slider,
    KIND_ROTATE: _verify_rotate,
    KIND_AUDIO: _verify_audio,
    KIND_RECAPTCHA_V2: _verify_token,
    KIND_RECAPTCHA_V3: _verify_token,
    KIND_HCAPTCHA: _verify_token,
    KIND_TURNSTILE: _verify_token,
    KIND_GEETEST: _verify_token,
    KIND_FUNCAPTCHA: _verify_token,
}


def verify_answer(puzzle: Puzzle, raw: Any) -> Verification:
    """Check a raw answer against the puzzle's structural constraints.

    Returns a :class:`Verification` whose ``value`` is the normalized answer
    (text, index list, point list, offset, angle, token, or GeeTest object).
    ``KIND_AUTO`` accepts any verifier that succeeds, trying text first.
    """
    kind = puzzle.canonical_kind
    if kind == KIND_AUTO:
        for candidate in (KIND_TEXT_IMAGE, KIND_MATH, KIND_NUMERIC):
            result = _VERIFIERS[candidate](puzzle, raw)
            if result.ok:
                return result
        return Verification(False, None, "no verifier accepted the answer")
    verifier = _VERIFIERS.get(kind)
    if verifier is None:
        return Verification(False, None, f"no verifier for {kind}")
    return verifier(puzzle, raw)


# ── Vision prompts ───────────────────────────────────────────────────────────

_TEXT_PROMPT = (
    "Read the text in this CAPTCHA image. Reply with the characters only, "
    "no spaces, no punctuation, no explanation."
)
_MATH_PROMPT = (
    "Solve the arithmetic CAPTCHA in this image. Reply with the number only, "
    "no explanation."
)
_NUMERIC_PROMPT = (
    "Read the number in this CAPTCHA image. Reply with the digits only, "
    "no spaces, no punctuation, no explanation."
)
_AUDIO_PROMPT = (
    "Transcribe the speech in this audio CAPTCHA. Reply with the characters "
    "only, no spaces, no punctuation, no explanation."
)


def vision_prompt(puzzle: Puzzle) -> str:
    """Build the instruction sent to the vision model for a puzzle."""
    kind = puzzle.canonical_kind
    instruction = (puzzle.prompt or "").strip()
    if kind == KIND_MATH:
        return _MATH_PROMPT
    if kind == KIND_NUMERIC:
        return _NUMERIC_PROMPT
    if kind == KIND_AUDIO:
        return _AUDIO_PROMPT
    if kind == KIND_TEXT_IMAGE:
        return _TEXT_PROMPT
    if kind == KIND_IMAGE_GRID:
        rows = puzzle.grid_rows or 3
        cols = puzzle.grid_cols or 3
        base = puzzle.grid_base
        return (
            f"This is a {rows}x{cols} grid of CAPTCHA tiles. {instruction} "
            f"Reply with a JSON list of the {base}-based tile indices in row-major "
            f"order (top-left is {base}). No explanation."
        )
    if kind == KIND_IMAGE_POINT:
        return (
            f"This is a CAPTCHA image. {instruction} Reply with a JSON list of "
            "click coordinates as [x, y] in a 0-1000 normalized grid (x from the "
            "left edge, y from the top edge). No explanation."
        )
    if kind == KIND_CLICK_ORDER:
        return (
            f"This is a CAPTCHA image with numbered circles. {instruction} "
            "Reply with a JSON list of their centers as [x, y] in a 0-1000 "
            "normalized grid, in click order. No explanation."
        )
    if kind == KIND_SLIDER:
        width = puzzle.track_width or puzzle.image_size_or_png()[0]
        if width > 0:
            return (
                f"This is a {width} pixel wide slide-to-verify CAPTCHA. A dark "
                "square sits at the left edge (x = 0) and an outlined square "
                "marks the gap. Estimate the gap's left edge x coordinate in "
                f"pixels (0 to {width}). Reply with a JSON object "
                '{"offset": N}. No explanation.'
            )
        return (
            "This is a slide-to-verify CAPTCHA. A dark square sits at the left "
            "edge and an outlined square marks the gap. Reply with a JSON object "
            '{"offset": N} where N is the horizontal distance in pixels the dark '
            "square must be dragged to fill the gap. No explanation."
        )
    if kind == KIND_ROTATE:
        return (
            "This image shows an arrow. Reply with a JSON object "
            '{"tail": [x, y], "tip": [x, y]} giving the tail (the plain end) '
            "and the tip (the pointed end) of the arrow in a 0-1000 normalized "
            "grid (x from the left edge, y from the top edge). No explanation."
        )
    return instruction or _TEXT_PROMPT


#: The normalized coordinate grid the vision prompts ask for. Vision-language
#: models report positions on a 0-1000 grid, so the prompts ask in that space
#: and :func:`normalize_vision_answer` converts the reply back to pixels.
NORMALIZED_GRID = 1000.0


def normalize_vision_answer(puzzle: Puzzle, raw: Any) -> Any:
    """Convert a vision model's normalized coordinates to pixels.

    The point and click-order prompts ask for coordinates on a 0-1000 grid
    because that is the space vision-language models report positions in; the
    verifiers and the click targets work in pixels. The vision route's reply is
    converted here using the puzzle's own geometry. Other kinds (the slider
    prompt asks for pixels directly) and other routes pass through unchanged.
    """
    kind = puzzle.canonical_kind
    if kind in (KIND_IMAGE_POINT, KIND_CLICK_ORDER):
        points = _parse_points(raw)
        if points is None:
            return raw
        width, height = puzzle.image_size_or_png()
        if width <= 0 or height <= 0:
            return raw
        return [
            [
                int(round(x * width / NORMALIZED_GRID)),
                int(round(y * height / NORMALIZED_GRID)),
            ]
            for x, y in points
        ]
    if kind == KIND_ROTATE:
        data = _extract_json(raw)
        if isinstance(data, dict) and "tail" in data and "tip" in data:
            tail = data.get("tail")
            tip = data.get("tip")
            if (
                isinstance(tail, (list, tuple))
                and len(tail) == 2
                and isinstance(tip, (list, tuple))
                and len(tip) == 2
                and all(
                    isinstance(value, (int, float)) and not isinstance(value, bool)
                    for value in (*tail, *tip)
                )
            ):
                width, height = puzzle.image_size_or_png()
                if width > 0 and height > 0:
                    tx = tail[0] * width / NORMALIZED_GRID
                    ty = tail[1] * height / NORMALIZED_GRID
                    px = tip[0] * width / NORMALIZED_GRID
                    py = tip[1] * height / NORMALIZED_GRID
                else:
                    tx, ty, px, py = tail[0], tail[1], tip[0], tip[1]
                angle = math.degrees(math.atan2(px - tx, -(py - ty)))
                return {"angle": round(angle, 2)}
        return raw
    return raw


# ── Vendor task mapping ──────────────────────────────────────────────────────


def _widget_kind_for(puzzle: Puzzle) -> Optional[str]:
    """The token-widget kind a grid/point puzzle belongs to, if any."""
    if puzzle.canonical_kind in _WIDGET_KINDS:
        return puzzle.canonical_kind
    if puzzle.widget:
        widget = puzzle_kind(puzzle.widget)
        if widget in _WIDGET_KINDS:
            return widget
    return None


def vendor_task(vendor: str, puzzle: Puzzle) -> Optional[tuple[str, dict[str, Any]]]:
    """Return ``(task_type, params)`` for a vendor, or ``None``.

    ``None`` means the vendor has no task for this kind (for example a
    standalone slider), so the router skips the vendor route instead of sending
    a task the vendor would reject.
    """
    vendor_key = str(vendor or "").strip().lower()
    tasks = _VENDOR_TASKS.get(vendor_key)
    if tasks is None:
        return None
    kind = puzzle.canonical_kind
    if kind in (KIND_IMAGE_GRID, KIND_IMAGE_POINT, KIND_CLICK_ORDER, KIND_SLIDER, KIND_ROTATE):
        widget = _widget_kind_for(puzzle)
        if widget is None:
            return None
        kind = widget
    task_type = tasks.get(kind)
    if task_type is None:
        return None
    params: dict[str, Any] = {}
    if kind in (KIND_TEXT_IMAGE, KIND_MATH, KIND_NUMERIC):
        if not puzzle.images:
            return None
        params["body"] = base64.b64encode(puzzle.images[0]).decode("ascii")
        return task_type, params
    if not puzzle.page_url or not puzzle.site_key:
        return None
    params["websiteURL"] = puzzle.page_url
    if kind == KIND_FUNCAPTCHA:
        params["websitePublicKey"] = puzzle.site_key
        if puzzle.metadata.get("data"):
            params["data"] = puzzle.metadata["data"]
        if puzzle.metadata.get("funcaptchaApiJSSubdomain"):
            params["funcaptchaApiJSSubdomain"] = puzzle.metadata["funcaptchaApiJSSubdomain"]
        return task_type, params
    params["websiteKey"] = puzzle.site_key
    if kind == KIND_RECAPTCHA_V2:
        if puzzle.enterprise:
            params["enterprisePayload"] = {"s": puzzle.metadata.get("s", "")}
        if puzzle.metadata.get("isInvisible"):
            params["isInvisible"] = True
    elif kind == KIND_RECAPTCHA_V3:
        if puzzle.action:
            params["pageAction"] = puzzle.action
        if puzzle.min_score > 0:
            params["minScore"] = puzzle.min_score
        if puzzle.enterprise:
            params["enterprisePayload"] = {"s": puzzle.metadata.get("s", "")}
    elif kind == KIND_HCAPTCHA:
        if puzzle.enterprise:
            params["enterprisePayload"] = {"rqdata": puzzle.metadata.get("rqdata", "")}
    elif kind == KIND_TURNSTILE:
        metadata = {}
        if puzzle.action:
            metadata["action"] = puzzle.action
        if puzzle.metadata.get("cdata"):
            metadata["cdata"] = puzzle.metadata["cdata"]
        if metadata:
            params["metadata"] = metadata
    elif kind == KIND_GEETEST:
        if puzzle.metadata.get("captchaId"):
            params["captchaId"] = puzzle.metadata["captchaId"]
            if puzzle.metadata.get("riskType"):
                params["riskType"] = puzzle.metadata["riskType"]
        else:
            params["gt"] = puzzle.metadata.get("gt", "")
            params["challenge"] = puzzle.metadata.get("challenge", "")
    return task_type, params


def puzzle_from_config(config: Mapping[str, Any]) -> Puzzle:
    """Build a :class:`Puzzle` from a converter config dictionary.

    Reads the keys the config converter writes (``captcha_type``,
    ``captcha_sitekey``, ``captcha_pageurl``, ``captcha_enterprise``) and the
    optional geometry keys, so a config's captcha block routes through the same
    table as a live page.
    """
    kind = puzzle_kind(str(config.get("captcha_type", KIND_RECAPTCHA_V2)))
    enterprise = str(config.get("captcha_enterprise", "False")).strip().lower() in (
        "true",
        "1",
        "yes",
    )
    metadata: dict[str, Any] = {}
    for key in ("gt", "challenge", "captchaId", "riskType", "data", "cdata", "rqdata", "s"):
        value = config.get(key)
        if value:
            metadata[key] = value
    return Puzzle(
        kind=kind,
        prompt=str(config.get("captcha_prompt", "") or ""),
        site_key=str(config.get("captcha_sitekey", "") or ""),
        page_url=str(config.get("captcha_pageurl", "") or config.get("website_target_link", "") or ""),
        action=str(config.get("captcha_action", "") or ""),
        min_score=float(config.get("captcha_min_score", 0) or 0),
        enterprise=enterprise,
        grid_rows=int(config.get("captcha_grid_rows", 0) or 0),
        grid_cols=int(config.get("captcha_grid_cols", 0) or 0),
        grid_base=int(config.get("captcha_grid_base", 0) or 0),
        expected_count=int(config.get("captcha_expected_count", 0) or 0),
        track_width=int(config.get("captcha_track_width", 0) or 0),
        widget=str(config.get("captcha_widget", "") or ""),
        metadata=metadata,
    )


# ── Router ───────────────────────────────────────────────────────────────────


class PuzzleRouter:
    """Execute a puzzle's route plan and return the first verified answer.

    Parameters
    ----------
    ocr_reader:
        ``callable(image_bytes) -> Optional[str]`` for the local OCR tier.
    vision_reader:
        ``callable(puzzle, prompt) -> Optional[str]`` for the local vision
        model (the proxy bridge or the OpenProxy gateway).
    vendor_solver:
        ``callable(task_type, params) -> Optional[Any]`` for the vendor API.
    vendor_name:
        ``"capsolver"``, ``"2captcha"`` or ``"anticaptcha"``.
    extension_solver:
        Object with ``capability`` (a string) and ``solve(puzzle)`` returning a
        raw answer, or ``None`` when no extension solver is installed.
    confirmer:
        ``callable(image_bytes, expected) -> Optional[bool]`` for model
        confirmation of a text reading; ``None`` disables confirmation.
    require_model:
        When true, a text reading is only accepted after ``confirmer`` agrees.
    """

    def __init__(
        self,
        *,
        ocr_reader: Optional[Callable[[bytes], Optional[str]]] = None,
        vision_reader: Optional[Callable[[Puzzle, str], Optional[Any]]] = None,
        vendor_solver: Optional[Callable[[str, dict[str, Any]], Optional[Any]]] = None,
        vendor_name: str = VENDOR_CAPSOLVER,
        extension_solver: Optional[Any] = None,
        confirmer: Optional[Callable[[bytes, str], Optional[bool]]] = None,
        require_model: bool = False,
    ) -> None:
        self.ocr_reader = ocr_reader
        self.vision_reader = vision_reader
        self.vendor_solver = vendor_solver
        self.vendor_name = vendor_name
        self.extension_solver = extension_solver
        self.confirmer = confirmer
        self.require_model = require_model

    def _route_available(self, route: str, puzzle: Puzzle) -> bool:
        if route == ROUTE_LOCAL_OCR:
            return self.ocr_reader is not None and bool(puzzle.images)
        if route == ROUTE_LOCAL_VISION:
            return self.vision_reader is not None and (bool(puzzle.images) or bool(puzzle.audio))
        if route == ROUTE_VENDOR:
            return self.vendor_solver is not None and vendor_task(self.vendor_name, puzzle) is not None
        if route == ROUTE_EXTENSION:
            if self.extension_solver is None:
                return False
            capability = required_capability(puzzle.canonical_kind)
            return bool(capability) and getattr(self.extension_solver, "capability", None) == capability
        return False

    def _run_route(self, route: str, puzzle: Puzzle) -> Optional[Any]:
        if route == ROUTE_LOCAL_OCR:
            assert self.ocr_reader is not None
            return self.ocr_reader(puzzle.images[0])
        if route == ROUTE_LOCAL_VISION:
            assert self.vision_reader is not None
            return self.vision_reader(puzzle, vision_prompt(puzzle))
        if route == ROUTE_VENDOR:
            assert self.vendor_solver is not None
            task = vendor_task(self.vendor_name, puzzle)
            if task is None:
                return None
            task_type, params = task
            return self.vendor_solver(task_type, params)
        if route == ROUTE_EXTENSION:
            assert self.extension_solver is not None
            return self.extension_solver.solve(puzzle)
        return None

    def _confirm(self, puzzle: Puzzle, answer: str) -> Optional[bool]:
        if not self.require_model:
            return True
        if self.confirmer is None or not puzzle.images:
            return None
        return self.confirmer(puzzle.images[0], answer)

    def solve(self, puzzle: Puzzle) -> PuzzleAnswer:
        """Run the puzzle's route plan and return the first verified answer."""
        import time

        kind = puzzle.canonical_kind
        attempts: list[RouteAttempt] = []
        for route in route_plan(kind):
            if not self._route_available(route, puzzle):
                continue
            started = time.monotonic()
            try:
                raw = self._run_route(route, puzzle)
            except Exception as exc:  # a broken route must not stop the next one
                logger.warning("[PuzzleRouter] %s route raised: %s", route, exc)
                attempts.append(
                    RouteAttempt(route, False, f"raised: {exc}", (time.monotonic() - started) * 1000.0)
                )
                continue
            elapsed_ms = (time.monotonic() - started) * 1000.0
            if raw is None:
                attempts.append(RouteAttempt(route, False, "no answer", elapsed_ms))
                continue
            if route == ROUTE_LOCAL_VISION:
                raw = normalize_vision_answer(puzzle, raw)
            verification = verify_answer(puzzle, raw)
            if not verification.ok:
                attempts.append(RouteAttempt(route, False, verification.reason, elapsed_ms))
                continue
            if route == ROUTE_LOCAL_OCR and puzzle.canonical_kind in (
                KIND_TEXT_IMAGE,
                KIND_MATH,
                KIND_NUMERIC,
            ):
                confirmed = self._confirm(puzzle, str(verification.value))
                if confirmed is not True:
                    detail = "model disagreed" if confirmed is False else "model unavailable"
                    attempts.append(RouteAttempt(route, False, detail, elapsed_ms))
                    continue
            attempts.append(RouteAttempt(route, True, verification.reason, elapsed_ms))
            logger.info(
                "[PuzzleRouter] %s solved by %s (%s) in %.0f ms",
                kind,
                route,
                verification.reason,
                elapsed_ms,
            )
            return PuzzleAnswer(
                answer=verification.value,
                route=route,
                verified=True,
                reason=verification.reason,
                attempts=tuple(attempts),
            )
        logger.info("[PuzzleRouter] %s declined after %d route(s)", kind, len(attempts))
        return PuzzleAnswer(
            answer=None,
            route=ROUTE_DECLINE,
            verified=False,
            reason="every route declined",
            attempts=tuple(attempts),
        )
