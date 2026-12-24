"""
ai_captcha/captcha_dispatcher.py
===================================
Central dispatcher that routes captcha solve requests to the configured
service (CapSolver, 2captcha, AntiCaptcha) and records telemetry in
``CaptchaStatsManager`` for every attempt.

Image CAPTCHAs go through :meth:`CaptchaDispatcher.solve_image`, which tries
three tiers in order and stops at the first answer: the local RapidOCR CPU
engine (:mod:`ai_captcha.ocr_engine`), the local Claude proxy's vision model
(:mod:`ai_captcha.claude_proxy_bridge`), and finally the paid vendor API. The
local tiers are free and offline, so a text CAPTCHA normally never reaches a
network call.
"""
from __future__ import annotations

import base64
import os
import time
import logging
from typing import Any, Optional, Sequence

from .capsolver_api import CapsolverAPI
from .twocaptcha_api import TwoCaptchaAPI
from .anticaptcha_api import AntiCaptchaAPI

logger = logging.getLogger(__name__)

# Captcha type constants
TYPE_6CHAR       = "6char_alphanum"
TYPE_TEXT        = "text_variable"
TYPE_MATH        = "math_captcha"
TYPE_IMG_SELECT  = "image_select"
TYPE_AUDIO       = "audio_captcha"
TYPE_RECAPTCHA   = "recaptcha_v2"
TYPE_HCAPTCHA    = "hcaptcha"
TYPE_AUTO        = "auto"

#: Environment switch for the adjudication tier. Off by default: measured against
#: a real vision model, choosing from the panel's shortlist recovered 6 of 17
#: refusals and picked a wrong string 10 times, so it is a tool for an operator
#: who wants the extra recovery, not a default for a precision-first tier.
ENV_ADJUDICATE = "UC_OCR_ADJUDICATE"

#: Environment switch for the strictest mode: an OCR answer is typed only when the
#: proxy's model reads the same string independently. A mismatch, or a proxy that
#: cannot be reached, declines the image entirely so the solve loop takes a fresh
#: challenge instead of typing a guess.
ENV_REQUIRE_MODEL = "UC_OCR_REQUIRE_MODEL"

#: Whether model confirmation is the standing behaviour. It is on wherever a
#: model is configured to confirm with — the proxy tier on and the local OCR
#: tier reading the image — and ``0`` restores the plain tier ladder. Where no
#: model is configured there is nothing to confirm with, so the strict panel
#: stays the last word.
DEFAULT_REQUIRE_MODEL = True


def _env_flag(name: str, default: bool) -> bool:
    """Read a boolean environment switch, falling back to ``default``."""
    raw = os.getenv(name)
    if raw is None or not raw.strip():
        return default
    return raw.strip().lower() in ("1", "true", "yes", "on")

#: Service labels the image tiers record their telemetry under.
SERVICE_LOCAL_OCR = "local-ocr"
SERVICE_LOCAL_OCR_ADJUDICATED = "local-ocr-adjudicated"
SERVICE_CLAUDE_PROXY = "claude-proxy"

#: The vendor task type every one of the three services uses for "read this image".
VENDOR_IMAGE_TASK = "ImageToTextTask"


class CaptchaDispatcher:
    """
    Routes captcha solve requests to the active service and records
    all attempts to ``CaptchaStatsManager``.

    Parameters
    ----------
    service : str
        One of ``"capsolver"``, ``"2captcha"``, ``"anticaptcha"``.
    api_key : str
        API key for the selected service.
    use_local_ocr : bool
        Run the local RapidOCR CPU tier before any network call.
    use_proxy : bool
        Ask the local Claude proxy's vision model when the local tier declines.
    proxy_model, proxy_base_url, proxy_token
        Overrides for the proxy tier; ``None`` uses the bridge defaults.
    """

    def __init__(
        self,
        service: str = "capsolver",
        api_key: str = "",
        *,
        use_local_ocr: bool = True,
        use_proxy: bool = True,
        adjudicate: Optional[bool] = None,
        require_model: Optional[bool] = None,
        proxy_model: Optional[str] = None,
        proxy_base_url: Optional[str] = None,
        proxy_token: Optional[str] = None,
    ) -> None:
        self.service = service
        self.api_key = api_key
        self.use_local_ocr = use_local_ocr
        self.use_proxy = use_proxy
        self.adjudicate = (
            adjudicate
            if adjudicate is not None
            else os.getenv(ENV_ADJUDICATE, "").strip().lower() in ("1", "true", "yes", "on")
        )
        self.require_model = (
            require_model
            if require_model is not None
            else _env_flag(ENV_REQUIRE_MODEL, DEFAULT_REQUIRE_MODEL)
        )
        self.proxy_model = proxy_model
        self.proxy_base_url = proxy_base_url
        self.proxy_token = proxy_token

        if service == "capsolver":
            self.api = CapsolverAPI(api_key)
        elif service == "2captcha":
            self.api = TwoCaptchaAPI(api_key)
        elif service == "anticaptcha":
            self.api = AntiCaptchaAPI(api_key)
        else:
            logger.warning("[CaptchaDispatcher] Unknown service %r — no API client.", service)
            self.api = None

        # Lazy-import to avoid circular deps at module load time
        self._stats: Optional[Any] = None

    def _get_stats(self) -> Any:
        """Return (and cache) the CaptchaStatsManager singleton."""
        if self._stats is None:
            try:
                from engine.registry.captcha_stats import CaptchaStatsManager
                self._stats = CaptchaStatsManager()
            except Exception as exc:
                logger.warning("[CaptchaDispatcher] CaptchaStatsManager unavailable: %s", exc)
        return self._stats

    def solve(self, task_type: str, **kwargs: Any) -> Optional[str]:
        """
        Dispatch a captcha solve request to the active API and record
        the outcome in CaptchaStatsManager.

        Parameters
        ----------
        task_type : str
            One of the TYPE_* constants defined in this module.
        **kwargs
            Passed verbatim to the underlying API's ``solve()`` method.

        Returns
        -------
        str or None
            The solved captcha token/answer, or ``None`` on failure.
        """
        if not self.api:
            logger.error("[CaptchaDispatcher] No API client configured for service %r.", self.service)
            return None

        stats = self._get_stats()
        if stats:
            try:
                stats.record_request(self.service)
            except Exception:
                pass

        start = time.monotonic()
        result: Optional[str] = None
        success = False

        try:
            result = self.api.solve(task_type, **kwargs)
            success = result is not None
        except Exception as exc:
            logger.error("[CaptchaDispatcher] Solve error (%s/%s): %s", self.service, task_type, exc)
            success = False
        finally:
            elapsed = time.monotonic() - start
            if stats:
                try:
                    if success:
                        stats.record_success(self.service, elapsed)
                    else:
                        stats.record_failure(self.service, elapsed)
                except Exception:
                    pass

        return result

    # ── Image CAPTCHAs: local OCR, then the proxy, then the vendor ────────────

    def _record(self, service: str, success: bool, elapsed: float) -> None:
        """Record one tier's outcome, swallowing telemetry failures."""
        stats = self._get_stats()
        if not stats:
            return
        try:
            stats.record_request(service)
            if success:
                stats.record_success(service, elapsed)
            else:
                stats.record_failure(service, elapsed)
        except Exception:
            pass

    def prewarm(self) -> bool:
        """
        Load the local OCR engine before the first image.

        The engine is a process-wide singleton, so warming it once at the start
        of a run keeps the model load off the first CAPTCHA. Returns ``True``
        when the tier is warm, ``False`` when it is disabled, not installed, or
        failed to start — none of which is fatal, because the next solve retries.
        """
        if not self.use_local_ocr:
            return False
        try:
            from .ocr_engine import get_engine, is_available, ocr_enabled

            if not (ocr_enabled() and is_available()):
                return False
            engine = get_engine()
            engine.engine()
            logger.info("[CaptchaDispatcher] local OCR engine warm")
            return True
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] local OCR warmup failed: %s", exc)
            return False

    def _solve_local_ocr(
        self,
        image_bytes: bytes,
        previous: Sequence[str],
    ) -> Optional[str]:
        """Tier 1: the local RapidOCR CPU engine."""
        if not self.use_local_ocr:
            return None
        try:
            from .ocr_engine import read_captcha

            answer = read_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] local OCR tier failed: %s", exc)
            return None
        if answer:
            logger.info("[CaptchaDispatcher] solved locally by RapidOCR: %r", answer)
        return answer

    def _solve_proxy(self, image_bytes: bytes, previous: Sequence[str]) -> Optional[str]:
        """Tier 2: the local Claude proxy's vision model."""
        if not self.use_proxy:
            return None
        try:
            from .claude_proxy_bridge import solve_image_via_proxy

            return solve_image_via_proxy(
                image_bytes,
                previous=previous,
                model=self.proxy_model,
                base_url=self.proxy_base_url,
                auth_token=self.proxy_token,
            )
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] proxy tier failed: %s", exc)
            return None

    def _solve_confirmed(self, image_bytes: bytes, previous: Sequence[str]) -> Optional[str]:
        """
        The standing mode wherever a model is available: type an OCR answer
        only when that model reads it too.

        The panels are one engine looking at one image; a model is a different
        reader, so its independent agreement is the only evidence the tier cannot
        manufacture for itself. When it disagrees — or cannot be asked — nothing
        is typed at all, and the solve loop takes a fresh challenge. That trades
        throughput for the one property worth having here: no wrong answer ever
        reaches the form from this tier.
        """
        start = time.monotonic()
        try:
            from .ocr_engine import read_captcha

            answer = read_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] local OCR tier failed: %s", exc)
            answer = None
        elapsed = time.monotonic() - start
        if not answer:
            self._record(SERVICE_LOCAL_OCR, False, elapsed)
            logger.info("[CaptchaDispatcher] nothing to confirm; declining the image")
            return None
        self._record(SERVICE_LOCAL_OCR, True, elapsed)

        try:
            from .claude_proxy_bridge import confirm_with_model

            agrees = confirm_with_model(
                image_bytes,
                answer,
                model=self.proxy_model,
                base_url=self.proxy_base_url,
                auth_token=self.proxy_token,
            )
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] model confirmation failed: %s", exc)
            agrees = None
        if agrees:
            self._record(SERVICE_LOCAL_OCR_ADJUDICATED, True, time.monotonic() - start)
            logger.info("[CaptchaDispatcher] %r confirmed by the model", answer)
            return answer
        self._record(SERVICE_LOCAL_OCR_ADJUDICATED, False, time.monotonic() - start)
        logger.info(
            "[CaptchaDispatcher] %r was not confirmed (%s); declining the image",
            answer,
            "no model" if agrees is None else "model disagreed",
        )
        return None

    def _solve_adjudicated(self, image_bytes: bytes, previous: Sequence[str]) -> Optional[str]:
        """
        Tier 1.5: have the proxy's model choose among the OCR panel's candidates.

        The local tier can decline while its judge panel still proposed two or
        three plausible strings. Choosing between those is a far smaller task
        than reading the image blind, and the answer cannot leave the set the
        OCR engine produced — which is why this tier sits between the free local
        engine and the unconstrained vision read.
        """
        if not self.use_proxy or not self.use_local_ocr or not self.adjudicate:
            return None
        try:
            from .ocr_engine import analyse_captcha

            outcome = analyse_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] judge panel failed: %s", exc)
            return None
        if outcome.reading is not None:
            # The panel voted an answer during that run; the local tier's own
            # refusal was only the ladder's. Answering here keeps the claim.
            logger.info(
                "[CaptchaDispatcher] judge panel answered %r (%d judges)",
                outcome.reading.text,
                outcome.reading.votes,
            )
            return outcome.reading.text
        if not outcome.candidates:
            return None
        try:
            from .claude_proxy_bridge import adjudicate_candidates

            chosen = adjudicate_candidates(
                image_bytes,
                [candidate.text for candidate in outcome.candidates],
                previous=previous,
                model=self.proxy_model,
                base_url=self.proxy_base_url,
                auth_token=self.proxy_token,
            )
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] adjudication failed: %s", exc)
            return None
        if chosen:
            logger.info("[CaptchaDispatcher] model adjudicated the panel's %r", chosen)
        return chosen

    def _solve_vendor(self, image_bytes: bytes) -> Optional[str]:
        """Tier 3: the paid vendor's image-to-text task."""
        if not self.api or not (self.api_key or "").strip():
            return None
        body = base64.b64encode(image_bytes).decode("ascii")
        try:
            answer = self.api.solve(VENDOR_IMAGE_TASK, body=body)
        except Exception as exc:
            logger.error("[CaptchaDispatcher] vendor image task failed: %s", exc)
            return None
        if isinstance(answer, dict):
            answer = answer.get("text") or answer.get("solution")
        return str(answer) if answer else None

    def solve_image(
        self,
        image_bytes: bytes,
        captcha_type: str = TYPE_AUTO,
        previous_attempts: Optional[Sequence[str]] = None,
    ) -> Optional[str]:
        """
        Solve an image CAPTCHA through the tiers, in cost order.

        The local OCR tier is free and offline; adjudicating the panel's
        candidates costs one local model call and cannot leave the candidate
        set; the unconstrained vision read costs the same call without that
        guard; the vendor tier costs money. Each runs only when the one before
        it produced nothing. ``previous_attempts`` are the answers the form
        already rejected — every tier is told about them so none of them
        repeats a known-wrong answer.

        When model confirmation is on (the default) and a model is configured
        to confirm with — the proxy tier on and the local OCR tier reading the
        image — the confirmed path replaces the ladder: only an answer the
        model reads too is typed. With no model to confirm with, or with the
        local tier switched off, the ladder runs as before.

        Returns the answer, or ``None`` when every tier declined. Never raises.
        """
        if not image_bytes:
            return None
        previous = [str(item) for item in (previous_attempts or ()) if str(item).strip()]

        if self.require_model and self.use_proxy and self.use_local_ocr:
            return self._solve_confirmed(image_bytes, previous)

        for label, tier in (
            (SERVICE_LOCAL_OCR, lambda: self._solve_local_ocr(image_bytes, previous)),
            (
                SERVICE_LOCAL_OCR_ADJUDICATED,
                lambda: self._solve_adjudicated(image_bytes, previous),
            ),
            (SERVICE_CLAUDE_PROXY, lambda: self._solve_proxy(image_bytes, previous)),
            (self.service, lambda: self._solve_vendor(image_bytes)),
        ):
            start = time.monotonic()
            try:
                answer = tier()
            except Exception as exc:
                logger.error("[CaptchaDispatcher] %s tier raised: %s", label, exc)
                answer = None
            elapsed = time.monotonic() - start
            if answer:
                self._record(label, True, elapsed)
                logger.info(
                    "[CaptchaDispatcher] %s solved the image CAPTCHA (%s) in %.0f ms",
                    label,
                    captcha_type,
                    elapsed * 1000.0,
                )
                return answer
            self._record(label, False, elapsed)

        logger.warning("[CaptchaDispatcher] every image tier declined (%s)", captcha_type)
        return None

    def _vision_read_puzzle(self, puzzle: Any, prompt: str) -> Optional[str]:
        """Read a structured puzzle (grid, point, slider, ...) with the model."""
        if not self.use_proxy or not getattr(puzzle, "images", ()):
            return None
        try:
            from .claude_proxy_bridge import read_puzzle_with_model

            return read_puzzle_with_model(
                puzzle.images[0],
                prompt,
                model=self.proxy_model,
                base_url=self.proxy_base_url,
                auth_token=self.proxy_token,
            )
        except Exception as exc:
            logger.warning("[CaptchaDispatcher] puzzle vision read failed: %s", exc)
            return None

    def _vendor_solve_puzzle(self, task_type: str, params: dict) -> Optional[Any]:
        """Send one puzzle task to the configured vendor."""
        if not self.api or not (self.api_key or "").strip():
            return None
        try:
            return self.api.solve(task_type, **params)
        except Exception as exc:
            logger.error("[CaptchaDispatcher] vendor puzzle task failed: %s", exc)
            return None

    def solve_puzzle(self, puzzle: Any) -> Any:
        """
        Solve any puzzle kind through the router: text, math, numeric, grid,
        point, click-order, slider, rotate, audio, or a token widget.

        The router tries the puzzle's routes in cost order — local OCR, the
        local vision model, the vendor, an extension solver — and verifies each
        answer structurally before returning it. Returns a
        :class:`ai_captcha.puzzle_router.PuzzleAnswer`; ``answer.solved`` is
        false when every route declined.
        """
        from .puzzle_router import PuzzleRouter

        confirmer = None
        if self.use_proxy:
            from .claude_proxy_bridge import confirm_with_model

            confirmer = lambda image, expected: confirm_with_model(  # noqa: E731
                image,
                expected,
                model=self.proxy_model,
                base_url=self.proxy_base_url,
                auth_token=self.proxy_token,
            )
        router = PuzzleRouter(
            ocr_reader=(
                (lambda image: self._solve_local_ocr(image, list(getattr(puzzle, "previous", ()))))
                if self.use_local_ocr
                else None
            ),
            vision_reader=self._vision_read_puzzle,
            vendor_solver=self._vendor_solve_puzzle,
            vendor_name=self.service,
            confirmer=confirmer,
            require_model=bool(self.require_model and self.use_proxy and self.use_local_ocr),
        )
        return router.solve(puzzle)


def get_dispatcher(
    service: str = "capsolver",
    api_key: str = "",
    api_keys: Optional[list] = None,
    force_new: bool = False,
    force_proxy: bool = False,
) -> CaptchaDispatcher:
    """
    Factory helper — returns a configured ``CaptchaDispatcher``.

    Key precedence matches the engine's CLI rule: an explicit ``api_key`` wins,
    then the first entry of the ``api_keys`` rotation list. ``force_new`` is
    accepted so callers can express their intent; the dispatcher holds no
    cached instance and the vendor clients are constructed per call, so the flag
    changes nothing here. ``force_proxy`` skips the local OCR tier, which is what
    the GUI toggle means: send the image to the model, not to the CPU engine.
    """
    resolved_key = (api_key or "").strip()
    if not resolved_key and api_keys:
        resolved_key = str(api_keys[0] or "").strip()
    return CaptchaDispatcher(service, resolved_key, use_local_ocr=not force_proxy)

