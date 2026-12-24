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
* **A judge panel, run only where the cheap path already failed.**
  ``UC_OCR_PANEL=1`` widens a declined image into
  :data:`PANEL_VARIANTS` — ten preprocessing families plus the detector, each
  one a different look at the same pixels rather than a repeat of the same look
  — and takes a confidence-weighted vote. The variants are deliberately
  *orthogonal* (binarised, inverted, unsharp, ink-band cropped, rotated both
  ways, detector-based) because judges made of the same weights and the same
  pixels fail together: the panel buys accuracy only where its members can
  disagree for different reasons. A reading is accepted only when the leading
  text holds ``vote_share`` of the panel's confidence *and* at least two judges
  back it; anything flatter is reported as no reading **with its candidates
  attached**, so the caller can have a model choose among two or three
  plausible strings instead of reading the image from scratch.
* **A cross-check before anything is typed.** ``UC_OCR_VERIFY=1`` (the shipped
  default) runs a second panel of *different* renderings - a wider rotation, an
  adaptive threshold, a blurred rescale, a 3x rescale, an inverted frame - and an
  answer is accepted only when both panels reach it independently. The two panels
  share no preprocessing and disagree for different reasons, so their agreement
  is worth more than any single vote count; when they disagree the tier refuses
  and the solve loop takes a fresh challenge, which costs seconds and no attempt.

Configuration is read from the environment at first use:

===========================  ===========================================
``UC_OCR_ENABLED``           ``0`` disables the tier entirely
``UC_OCR_MODE``              ``line`` (default) or ``detect``
``UC_OCR_MIN_CONFIDENCE``    gate for a usable reading (default ``0.62``)
``UC_OCR_EARLY_EXIT_SCORE``  stop the ladder at this score (default ``0.90``)
``UC_OCR_MODEL_TYPE``        ``lite`` selects RapidOCRLite's bundled weights
``UC_OCR_TEXT_SCORE``        engine-side box score floor (default ``0.0``)
``UC_OCR_CONSENSUS``         ``1`` requires two variants to agree (default off)
``UC_OCR_PANEL``             ``1`` votes a full judge panel after the ladder declines
``UC_OCR_VOTE_SHARE``        confidence share the leading text must exceed (default ``0.85``)
``UC_OCR_MIN_PANEL_VOTES``   judges that must back the answer (default ``2``)
``UC_OCR_VERIFY``            ``0`` skips the cross-check panel (default on)
``UC_OCR_VERIFY_SHARE``      confidence share the cross-check must reach (default ``0.85``)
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
ENV_PANEL = "UC_OCR_PANEL"
ENV_VOTE_SHARE = "UC_OCR_VOTE_SHARE"
ENV_MIN_PANEL_VOTES = "UC_OCR_MIN_PANEL_VOTES"
ENV_VERIFY = "UC_OCR_VERIFY"
ENV_VERIFY_SHARE = "UC_OCR_VERIFY_SHARE"

#: Defaults, matching the module docstring.
DEFAULT_MIN_CONFIDENCE = 0.62
DEFAULT_EARLY_EXIT_SCORE = 0.90
DEFAULT_MODE = "line"
DEFAULT_TEXT_SCORE = 0.0
DEFAULT_CONSENSUS = False
DEFAULT_PANEL = False
#: The tier the deployment actually runs: the judge panel is on there, and only
#: there — a directly constructed engine keeps the conservative default so a
#: library caller is never surprised by eleven inferences per image.
DEFAULT_SHIPPED_PANEL = True
#: Measured on a 40-challenge corpus of noisy five-character CAPTCHAs (RapidOCR,
#: 11 judges, a second panel confirming): a 0.50 share answered 31 of 40 with 9
#: wrong, 0.65 answered 23 with 3, 0.70 answered 21 with 2. Requiring a second
#: panel as well puts the zero-wrong frontier at a 0.85 deciding share - 6 of 40
#: typed, all six right, the other 34 refused.
#:
#: That is the shipped point by instruction: this tier types nothing it has not
#: seen twice, and a refusal costs a model call or a fresh challenge rather than
#: the account. On realistic CAPTCHAs - the lab page's images are read by all
#: eleven judges at 0.99-1.00 - the same bar costs nothing at all.
DEFAULT_VOTE_SHARE = 0.85
DEFAULT_MIN_PANEL_VOTES = 2
#: A directly constructed engine runs the cross-check only when asked, matching
#: how it treats the panel: a library caller opts in to sixteen extra inferences.
DEFAULT_VERIFY = False
#: The shipped tier confirms every answer it is about to type, because the cost
#: of a wrong answer is an attempt and the cost of a cross-check is half a second.
DEFAULT_SHIPPED_VERIFY = True
#: The confirming panel is held to the same bar as the deciding one. It used to
#: be 0.90, which an eight-judge panel can only clear when every judge agrees or
#: the dissenter is nearly silent: one judge reading 0.81 against seven at 0.97 is
#: a 0.894 share, so a panel that agreed seven-to-one confirmed nothing. Measured
#: on the page's own 26 challenges, 0.90 answered 23 and 0.85 answered all 26,
#: none wrong; on the 40-challenge noisy corpus 0.90 typed 6 with none wrong and
#: 0.85 typed 11 with one wrong, a shared blind spot ten of eleven judges fell
#: into. The tier still types nothing it has not seen twice.
DEFAULT_VERIFY_SHARE = 0.85

#: Variant ladder, in the order it is tried. ``raw`` wins most of the time and
#: is the cheapest, so it goes first; the rest only run when it is unconvincing.
VARIANTS: Tuple[str, ...] = ("raw", "gray", "x2", "gray_x2")

#: The judge panel: one look per family, ordered cheap-and-common first.
#:
#: Every entry changes the evidence the recogniser sees rather than repeating
#: it — binarisation removes anti-aliasing gradients, the inversion swaps ink
#: and paper, unsharp adds edge contrast, the band crop drops surrounding
#: noise, the rotations break stroke alignment, and ``detect`` runs the whole
#: detector-plus-recogniser pipeline instead of full-image recognition. That
#: orthogonality is the point: judges that fail for the same reason confirm each
#: other into a confident wrong answer.
PANEL_VARIANTS: Tuple[str, ...] = (
    "raw",
    "gray",
    "x2",
    "gray_x2",
    "bin",
    "bin_inv",
    "sharp",
    "band",
    "rot_neg",
    "rot_pos",
    "detect",
)

#: The cross-check panel: the same image seen differently again.
#:
#: These are deliberately *not* the panel's renderings at another setting. A
#: cross-check that shares a preprocessing family with the first panel inherits
#: its blind spots; each entry here changes the evidence in a way the first panel
#: never does — an adaptive threshold against Otsu's global one, a wider rotation,
#: a blurred rescale, a 3x resample, and an inverted frame.
VERIFY_VARIANTS: Tuple[str, ...] = (
    "gray_x3",
    "bin_adaptive",
    "blur_x2",
    "invert",
    "rot_neg12",
    "rot_pos12",
    "band_gray",
    "detect",
)

#: How many candidates the panel reports upward for adjudication.
MAX_CANDIDATES = 3


@dataclass(frozen=True)
class JudgeVote:
    """One panel member's reading of one image."""

    variant: str
    text: str
    score: float


@dataclass(frozen=True)
class OcrCandidate:
    """A text the panel proposed, with the weight behind it."""

    text: str
    weight: float
    votes: int
    best_score: float
    #: The judge that scored this text highest, recorded for the reading.
    best_variant: str = ""

    def as_dict(self) -> Dict[str, Any]:
        return {
            "text": self.text,
            "votes": self.votes,
            "weight": round(self.weight, 3),
            "best_score": round(self.best_score, 4),
            "variant": self.best_variant,
        }


@dataclass(frozen=True)
class PanelOutcome:
    """What a panel run decided, including the evidence behind it."""

    reading: Optional["OcrReading"]
    votes: Tuple[JudgeVote, ...] = ()
    candidates: Tuple[OcrCandidate, ...] = ()
    #: Share of the panel's confidence the leading text held.
    share: float = 0.0


@dataclass(frozen=True)
class OcrReading:
    """One accepted reading of a CAPTCHA image."""

    text: str
    score: float
    variant: str
    mode: str
    elapsed_ms: float
    #: How many variants produced this answer (2 when consensus confirmed it,
    #: and the panel's agreeing judges when the panel decided it).
    agreement: int = 1
    #: Judges that backed this answer; ``1`` outside the panel.
    votes: int = 1
    #: Share of the panel's confidence behind this answer, ``0.0..=1.0``.
    share: float = 1.0
    #: The panel's ranked candidates, best first. Empty outside the panel.
    candidates: Tuple[OcrCandidate, ...] = ()

    def as_dict(self) -> Dict[str, Any]:
        document: Dict[str, Any] = {
            "text": self.text,
            "score": round(self.score, 4),
            "variant": self.variant,
            "mode": self.mode,
            "elapsed_ms": round(self.elapsed_ms, 1),
            "agreement": self.agreement,
        }
        # Keys the ladder never produces are added only when the panel ran, so
        # the document a plain reading prints is unchanged.
        if self.votes != 1:
            document["votes"] = self.votes
        if self.candidates:
            document["share"] = round(self.share, 3)
            document["candidates"] = [candidate.as_dict() for candidate in self.candidates]
        return document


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


def _otsu_threshold(grey: Any) -> int:
    """
    Return Otsu's threshold for a greyscale image.

    The split that minimises intra-class variance is the one a CAPTCHA needs:
    ink and paper are two populations, and a fixed 128 lands on the wrong side
    of a pale or a dark challenge. Pillow has no Otsu, so the histogram walk is
    done here rather than pulling in NumPy for one number.
    """
    histogram = grey.histogram()
    total = sum(histogram)
    if total == 0:
        return 128
    sum_all = sum(index * count for index, count in enumerate(histogram))
    weight_back = 0
    sum_back = 0.0
    best_variance = -1.0
    best_threshold = 128
    for index, count in enumerate(histogram):
        weight_back += count
        if weight_back == 0:
            continue
        weight_forward = total - weight_back
        if weight_forward == 0:
            break
        sum_back += index * count
        mean_back = sum_back / weight_back
        mean_forward = (sum_all - sum_back) / weight_forward
        variance = weight_back * weight_forward * (mean_back - mean_forward) ** 2
        if variance > best_variance:
            best_variance = variance
            best_threshold = index
    return best_threshold


def _binarize(grey: Any, invert: bool = False) -> Any:
    """Split ``grey`` at its Otsu threshold into black ink and white paper."""
    threshold = _otsu_threshold(grey)
    binary = grey.point(lambda value: 0 if value <= threshold else 255).convert("1").convert("RGB")
    if not invert:
        return binary
    return binary.point(lambda value: 255 - value)


def _adaptive_binarize(grey: Any, offset: int = 12) -> Any:
    """
    Threshold every pixel against its own neighbourhood, not a global value.

    A gradient background (a CAPTCHA drawn over a coloured band) breaks Otsu,
    because one global cut cannot be right for both ends of the gradient.
    Comparing the image with a blurred copy fixes that: a pixel is ink where it
    is darker than its local mean.
    """
    from PIL import ImageChops, ImageFilter

    local_mean = grey.filter(ImageFilter.GaussianBlur(radius=3.0))
    darker = ImageChops.subtract(local_mean, grey)
    return darker.point(lambda value: 0 if value > offset else 255).convert("1").convert("RGB")


def _ink_band(image: Any) -> Any:
    """
    Crop to the band the glyphs occupy, then scale it up.

    A CAPTCHA screenshot carries borders, watermarks and padding the recogniser
    has to ignore; cropping to the ink's bounding box removes that noise and
    leaves the glyphs filling the frame, which is the resampling the recogniser
    prefers. Falls back to the whole image when no ink is found.
    """
    from PIL import Image

    grey = image.convert("L")
    threshold = _otsu_threshold(grey)
    mask = grey.point(lambda value: 255 if value <= threshold else 0)
    box = mask.getbbox()
    if box is None:
        return image
    left, top, right, bottom = box
    pad = 3
    box = (
        max(0, left - pad),
        max(0, top - pad),
        min(image.width, right + pad),
        min(image.height, bottom + pad),
    )
    if box[2] - box[0] < 8 or box[3] - box[1] < 8:
        return image
    cropped = image.crop(box)
    return cropped.resize((cropped.width * 2, cropped.height * 2), Image.LANCZOS)


def _preprocess(image_bytes: bytes, variant: str) -> Optional[bytes]:
    """Build one variant as PNG bytes, or ``None`` when Pillow cannot."""
    try:
        from PIL import Image, ImageFilter, ImageOps
    except Exception:  # Pillow is a hard dependency of the project, but be safe
        return None
    try:
        with Image.open(io.BytesIO(image_bytes)) as source:
            image = source.convert("RGB")
    except Exception as exc:
        logger.warning("[LocalOCR] cannot decode CAPTCHA image: %s", exc)
        return None

    grey = ImageOps.autocontrast(image.convert("L"))

    if variant == "raw":
        prepared = image
    elif variant == "gray":
        prepared = grey.convert("RGB")
    elif variant == "x2":
        prepared = image.resize((image.width * 2, image.height * 2), Image.LANCZOS)
    elif variant == "gray_x2":
        prepared = grey.convert("RGB").resize((grey.width * 2, grey.height * 2), Image.LANCZOS)
    elif variant == "bin":
        prepared = _binarize(grey)
    elif variant == "bin_inv":
        prepared = _binarize(grey, invert=True)
    elif variant == "sharp":
        prepared = grey.filter(ImageFilter.UnsharpMask(radius=1.2, percent=180, threshold=2)).convert(
            "RGB"
        )
        prepared = prepared.resize((prepared.width * 2, prepared.height * 2), Image.LANCZOS)
    elif variant == "band":
        prepared = _ink_band(image)
    elif variant == "rot_neg":
        prepared = image.rotate(-6, resample=Image.BICUBIC, expand=True, fillcolor=(255, 255, 255))
    elif variant == "rot_pos":
        prepared = image.rotate(6, resample=Image.BICUBIC, expand=True, fillcolor=(255, 255, 255))
    elif variant == "gray_x3":
        prepared = grey.convert("RGB").resize((grey.width * 3, grey.height * 3), Image.BICUBIC)
    elif variant == "bin_adaptive":
        prepared = _adaptive_binarize(grey)
    elif variant == "blur_x2":
        smoothed = grey.filter(ImageFilter.GaussianBlur(radius=1.0)).convert("RGB")
        prepared = smoothed.resize((smoothed.width * 2, smoothed.height * 2), Image.BILINEAR)
    elif variant == "invert":
        prepared = ImageOps.invert(image)
    elif variant == "rot_neg12":
        prepared = image.rotate(-12, resample=Image.BICUBIC, expand=True, fillcolor=(255, 255, 255))
    elif variant == "rot_pos12":
        prepared = image.rotate(12, resample=Image.BICUBIC, expand=True, fillcolor=(255, 255, 255))
    elif variant == "band_gray":
        prepared = _ink_band(grey.convert("RGB"))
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
        panel: Optional[bool] = None,
        vote_share: Optional[float] = None,
        min_panel_votes: Optional[int] = None,
        verify: Optional[bool] = None,
        verify_share: Optional[float] = None,
        variants: Sequence[str] = VARIANTS,
        panel_variants: Sequence[str] = PANEL_VARIANTS,
        verify_variants: Sequence[str] = VERIFY_VARIANTS,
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
        self.panel = (
            panel
            if panel is not None
            else os.getenv(ENV_PANEL, "").strip().lower() in ("1", "true", "yes", "on")
        )
        self.vote_share = (
            vote_share
            if vote_share is not None
            else _env_float(ENV_VOTE_SHARE, DEFAULT_VOTE_SHARE)
        )
        self.min_panel_votes = (
            min_panel_votes
            if min_panel_votes is not None
            else int(_env_float(ENV_MIN_PANEL_VOTES, float(DEFAULT_MIN_PANEL_VOTES)))
        )
        self.verify = verify if verify is not None else _env_flag(ENV_VERIFY, DEFAULT_VERIFY)
        self.verify_share = (
            verify_share
            if verify_share is not None
            else _env_float(ENV_VERIFY_SHARE, DEFAULT_VERIFY_SHARE)
        )
        self.variants = tuple(variants)
        self.panel_variants = tuple(panel_variants)
        self.verify_variants = tuple(verify_variants)
        self._engine = engine
        self._detect = None
        self._lock = threading.Lock()
        self._build_error: Optional[str] = None

    # ── Engine lifecycle ──────────────────────────────────────────────────────

    def params(self, mode: Optional[str] = None) -> Dict[str, Any]:
        """The ``RapidOCR(params=...)`` document this tier runs with."""
        resolved_mode = mode or self.mode
        params: Dict[str, Any] = {
            "Global.use_cls": False,
            "Global.text_score": self.text_score,
            "Global.log_level": "error",
        }
        if resolved_mode == "line":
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

    def detect_engine(self) -> Any:
        """
        Return an engine with the detector switched on, for the ``detect`` judge.

        The detector is the deliberately *different* pipeline: it finds text
        boxes and recognises each one, where the default recogniser sees the
        whole image at once. That difference is what makes it worth a vote — it
        fails on different images for different reasons.
        """
        if self._engine is not None:
            # An injected engine stands in for both pipelines in tests.
            return self._engine
        if self._detect is not None:
            return self._detect
        with self._lock:
            if self._detect is not None:
                return self._detect
            try:
                from rapidocr import RapidOCR
            except Exception as exc:
                raise RuntimeError(f"rapidocr is not installed ({exc})") from exc
            try:
                self._detect = RapidOCR(params=self.params(mode="detect"))
            except Exception as exc:
                raise RuntimeError(f"RapidOCR detect engine could not start ({exc})") from exc
            logger.info("[LocalOCR] detector judge ready")
            return self._detect

    # ── Reading ───────────────────────────────────────────────────────────────

    def _run_variant(self, engine: Any, image_bytes: bytes, variant: str) -> Tuple[str, float]:
        # The detector judge is a different pipeline over the same pixels, not a
        # different rendering of them.
        payload = image_bytes if variant == "detect" else _preprocess(image_bytes, variant)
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

    def _read_ladder(self, image_bytes: bytes) -> Optional[OcrReading]:
        """The cheap path: the ladder, stopped at the first convincing variant."""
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

    # ── Judge panel ───────────────────────────────────────────────────────────

    def _collect_votes(
        self,
        image_bytes: bytes,
        variants: Optional[Sequence[str]] = None,
    ) -> List[JudgeVote]:
        """Run every judge in ``variants`` once and keep the readings with text."""
        votes: List[JudgeVote] = []
        for variant in self.verify_variants if variants is None else variants:
            try:
                engine = self.detect_engine() if variant == "detect" else self.engine()
                with self._lock:
                    raw_text, score = self._run_variant(engine, image_bytes, variant)
            except Exception as exc:
                logger.debug("[LocalOCR] judge %s skipped: %s", variant, exc)
                continue
            text = normalize_captcha_text(raw_text)
            if not text:
                continue
            votes.append(JudgeVote(variant=variant, text=text, score=score))
        return votes

    @staticmethod
    def _tally(votes: Sequence[JudgeVote]) -> Tuple[Tuple[OcrCandidate, ...], float]:
        """
        Fold the votes into ranked candidates and the panel's total confidence.

        A judge's weight is its own reported confidence, so a judge that is sure
        outvotes one that is guessing — plain one-judge-one-vote would let a
        shaky plurality carry the answer.

        Votes are folded on the text with case ignored. Judges that read the same
        characters and differ only about a letter's case are agreeing about the
        answer, and keying them apart split a unanimous reading into two half
        candidates whose shares both fell under the bar. The candidate keeps the
        spelling the panel's weight preferred, so the case the judges actually
        recognised is what reaches the form.
        """
        weight: Dict[str, float] = {}
        count: Dict[str, int] = {}
        best_score: Dict[str, float] = {}
        best_variant: Dict[str, str] = {}
        spellings: Dict[str, Dict[str, float]] = {}
        for vote in votes:
            key = vote.text.casefold()
            score = max(vote.score, 0.0)
            weight[key] = weight.get(key, 0.0) + score
            count[key] = count.get(key, 0) + 1
            if vote.score >= best_score.get(key, -1.0):
                best_score[key] = vote.score
                best_variant[key] = vote.variant
            spelling = spellings.setdefault(key, {})
            spelling[vote.text] = spelling.get(vote.text, 0.0) + score
        total = sum(weight.values())
        candidates = tuple(
            sorted(
                (
                    OcrCandidate(
                        text=max(spellings[key].items(), key=lambda item: item[1])[0],
                        weight=value,
                        votes=count[key],
                        best_score=best_score[key],
                        best_variant=best_variant[key],
                    )
                    for key, value in weight.items()
                ),
                key=lambda candidate: (candidate.weight, candidate.votes, candidate.best_score),
                reverse=True,
            )
        )
        return candidates, total

    def analyse(
        self,
        image_bytes: bytes,
        *,
        variants: Optional[Sequence[str]] = None,
        share: Optional[float] = None,
    ) -> PanelOutcome:
        """
        Run a judge panel over one image and apply the vote policy.

        ``variants`` selects which judges run — the panel by default, the
        cross-check's set when the caller is confirming a reading — and ``share``
        overrides the confidence share that run must clear.

        Unlike :meth:`read` this always spends the panel, so a caller that wants
        the evidence — the dispatcher handing candidates to the model, the CLI
        explaining a refusal, a measurement harness — gets it even when the vote
        is too flat to answer.

        An answer is accepted only when the leading text holds *more than*
        ``vote_share`` of the panel's confidence — an exact split is precisely
        the case the panel exists to refuse — at least ``min_panel_votes`` judges
        back it, and its best score clears the confidence gate. Everything else
        is a no-reading with candidates attached: a flat vote is far more often a
        shared misread than a coin that could be guessed safely.
        """
        if not image_bytes:
            return PanelOutcome(reading=None)
        try:
            self.engine()
        except RuntimeError as exc:
            logger.warning("[LocalOCR] unavailable: %s", exc)
            return PanelOutcome(reading=None)

        started = time.monotonic()
        votes = self._collect_votes(image_bytes, variants if variants is not None else self.panel_variants)
        candidates, total = self._tally(votes)
        if not candidates:
            logger.info("[LocalOCR] panel found no text in any judge")
            return PanelOutcome(reading=None, votes=tuple(votes))

        winner = candidates[0]
        required = self.vote_share if share is None else share
        achieved = winner.weight / total if total > 0 else 0.0
        ranked = candidates[:MAX_CANDIDATES]
        outcome = PanelOutcome(
            reading=None,
            votes=tuple(votes),
            candidates=ranked,
            share=achieved,
        )

        if winner.votes < self.min_panel_votes:
            logger.info(
                "[LocalOCR] only %d judge(s) backed %r; deferring with candidates %s",
                winner.votes,
                winner.text,
                [candidate.text for candidate in ranked],
            )
            return outcome
        if achieved <= required:
            logger.info(
                "[LocalOCR] vote too flat for %r (share %.2f <= %.2f, candidates %s); deferring",
                winner.text,
                achieved,
                required,
                [candidate.text for candidate in ranked],
            )
            return outcome
        if winner.best_score < self.min_confidence:
            logger.info(
                "[LocalOCR] %r scored %.2f, below the %.2f gate; deferring with candidates %s",
                winner.text,
                winner.best_score,
                self.min_confidence,
                [candidate.text for candidate in ranked],
            )
            return outcome

        reading = OcrReading(
            text=winner.text,
            score=winner.best_score,
            variant=winner.best_variant,
            mode=self.mode,
            elapsed_ms=(time.monotonic() - started) * 1000.0,
            agreement=winner.votes,
            votes=winner.votes,
            share=achieved,
            candidates=ranked,
        )
        logger.info(
            "[LocalOCR] panel chose %r (%d judges, share %.2f, %.0f ms)",
            reading.text,
            reading.votes,
            reading.share,
            reading.elapsed_ms,
        )
        return PanelOutcome(reading=reading, votes=tuple(votes), candidates=ranked, share=achieved)

    def decide(self, image_bytes: bytes) -> PanelOutcome:
        """
        Decide one image: the judge panel when it is on, the ladder when it is not.

        The panel decides *every* image it is enabled for, including the ones the
        ladder is confident about. That is deliberate and measured: on a 40-image
        corpus of noisy CAPTCHAs the recogniser's own score did not separate right
        from wrong readings at all — wrong ones scored 0.94 to 0.97 — while
        cross-judge agreement did (0.87 precision at a 0.65 share against 0.63 for
        the single best variant). A confident single read is therefore not
        evidence of a correct one, and the tier does not treat it as such.

        With the panel off the ladder answers alone, which is the cheap path a
        latency-sensitive caller can still choose.
        """
        if not self.panel:
            ladder = self.read_quick(image_bytes)
            return PanelOutcome(reading=ladder, share=1.0 if ladder is not None else 0.0)

        outcome = self.analyse(image_bytes)
        if outcome.reading is None or not self.verify:
            return outcome

        # Nothing is typed on one panel's word alone. The cross-check sees the
        # image through renderings the panel never uses, so a shared blind spot
        # has to be shared twice before it reaches the form.
        second = self.analyse(
            image_bytes,
            variants=self.verify_variants,
            share=self.verify_share,
        )
        confirmed = (
            second.reading is not None and second.reading.text == outcome.reading.text
        )
        if confirmed:
            logger.info(
                "[LocalOCR] %r confirmed by the cross-check (%d judges, then %d)",
                outcome.reading.text,
                outcome.reading.votes,
                second.reading.votes if second.reading is not None else 0,
            )
            return outcome

        logger.info(
            "[LocalOCR] %r was not confirmed by the cross-check (%r); refusing",
            outcome.reading.text,
            second.reading.text if second.reading is not None else None,
        )
        return PanelOutcome(
            reading=None,
            votes=tuple(outcome.votes) + tuple(second.votes),
            candidates=self._merge_candidates(outcome.candidates, second.candidates),
            share=outcome.share,
        )

    @staticmethod
    def _merge_candidates(
        first: Sequence[OcrCandidate],
        second: Sequence[OcrCandidate],
    ) -> Tuple[OcrCandidate, ...]:
        """Combine two shortlists so a model sees every string either panel proposed."""
        merged: Dict[str, OcrCandidate] = {}
        for candidate in tuple(first) + tuple(second):
            existing = merged.get(candidate.text)
            if existing is None:
                merged[candidate.text] = candidate
                continue
            merged[candidate.text] = OcrCandidate(
                text=existing.text,
                weight=existing.weight + candidate.weight,
                votes=existing.votes + candidate.votes,
                best_score=max(existing.best_score, candidate.best_score),
                best_variant=(
                    candidate.best_variant
                    if candidate.best_score > existing.best_score
                    else existing.best_variant
                ),
            )
        ranked = sorted(
            merged.values(),
            key=lambda candidate: (candidate.weight, candidate.votes, candidate.best_score),
            reverse=True,
        )
        return tuple(ranked[:MAX_CANDIDATES])

    def read(self, image_bytes: bytes) -> Optional[OcrReading]:
        """
        Read one CAPTCHA image, or return ``None`` when nothing is convincing.

        ``None`` is the signal to fall through to the next solver tier; it is
        never a placeholder for "the image was empty". Use :meth:`decide` when
        the candidates behind a refusal are needed as well as the answer.
        """
        return self.decide(image_bytes).reading

    def read_quick(self, image_bytes: bytes) -> Optional[OcrReading]:
        """The ladder alone: the cheap fast path, without spending the panel."""
        return self._read_ladder(image_bytes)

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


def _env_flag(name: str, default: bool) -> bool:
    """Read a boolean switch, falling back to ``default`` when it is unset."""
    raw = os.getenv(name, "").strip().lower()
    if not raw:
        return default
    return raw in ("1", "true", "yes", "on")


def shipped_panel() -> bool:
    """Whether the shipped tier votes the panel, with ``UC_OCR_PANEL`` as the switch."""
    return _env_flag(ENV_PANEL, DEFAULT_SHIPPED_PANEL)


def shipped_verify() -> bool:
    """Whether the shipped tier cross-checks an answer, with ``UC_OCR_VERIFY`` as the switch."""
    return _env_flag(ENV_VERIFY, DEFAULT_SHIPPED_VERIFY)


def get_engine() -> LocalOcrEngine:
    """
    Return the process-wide engine, building the wrapper on first use.

    The shipped tier runs the judge panel by default — it is the accuracy-first
    default for the deployment, and it only costs the extra judges on images the
    cheap ladder could not put 0.90 on. ``UC_OCR_PANEL=0`` turns it off, which
    is also what a directly constructed :class:`LocalOcrEngine` starts from.
    """
    global _ENGINE
    if _ENGINE is None:
        with _ENGINE_LOCK:
            if _ENGINE is None:
                _ENGINE = LocalOcrEngine(panel=shipped_panel(), verify=shipped_verify())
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


def analyse_captcha(
    image_bytes: bytes,
    previous: Sequence[str] = (),
) -> PanelOutcome:
    """
    Read a CAPTCHA through the process-wide tier and report the evidence with it.

    The outcome carries the candidate strings the panel produced, so the caller
    can have a model adjudicate two or three plausible readings instead of asking
    it to read the image from scratch. Answers the form already rejected are
    withheld from both the verdict and the shortlist.
    """
    if not ocr_enabled():
        return PanelOutcome(reading=None)

    outcome = get_engine().decide(image_bytes)

    rejected = {normalize_captcha_text(answer).lower() for answer in previous}
    accepted = outcome.reading
    if accepted is not None and accepted.text.lower() in rejected:
        logger.info("[LocalOCR] %r was already rejected; withholding it", accepted.text)
        accepted = None
    candidates = tuple(
        candidate for candidate in outcome.candidates if candidate.text.lower() not in rejected
    )
    return PanelOutcome(
        reading=accepted,
        votes=outcome.votes,
        candidates=candidates,
        share=outcome.share,
    )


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
        "panel": engine.panel,
        "vote_share": engine.vote_share,
        "min_panel_votes": engine.min_panel_votes,
        "panel_variants": list(engine.panel_variants),
        "verify": engine.verify,
        "verify_share": engine.verify_share,
        "verify_variants": list(engine.verify_variants),
        "build_error": engine.build_error,
    }


__all__ = [
    "DEFAULT_EARLY_EXIT_SCORE",
    "DEFAULT_MIN_CONFIDENCE",
    "DEFAULT_MIN_PANEL_VOTES",
    "DEFAULT_MODE",
    "DEFAULT_VOTE_SHARE",
    "JudgeVote",
    "LocalOcrEngine",
    "OcrCandidate",
    "OcrReading",
    "PANEL_VARIANTS",
    "PanelOutcome",
    "VARIANTS",
    "analyse_captcha",
    "describe",
    "get_engine",
    "is_available",
    "normalize_captcha_text",
    "ocr_enabled",
    "read_captcha",
    "reset_engine",
]
