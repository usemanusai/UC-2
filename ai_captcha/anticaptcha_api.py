"""
ai_captcha/anticaptcha_api.py
=========================
AntiCaptcha client. The protocol loop lives in :mod:`ai_captcha.base_api`; this
module fixes the service endpoint and the public class name.
"""
from __future__ import annotations

from .base_api import BaseCaptchaAPI


class AntiCaptchaAPI(BaseCaptchaAPI):
    """AntiCaptcha JSON API client."""

    base_url = "https://api.anti-captcha.com"
