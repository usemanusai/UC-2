"""Coverage for engine.core.app_config.

The registry is the only place every subsystem reads runtime settings from, so
the tests exercise the real loader end to end: the encrypted document that
``validator_pro_v2.save_settings`` writes, the plaintext form, the ``.bak``
rotation, and the graceful degradation that keeps a broken document from
stopping startup.
"""

from __future__ import annotations

import json
import threading

import pytest

from engine.core import app_config
from engine.core.app_config import (
    AppConfig,
    _first_present,
    _to_bool,
    _to_int,
    _to_list,
    get_config,
    load_settings_document,
    reload_config,
    set_config,
    settings_document_path,
)

pytestmark = [pytest.mark.unit, pytest.mark.filesystem]


@pytest.fixture(autouse=True)
def _isolate_config(monkeypatch, tmp_path):
    """Reset the singleton and point the loader at a sandbox document."""
    original = app_config._config
    monkeypatch.setenv("UC_SETTINGS_PATH", str(tmp_path / "settings.json"))
    app_config._config = None
    yield
    app_config._config = original


def write_settings(tmp_path, payload, *, encrypt=False, name="settings.json"):
    path = tmp_path / name
    text = json.dumps(payload)
    if encrypt:
        from engine.kernel.math_engine.crypto import encrypt_string

        text = encrypt_string(text)
    path.write_text(text, encoding="utf-8")
    return path


# ── Defaults ─────────────────────────────────────────────────────────────────


def test_defaults_are_complete_and_safe():
    config = AppConfig()

    assert config.openrouter_keys == []
    assert config.headless is False
    assert config.thread_count == 1
    assert config.debug_port_base == 9222
    assert config.captcha_service == "capsolver"
    assert config.proxy_mode == "No Proxy"
    assert config.proxy_list == []
    assert config.session_max_age == 3600
    assert config.output_dir == "results"
    assert config.chrome_binary is None
    assert config.chromedriver_path is None
    assert "Mozilla/5.0" in config.user_agent


def test_preferred_model_comes_from_the_registry_not_a_frozen_string():
    from extension_configurator import BYOK_PROVIDERS

    assert AppConfig().preferred_model == BYOK_PROVIDERS["openrouter"]["model"]


def test_claude_proxy_model_comes_from_the_registry():
    from extension_configurator import BYOK_PROVIDERS

    assert AppConfig().claude_proxy_model == BYOK_PROVIDERS["gemini"]["model"]


# ── Singleton lifecycle ──────────────────────────────────────────────────────


def test_get_config_caches_one_instance():
    first = get_config()
    second = get_config()

    assert first is second


def test_reload_config_replaces_the_cached_instance():
    first = get_config()
    second = reload_config()

    assert second is not first
    assert get_config() is second


def test_set_config_injects_an_instance():
    custom = AppConfig(headless=True)
    set_config(custom)

    assert get_config() is custom
    assert get_config().headless is True


def test_get_config_is_thread_safe():
    results: list = []
    barrier = threading.Barrier(8)

    def read():
        barrier.wait()
        results.append(get_config())

    threads = [threading.Thread(target=read) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()

    assert len({id(config) for config in results}) == 1


# ── Document resolution ──────────────────────────────────────────────────────


def test_settings_path_honours_the_environment_override(monkeypatch, tmp_path):
    target = tmp_path / "custom" / "settings.json"
    monkeypatch.setenv("UC_SETTINGS_PATH", str(target))

    assert settings_document_path() == str(target)


def test_settings_path_defaults_to_the_registry_document(monkeypatch):
    monkeypatch.delenv("UC_SETTINGS_PATH", raising=False)

    path = settings_document_path(project_root="/opt/uc")

    assert path == str(__import__("os").path.join("/opt/uc", "engine", "registry", "settings.json"))


def test_missing_document_loads_an_empty_mapping(tmp_path):
    assert load_settings_document(str(tmp_path / "absent.json")) == {}


def test_plaintext_document_is_read(tmp_path):
    path = write_settings(tmp_path, {"var_headless": True})

    assert load_settings_document(str(path)) == {"var_headless": True}


def test_encrypted_document_is_read(tmp_path):
    path = write_settings(tmp_path, {"var_headless": True, "var_thread_count": 4}, encrypt=True)
    raw = path.read_text(encoding="utf-8")
    assert "var_headless" not in raw  # ciphertext at rest, not plaintext

    assert load_settings_document(str(path)) == {"var_headless": True, "var_thread_count": 4}


def test_corrupt_document_falls_back_to_the_backup(tmp_path):
    path = tmp_path / "settings.json"
    path.write_text("{not json", encoding="utf-8")
    (tmp_path / "settings.json.bak").write_text(json.dumps({"var_headless": True}), encoding="utf-8")

    assert load_settings_document(str(path)) == {"var_headless": True}


def test_empty_document_is_skipped_in_favour_of_the_backup(tmp_path):
    path = tmp_path / "settings.json"
    path.write_text("   ", encoding="utf-8")
    (tmp_path / "settings.json.bak").write_text(json.dumps({"var_headless": True}), encoding="utf-8")

    assert load_settings_document(str(path)) == {"var_headless": True}


def test_non_object_document_is_rejected(tmp_path):
    path = write_settings(tmp_path, ["not", "an", "object"])

    assert load_settings_document(str(path)) == {}


def test_non_json_text_without_a_backup_yields_empty(tmp_path):
    path = tmp_path / "settings.json"
    path.write_text("plain text, not json", encoding="utf-8")

    assert load_settings_document(str(path)) == {}


# ── Key mapping ─────────────────────────────────────────────────────────────


def test_saved_gui_document_maps_onto_the_config(tmp_path):
    write_settings(
        tmp_path,
        {
            "var_openrouter_keys": "key-one\nkey-two\n",
            "var_openrouter_model": "google/gemini-3.5-flash-lite",
            "var_claude_proxy_enabled": True,
            "var_claude_proxy_url": "http://127.0.0.1:9999",
            "var_claude_proxy_model": "gemini-3.5-flash-lite",
            "var_headless": True,
            "var_thread_count": 6,
            "debug_port_base": 9300,
            "var_chrome_binary": r"C:\Chrome\chrome.exe",
            "var_chromedriver_path": r"C:\Chrome\chromedriver.exe",
            "captcha_service": "twocaptcha",
            "captcha_api_key": "captcha-key",
            "var_rektcaptcha_enabled": False,
            "var_proxy_enabled": True,
            "var_proxy_list_path": "proxies.txt",
            "proxy_list": "http://p1:8080\nhttp://p2:8080",
            "proxy_update_interval": 120,
            "session_max_age": 900,
            "session_cleanup_interval": 60,
            "capture_telegram_bot_token": "token",
            "capture_telegram_chat_id": "-100123",
            "output_dir": "out",
        },
    )

    config = reload_config()

    assert config.openrouter_keys == ["key-one", "key-two"]
    assert config.preferred_model == "google/gemini-3.5-flash-lite"
    assert config.claude_proxy_enabled is True
    assert config.claude_proxy_url == "http://127.0.0.1:9999"
    assert config.claude_proxy_model == "gemini-3.5-flash-lite"
    assert config.headless is True
    assert config.thread_count == 6
    assert config.debug_port_base == 9300
    assert config.chrome_binary == r"C:\Chrome\chrome.exe"
    assert config.chromedriver_path == r"C:\Chrome\chromedriver.exe"
    assert config.captcha_service == "twocaptcha"
    assert config.captcha_api_key == "captcha-key"
    assert config.use_rekt_captcha is False
    assert config.proxy_mode == "Rotating Proxies"
    assert config.proxy_source_url == "proxies.txt"
    assert config.proxy_list == ["http://p1:8080", "http://p2:8080"]
    assert config.proxy_update_interval == 120
    assert config.session_max_age == 900
    assert config.session_cleanup_interval == 60
    assert config.telegram_bot_token == "token"
    assert config.telegram_chat_id == "-100123"
    assert config.output_dir == "out"


def test_legacy_key_spellings_still_load(tmp_path):
    write_settings(
        tmp_path,
        {
            "openrouter_api_keys": "legacy-key",
            "preferred_model": "google/gemini-3.5-flash-lite",
            "headless": True,
            "captcha_service": "capsolver",
            "telegram_bot_token": "legacy-token",
        },
    )

    config = reload_config()

    assert config.openrouter_keys == ["legacy-key"]
    assert config.preferred_model == "google/gemini-3.5-flash-lite"
    assert config.headless is True
    assert config.telegram_bot_token == "legacy-token"


def test_explicit_proxy_mode_wins_over_the_toggle(tmp_path):
    write_settings(tmp_path, {"var_proxy_enabled": False, "proxy_mode": "Static Proxies"})

    assert reload_config().proxy_mode == "Static Proxies"


def test_disabled_proxy_toggle_means_no_proxy(tmp_path):
    write_settings(tmp_path, {"var_proxy_enabled": False})

    assert reload_config().proxy_mode == "No Proxy"


def test_blank_values_keep_the_defaults(tmp_path):
    write_settings(
        tmp_path,
        {
            "var_openrouter_model": "",
            "var_claude_proxy_url": "",
            "captcha_service": "   ",
            "output_dir": "",
            "user_agent": "",
        },
    )

    config = reload_config()

    assert config.preferred_model == AppConfig().preferred_model
    assert config.claude_proxy_url == "http://localhost:8080"
    assert config.captcha_service == "capsolver"
    assert config.output_dir == "results"
    assert "Mozilla/5.0" in config.user_agent


def test_unusable_numbers_fall_back_to_defaults(tmp_path):
    write_settings(tmp_path, {"var_thread_count": "many", "session_max_age": None, "proxy_update_interval": "x"})

    config = reload_config()

    assert config.thread_count == 1
    assert config.session_max_age == 3600
    assert config.proxy_update_interval == 300


def test_thread_count_is_clamped_to_at_least_one(tmp_path):
    write_settings(tmp_path, {"var_thread_count": 0})

    assert reload_config().thread_count == 1


def test_broken_document_degrades_to_defaults(tmp_path):
    (tmp_path / "settings.json").write_text("{broken", encoding="utf-8")

    config = reload_config()

    assert config.headless is False
    assert config.output_dir == "results"


# ── Helper coercion ─────────────────────────────────────────────────────────


@pytest.mark.parametrize(
    "value, expected",
    [
        (True, True),
        (False, False),
        (1, True),
        (0, False),
        ("true", True),
        ("TRUE", True),
        ("yes", True),
        ("on", True),
        ("enabled", True),
        ("1", True),
        ("false", False),
        ("no", False),
        ("off", False),
        ("disabled", False),
        ("", False),
        (None, False),
    ],
)
def test_to_bool_spellings(value, expected):
    assert _to_bool(value) is expected


def test_to_bool_keeps_the_default_for_unknown_text():
    assert _to_bool("maybe", default=True) is True
    assert _to_bool("maybe", default=False) is False


def test_to_int_parses_and_falls_back():
    assert _to_int(" 42 ", 7) == 42
    assert _to_int(3.9, 7) == 3
    assert _to_int(None, 7) == 7
    assert _to_int("abc", 7) == 7


def test_first_present_skips_missing_and_none():
    document = {"a": None, "b": 0, "c": 5}

    assert _first_present(document, ("a", "b", "c")) == 0
    assert _first_present(document, ("missing", "c")) == 5
    assert _first_present(document, ("missing",), "fallback") == "fallback"


@pytest.mark.parametrize(
    "value, expected",
    [
        ([" a ", "b", "", None], ["a", "b", "None"]),
        ("a\nb\n\nc", ["a", "b", "c"]),
        ("a, b ,c", ["a", "b", "c"]),
        (" single ", ["single"]),
        ("", []),
        (None, []),
        ("  ", []),
    ],
)
def test_to_list_normalises_every_shape(value, expected):
    assert _to_list(value) == expected
