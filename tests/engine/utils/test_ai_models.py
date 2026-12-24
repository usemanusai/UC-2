"""Coverage for `engine.utils.ai_models`, the Python parity layer for the catalog.

Catalogue files are real JSON documents in a temp directory, and the refresh path
is driven against a real local HTTP endpoint so the URL building, headers,
parsing, ranking and persistence are all exercised over a socket.
"""

from __future__ import annotations

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from engine.utils import ai_models as am


class _ModelServer:
    """Local endpoint that answers with a scripted model listing."""

    def __init__(self, payload, status=200):
        self.payload = payload
        self.status = status
        self.requests: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                server.requests.append((self.path, dict(self.headers)))
                body = (
                    server.payload
                    if isinstance(server.payload, bytes)
                    else json.dumps(server.payload).encode("utf-8")
                )
                self.send_response(server.status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_args):
                return

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)

    @property
    def url(self) -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}"


def _catalog(provider, models, fetched_at=None, error=None):
    return {
        "version": am.CATALOG_VERSION,
        "providers": [
            {
                "provider": provider,
                "fetched_at": int(time.time()) if fetched_at is None else fetched_at,
                "source": "https://example.test/models",
                "models": models,
                "error": error,
            }
        ],
    }


# ── Paths and classifiers ─────────────────────────────────────────────────


@pytest.mark.unit
def test_catalogue_path_honours_the_environment_override(monkeypatch, tmp_path):
    override = tmp_path / "catalog.json"
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(override))

    assert am.catalogue_path() == str(override)


@pytest.mark.unit
def test_catalogue_path_defaults_to_the_project_root(monkeypatch, tmp_path):
    monkeypatch.delenv(am.CATALOG_PATH_ENV, raising=False)

    assert am.catalogue_path(str(tmp_path)) == str(tmp_path / am.CATALOG_FILE)
    assert am.catalogue_path().endswith(am.CATALOG_FILE)


@pytest.mark.unit
@pytest.mark.parametrize(
    ("model", "expected"),
    [
        ("gpt-4o-vision", True),
        ("claude-3-vl", True),
        ("gemini-flash", True),
        ("llama-text", False),
        ("openai/gpt-oss-20b", False),
        ("gpt-3.5-turbo", False),
        ("", False),
    ],
)
def test_looks_like_vision_model(model, expected):
    assert am.looks_like_vision_model(model) is expected


@pytest.mark.unit
@pytest.mark.parametrize(
    ("model", "expected"),
    [
        ("gpt-6.1-terra", True),
        ("", False),
        ("text-embedding-3-large", False),
        ("whisper-1", False),
        ("dall-e-3", False),
        ("tts-1", False),
    ],
)
def test_is_chat_model(model, expected):
    assert am.is_chat_model(model) is expected


# ── Version ordering ──────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("model", "expected"),
    [
        ("gpt-4.1-mini", [4, 1]),
        ("claude-3-5-sonnet", [3, 5]),
        ("gpt-4o-2024-08-06", [4, 8, 6]),
        ("llama-3.3-70b", [3, 3, 70]),
        ("no-digits", []),
        ("model-2025-01-01", [1, 1]),
    ],
)
def test_version_tuple(model, expected):
    assert am.version_tuple(model) == expected


@pytest.mark.unit
def test_version_tuple_is_bounded_to_four_groups():
    assert len(am.version_tuple("a1b2c3d4e5f6")) == 4


@pytest.mark.unit
def test_snapshot_group_detection():
    assert am._is_snapshot_group("2024") is True
    assert am._is_snapshot_group("081") is True
    assert am._is_snapshot_group("70") is False


# ── Ranking ───────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_make_entry_detects_vision():
    entry = am.make_entry("gpt-4o")

    assert entry["id"] == "gpt-4o"
    assert entry["vision"] is True
    assert entry["created"] is None


@pytest.mark.unit
def test_rank_models_prefers_the_highest_version():
    models = [am.make_entry("gpt-3.5-turbo"), am.make_entry("gpt-4.1"), am.make_entry("gpt-4")]

    # A longer version tuple wins the prefix tie, exactly as `Vec<u32>` ordering
    # does in `uc_core::ai_catalog`.
    assert [entry["id"] for entry in am.rank_models(models)] == ["gpt-4.1", "gpt-4", "gpt-3.5-turbo"]


@pytest.mark.unit
def test_rank_models_excludes_non_chat_ids():
    models = [am.make_entry("text-embedding-3-large"), am.make_entry("gpt-4o-mini")]

    assert [entry["id"] for entry in am.rank_models(models)] == ["gpt-4o-mini"]


@pytest.mark.unit
def test_rank_models_can_require_vision():
    models = [am.make_entry("llama-3"), am.make_entry("gemini-vision")]

    assert am.best_model(models, vision_required=True) == "gemini-vision"
    assert am.best_model(models) in {"llama-3", "gemini-vision"}


@pytest.mark.unit
def test_rank_models_breaks_version_ties_by_id_length_then_name():
    models = [am.make_entry("aa-1"), am.make_entry("bbb-1"), am.make_entry("ccc-1")]

    assert [entry["id"] for entry in am.rank_models(models)] == ["bbb-1", "ccc-1", "aa-1"]


@pytest.mark.unit
def test_best_model_without_candidates_is_none():
    assert am.best_model([]) is None


# ── Catalogue persistence ─────────────────────────────────────────────────


@pytest.mark.filesystem
def test_load_catalog_reads_a_document_and_fills_defaults(tmp_path):
    path = tmp_path / "catalog.json"
    path.write_text(json.dumps({"providers": [{"provider": "gemini"}]}), encoding="utf-8")

    catalog = am.load_catalog(str(path))

    assert catalog["version"] == am.CATALOG_VERSION
    assert catalog["providers"] == [{"provider": "gemini"}]


@pytest.mark.filesystem
def test_load_catalog_falls_back_to_the_backup(tmp_path):
    path = tmp_path / "catalog.json"
    path.write_text("{ broken", encoding="utf-8")
    (tmp_path / "catalog.json.bak").write_text(
        json.dumps({"version": 2, "providers": [{"provider": "backup"}]}), encoding="utf-8"
    )

    catalog = am.load_catalog(str(path))

    assert catalog["version"] == 2
    assert catalog["providers"] == [{"provider": "backup"}]


@pytest.mark.filesystem
def test_load_catalog_ignores_a_non_object_document(tmp_path):
    path = tmp_path / "catalog.json"
    path.write_text("[1, 2, 3]", encoding="utf-8")

    assert am.load_catalog(str(path)) == {"version": am.CATALOG_VERSION, "providers": []}


@pytest.mark.unit
def test_load_catalog_without_a_file_is_empty(tmp_path):
    assert am.load_catalog(str(tmp_path / "missing.json")) == {
        "version": am.CATALOG_VERSION,
        "providers": [],
    }


@pytest.mark.filesystem
def test_save_catalog_rotates_the_previous_document(tmp_path):
    path = tmp_path / "nested" / "catalog.json"

    am.save_catalog({"version": 1, "providers": []}, str(path))
    am.save_catalog({"version": 2, "providers": []}, str(path))

    assert json.loads(path.read_text(encoding="utf-8"))["version"] == 2
    assert json.loads((tmp_path / "nested" / "catalog.json.bak").read_text(encoding="utf-8"))[
        "version"
    ] == 1
    assert not (tmp_path / "nested" / "catalog.json.tmp").exists()
    assert path.read_text(encoding="utf-8").endswith("\n")


@pytest.mark.filesystem
def test_save_catalog_seeds_the_environment_override(monkeypatch, tmp_path):
    target = tmp_path / "from-env.json"
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(target))

    am.save_catalog({"version": 5, "providers": []})

    assert json.loads(target.read_text(encoding="utf-8"))["version"] == 5


@pytest.mark.unit
def test_entry_for_finds_the_provider_or_none():
    catalog = _catalog("gemini", [])

    assert am.entry_for(catalog, "gemini")["provider"] == "gemini"
    assert am.entry_for(catalog, "absent") is None


@pytest.mark.unit
def test_is_fresh_respects_the_ttl():
    now = 1_000_000
    entry = {"fetched_at": now - 10, "models": [{"id": "a"}]}

    assert am.is_fresh(entry, now) is True
    assert am.is_fresh(entry, now, ttl=5) is False
    assert am.is_fresh({"fetched_at": now - 10, "models": []}, now) is False
    assert am.is_fresh(None, now) is False


# ── Resolution ────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_resolve_model_prefers_an_explicit_choice():
    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", explicit="explicit-a"
    )

    assert (model, source) == ("explicit-a", am.SOURCE_EXPLICIT)


@pytest.mark.unit
def test_resolve_model_ignores_an_auto_explicit_choice():
    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", explicit="auto", catalog={}
    )

    assert (model, source) == ("default-a", am.SOURCE_DEFAULT)


@pytest.mark.unit
def test_resolve_model_prefers_a_configured_model():
    model, source = am.resolve_model(
        "gemini", configured_model="chosen", static_default="default-a", catalog={}
    )

    assert (model, source) == ("chosen", am.SOURCE_ENVIRONMENT)


@pytest.mark.unit
def test_resolve_model_ignores_a_configured_default():
    model, source = am.resolve_model(
        "gemini", configured_model="default-a", static_default="default-a", catalog={}
    )

    assert (model, source) == ("default-a", am.SOURCE_DEFAULT)


@pytest.mark.unit
def test_resolve_model_uses_a_fresh_catalogue_entry():
    catalog = _catalog("gemini", [am.make_entry("gemini-1-vision")], fetched_at=int(time.time()))

    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", catalog=catalog
    )

    assert (model, source) == ("gemini-1-vision", am.SOURCE_DISCOVERED)


@pytest.mark.unit
def test_resolve_model_prefers_a_vision_model_when_required():
    catalog = _catalog(
        "gemini",
        [am.make_entry("gemini-plain"), am.make_entry("gemini-vision")],
        fetched_at=int(time.time()),
    )

    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", catalog=catalog
    )

    assert (model, source) == ("gemini-vision", am.SOURCE_DISCOVERED)


@pytest.mark.unit
def test_resolve_model_accepts_a_non_vision_catalogue_when_nothing_else_exists():
    catalog = _catalog("gemini", [am.make_entry("gemini-plain")], fetched_at=int(time.time()))

    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", catalog=catalog
    )

    assert (model, source) == ("gemini-plain", am.SOURCE_DISCOVERED)


@pytest.mark.unit
def test_resolve_model_falls_back_when_the_entry_is_stale():
    catalog = _catalog("gemini", [am.make_entry("gemini-old")], fetched_at=1)

    model, source = am.resolve_model(
        "gemini", configured_model="", static_default="default-a", catalog=catalog
    )

    assert (model, source) == ("default-a", am.SOURCE_DEFAULT)


@pytest.mark.unit
def test_provider_static_default_reads_the_registry_table():
    assert am.provider_static_default("gemini") == "gemini-3.5-flash-lite"
    assert am.provider_static_default("not-a-provider") == ""


@pytest.mark.unit
def test_default_chat_model_applies_the_precedence():
    assert am.default_chat_model("gemini", catalog={}) == "gemini-3.5-flash-lite"
    assert (
        am.default_chat_model("gemini", configured_model="chosen", catalog={}) == "chosen"
    )


@pytest.mark.unit
def test_suggested_models_lists_the_ranked_catalogue():
    catalog = _catalog(
        "gemini",
        [am.make_entry("gemini-1"), am.make_entry("gemini-2"), am.make_entry("gemini-2-vision")],
        fetched_at=int(time.time()),
    )

    assert am.suggested_models("gemini", limit=2, catalog=catalog) == ["gemini-2-vision", "gemini-2"]


@pytest.mark.unit
def test_suggested_models_filters_by_vision():
    catalog = _catalog(
        "gemini",
        [am.make_entry("llama-3"), am.make_entry("gemini-vision")],
        fetched_at=int(time.time()),
    )

    assert am.suggested_models("gemini", catalog=catalog, vision_required=False) == ["llama-3"]
    assert am.suggested_models("gemini", catalog=catalog, vision_required=True) == ["gemini-vision"]


@pytest.mark.unit
def test_suggested_models_falls_back_to_the_registry_default():
    assert am.suggested_models("gemini", catalog={}) == ["gemini-3.5-flash-lite"]
    assert am.suggested_models("unknown-provider", catalog={}) == []


# ── Listing endpoints ─────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("protocol", "base_url", "expected"),
    [
        ("openai_chat", "https://api.test/v1/chat/completions", "https://api.test/v1/models"),
        ("openai_chat", "https://api.test/v1/", "https://api.test/v1/models"),
        ("anthropic_messages", "https://api.test/v1/messages", "https://api.test/v1/models"),
        ("anthropic_messages", "https://api.test/v1", "https://api.test/v1/v1/models"),
        ("gemini_generate_content", "https://api.test/v1beta/models", "https://api.test/v1beta/models"),
        ("cohere_chat", "https://api.test/v2/chat", "https://api.test/v1/models"),
        ("cohere_chat", "https://api.test", "https://api.test/v1/models"),
        ("unknown_protocol", "https://api.test", ""),
    ],
)
def test_models_url(protocol, base_url, expected):
    assert am.models_url(protocol, base_url, "key") == expected


@pytest.mark.unit
def test_request_headers_per_protocol():
    assert am._request_headers("openai_chat", "k") == {
        "accept": "application/json",
        "authorization": "Bearer k",
    }
    anthropic = am._request_headers("anthropic_messages", "k")
    assert anthropic["x-api-key"] == "k"
    assert anthropic["anthropic-version"] == "2023-06-01"
    assert am._request_headers("gemini_generate_content", "k")["x-goog-api-key"] == "k"
    assert am._request_headers("cohere_chat", "k")["authorization"] == "Bearer k"
    assert am._request_headers("other", "k") == {"accept": "application/json"}


@pytest.mark.unit
def test_parse_models_handles_both_payload_shapes():
    assert am.parse_models(
        "gemini_generate_content", {"models": [{"name": "models/gemini-2"}, {"name": "custom"}]}
    ) == ["gemini-2", "custom"]
    assert am.parse_models("openai_chat", {"data": [{"id": "gpt-6.1"}, {"id": ""}]}) == ["gpt-6.1"]


@pytest.mark.unit
def test_parse_models_ignores_malformed_payloads():
    assert am.parse_models("openai_chat", None) == []
    assert am.parse_models("openai_chat", {"data": ["not-a-dict", {"id": 7}]}) == []
    assert am.parse_models("gemini_generate_content", {"models": [{"name": None}]}) == []


@pytest.mark.unit
def test_redact_hides_the_api_key_and_bounds_the_length():
    text = "failed for key sk-abcdefghij on request\nwith newline"

    redacted = am._redact(text, "sk-abcdefghij")

    assert "<key>" in redacted
    assert "\n" not in redacted
    assert len(am._redact("x" * 500)) == 200
    assert am._redact("short", "abc") == "short"


# ── Refresh ───────────────────────────────────────────────────────────────


@pytest.mark.network
def test_refresh_provider_records_the_live_listing():
    payload = {"data": [{"id": "gpt-6.1-terra"}, {"id": "text-embedding-3"}, {"id": "gpt-4o"}]}
    with _ModelServer(payload) as server:
        entry = am.refresh_provider(
            {"id": "openai", "protocol": "openai_chat"},
            api_key="secret",
            base_url=server.url + "/v1/chat/completions",
            catalog={},
        )

    assert entry["provider"] == "openai"
    assert entry["error"] is None
    assert entry["source"] == server.url + "/v1/models"
    assert [model["id"] for model in entry["models"]] == ["gpt-6.1-terra", "gpt-4o"]
    assert entry["fetched_at"] > 0


@pytest.mark.network
def test_refresh_provider_sends_the_protocol_headers():
    with _ModelServer({"models": [{"name": "models/gemini-2"}]}) as server:
        entry = am.refresh_provider(
            {"id": "gemini", "protocol": "gemini_generate_content"},
            api_key="secret-key",
            base_url=server.url + "/v1beta/models",
            catalog={},
        )

        headers = {name.lower(): value for name, value in server.requests[0][1].items()}

    assert headers["x-goog-api-key"] == "secret-key"
    assert [model["id"] for model in entry["models"]] == ["gemini-2"]


@pytest.mark.network
def test_refresh_provider_records_an_unreachable_endpoint():
    entry = am.refresh_provider(
        {"id": "openai", "protocol": "openai_chat"},
        api_key="",
        base_url="http://127.0.0.1:1/v1",
        catalog={},
    )

    assert entry["error"]
    assert entry["models"] == []


@pytest.mark.network
def test_refresh_provider_records_a_malformed_response():
    with _ModelServer(b"not json") as server:
        entry = am.refresh_provider(
            {"id": "openai", "protocol": "openai_chat"},
            api_key="",
            base_url=server.url + "/v1",
            catalog={},
        )

    assert entry["error"]


@pytest.mark.unit
def test_refresh_provider_keeps_the_previous_entry_on_failure(tmp_path):
    previous = {"provider": "openai", "fetched_at": 10, "source": "old", "models": [{"id": "keep"}]}
    catalog = {"version": am.CATALOG_VERSION, "providers": [previous]}

    entry = am.refresh_provider(
        {"id": "openai", "protocol": "openai_chat"},
        api_key="",
        base_url="http://127.0.0.1:1/v1",
        catalog=catalog,
    )

    assert entry["models"] == [{"id": "keep"}]
    assert entry["fetched_at"] == 10


@pytest.mark.unit
def test_refresh_provider_reports_a_protocol_without_listing():
    entry = am.refresh_provider(
        {"id": "custom", "protocol": "unknown"},
        api_key="",
        base_url="https://example.test",
        catalog={},
    )

    assert entry["error"] == "this provider exposes no model-listing endpoint"
    assert entry["models"] == []


@pytest.mark.network
def test_refresh_catalog_persists_and_sorts_every_provider(monkeypatch, tmp_path):
    target = tmp_path / "catalog.json"
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(target))
    with _ModelServer({"data": [{"id": "gpt-6.1-terra"}]}) as server:
        catalog = am.refresh_catalog(
            [
                {
                    "provider_definition": {"id": "openai", "protocol": "openai_chat"},
                    "apiKey": "",
                    "baseUrl": server.url + "/v1",
                },
                {"apiKey": "", "baseUrl": server.url},
                {
                    "provider_definition": {"id": "gemini", "protocol": "gemini_generate_content"},
                    "apiKey": "",
                    "baseUrl": server.url + "/v1beta/models",
                },
            ]
        )

    on_disk = json.loads(target.read_text(encoding="utf-8"))
    assert [entry["provider"] for entry in on_disk["providers"]] == ["gemini", "openai"]
    assert [entry["provider"] for entry in catalog["providers"]] == ["gemini", "openai"]
    assert on_disk["providers"][1]["models"][0]["id"] == "gpt-6.1-terra"


@pytest.mark.unit
def test_refresh_catalog_reuses_the_loaded_catalogue(monkeypatch, tmp_path):
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(tmp_path / "catalog.json"))

    catalog = am.refresh_catalog([], catalog={"version": 9, "providers": []})

    assert catalog["version"] == 9


@pytest.mark.unit
def test_summarise_describes_each_provider():
    catalog = _catalog(
        "gemini",
        [am.make_entry("gemini-2"), am.make_entry("gemini-2-vision")],
        fetched_at=int(time.time()),
        error=None,
    )

    summary = am.summarise(catalog)

    assert summary["ttl_seconds"] == am.DEFAULT_TTL_SECONDS
    assert summary["path"].endswith(am.CATALOG_FILE)
    entry = summary["providers"][0]
    assert entry["fresh"] is True
    assert entry["models"] == ["gemini-2", "gemini-2-vision"]
    assert entry["best_vision"] == "gemini-2-vision"


@pytest.mark.unit
def test_summarise_of_an_empty_catalogue():
    summary = am.summarise({"version": 1, "providers": []})

    assert summary["providers"] == []


# ── Gateway listings and live resolution ──────────────────────────────────


@pytest.mark.unit
def test_rank_models_prefers_live_gateway_models_by_priority():
    models = [
        am.make_entry("obscure/fine-tune-9", live_targets=0, priority=99, health="healthy"),
        am.make_entry("openai/gpt-oss-20b", live_targets=1, priority=90, health="healthy"),
        am.make_entry("qwen/qwen3.8-27b", live_targets=1, priority=87, health="healthy"),
        am.make_entry("gemini-4-carbon", live_targets=1, priority=30, health="healthy"),
        am.make_entry("degraded/model", live_targets=1, priority=95, health="degraded"),
        am.make_entry("tier1/model", health="healthy"),
    ]

    ranked = am.rank_models(models, vision_required=True)

    assert [entry["id"] for entry in ranked] == ["qwen/qwen3.8-27b", "gemini-4-carbon"]


@pytest.mark.unit
def test_rank_models_keeps_version_order_without_gateway_metadata():
    models = [am.make_entry("gpt-4.1"), am.make_entry("gpt-4")]

    assert [entry["id"] for entry in am.rank_models(models)] == ["gpt-4.1", "gpt-4"]


@pytest.mark.unit
def test_parse_model_entries_keeps_gateway_metadata():
    entries = am.parse_model_entries(
        "openai_chat",
        {
            "data": [
                {
                    "id": "qwen/qwen3.8-27b",
                    "created": 123,
                    "live_targets": 1,
                    "priority": 87,
                    "health": "healthy",
                },
                {"id": "tier1/model", "tier": "tier1"},
            ]
        },
    )

    assert entries[0] == {
        "id": "qwen/qwen3.8-27b",
        "created": 123,
        "vision": True,
        "live_targets": 1,
        "priority": 87,
        "health": "healthy",
    }
    assert entries[1] == {"id": "tier1/model", "created": None, "vision": False}


@pytest.mark.unit
@pytest.mark.parametrize(
    ("base_url", "expected"),
    [
        ("http://127.0.0.1:16384", "http://127.0.0.1:16384/v1/models"),
        ("http://127.0.0.1:16384/", "http://127.0.0.1:16384/v1/models"),
        ("http://127.0.0.1:16384/v1", "http://127.0.0.1:16384/v1/models"),
        (
            "http://127.0.0.1:16384/v1/chat/completions",
            "http://127.0.0.1:16384/v1/models",
        ),
    ],
)
def test_models_url_for_base(base_url, expected):
    assert am.models_url_for_base(base_url) == expected


@pytest.mark.unit
@pytest.mark.parametrize(
    ("base_url", "expected"),
    [
        ("http://127.0.0.1:16384", "http://127.0.0.1:16384/v1/chat/completions"),
        ("http://127.0.0.1:16384/v1", "http://127.0.0.1:16384/v1/chat/completions"),
        (
            "http://127.0.0.1:16384/v1/chat/completions",
            "http://127.0.0.1:16384/v1/chat/completions",
        ),
    ],
)
def test_chat_completions_url(base_url, expected):
    assert am.chat_completions_url(base_url) == expected


@pytest.mark.unit
def test_resolve_live_model_prefers_an_explicit_pin():
    assert (
        am.resolve_live_model(
            am.OCR_CONFIRM_PROVIDER,
            base_url="http://127.0.0.1:1",
            explicit="pinned/model",
            catalog={},
            refresh=False,
        )
        == "pinned/model"
    )


@pytest.mark.unit
def test_resolve_live_model_uses_a_fresh_entry_for_the_same_endpoint():
    catalog = _catalog(
        am.OCR_CONFIRM_PROVIDER,
        [
            am.make_entry("openai/gpt-oss-20b", live_targets=1, priority=90, health="healthy"),
            am.make_entry("qwen/qwen3.8-27b", live_targets=1, priority=87, health="healthy"),
        ],
    )
    catalog["providers"][0]["source"] = "http://127.0.0.1:16384/v1/models"

    assert (
        am.resolve_live_model(
            am.OCR_CONFIRM_PROVIDER,
            base_url="http://127.0.0.1:16384",
            catalog=catalog,
            refresh=False,
        )
        == "qwen/qwen3.8-27b"
    )


@pytest.mark.unit
def test_resolve_live_model_ignores_an_entry_from_another_endpoint():
    catalog = _catalog(
        am.OCR_CONFIRM_PROVIDER,
        [am.make_entry("qwen/qwen3.8-27b", live_targets=1, priority=87, health="healthy")],
    )
    catalog["providers"][0]["source"] = "http://127.0.0.1:9999/v1/models"

    assert (
        am.resolve_live_model(
            am.OCR_CONFIRM_PROVIDER,
            base_url="http://127.0.0.1:16384",
            catalog=catalog,
            refresh=False,
        )
        is None
    )


@pytest.mark.network
def test_resolve_live_model_refreshes_from_the_endpoint_and_persists(monkeypatch, tmp_path):
    target = tmp_path / "catalog.json"
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(target))
    payload = {
        "data": [
            {"id": "openai/gpt-oss-20b", "live_targets": 1, "priority": 90, "health": "healthy"},
            {"id": "qwen/qwen3.8-27b", "live_targets": 1, "priority": 87, "health": "healthy"},
            {"id": "tier1/model", "tier": "tier1", "health": "healthy"},
        ]
    }
    with _ModelServer(payload) as server:
        model = am.resolve_live_model(
            am.OCR_CONFIRM_PROVIDER,
            base_url=server.url,
            api_key="gateway-key",
            catalog={"version": am.CATALOG_VERSION, "providers": []},
        )

    assert model == "qwen/qwen3.8-27b"
    on_disk = json.loads(target.read_text(encoding="utf-8"))
    entry = on_disk["providers"][0]
    assert entry["provider"] == am.OCR_CONFIRM_PROVIDER
    assert entry["source"] == server.url + "/v1/models"
    assert [item["id"] for item in entry["models"]] == [
        "openai/gpt-oss-20b",
        "qwen/qwen3.8-27b",
    ]


@pytest.mark.network
def test_resolve_live_model_declines_when_no_vision_model_is_live(monkeypatch, tmp_path):
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(tmp_path / "catalog.json"))
    payload = {
        "data": [
            {"id": "openai/gpt-oss-20b", "live_targets": 1, "priority": 90, "health": "healthy"},
            {"id": "text-only/model", "live_targets": 1, "priority": 80, "health": "healthy"},
        ]
    }
    with _ModelServer(payload) as server:
        model = am.resolve_live_model(
            am.OCR_CONFIRM_PROVIDER,
            base_url=server.url,
            catalog={"version": am.CATALOG_VERSION, "providers": []},
        )

    assert model is None


# ── Command line ──────────────────────────────────────────────────────────


@pytest.mark.unit
def test_main_prints_json(monkeypatch, tmp_path, capsys):
    path = tmp_path / "catalog.json"
    path.write_text(json.dumps(_catalog("gemini", [am.make_entry("gemini-2")])), encoding="utf-8")
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(path))

    assert am.main(["--json"]) == 0

    payload = json.loads(capsys.readouterr().out)
    assert payload["providers"][0]["provider"] == "gemini"


@pytest.mark.unit
def test_main_prints_a_human_summary(monkeypatch, tmp_path, capsys):
    path = tmp_path / "catalog.json"
    path.write_text(
        json.dumps(
            _catalog(
                "gemini",
                [am.make_entry("gemini-2-vision")],
                fetched_at=1,
                error="rate limited",
            )
        ),
        encoding="utf-8",
    )
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(path))

    assert am.main([]) == 0

    out = capsys.readouterr().out
    assert "catalogue: " in out
    assert "gemini" in out
    assert "stale" in out
    assert "best vision: gemini-2-vision" in out
    assert "error: rate limited" in out


@pytest.mark.network
def test_main_refreshes_from_the_configured_providers(monkeypatch, tmp_path, capsys):
    target = tmp_path / "catalog.json"
    monkeypatch.setenv(am.CATALOG_PATH_ENV, str(target))
    monkeypatch.setattr(
        am,
        "load_catalog",
        lambda path=None: {"version": am.CATALOG_VERSION, "providers": []},
    )
    with _ModelServer({"data": [{"id": "gpt-6.1-terra"}]}) as server:
        monkeypatch.setenv("UC_AI_PROVIDER", "openai")
        monkeypatch.setenv("OPENAI_API_KEY", "secret")
        monkeypatch.setenv("OPENAI_BASE_URL", server.url + "/v1")

        assert am.main(["--refresh", "--json"]) == 0

    payload = json.loads(capsys.readouterr().out)
    providers = {entry["provider"]: entry for entry in payload["providers"]}
    assert "openai" in providers
    assert providers["openai"]["models"] == ["gpt-6.1-terra"]
