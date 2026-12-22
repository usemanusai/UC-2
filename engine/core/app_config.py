"""
engine/core/app_config.py
===========================
Central application configuration registry.

Provides a single ``AppConfig`` dataclass that is loaded once at startup
from the active settings manager and cached as a module-level singleton.
All subsystems (browser_factory, discovery_bridge, captcha_dispatcher) read
from this object instead of querying settings individually.

Usage
-----
    from engine.core.app_config import get_config, reload_config

    cfg = get_config()
    print(cfg.openrouter_keys)
"""
from __future__ import annotations

import json
import logging
import os
import threading
from dataclasses import dataclass, field
from typing import Any, Dict, Iterable, List, Optional

logger = logging.getLogger(__name__)

_lock = threading.RLock()
_config: Optional["AppConfig"] = None

#: Document written by ``validator_pro_v2.save_settings`` (encrypted at rest).
SETTINGS_RELATIVE_PATH = os.path.join("engine", "registry", "settings.json")
#: Path override, mirroring ``ai_models.CATALOG_PATH_ENV`` so tests and
#: alternate installs can point the loader at their own document.
SETTINGS_PATH_ENV = "UC_SETTINGS_PATH"


def _default_chat_model(provider_id: str = "openrouter") -> str:
    """Default model for a provider, resolved through the catalogue layer."""
    try:
        from engine.utils.ai_models import default_chat_model

        return default_chat_model(provider_id) or ""
    except Exception as exc:  # catalogue unavailable at import time
        logger.debug("[AppConfig] Catalogue default unavailable: %s", exc)
        return ""


def _default_chat_model_for(provider_id: str) -> str:
    """Provider-scoped alias of :func:`_default_chat_model` for dataclass factories."""
    return _default_chat_model(provider_id)


@dataclass
class AppConfig:
    """
    Runtime configuration snapshot.

    All fields have safe defaults so the application can start even when no
    settings file exists yet.
    """
    # --- AI / LLM ---
    openrouter_keys: List[str] = field(default_factory=list)
    # Resolved through the catalogue layer so the dashboard cannot pin a model
    # the engine has already retired (see engine.utils.ai_models).
    preferred_model: str = field(default_factory=_default_chat_model)
    claude_proxy_enabled: bool = False
    claude_proxy_url: str = "http://localhost:8080"
    claude_proxy_model: str = field(default_factory=lambda: _default_chat_model_for("gemini"))

    # --- Browser ---
    headless: bool = False
    thread_count: int = 1
    debug_port_base: int = 9222
    chrome_binary: Optional[str] = None
    chromedriver_path: Optional[str] = None
    user_agent: str = (
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
        "AppleWebKit/537.36 (KHTML, like Gecko) "
        "Chrome/124.0.0.0 Safari/537.36"
    )
    extensions_dir: str = "_ext_unpacked"

    # --- Captcha ---
    captcha_service: str = "capsolver"
    captcha_api_key: str = ""
    use_rekt_captcha: bool = True

    # --- Proxy ---
    proxy_mode: str = "No Proxy"
    proxy_list: List[str] = field(default_factory=list)
    proxy_source_url: str = ""
    proxy_update_interval: int = 300

    # --- Session ---
    temp_sessions_dir: str = "temp_sessions"
    session_max_age: int = 3600
    session_cleanup_interval: int = 300

    # --- Telegram ---
    telegram_bot_token: str = ""
    telegram_chat_id: str = ""

    # --- Output ---
    output_dir: str = "results"


def get_config() -> AppConfig:
    """Return the active ``AppConfig``, loading defaults if not yet initialised."""
    global _config
    with _lock:
        if _config is None:
            _config = _load_from_settings()
        return _config


def reload_config() -> AppConfig:
    """Force a reload from the settings manager and return the new config."""
    global _config
    with _lock:
        _config = _load_from_settings()
        return _config


def set_config(cfg: AppConfig) -> None:
    """Inject a pre-built config (used in tests or GUI live-reload)."""
    global _config
    with _lock:
        _config = cfg


# ── Internal ──────────────────────────────────────────────────────────────────

def settings_document_path(project_root: Optional[str] = None) -> str:
    """Resolve the settings document: environment override, then the project root."""
    override = (os.environ.get(SETTINGS_PATH_ENV) or "").strip()
    if override:
        return override
    root = project_root or os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
    return os.path.join(root, SETTINGS_RELATIVE_PATH)


def load_settings_document(path: Optional[str] = None) -> Dict[str, Any]:
    """
    Read the settings document, tolerating both at-rest forms.

    ``save_settings`` writes AES-GCM ciphertext through
    ``math_engine.crypto.encrypt_string``; that helper's ``decrypt_string``
    returns plaintext JSON unchanged, so one code path reads both an encrypted
    production document and a hand-written plaintext one. A corrupt primary
    falls through to the ``.bak`` rotation, mirroring ``load_settings``.
    """
    path = path or settings_document_path()
    for candidate in (path, path + ".bak"):
        try:
            with open(candidate, "r", encoding="utf-8") as handle:
                raw = handle.read().strip()
        except OSError:
            continue
        if not raw:
            continue
        plaintext = raw
        try:
            from engine.kernel.math_engine.crypto import decrypt_string

            plaintext = decrypt_string(raw)
        except Exception as exc:  # crypto layer unavailable or key mismatch
            logger.debug("[AppConfig] Decryption unavailable for %s: %s", candidate, exc)
        try:
            document = json.loads(plaintext)
        except (TypeError, ValueError):
            logger.warning("[AppConfig] %s is not a JSON settings document", candidate)
            continue
        if isinstance(document, dict):
            return document
        logger.warning("[AppConfig] %s holds %s, not a settings object", candidate, type(document).__name__)
    return {}


def _first_present(document: Dict[str, Any], keys: Iterable[str], default: Any = None) -> Any:
    """Return the first value whose key exists and is not ``None``."""
    for key in keys:
        if key in document and document[key] is not None:
            return document[key]
    return default


def _to_bool(value: Any, default: bool = False) -> bool:
    """Coerce the several truthy spellings the settings UI and JSON produce."""
    if isinstance(value, bool):
        return value
    if value is None:
        return default
    if isinstance(value, (int, float)):
        return value != 0
    text = str(value).strip().lower()
    if text in ("1", "true", "yes", "on", "enabled"):
        return True
    if text in ("0", "false", "no", "off", "disabled", ""):
        return False
    return default


def _to_int(value: Any, default: int) -> int:
    """
    Coerce to int, keeping ``default`` when the value is unusable.

    JSON documents hand back floats for numeric fields written by other tools
    (``6.0``), so real numbers are truncated rather than rejected.
    """
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return int(value) if value == value and abs(value) != float("inf") else default
    try:
        return int(str(value).strip())
    except (TypeError, ValueError):
        return default


def _load_from_settings() -> AppConfig:
    """
    Build an :class:`AppConfig` from the settings layer.

    Preference order: the optional ``engine.registry.settings_manager`` façade
    when an install provides one, then the JSON document that
    ``validator_pro_v2.save_settings`` writes. Both carry the GUI's ``var_*``
    keys, and the legacy ``openrouter_api_keys``/``preferred_model`` spellings
    are still honoured so an older document keeps working. Any failure degrades
    to the dataclass defaults — startup must never block on settings.
    """
    cfg = AppConfig()
    try:
        document = _read_via_settings_manager()
        if document is None:
            document = load_settings_document()
    except Exception as exc:
        logger.warning("[AppConfig] Could not load settings (%s); using defaults.", exc)
        return cfg

    if not document:
        logger.info("[AppConfig] No settings document found; using defaults.")
        return cfg

    try:
        cfg.openrouter_keys = _to_list(
            _first_present(document, ("var_openrouter_keys", "openrouter_api_keys", "openrouter_api_key"), "")
        )
        cfg.preferred_model = (
            str(_first_present(document, ("var_openrouter_model", "preferred_model"), "") or "").strip()
            or cfg.preferred_model
        )
        cfg.claude_proxy_enabled = _to_bool(
            _first_present(document, ("var_claude_proxy_enabled", "claude_proxy_enabled"), False)
        )
        cfg.claude_proxy_url = (
            str(_first_present(document, ("var_claude_proxy_url", "claude_proxy_url"), "") or "").strip()
            or cfg.claude_proxy_url
        )
        cfg.claude_proxy_model = (
            str(_first_present(document, ("var_claude_proxy_model", "claude_proxy_model"), "") or "").strip()
            or cfg.claude_proxy_model
        )

        cfg.headless = _to_bool(_first_present(document, ("var_headless", "headless"), False))
        cfg.thread_count = max(1, _to_int(_first_present(document, ("thread_count", "var_thread_count"), 1), 1))
        cfg.debug_port_base = _to_int(
            _first_present(document, ("debug_port_base", "var_debug_port_base"), cfg.debug_port_base),
            cfg.debug_port_base,
        )
        cfg.chrome_binary = str(_first_present(document, ("chrome_binary", "var_chrome_binary"), "") or "").strip() or None
        cfg.chromedriver_path = (
            str(_first_present(document, ("chromedriver_path", "var_chromedriver_path"), "") or "").strip() or None
        )
        cfg.user_agent = (
            str(_first_present(document, ("user_agent", "var_user_agent"), "") or "").strip() or cfg.user_agent
        )
        cfg.extensions_dir = (
            str(_first_present(document, ("extensions_dir", "var_extensions_dir"), "") or "").strip()
            or cfg.extensions_dir
        )

        cfg.captcha_service = (
            str(_first_present(document, ("captcha_service", "var_captcha_service"), "") or "").strip()
            or cfg.captcha_service
        )
        cfg.captcha_api_key = str(_first_present(document, ("captcha_api_key", "var_captcha_api_key"), "") or "")
        cfg.use_rekt_captcha = _to_bool(
            _first_present(document, ("var_rektcaptcha_enabled", "use_rekt_captcha"), cfg.use_rekt_captcha),
            cfg.use_rekt_captcha,
        )

        proxy_enabled = _to_bool(_first_present(document, ("var_proxy_enabled",), False))
        proxy_mode = str(_first_present(document, ("proxy_mode", "var_proxy_mode"), "") or "").strip()
        if proxy_mode:
            cfg.proxy_mode = proxy_mode
        elif proxy_enabled:
            cfg.proxy_mode = "Rotating Proxies"
        else:
            cfg.proxy_mode = "No Proxy"
        cfg.proxy_list = _to_list(_first_present(document, ("proxy_list", "var_proxy_list"), ""))
        cfg.proxy_source_url = str(
            _first_present(document, ("proxy_source_url", "var_proxy_list_path"), "") or ""
        ).strip()
        cfg.proxy_update_interval = _to_int(
            _first_present(document, ("proxy_update_interval", "var_proxy_update_interval"), cfg.proxy_update_interval),
            cfg.proxy_update_interval,
        )

        cfg.temp_sessions_dir = (
            str(_first_present(document, ("temp_sessions_dir", "var_temp_sessions_dir"), "") or "").strip()
            or cfg.temp_sessions_dir
        )
        cfg.session_max_age = _to_int(
            _first_present(document, ("session_max_age", "var_session_max_age"), cfg.session_max_age),
            cfg.session_max_age,
        )
        cfg.session_cleanup_interval = _to_int(
            _first_present(
                document, ("session_cleanup_interval", "var_session_cleanup_interval"), cfg.session_cleanup_interval
            ),
            cfg.session_cleanup_interval,
        )

        cfg.telegram_bot_token = str(
            _first_present(document, ("capture_telegram_bot_token", "telegram_bot_token"), "") or ""
        )
        cfg.telegram_chat_id = str(
            _first_present(document, ("capture_telegram_chat_id", "telegram_chat_id"), "") or ""
        )

        cfg.output_dir = (
            str(_first_present(document, ("output_dir", "var_output_dir"), "") or "").strip() or cfg.output_dir
        )

        logger.info("[AppConfig] Loaded %d settings key(s).", len(document))
    except Exception as exc:
        logger.warning("[AppConfig] Settings document unusable (%s); using defaults.", exc)
        return AppConfig()
    return cfg


def _read_via_settings_manager() -> Optional[Dict[str, Any]]:
    """
    Return the settings mapping from ``engine.registry.settings_manager``.

    That façade ships in some installs only, so its absence is reported as
    ``None`` rather than as an error; the JSON document is the documented
    fallback. A manager that is present but fails is also downgraded to ``None``
    so a broken façade cannot stop the application from starting.
    """
    try:
        from engine.registry.settings_manager import SettingsManager  # type: ignore
    except ImportError:
        return None
    try:
        settings = SettingsManager().get_all()
    except Exception as exc:
        logger.warning("[AppConfig] SettingsManager failed (%s); falling back to the JSON document.", exc)
        return None
    if isinstance(settings, dict):
        return settings
    logger.warning("[AppConfig] SettingsManager returned %s; falling back to the JSON document.", type(settings).__name__)
    return None


def _to_list(value: object) -> List[str]:
    """Convert a newline/comma-delimited string (or list) to a clean list of strings."""
    if isinstance(value, list):
        return [str(v).strip() for v in value if str(v).strip()]
    if not value:
        return []
    raw = str(value)
    if "\n" in raw:
        return [s.strip() for s in raw.splitlines() if s.strip()]
    if "," in raw:
        return [s.strip() for s in raw.split(",") if s.strip()]
    stripped = raw.strip()
    return [stripped] if stripped else []
