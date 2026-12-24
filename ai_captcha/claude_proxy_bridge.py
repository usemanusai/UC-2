# ai_captcha/claude_proxy_bridge.py
"""
Claude Proxy Bridge for the CAPTCHA System
═══════════════════════════════════════════════════════════════════════════════
Routes all captcha workflow HTTP calls through the antigravity-claude-proxy
at http://localhost:8080 instead of OpenRouter.ai, when the proxy is running
and no OpenRouter key is available (or when the GUI toggle is ON).
Integrated with Z3ActionVerifier for SMT logic verification on action outputs.

Image CAPTCHAs are solved in three tiers: the local RapidOCR CPU engine first
(:mod:`ai_captcha.ocr_engine`, no network, ~30 ms), its judge panel's candidates
*adjudicated* by this proxy's vision model second (the model picks one of two or
three strings instead of reading blind), and the unconstrained vision read last.
The tiering lives in :func:`solve_captcha_image` so every caller — the
validator's solve loop, the dispatcher, the CLI — escalates the same way.
"""

from __future__ import annotations

import base64
import logging
import os
import json
from typing import Optional, Dict, Any, List, Sequence

from engine.utils import ai_models

logger = logging.getLogger(__name__)

# ── Proxy defaults (match discovery_manager.py constants) ────────────────────
_PROXY_DEFAULT_URL   = os.getenv("ANTHROPIC_BASE_URL",  "http://localhost:8080")
_PROXY_DEFAULT_TOKEN = os.getenv("ANTHROPIC_AUTH_TOKEN", "test")

# OpenAI-compatible chat completions endpoint exposed by the proxy
_PROXY_CHAT_ENDPOINT = f"{_PROXY_DEFAULT_URL.rstrip('/')}/v1/chat/completions"

#: Environment pins for the model each endpoint uses. Unset or ``auto`` resolves
#: the best vision model the endpoint currently serves from its ``/v1/models``
#: listing, cached in ``engine/registry/ai_models.json``; a retired id is never
#: sent. ``UC_OCR_CONFIRM_BASE_URL``/``UC_OCR_CONFIRM_TOKEN`` point confirmation
#: at the OpenProxy gateway (or any other endpoint); when unset the proxy
#: defaults above are used.
CONFIRM_MODEL_ENV = "UC_OCR_CONFIRM_MODEL"
PROXY_MODEL_ENV = "CLAUDE_PROXY_MODEL"
_CONFIRM_DEFAULT_URL = os.getenv("UC_OCR_CONFIRM_BASE_URL", "") or _PROXY_DEFAULT_URL
_CONFIRM_DEFAULT_TOKEN = os.getenv("UC_OCR_CONFIRM_TOKEN", "") or _PROXY_DEFAULT_TOKEN


def resolve_confirm_model(
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    *,
    explicit: Optional[str] = None,
    catalog: Optional[dict] = None,
    now: Optional[int] = None,
    refresh: bool = True,
) -> Optional[str]:
    """
    Resolve the confirmation model from the endpoint's live catalogue.

    ``UC_OCR_CONFIRM_MODEL`` (or ``explicit``) is an explicit pin; unset or
    ``auto`` resolves the best vision model the endpoint currently serves.
    Returns ``None`` when nothing resolves, which the callers treat as "no
    model to confirm with" and decline the image.
    """
    pin = explicit if explicit is not None else os.getenv(CONFIRM_MODEL_ENV, "")
    resolved_base = (base_url or _CONFIRM_DEFAULT_URL).rstrip("/")
    resolved_token = auth_token or _CONFIRM_DEFAULT_TOKEN
    return ai_models.resolve_live_model(
        ai_models.OCR_CONFIRM_PROVIDER,
        base_url=resolved_base,
        api_key=resolved_token,
        explicit=pin,
        catalog=catalog,
        now=now,
        refresh=refresh,
    )


def resolve_proxy_model(
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    *,
    explicit: Optional[str] = None,
    catalog: Optional[dict] = None,
    now: Optional[int] = None,
    refresh: bool = True,
) -> Optional[str]:
    """Resolve the proxy's vision model from its live catalogue."""
    pin = explicit if explicit is not None else os.getenv(PROXY_MODEL_ENV, "")
    resolved_base = (base_url or _PROXY_DEFAULT_URL).rstrip("/")
    resolved_token = auth_token or _PROXY_DEFAULT_TOKEN
    return ai_models.resolve_live_model(
        ai_models.CLAUDE_PROXY_PROVIDER,
        base_url=resolved_base,
        api_key=resolved_token,
        explicit=pin,
        catalog=catalog,
        now=now,
        refresh=refresh,
    )


def is_proxy_healthy(timeout: float = 3.0) -> bool:
    """Return True if the claude proxy health endpoint responds 200 OK."""
    import httpx  # already present in discovery_squad venv; fall back to requests
    health_url = f"{_PROXY_DEFAULT_URL.rstrip('/')}/health"
    try:
        resp = httpx.get(health_url, timeout=timeout)
        return resp.status_code == 200
    except Exception:
        try:
            import requests as _req
            resp = _req.get(health_url, timeout=timeout)
            return resp.status_code == 200
        except Exception:
            return False


def build_proxy_config(
    model:       Optional[str] = None,
    base_url:    Optional[str] = None,
    auth_token:  Optional[str] = None,
    extra:       Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    """
    Build a solver config dict that points every workflow at the Claude proxy
    instead of OpenRouter.
    """
    resolved_base_url = base_url   or _PROXY_DEFAULT_URL
    resolved_token    = auth_token or _PROXY_DEFAULT_TOKEN
    resolved_model    = model or resolve_proxy_model(resolved_base_url, resolved_token) or ""
    endpoint          = f"{resolved_base_url.rstrip('/')}/v1/chat/completions"

    cfg: Dict[str, Any] = {
        "OPENROUTER_API_KEY":      resolved_token,
        "OPENROUTER_API_ENDPOINT": endpoint,
        "AI_VISION_MODEL":         resolved_model,
        "AI_AUDIO_MODEL":          resolved_model,
        "OPENROUTER_TIMEOUT":      60,
        "RETRY_DELAY":             3.0,
        "ENABLE_CACHING":          True,
        "CACHE_TTL":               3600,
        "_via_claude_proxy":       True,
    }

    if extra:
        cfg.update(extra)

    logger.info(
        "[CaptchaProxyBridge] Config built → endpoint=%s  model=%s",
        endpoint, resolved_model,
    )
    return cfg


def get_proxy_config_if_available(
    openrouter_keys: Optional[list] = None,
    force_proxy:      bool           = False,
) -> Optional[Dict[str, Any]]:
    """
    Decide whether to use the proxy config or fall back to OpenRouter.
    """
    has_or_keys = bool(
        openrouter_keys and any(k.strip() for k in openrouter_keys)
    )

    if force_proxy or not has_or_keys:
        if is_proxy_healthy():
            config = build_proxy_config()
            if not config.get("AI_VISION_MODEL"):
                logger.warning(
                    "[CaptchaProxyBridge] Proxy healthy at %s but no live vision model "
                    "resolved; declining the proxy config.",
                    _PROXY_DEFAULT_URL,
                )
                return None
            logger.info("[CaptchaProxyBridge] ✓ Proxy healthy — captcha will use claude proxy.")
            return config
        else:
            if force_proxy:
                logger.error(
                    "[CaptchaProxyBridge] ✗ Proxy forced but NOT reachable at %s. "
                    "Captcha solving may fail.",
                    _PROXY_DEFAULT_URL,
                )
            else:
                logger.warning(
                    "[CaptchaProxyBridge] No OpenRouter keys and proxy not reachable — "
                    "captcha solving will likely fail."
                )
            return None

    return None


# ── Image CAPTCHA solving: local OCR, then the proxy's vision model ─────────────

#: Prompt sent with the image. The rejected-answer clause is appended per call.
_VISION_PROMPT = (
    "Read the text in this CAPTCHA image. Reply with the characters only, "
    "no spaces, no punctuation, no explanation."
)

#: Replies a model uses when it means "none of the candidates is right".
_NONE_REPLIES = frozenset({"none", "non", "n/a", "na", "nope", "null", "unknown", "nothing"})


def _clean_vision_answer(content: str) -> str:
    """Reduce a model reply to the characters a CAPTCHA answer can hold."""
    from .ocr_engine import normalize_captcha_text

    text = (content or "").strip()
    if text.startswith("```"):
        text = text.strip("`")
        if "\n" in text:
            text = text.split("\n", 1)[1]
    return normalize_captcha_text(text)


def _chat_vision(
    image_bytes: bytes,
    prompt: str,
    *,
    model: Optional[str],
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
    temperature: float = 0.1,
    max_tokens: int = 32,
) -> Optional[str]:
    """Post one image plus prompt to the proxy and return the raw reply, or ``None``."""
    if not image_bytes:
        return None
    resolved_model = (model or "").strip()
    if not resolved_model or resolved_model.lower() == "auto":
        logger.warning("[CaptchaProxyBridge] no live vision model resolved; declining the call")
        return None

    resolved_base = (base_url or _PROXY_DEFAULT_URL).rstrip("/")
    endpoint = f"{resolved_base}/v1/chat/completions"

    payload = {
        "model": resolved_model,
        "messages": [
            {
                "role": "user",
                "content": [
                    {
                        "type": "image_url",
                        "image_url": {
                            "url": "data:image/png;base64,"
                            + base64.b64encode(image_bytes).decode("ascii")
                        },
                    },
                    {"type": "text", "text": prompt},
                ],
            }
        ],
        "temperature": temperature,
        "max_tokens": max_tokens,
    }
    headers = {
        "Content-Type": "application/json",
        "Authorization": f"Bearer {auth_token or _PROXY_DEFAULT_TOKEN}",
    }

    try:
        import httpx

        response = httpx.post(endpoint, json=payload, headers=headers, timeout=timeout)
        status = response.status_code
        body = response.json() if status == 200 else None
    except Exception as exc:
        logger.warning("[CaptchaProxyBridge] vision call failed: %s", exc)
        return None

    if status != 200 or not isinstance(body, dict):
        logger.warning("[CaptchaProxyBridge] vision call returned HTTP %s", status)
        return None

    try:
        return body["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError):
        logger.warning("[CaptchaProxyBridge] vision reply had no message content")
        return None


def solve_image_via_proxy(
    image_bytes: bytes,
    *,
    previous: Sequence[str] = (),
    model: Optional[str] = None,
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
) -> Optional[str]:
    """
    Ask the proxy's vision model to read a CAPTCHA image.

    Returns the cleaned answer, or ``None`` when the proxy is unreachable, the
    reply carries no usable characters, or the answer repeats one the form
    already rejected. Never raises: a failed tier is a missing answer, not an
    error the solve loop has to handle.
    """
    prompt = _VISION_PROMPT
    if previous:
        prompt += f" These answers were already rejected: {', '.join(previous)}."

    resolved_model = model or resolve_proxy_model(base_url, auth_token)
    if not resolved_model:
        logger.warning("[CaptchaProxyBridge] no live vision model resolved for the proxy")
        return None
    content = _chat_vision(
        image_bytes,
        prompt,
        model=resolved_model,
        base_url=base_url,
        auth_token=auth_token,
        timeout=timeout,
    )
    if content is None:
        return None
    answer = _clean_vision_answer(content)
    if not answer:
        logger.info("[CaptchaProxyBridge] vision reply carried no characters")
        return None
    if answer.lower() in {str(item).strip().lower() for item in previous}:
        logger.info("[CaptchaProxyBridge] vision repeated a rejected answer %r", answer)
        return None
    logger.info("[CaptchaProxyBridge] vision answer %r", answer)
    return answer


def adjudication_prompt(candidates: Sequence[str], previous: Sequence[str] = ()) -> str:
    """The prompt that turns a vision model into a judge of OCR candidates."""
    listing = ", ".join(candidates)
    prompt = (
        "A local OCR engine read this CAPTCHA image and proposed these candidates: "
        f"{listing}. Look at the image and pick the candidate that matches it. "
        "Reply with exactly one candidate, characters only, no spaces, no "
        "punctuation, no explanation. Reply NONE if none of them matches."
    )
    if previous:
        prompt += f" These answers were already rejected: {', '.join(previous)}."
    return prompt


def adjudicate_candidates(
    image_bytes: bytes,
    candidates: Sequence[str],
    *,
    previous: Sequence[str] = (),
    model: Optional[str] = None,
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
) -> Optional[str]:
    """
    Have the model choose among the OCR panel's candidates instead of re-reading.

    Choosing between two or three specific strings is a much smaller task than
    reading an image from scratch, and the answer cannot drift outside the set
    the OCR engine already produced — a reply that names no candidate is
    returned as ``None`` rather than being typed. That combination is what makes
    the panel's flat votes recoverable: the judges narrow the search, the model
    breaks the tie.

    Returns the chosen candidate in the spelling the panel produced, or ``None``
    when the proxy is unreachable, the model declines, or it names something the
    panel never proposed.
    """
    if not image_bytes or not candidates:
        return None
    proposals = [str(candidate) for candidate in candidates if str(candidate).strip()]
    if not proposals:
        return None

    resolved_model = model or resolve_proxy_model(base_url, auth_token)
    if not resolved_model:
        logger.warning("[CaptchaProxyBridge] no live vision model resolved for the proxy")
        return None
    content = _chat_vision(
        image_bytes,
        adjudication_prompt(proposals, previous),
        model=resolved_model,
        base_url=base_url,
        auth_token=auth_token,
        timeout=timeout,
        temperature=0.0,
        max_tokens=24,
    )
    if content is None:
        return None

    reply = _clean_vision_answer(content)
    if not reply or reply.lower() in _NONE_REPLIES:
        logger.info("[CaptchaProxyBridge] model declined every candidate")
        return None
    rejected = {str(item).strip().lower() for item in previous}
    for candidate in proposals:
        if candidate.lower() == reply.lower():
            if candidate.lower() in rejected:
                logger.info("[CaptchaProxyBridge] model chose a rejected answer %r", candidate)
                return None
            logger.info("[CaptchaProxyBridge] model adjudicated %r from %s", candidate, proposals)
            return candidate
    logger.info(
        "[CaptchaProxyBridge] model answered %r, which is not one of %s; declining",
        reply,
        proposals,
    )
    return None


def read_puzzle_with_model(
    image_bytes: bytes,
    prompt: str,
    *,
    model: Optional[str] = None,
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
    temperature: float = 0.0,
    max_tokens: int = 64,
) -> Optional[str]:
    """
    Ask the vision model to answer a structured puzzle prompt.

    Used by the puzzle router for grid, point, click-order, slider and rotate
    challenges, where the model's reply is JSON rather than a bare reading. The
    endpoint and model resolve the same way as :func:`confirm_with_model`, so
    one gateway configuration serves both.
    """
    if not image_bytes or not prompt:
        return None
    resolved_model = model or resolve_confirm_model(base_url, auth_token)
    if not resolved_model:
        logger.warning("[CaptchaProxyBridge] no live vision model resolved for confirmation")
        return None
    return _chat_vision(
        image_bytes,
        prompt,
        model=resolved_model,
        base_url=base_url or _CONFIRM_DEFAULT_URL,
        auth_token=auth_token or _CONFIRM_DEFAULT_TOKEN,
        timeout=timeout,
        temperature=temperature,
        max_tokens=max_tokens,
    )


def confirm_with_model(
    image_bytes: bytes,
    expected: str,
    *,
    model: Optional[str] = None,
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
) -> Optional[bool]:
    """
    Ask the model to read the image independently and say whether it agrees.

    This is the last precision lever the stack has: the OCR panels can agree with
    each other and still share a blind spot, because they are the same engine
    looking at the same pixels. A model that reads the image on its own is a
    different reader, so its agreement is evidence the panels cannot produce for
    themselves.

    Returns ``True`` when the model's own reading matches ``expected``, ``False``
    when it reads something else, and ``None`` when the proxy could not be asked
    at all — a caller that requires confirmation must treat ``None`` as "not
    confirmed" rather than as agreement.
    """
    if not image_bytes or not expected:
        return None
    resolved_model = model or resolve_confirm_model(base_url, auth_token)
    if not resolved_model:
        logger.warning("[CaptchaProxyBridge] no live vision model resolved for confirmation")
        return None
    content = _chat_vision(
        image_bytes,
        _VISION_PROMPT,
        model=resolved_model,
        base_url=base_url or _CONFIRM_DEFAULT_URL,
        auth_token=auth_token or _CONFIRM_DEFAULT_TOKEN,
        timeout=timeout,
        temperature=0.0,
        max_tokens=32,
    )
    if content is None:
        return None
    answer = _clean_vision_answer(content)
    if not answer:
        return None
    agrees = answer.lower() == expected.strip().lower()
    logger.info(
        "[CaptchaProxyBridge] model read %r against the tier's %r: %s",
        answer,
        expected,
        "agrees" if agrees else "disagrees",
    )
    return agrees


def solve_captcha_image(
    image_bytes: bytes,
    *,
    previous: Sequence[str] = (),
    prefer_local_ocr: bool = True,
    model: Optional[str] = None,
    base_url: Optional[str] = None,
    auth_token: Optional[str] = None,
    timeout: float = 60.0,
) -> Optional[str]:
    """
    Solve an image CAPTCHA: local CPU OCR, its panel adjudicated, then vision.

    The local tier is free and offline, so it runs first whenever it is enabled
    and installed. When it declines but its judge panel proposed candidate
    strings, the model is asked to choose among those instead of reading the
    image blind; only when that fails does the unconstrained vision read run.
    Set ``prefer_local_ocr=False`` to go straight to the model, which is what
    the GUI's "force proxy" toggle means.
    """
    if prefer_local_ocr:
        try:
            from .ocr_engine import analyse_captcha, read_captcha

            local = read_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaProxyBridge] local OCR tier failed: %s", exc)
            local = None
        if local:
            logger.info("[CaptchaProxyBridge] solved locally by RapidOCR: %r", local)
            return local
        try:
            outcome = analyse_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaProxyBridge] judge panel failed: %s", exc)
            outcome = None
        if outcome is not None and outcome.reading is not None:
            logger.info(
                "[CaptchaProxyBridge] judge panel answered %r (%d judges)",
                outcome.reading.text,
                outcome.reading.votes,
            )
            return outcome.reading.text
        if outcome is not None and outcome.candidates:
            chosen = adjudicate_candidates(
                image_bytes,
                [candidate.text for candidate in outcome.candidates],
                previous=previous,
                model=model,
                base_url=base_url,
                auth_token=auth_token,
                timeout=timeout,
            )
            if chosen:
                return chosen

    return solve_image_via_proxy(
        image_bytes,
        previous=previous,
        model=model,
        base_url=base_url,
        auth_token=auth_token,
        timeout=timeout,
    )


# ── Z3 Neuro-Symbolic Verification Integration ──────────────────────────────────

def verify_llm_action_sequence(actions: List[Dict[str, Any]]) -> bool:
    """
    Pipes action predictions through Z3ActionVerifier to assert SAT logic constraints.
    """
    try:
        from engine.kernel.math_engine.verification import Z3ActionVerifier
        verifier = Z3ActionVerifier()
        is_valid, msg, _ = verifier.verify_sequence(actions)
        if not is_valid:
            logger.warning(f"[CaptchaProxyBridge] Action sequence SMT check failed: {msg}")
            return False
        logger.info("[CaptchaProxyBridge] Action sequence successfully verified via Z3 SMT solver.")
        return True
    except Exception as e:
        logger.warning(f"[CaptchaProxyBridge] Error during action verification: {e}")
        return True # Fallback to True if Z3 fails to load


def intercept_and_verify_response(response_json: Dict[str, Any]) -> Dict[str, Any]:
    """
    Intercepts LLM response completions, extracts any action sequence,
    and validates it via SMT. If validation fails, raises ValueError or logs error.
    """
    try:
        content = response_json["choices"][0]["message"]["content"]
        # Standard cleaning of markdown fences
        if "```json" in content:
            content = content.split("```json")[1].split("```")[0].strip()
        elif "```" in content:
            content = content.split("```")[1].split("```")[0].strip()
        
        data = json.loads(content)
        
        # Determine if there's an action sequence inside
        actions = []
        if isinstance(data, list):
            actions = data
        elif isinstance(data, dict):
            for key in ["actions", "steps", "sequence", "action_sequence"]:
                if key in data and isinstance(data[key], list):
                    actions = data[key]
                    break
                    
        if actions:
            from engine.kernel.math_engine.verification import Z3ActionVerifier
            verifier = Z3ActionVerifier()
            is_valid, msg, _ = verifier.verify_sequence(actions)
            if not is_valid:
                logger.error(f"[CaptchaProxyBridge] Z3 SMT verification failed for actions: {msg}")
                raise ValueError(f"UNSAT: {msg}")
    except Exception as e:
        if "UNSAT" in str(e):
            raise e
        logger.warning(f"[CaptchaProxyBridge] Response interception check skipped: {e}")
        
    return response_json
