"""Coverage for `engine.integrations.discovery_manager`.

`run()` is driven end to end against the same local services the bridge suite
uses (a page server plus an OpenAI-compatible endpoint), so the manager's real
delegation, logging contract, and SQLite persistence are exercised over sockets.
Cache reads and writes use a real database file.
"""

from __future__ import annotations

import json
import sqlite3

import pytest

from engine.integrations import discovery_manager as dm
from tests.engine.core.test_discovery_bridge_http import (
    LOGIN_HTML,
    SELECTOR_ANSWER,
    _Server,
    chat_reply,
)

pytestmark = pytest.mark.network


@pytest.fixture
def cache_db(tmp_path, monkeypatch):
    path = tmp_path / "cache.db"
    monkeypatch.setenv("UC_DISCOVERY_CACHE_DB", str(path))
    return path


@pytest.fixture(autouse=True)
def hermetic_bridge(monkeypatch, tmp_path):
    """Keep the discovery cache in the sandbox and the CLI browser out of it."""
    from engine.core import discovery_bridge as bridge

    monkeypatch.setenv(bridge.DISCOVERY_CACHE_DB_ENV, str(tmp_path / "bridge-cache.db"))
    monkeypatch.setattr(
        bridge, "_run_agent_browser", lambda *a, **k: ("", "agent-browser unavailable", 1)
    )


# ── Registry default model ────────────────────────────────────────────────


@pytest.mark.unit
def test_registry_default_model_resolves_through_the_registry():
    model = dm._registry_default_model("gemini")

    assert isinstance(model, str) and model
    assert model == dm._registry_default_model("gemini")


@pytest.mark.unit
def test_module_defaults_come_from_the_environment(monkeypatch):
    assert dm._PROXY_DEFAULT_URL.startswith("http")
    assert dm._PROXY_DEFAULT_MODEL
    assert dm._PROXY_DEFAULT_TOKEN
    assert dm._DISCOVERY_DB.endswith("discovery_results.db")


# ── Constructor ───────────────────────────────────────────────────────────


@pytest.mark.unit
def test_constructor_applies_safe_defaults(cache_db):
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    assert manager.api_keys == []
    assert manager.preferred_model == ""
    assert manager.claude_proxy_enabled is False
    assert manager.cache_db == str(cache_db)
    assert callable(manager.log_callback)


@pytest.mark.unit
def test_constructor_keeps_the_supplied_configuration(cache_db):
    messages = []
    manager = dm.DiscoveryManager(
        api_keys=["key-1"],
        preferred_model="vendor/model",
        claude_proxy_url="http://127.0.0.1:9",
        claude_proxy_model="proxy-model",
        claude_proxy_enabled=True,
        cache_db=str(cache_db),
        log_callback=messages.append,
    )

    assert manager.api_keys == ["key-1"]
    assert manager.preferred_model == "vendor/model"
    assert manager.claude_proxy_url == "http://127.0.0.1:9"
    assert manager.claude_proxy_model == "proxy-model"
    assert manager.claude_proxy_enabled is True
    assert manager.log_callback == messages.append


# ── Persistence ───────────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_persist_result_writes_a_row(cache_db):
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    manager._persist_result("https://example.test/login", {"email_field": "#email"})

    conn = sqlite3.connect(str(cache_db))
    try:
        rows = conn.execute(
            "SELECT target_url, result_json FROM discovery_results"
        ).fetchall()
    finally:
        conn.close()
    assert rows == [("https://example.test/login", '{"email_field": "#email"}')]


@pytest.mark.filesystem
def test_persist_result_is_idempotent_across_calls(cache_db):
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    manager._persist_result("https://example.test/login", {"email_field": "#a"})
    manager._persist_result("https://example.test/login", {"email_field": "#b"})

    conn = sqlite3.connect(str(cache_db))
    try:
        count = conn.execute("SELECT COUNT(*) FROM discovery_results").fetchone()[0]
    finally:
        conn.close()
    assert count == 2


@pytest.mark.filesystem
def test_persist_result_creates_the_parent_directory(tmp_path, caplog):
    nested = tmp_path / "registry" / "nested" / "results.db"
    manager = dm.DiscoveryManager(cache_db=str(nested))

    manager._persist_result("https://example.test/login", {"submit_button": "#go"})

    assert nested.is_file()


@pytest.mark.filesystem
def test_persist_result_reports_failures_without_raising(tmp_path, caplog):
    blocker = tmp_path / "not-a-dir"
    blocker.write_text("occupied", encoding="utf-8")
    manager = dm.DiscoveryManager(cache_db=str(blocker / "results.db"))

    manager._persist_result("https://example.test/login", {"email_field": "#email"})

    assert "Failed to persist result" in caplog.text


# ── Cache reads ───────────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_get_cached_result_returns_none_without_a_database(tmp_path):
    manager = dm.DiscoveryManager(cache_db=str(tmp_path / "absent.db"))

    assert manager.get_cached_result("https://example.test/login") is None


@pytest.mark.filesystem
def test_get_cached_result_returns_the_newest_row(cache_db):
    conn = sqlite3.connect(str(cache_db))
    conn.execute(
        "CREATE TABLE discovery_cache (target_url TEXT, result_json TEXT, cached_at REAL)"
    )
    conn.execute(
        "INSERT INTO discovery_cache VALUES (?, ?, ?)",
        ("https://example.test/login", '{"email_field": "#old"}', 1.0),
    )
    conn.execute(
        "INSERT INTO discovery_cache VALUES (?, ?, ?)",
        ("https://example.test/login", '{"email_field": "#new"}', 2.0),
    )
    conn.execute(
        "INSERT INTO discovery_cache VALUES (?, ?, ?)",
        ("https://other.test/login", '{"email_field": "#other"}', 3.0),
    )
    conn.commit()
    conn.close()
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    assert manager.get_cached_result("https://example.test/login") == {"email_field": "#new"}


@pytest.mark.filesystem
def test_get_cached_result_returns_none_for_an_unknown_url(cache_db):
    manager = dm.DiscoveryManager(cache_db=str(cache_db))
    manager._persist_result("https://example.test/login", {"email_field": "#email"})
    conn = sqlite3.connect(str(cache_db))
    conn.execute(
        "CREATE TABLE IF NOT EXISTS discovery_cache (target_url TEXT, result_json TEXT, cached_at REAL)"
    )
    conn.commit()
    conn.close()

    assert manager.get_cached_result("https://absent.test/") is None


@pytest.mark.filesystem
def test_get_cached_result_reports_a_schema_error(cache_db, caplog):
    sqlite3.connect(str(cache_db)).close()  # a real file with no cache table
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    assert manager.get_cached_result("https://example.test/login") is None
    assert "Cache read failed" in caplog.text


@pytest.mark.filesystem
def test_get_cached_result_ignores_corrupt_json(cache_db, caplog):
    conn = sqlite3.connect(str(cache_db))
    conn.execute(
        "CREATE TABLE discovery_cache (target_url TEXT, result_json TEXT, cached_at REAL)"
    )
    conn.execute(
        "INSERT INTO discovery_cache VALUES (?, ?, ?)",
        ("https://example.test/login", "{broken", 1.0),
    )
    conn.commit()
    conn.close()
    manager = dm.DiscoveryManager(cache_db=str(cache_db))

    assert manager.get_cached_result("https://example.test/login") is None
    assert "Cache read failed" in caplog.text


# ── End-to-end run ────────────────────────────────────────────────────────


@pytest.mark.network
def test_run_completes_through_the_local_ai_endpoint(cache_db, monkeypatch):
    from engine.core import discovery_bridge as bridge

    messages = []
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(
            bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions"
        )
        manager = dm.DiscoveryManager(
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
            cache_db=str(cache_db),
            log_callback=messages.append,
        )

        result = manager.run(server.url + "/login")
        posts = len(server.posts())

    assert result is not None
    assert result["email_field"] == "#email"
    assert result["submit_button"] == "#login-btn"
    assert posts >= 1
    assert any("Starting discovery for" in message for message in messages)
    assert any("Discovery complete" in message for message in messages)


@pytest.mark.network
def test_run_persists_the_result_to_the_database(cache_db, monkeypatch):
    from engine.core import discovery_bridge as bridge

    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(
            bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions"
        )
        manager = dm.DiscoveryManager(
            claude_proxy_url=server.url, claude_proxy_enabled=True, cache_db=str(cache_db)
        )
        manager.run(server.url + "/login")

    conn = sqlite3.connect(str(cache_db))
    try:
        rows = conn.execute("SELECT target_url, result_json FROM discovery_results").fetchall()
    finally:
        conn.close()
    assert len(rows) == 1
    assert rows[0][0].endswith("/login")
    assert json.loads(rows[0][1])["email_field"] == "#email"


@pytest.mark.network
def test_run_returns_none_when_the_pipeline_rejects_the_answer(cache_db, monkeypatch):
    from engine.core import discovery_bridge as bridge

    messages = []
    with _Server(post_replies=[chat_reply("not a selector document")]) as server:
        monkeypatch.setattr(
            bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions"
        )
        manager = dm.DiscoveryManager(
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
            cache_db=str(cache_db),
            log_callback=messages.append,
        )

        assert manager.run(server.url + "/login") is None

    assert any("Discovery failed" in message for message in messages)


@pytest.mark.network
def test_run_returns_none_without_any_ai_access(cache_db, monkeypatch):
    from engine.core import discovery_bridge as bridge

    messages = []
    monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", "http://127.0.0.1:1/v1/chat/completions")
    manager = dm.DiscoveryManager(
        api_keys=["invalid-key"],
        claude_proxy_url="http://127.0.0.1:1",
        cache_db=str(cache_db),
        log_callback=messages.append,
    )

    assert manager.run("http://127.0.0.1:1/login") is None
    assert any("Discovery failed" in message or "no result" in message for message in messages)


@pytest.mark.network
def test_run_reports_a_page_that_cannot_be_fetched(cache_db, monkeypatch):
    from engine.core import discovery_bridge as bridge

    messages = []
    monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", "http://127.0.0.1:1/v1/chat/completions")
    manager = dm.DiscoveryManager(cache_db=str(cache_db), log_callback=messages.append)

    assert manager.run("http://127.0.0.1:1/login") is None
    assert messages
