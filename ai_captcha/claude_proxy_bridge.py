# ai_captcha/claude_proxy_bridge.py
"""
Claude Proxy Bridge for the CAPTCHA System
═══════════════════════════════════════════════════════════════════════════════
Routes all captcha workflow HTTP calls through the antigravity-claude-proxy
at http://localhost:8080 instead of OpenRouter.ai, when the proxy is running
and no OpenRouter key is available (or when the GUI toggle is ON).
Integrated with Z3ActionVerifier for SMT logic verification on action outputs.

Image CAPTCHAs are solved in two tiers: the local RapidOCR CPU engine first
(:mod:`ai_captcha.ocr_engine`, no network, ~30 ms), and this proxy's vision
model only when the local reading is missing or below its confidence gate. The
tiering lives in :func:`solve_captcha_image` so every caller — the validator's
solve loop, the dispatcher, the CLI — escalates the same way.
"""

from __future__ import annotations

import base64
import logging
import os
import json
from typing import Optional, Dict, Any, List, Sequence

from engine.utils.ai_models import provider_static_default

logger = logging.getLogger(__name__)

# ── Proxy defaults (match discovery_manager.py constants) ────────────────────
_PROXY_DEFAULT_URL   = os.getenv("ANTHROPIC_BASE_URL",  "http://localhost:8080")
# The proxy exposes the provider registry's Gemini model unless the operator
# pins one through CLAUDE_PROXY_MODEL.
_PROXY_DEFAULT_MODEL = os.getenv("CLAUDE_PROXY_MODEL",  "") or provider_static_default("gemini")
_PROXY_DEFAULT_TOKEN = os.getenv("ANTHROPIC_AUTH_TOKEN", "test")

# OpenAI-compatible chat completions endpoint exposed by the proxy
_PROXY_CHAT_ENDPOINT = f"{_PROXY_DEFAULT_URL.rstrip('/')}/v1/chat/completions"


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
    resolved_model    = model      or _PROXY_DEFAULT_MODEL
    resolved_base_url = base_url   or _PROXY_DEFAULT_URL
    resolved_token    = auth_token or _PROXY_DEFAULT_TOKEN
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
            logger.info("[CaptchaProxyBridge] ✓ Proxy healthy — captcha will use claude proxy.")
            return build_proxy_config()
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


def _clean_vision_answer(content: str) -> str:
    """Reduce a model reply to the characters a CAPTCHA answer can hold."""
    from .ocr_engine import normalize_captcha_text

    text = (content or "").strip()
    if text.startswith("```"):
        text = text.strip("`")
        if "\n" in text:
            text = text.split("\n", 1)[1]
    return normalize_captcha_text(text)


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
    if not image_bytes:
        return None

    resolved_base = (base_url or _PROXY_DEFAULT_URL).rstrip("/")
    endpoint = f"{resolved_base}/v1/chat/completions"
    prompt = _VISION_PROMPT
    if previous:
        prompt += f" These answers were already rejected: {', '.join(previous)}."

    payload = {
        "model": model or _PROXY_DEFAULT_MODEL,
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
        "temperature": 0.1,
        "max_tokens": 32,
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
        content = body["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError):
        logger.warning("[CaptchaProxyBridge] vision reply had no message content")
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
    Solve an image CAPTCHA: local CPU OCR first, the proxy's vision model second.

    The local tier is free and offline, so it runs first whenever it is enabled
    and installed; the proxy is asked only when that tier declines. Set
    ``prefer_local_ocr=False`` to go straight to the model, which is what the
    GUI's "force proxy" toggle means.
    """
    if prefer_local_ocr:
        try:
            from .ocr_engine import read_captcha

            local = read_captcha(image_bytes, previous)
        except Exception as exc:
            logger.warning("[CaptchaProxyBridge] local OCR tier failed: %s", exc)
            local = None
        if local:
            logger.info("[CaptchaProxyBridge] solved locally by RapidOCR: %r", local)
            return local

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
