"""
ai_captcha/ocr_engine.py
========================
Local CPU OCR tier for the CAPTCHA solver.

Two interchangeable packages expose the same ``from rapidocr import RapidOCR``
call, so one code path serves both:

* ``rapidocr`` (RapidOCR 3.x) — the ONNX Runtime line. Apache-2.0 models
  (PP-OCRv6 tiny/small/medium) downloaded once on first use.
* ``rapidocrlite`` (RapidOCRLite 5.x) — the native C++ PP-OCRv6 engine with a
  C ABI and a Python binding. No ONNX Runtime, no OpenCV, no PyTorch. Its
  ``model_type="lite"`` mode bundles ~17 MB of Indra OCR weights and downloads
  nothing, but those weights carry a modified OpenRAIL-M licence, so this module
  never selects them on its own: an operator opts in with
  ``UC_OCR_MODEL_TYPE=lite``.

The packages are alternatives, not companions: both install the same
``rapidocr`` package directory, so only one may be present in an environment.

What this module adds on top of the raw engine is the CAPTCHA half:

* **Detection-free recognition by default.** A CAPTCHA is one line of text, and
  the PP-OCR detector is a *text-line* detector: on rotated, overlapping
  characters it merges and drops glyphs, which costs whole answers. Running the
  recogniser over the full image (``Global.use_det: False``) measured 12/12
  exact matches on a synthetic corpus where the detector managed 3/12, and it
  is an order of magnitude faster (~30 ms against ~450 ms per image on a
  desktop CPU). ``mode="detect"`` keeps the detector for segmented or
  multi-line images.
* **A preprocessing ladder.** Raw, autocontrasted greyscale, 2x upscale, and
  greyscale 2x, tried in that order and stopped early once a variant clears
  ``early_exit_score``. Pillow only — no OpenCV.
* **Text normalisation and a confidence gate.** OCR output is reduced to
  alphanumerics, and a reading below ``min_confidence`` is reported as ``None``
  so the caller falls through to the Claude proxy instead of typing a guess.
* **Optional consensus.** ``UC_OCR_CONSENSUS=1`` runs the whole ladder and
  accepts an answer only when the two best variants agree; a disagreement is
  reported as no reading, so the next solver tries instead of a wrong answer
  being typed. It costs the full ladder (~80 ms) rather than one variant, which
  is why it is off by default: this tier is a fallback, and declining is cheap.

Configuration is read from the environment at first use:

===========================  ===========================================
``UC_OCR_ENABLED``           ``0`` disables the tier entirely
``UC_OCR_MODE``              ``line`` (default) or ``detect``
``UC_OCR_MIN_CONFIDENCE``    gate for a usable reading (default ``0.62``)
``UC_OCR_EARLY_EXIT_SCORE``  stop the ladder at this score (default ``0.90``)
``UC_OCR_MODEL_TYPE``        ``lite`` selects RapidOCRLite's bundled weights
``UC_OCR_TEXT_SCORE``        engine-side box score floor (default ``0.0``)
``UC_OCR_CONSENSUS``         ``1`` requires two variants to agree (default off)
===========================  ===========================================
"""

from __future__ import annotations

import io
import logging
import os
import threading
import time
from dataclasses import dataclass
from typing import Any, Dict, List, Optional, Sequence, Tuple

logger = logging.getLogger(__name__)

#: Environment switches, named once so callers and tests agree on the spelling.
ENV_ENABLED = "UC_OCR_ENABLED"
ENV_MODE = "UC_OCR_MODE"
ENV_MIN_CONFIDENCE = "UC_OCR_MIN_CONFIDENCE"
ENV_EARLY_EXIT_SCORE = "UC_OCR_EARLY_EXIT_SCORE"
ENV_MODEL_TYPE = "UC_OCR_MODEL_TYPE"
ENV_TEXT_SCORE = "UC_OCR_TEXT_SCORE"
ENV_CONSENSUS = "UC_OCR_CONSENSUS"

#: Defaults, matching the module docstring.
DEFAULT_MIN_CONFIDENCE = 0.62
DEFAULT_EARLY_EXIT_SCORE = 0.90
DEFAULT_MODE = "line"
DEFAULT_TEXT_SCORE = 0.0
DEFAULT_CONSENSUS = False

#: Variant ladder, in the order it is tried. ``raw`` wins most of the time and
#: is the cheapest, so it goes first; the rest only run when it is unconvincing.
VARIANTS: Tuple[str, ...] = ("raw", "gray", "x2", "gray_x2")


@dataclass(frozen=True)
class OcrReading:
    """One accepted reading of a CAPTCHA image."""

    text: str
    score: float
    variant: str
    mode: str
    elapsed_ms: float
    #: How many variants produced this answer (2 when consensus confirmed it).
    agreement: int = 1

    def as_dict(self) -> Dict[str, Any]:
        return {
            "text": self.text,
            "score": round(self.score, 4),
            "variant": self.variant,
            "mode": self.mode,
            "elapsed_ms": round(self.elapsed_ms, 1),
            "agreement": self.agreement,
        }


def _env_float(name: str, default: float) -> float:
    raw = os.getenv(name, "").strip()
    if not raw:
        return default
    try:
        return float(raw)
    except ValueError:
        logger.warning("[LocalOCR] %s=%r is not a number; using %s", name, raw, default)
        return default


def ocr_enabled() -> bool:
    """Whether the local OCR tier is switched on (default: on when installed)."""
    raw = os.getenv(ENV_ENABLED, "").strip().lower()
    if raw in ("0", "false", "no", "off"):
        return False
    return True


def normalize_captcha_text(text: str) -> str:
    """
    Reduce engine output to the characters a CAPTCHA answer can contain.

    Whitespace, punctuation, and box-drawing artefacts are dropped; letters and
    digits are kept as they were recognised, because case is part of the answer
    on many forms and "fixing" it would invent information.
    """
    if not text:
        return ""
    return "".join(character for character in text if character.isalnum())


def _module_present(name: str) -> bool:
    """Whether an importable module exists, without importing it."""
    try:
        import importlib.util

        return importlib.util.find_spec(name) is not None
    except Exception:
        return False


def is_available() -> bool:
    """Return ``True`` when a RapidOCR-compatible package can be imported."""
    return _module_present("rapidocr")


def _preprocess(image_bytes: bytes, variant: str) -> Optional[bytes]:
    """Build one ladder variant as PNG bytes, or ``None`` when Pillow cannot."""
    try:
        from PIL import Image, ImageOps
    except Exception:  # Pillow is a hard dependency of the project, but be safe
        return None
    try:
        with Image.open(io.BytesIO(image_bytes)) as source:
            image = source.convert("RGB")
    except Exception as exc:
        logger.warning("[LocalOCR] cannot decode CAPTCHA image: %s", exc)
        return None

    if variant == "raw":
        prepared = image
    elif variant == "gray":
        prepared = ImageOps.autocontrast(image.convert("L")).convert("RGB")
    elif variant == "x2":
        prepared = image.resize((image.width * 2, image.height * 2), Image.LANCZOS)
    elif variant == "gray_x2":
        grey = ImageOps.autocontrast(image.convert("L")).convert("RGB")
        prepared = grey.resize((grey.width * 2, grey.height * 2), Image.LANCZOS)
    else:
        return None

    buffer = io.BytesIO()
    prepared.save(buffer, format="PNG")
    return buffer.getvalue()


class LocalOcrEngine:
    """
    A RapidOCR engine configured for CAPTCHA images.

    The engine is built lazily on the first :meth:`read` call, because
    constructing it loads model files and the first inference compiles the
    graph (a few seconds on a cold cache). Calls are serialised with a lock:
    the underlying runtimes are not documented as thread-safe, and the solver
    loop is the only caller.
    """

    def __init__(
        self,
        *,
        mode: Optional[str] = None,
        min_confidence: Optional[float] = None,
        early_exit_score: Optional[float] = None,
        model_type: Optional[str] = None,
        text_score: Optional[float] = None,
        consensus: Optional[bool] = None,
        variants: Sequence[str] = VARIANTS,
        engine: Any = None,
    ) -> None:
        self.mode = (mode or os.getenv(ENV_MODE, DEFAULT_MODE)).strip().lower()
        if self.mode not in ("line", "detect"):
            logger.warning("[LocalOCR] unknown mode %r; using %r", self.mode, DEFAULT_MODE)
            self.mode = DEFAULT_MODE
        self.min_confidence = (
            min_confidence
            if min_confidence is not None
            else _env_float(ENV_MIN_CONFIDENCE, DEFAULT_MIN_CONFIDENCE)
        )
        self.early_exit_score = (
            early_exit_score
            if early_exit_score is not None
            else _env_float(ENV_EARLY_EXIT_SCORE, DEFAULT_EARLY_EXIT_SCORE)
        )
        self.model_type = (model_type or os.getenv(ENV_MODEL_TYPE, "")).strip().lower()
        self.text_score = (
            text_score
            if text_score is not None
            else _env_float(ENV_TEXT_SCORE, DEFAULT_TEXT_SCORE)
        )
        self.consensus = (
            consensus
            if consensus is not None
            else os.getenv(ENV_CONSENSUS, "").strip().lower() in ("1", "true", "yes", "on")
        )
        self.variants = tuple(variants)
        self._engine = engine
        self._lock = threading.Lock()
        self._build_error: Optional[str] = None

    # ── Engine lifecycle ──────────────────────────────────────────────────────

    def params(self) -> Dict[str, Any]:
        """The ``RapidOCR(params=...)`` document this tier runs with."""
        params: Dict[str, Any] = {
            "Global.use_cls": False,
            "Global.text_score": self.text_score,
            "Global.log_level": "error",
        }
        if self.mode == "line":
            params["Global.use_det"] = False
        if self.model_type:
            params["Det.model_type"] = self.model_type
            params["Rec.model_type"] = self.model_type
        return params

    def engine(self) -> Any:
        """Return the underlying engine, building it on first use."""
        if self._engine is not None:
            return self._engine
        with self._lock:
            if self._engine is not None:
                return self._engine
            try:
                from rapidocr import RapidOCR
            except Exception as exc:
                self._build_error = f"rapidocr is not installed ({exc})"
                raise RuntimeError(self._build_error) from exc
            try:
                self._engine = RapidOCR(params=self.params())
            except Exception as exc:
                self._build_error = f"RapidOCR could not start ({exc})"
                raise RuntimeError(self._build_error) from exc
            logger.info(
                "[LocalOCR] engine ready (mode=%s, model_type=%s, min_confidence=%.2f)",
                self.mode,
                self.model_type or "default",
                self.min_confidence,
            )
            return self._engine

    @property
    def build_error(self) -> Optional[str]:
        """Why the engine could not be built, when that has happened."""
        return self._build_error

    # ── Reading ───────────────────────────────────────────────────────────────

    def _run_variant(self, engine: Any, image_bytes: bytes, variant: str) -> Tuple[str, float]:
        payload = _preprocess(image_bytes, variant)
        if payload is None:
            return "", 0.0
        result = engine(payload)
        texts = getattr(result, "txts", None) or ()
        scores = getattr(result, "scores", None) or ()
        if not texts:
            return "", 0.0
        joined = "".join(str(text) for text in texts)
        usable = [float(score) for score in scores if score is not None]
        score = sum(usable) / len(usable) if usable else 0.0
        return joined, score

    def read(self, image_bytes: bytes) -> Optional[OcrReading]:
        """
        Read one CAPTCHA image, or return ``None`` when no variant is convincing.

        ``None`` is the signal to fall through to the next solver tier; it is
        never a placeholder for "the image was empty".
        """
        if not image_bytes:
            return None
        try:
            engine = self.engine()
        except RuntimeError as exc:
            logger.warning("[LocalOCR] unavailable: %s", exc)
            return None

        started = time.monotonic()
        readings: List[OcrReading] = []
        for variant in self.variants:
            try:
                with self._lock:
                    raw_text, score = self._run_variant(engine, image_bytes, variant)
            except Exception as exc:
                logger.warning("[LocalOCR] variant %s failed: %s", variant, exc)
                continue
            text = normalize_captcha_text(raw_text)
            if not text:
                continue
            readings.append(
                OcrReading(
                    text=text,
                    score=score,
                    variant=variant,
                    mode=self.mode,
                    elapsed_ms=(time.monotonic() - started) * 1000.0,
                )
            )
            # Consensus needs the whole ladder; without it the first convincing
            # variant is enough, which is what keeps the common case at ~20 ms.
            if not self.consensus and score >= self.early_exit_score:
                break

        if not readings:
            logger.info("[LocalOCR] no text found in any variant")
            return None

        best = max(readings, key=lambda reading: reading.score)
        if self.consensus and len(readings) >= 2:
            runner_up = max(
                (reading for reading in readings if reading is not best),
                key=lambda reading: reading.score,
            )
            if runner_up.text.lower() != best.text.lower():
                logger.info(
                    "[LocalOCR] variants disagree (%r vs %r); deferring to the next solver",
                    best.text,
                    runner_up.text,
                )
                return None
            best = OcrReading(
                text=best.text,
                score=best.score,
                variant=best.variant,
                mode=best.mode,
                elapsed_ms=best.elapsed_ms,
                agreement=2,
            )

        if best.score < self.min_confidence:
            logger.info(
                "[LocalOCR] %r scored %.2f, below the %.2f gate; deferring to the next solver",
                best.text,
                best.score,
                self.min_confidence,
            )
            return None
        logger.info(
            "[LocalOCR] %r (score %.2f, variant %s, agreement %d, %.0f ms)",
            best.text,
            best.score,
            best.variant,
            best.agreement,
            best.elapsed_ms,
        )
        return best

    def read_text(
        self,
        image_bytes: bytes,
        previous: Sequence[str] = (),
    ) -> Optional[str]:
        """
        Read a CAPTCHA image, skipping answers the form already rejected.

        ``previous`` holds the solutions already typed and refused; a repeat of
        one of them cannot succeed, so it is treated as no reading at all and
        the caller escalates to the next tier.
        """
        reading = self.read(image_bytes)
        if reading is None:
            return None
        rejected = {normalize_captcha_text(answer).lower() for answer in previous}
        if reading.text.lower() in rejected:
            logger.info("[LocalOCR] %r was already rejected; escalating", reading.text)
            return None
        return reading.text


_ENGINE: Optional[LocalOcrEngine] = None
_ENGINE_LOCK = threading.Lock()


def get_engine() -> LocalOcrEngine:
    """Return the process-wide engine, building the wrapper on first use."""
    global _ENGINE
    if _ENGINE is None:
        with _ENGINE_LOCK:
            if _ENGINE is None:
                _ENGINE = LocalOcrEngine()
    return _ENGINE


def reset_engine(engine: Optional[LocalOcrEngine] = None) -> None:
    """Replace the process-wide engine (tests, and operators changing settings)."""
    global _ENGINE
    with _ENGINE_LOCK:
        _ENGINE = engine


def read_captcha(image_bytes: bytes, previous: Sequence[str] = ()) -> Optional[str]:
    """
    Read a CAPTCHA with the process-wide engine.

    Returns ``None`` when the tier is disabled, the package is missing, or no
    variant clears the confidence gate — the caller then uses the Claude proxy.
    """
    if not ocr_enabled():
        return None
    return get_engine().read_text(image_bytes, previous)


def describe() -> Dict[str, Any]:
    """Report the tier's configuration and availability, for `uc captcha health`."""
    engine = get_engine()
    return {
        "enabled": ocr_enabled(),
        "available": is_available(),
        "mode": engine.mode,
        "model_type": engine.model_type or "default",
        "min_confidence": engine.min_confidence,
        "early_exit_score": engine.early_exit_score,
        "consensus": engine.consensus,
        "variants": list(engine.variants),
        "build_error": engine.build_error,
    }


__all__ = [
    "DEFAULT_EARLY_EXIT_SCORE",
    "DEFAULT_MIN_CONFIDENCE",
    "DEFAULT_MODE",
    "LocalOcrEngine",
    "OcrReading",
    "VARIANTS",
    "describe",
    "get_engine",
    "is_available",
    "normalize_captcha_text",
    "ocr_enabled",
    "read_captcha",
    "reset_engine",
]
