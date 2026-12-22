"""
ai_captcha/twocaptcha_api.py
=========================
2Captcha client. The protocol loop lives in :mod:`ai_captcha.base_api`; this
module fixes the service endpoint and the public class name.
"""
from __future__ import annotations

from .base_api import BaseCaptchaAPI


class TwoCaptchaAPI(BaseCaptchaAPI):
    """2Captcha JSON API client."""

    base_url = "https://api.2captcha.com"
