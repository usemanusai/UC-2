"""Coverage for `extension_configurator`'s configuration layer.

These cases cover the parts that decide what the extensions receive: BYOK
provider resolution from the environment, the `chrome.storage` document, the
toolbar pinning pass, extension-ID derivation from real unpacked directories, and
the Chrome debug-port probe. Each provider case sets the real environment
variables and reads the real resolution result.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import platform

import pytest

import extension_configurator as ec

_PROVIDER_VARS = tuple(
    {
        name
        for spec in ec.BYOK_PROVIDERS.values()
        for name in (*spec["keys"], spec["base_env"], spec["model_env"])
        if name
    }
)

BYOK_VARS = (
    *_PROVIDER_VARS,
    "UC_AI_PROVIDER",
    "UC_AI_API_KEY",
    "UC_AI_MODEL",
    "UC_AI_BASE_URL",
    "UC_GEMINI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
    "UC_OPENROUTER_API_KEY",
    "OPENROUTER_API_KEY",
    "UC_AZURE_OPENAI_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "AZURE_OPENAI_ENDPOINT",
    "AZURE_OPENAI_BASE_URL",
    "AZURE_OPENAI_DEPLOYMENT",
    "AZURE_OPENAI_MODEL_NAME",
    "AZURE_OPENAI_API_VERSION",
    "OPENAI_API_VERSION",
    "CLOUDFLARE_ACCOUNT_ID",
    "CF_ACCOUNT_ID",
    "GOOGLE_CLOUD_PROJECT",
    "GCLOUD_PROJECT",
    "VERTEX_PROJECT",
    "VERTEX_LOCATION",
    "GOOGLE_CLOUD_LOCATION",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "UC_CLOUD_VISION_API_KEY",
    "GOOGLE_CLOUD_VISION_API_KEY",
    "UC_CUSTOM_MODEL",
    "CUSTOM_MODEL",
    "OLLAMA_BASE_URL",
    "OLLAMA_HOST",
)


@pytest.fixture(autouse=True)
def clean_byok_env(monkeypatch):
    for name in BYOK_VARS:
        monkeypatch.delenv(name, raising=False)
    yield
    ec._AI_MODEL_CATALOG = None


# ── Environment helpers ───────────────────────────────────────────────────


@pytest.mark.unit
def test_byok_env_trims_and_defaults_to_empty(monkeypatch):
    monkeypatch.setenv("UC_TEST_KEY", "  value  ")
    assert ec._byok_env("UC_TEST_KEY") == "value"
    assert ec._byok_env("UC_TEST_MISSING") == ""


@pytest.mark.unit
def test_byok_first_returns_the_first_non_empty_name(monkeypatch):
    monkeypatch.setenv("SECOND", "two")
    monkeypatch.setenv("FIRST", "   ")

    assert ec._byok_first(["FIRST", "SECOND"]) == "two"
    assert ec._byok_first(["MISSING", "ALSO_MISSING"]) == ""


@pytest.mark.unit
@pytest.mark.parametrize(
    ("raw", "expected"),
    [
        ("openai-compatible", "custom"),
        ("openai-compatible-endpoint", "custom"),
        ("GEMINI", "gemini"),
        ("  anthropic ", "anthropic"),
        ("", ""),
    ],
)
def test_byok_selected_provider_aliases(monkeypatch, raw, expected):
    monkeypatch.setenv("UC_AI_PROVIDER", raw)

    assert ec._byok_selected_provider() == expected


# ── Catalogue resolution ──────────────────────────────────────────────────


@pytest.mark.unit
def test_model_table_matches_the_registry(monkeypatch):
    from engine.utils.ai_models import provider_static_default

    drift = {
        provider_id: (spec["model"], provider_static_default(provider_id))
        for provider_id, spec in ec.BYOK_PROVIDERS.items()
        if spec["model"] != provider_static_default(provider_id)
    }

    assert drift == {}, f"extension BYOK table drifted from the model registry: {drift}"


@pytest.mark.unit
def test_ai_model_catalog_is_read_once(monkeypatch):
    reads = []

    class _Models:
        @staticmethod
        def load_catalog():
            reads.append(1)
            return {"providers": [{"id": "gemini"}]}

    monkeypatch.setattr(ec, "_ai_models", _Models)
    monkeypatch.setattr(ec, "_AI_MODEL_CATALOG", None)

    first = ec._ai_model_catalog()
    second = ec._ai_model_catalog()

    assert first is second
    assert len(reads) == 1


@pytest.mark.unit
def test_ai_model_catalog_without_the_registry_is_empty(monkeypatch):
    monkeypatch.setattr(ec, "_ai_models", None)
    monkeypatch.setattr(ec, "_AI_MODEL_CATALOG", None)

    assert ec._ai_model_catalog() == {"providers": []}


@pytest.mark.unit
def test_resolve_catalogue_model_short_circuits_without_the_registry(monkeypatch):
    monkeypatch.setattr(ec, "_ai_models", None)

    assert ec._resolve_catalogue_model("gemini", "static-model", "static-model") == "static-model"


@pytest.mark.unit
def test_resolve_catalogue_model_prefers_a_discovered_model(monkeypatch):
    class _Models:
        SOURCE_DISCOVERED = "discovered"

        @staticmethod
        def resolve_model(provider_id, configured_model, static_default, catalog):
            return "discovered-model", _Models.SOURCE_DISCOVERED

        @staticmethod
        def load_catalog():
            return {"providers": []}

    monkeypatch.setattr(ec, "_ai_models", _Models)
    monkeypatch.setattr(ec, "_AI_MODEL_CATALOG", None)

    assert ec._resolve_catalogue_model("gemini", "auto", "static-model") == "discovered-model"


@pytest.mark.unit
def test_resolve_catalogue_model_keeps_a_configured_model(monkeypatch):
    class _Models:
        SOURCE_DISCOVERED = "discovered"

        @staticmethod
        def resolve_model(provider_id, configured_model, static_default, catalog):
            return configured_model, "configured"

        @staticmethod
        def load_catalog():
            return {"providers": []}

    monkeypatch.setattr(ec, "_ai_models", _Models)
    monkeypatch.setattr(ec, "_AI_MODEL_CATALOG", None)

    assert ec._resolve_catalogue_model("gemini", "chosen-model", "static-model") == "chosen-model"


# ── Provider resolution ───────────────────────────────────────────────────


@pytest.mark.unit
def test_byok_config_rejects_an_unknown_provider():
    assert ec._byok_config("not-a-provider") is None


@pytest.mark.unit
def test_byok_config_requires_a_key_for_a_remote_provider():
    assert ec._byok_config("gemini") is None


@pytest.mark.unit
def test_byok_config_resolves_a_remote_provider(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "secret")

    config = ec._byok_config("gemini")

    assert config == {
        "provider": "gemini",
        "apiKey": "secret",
        "baseUrl": "https://generativelanguage.googleapis.com/v1beta/models",
        "model": ec.BYOK_PROVIDERS["gemini"]["model"],
        "protocol": "gemini_generate_content",
    }


@pytest.mark.unit
def test_byok_config_uses_the_provider_model_override(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "secret")
    monkeypatch.setenv("GEMINI_MODEL", "gemini-custom")

    config = ec._byok_config("gemini")

    assert config["model"] == "gemini-custom"


@pytest.mark.unit
def test_byok_config_selected_provider_uses_the_generic_overrides(monkeypatch):
    monkeypatch.setenv("UC_AI_PROVIDER", "gemini")
    monkeypatch.setenv("UC_AI_API_KEY", "generic-key")
    monkeypatch.setenv("UC_AI_MODEL", "generic-model")
    monkeypatch.setenv("UC_AI_BASE_URL", "https://proxy.test/v1")

    config = ec._byok_config("gemini")

    assert config["apiKey"] == "generic-key"
    assert config["model"] == "generic-model"
    assert config["baseUrl"] == "https://proxy.test/v1"


@pytest.mark.unit
def test_byok_config_applies_the_generic_overrides_to_any_provider(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "secret")
    monkeypatch.setenv("UC_AI_BASE_URL", "https://gateway.test/v1")
    monkeypatch.setenv("UC_AI_MODEL", "gateway-model")

    config = ec._byok_config("gemini")

    assert config["baseUrl"] == "https://gateway.test/v1"
    assert config["model"] == "gateway-model"


@pytest.mark.unit
def test_byok_config_prefers_the_provider_specific_base(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "secret")
    monkeypatch.setenv("GEMINI_BASE_URL", "https://gemini.test/v1")
    monkeypatch.setenv("UC_AI_BASE_URL", "https://generic.test/v1")

    assert ec._byok_config("gemini")["baseUrl"] == "https://gemini.test/v1"


@pytest.mark.unit
def test_byok_config_composes_an_azure_deployment_url(monkeypatch):
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "secret")
    monkeypatch.setenv("AZURE_OPENAI_ENDPOINT", "https://example.openai.azure.com")
    monkeypatch.setenv("AZURE_OPENAI_DEPLOYMENT", "gpt-deployment")
    monkeypatch.setenv("AZURE_OPENAI_API_VERSION", "2025-01-01")

    config = ec._byok_config("azure-openai")

    assert config["baseUrl"] == (
        "https://example.openai.azure.com/openai/deployments/gpt-deployment"
        "/chat/completions?api-version=2025-01-01"
    )
    # The deployment names the URL path; `model` stays as resolved, exactly as
    # `uc_core::ai` does it.
    assert config["model"] == ""


@pytest.mark.unit
def test_byok_config_keeps_a_complete_azure_endpoint(monkeypatch):
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "secret")
    monkeypatch.setenv("AZURE_OPENAI_ENDPOINT", "https://example.test/openai/chat/completions")

    assert ec._byok_config("azure-openai")["baseUrl"] == "https://example.test/openai/chat/completions"


@pytest.mark.unit
def test_byok_config_defaults_the_azure_version(monkeypatch):
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "secret")
    monkeypatch.setenv("AZURE_OPENAI_ENDPOINT", "https://example.test/")
    monkeypatch.setenv("AZURE_OPENAI_MODEL", "deployment-name")

    config = ec._byok_config("azure-openai")

    assert "api-version=2024-10-21" in config["baseUrl"]
    assert "/deployments/deployment-name/" in config["baseUrl"]


@pytest.mark.unit
def test_byok_config_requires_an_azure_endpoint(monkeypatch):
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "secret")

    assert ec._byok_config("azure-openai") is None


@pytest.mark.unit
def test_byok_config_substitutes_cloudflare_placeholders(monkeypatch):
    monkeypatch.setenv("CLOUDFLARE_API_TOKEN", "secret")
    monkeypatch.setenv("CLOUDFLARE_ACCOUNT_ID", "account-123")

    config = ec._byok_config("cloudflare")

    assert config is not None
    assert "account-123" in config["baseUrl"]
    assert "{" not in config["baseUrl"]


@pytest.mark.unit
def test_byok_config_rejects_cloudflare_without_an_account(monkeypatch):
    monkeypatch.setenv("CLOUDFLARE_API_TOKEN", "secret")

    assert ec._byok_config("cloudflare") is None


@pytest.mark.unit
def test_byok_config_substitutes_vertex_placeholders(monkeypatch):
    monkeypatch.setenv("VERTEX_API_KEY", "secret")
    monkeypatch.setenv("GOOGLE_CLOUD_PROJECT", "project-1")
    monkeypatch.setenv("VERTEX_LOCATION", "europe-west4")

    config = ec._byok_config("vertex")

    assert "project-1" in config["baseUrl"]
    assert "europe-west4" in config["baseUrl"]
    assert "{" not in config["baseUrl"]


@pytest.mark.unit
def test_byok_config_rejects_vertex_without_a_project(monkeypatch):
    monkeypatch.setenv("VERTEX_API_KEY", "secret")

    assert ec._byok_config("vertex") is None


@pytest.mark.unit
def test_byok_config_defaults_the_vertex_region(monkeypatch):
    monkeypatch.setenv("VERTEX_API_KEY", "secret")
    monkeypatch.setenv("GCLOUD_PROJECT", "project-2")

    config = ec._byok_config("vertex")

    assert "us-central1" in config["baseUrl"]


@pytest.mark.unit
def test_byok_config_substitutes_the_model_placeholder(monkeypatch):
    monkeypatch.setenv("UC_GEMINI_API_KEY", "secret")
    monkeypatch.setenv("GEMINI_BASE_URL", "https://gemini.test/models/{model}")

    config = ec._byok_config("gemini")

    assert config["baseUrl"] == f"https://gemini.test/models/{config['model']}"


@pytest.mark.unit
def test_byok_config_rejects_an_unresolved_placeholder(monkeypatch):
    monkeypatch.setenv("UC_GEMINI_API_KEY", "secret")
    monkeypatch.setenv("GEMINI_BASE_URL", "https://gemini.test/{unknown}")

    assert ec._byok_config("gemini") is None


@pytest.mark.unit
def test_byok_config_local_provider_needs_a_key_or_selection(monkeypatch):
    assert ec._byok_config("ollama") is None

    monkeypatch.setenv("UC_AI_PROVIDER", "ollama")
    config = ec._byok_config("ollama")

    assert config is not None
    assert config["provider"] == "ollama"


@pytest.mark.unit
def test_byok_config_local_provider_accepts_an_explicit_base(monkeypatch):
    monkeypatch.setenv("OLLAMA_BASE_URL", "http://127.0.0.1:11434")

    config = ec._byok_config("ollama")

    assert config is not None
    assert config["baseUrl"] == "http://127.0.0.1:11434"


@pytest.mark.unit
def test_byok_config_custom_provider_uses_the_generic_key(monkeypatch):
    monkeypatch.setenv("UC_AI_API_KEY", "custom-key")
    monkeypatch.setenv("UC_AI_BASE_URL", "https://custom.test/v1/chat/completions")

    config = ec._byok_config("custom")

    assert config is not None
    assert config["apiKey"] == "custom-key"
    assert config["baseUrl"] == "https://custom.test/v1/chat/completions"


# ── Chain and storage document ────────────────────────────────────────────


@pytest.mark.unit
def test_byok_chain_is_empty_without_credentials():
    assert ec.byok_chain() == []


@pytest.mark.unit
def test_byok_chain_puts_the_selected_provider_first(monkeypatch):
    monkeypatch.setenv("UC_AI_PROVIDER", "openrouter")
    monkeypatch.setenv("OPENROUTER_API_KEY", "openrouter-key")
    monkeypatch.setenv("GEMINI_API_KEY", "gemini-key")

    chain = ec.byok_chain()

    assert [entry["provider"] for entry in chain] == ["openrouter", "gemini"]


@pytest.mark.unit
def test_byok_chain_lists_every_configured_provider_once(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "gemini-key")
    monkeypatch.setenv("OPENROUTER_API_KEY", "openrouter-key")
    monkeypatch.setenv("GROQ_API_KEY", "groq-key")

    providers = [entry["provider"] for entry in ec.byok_chain()]

    assert providers == list(dict.fromkeys(providers))
    assert set(providers) == {"gemini", "openrouter", "groq"}


@pytest.mark.unit
def test_byok_llm_storage_is_empty_without_a_provider():
    assert ec.byok_llm_storage() == {}


@pytest.mark.unit
def test_byok_llm_storage_writes_the_primary_provider(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "gemini-key")

    document = ec.byok_llm_storage()

    assert document["ucProvider"] == "gemini"
    assert document["ucApiKey"] == "gemini-key"
    assert document["ucProtocol"] == "gemini_generate_content"
    assert document["ucPrompt"] == ec.CAPTCHA_PROMPT
    assert document["ucProviderChain"][0]["provider"] == "gemini"
    assert document["geminiApiKey"] == "gemini-key"


@pytest.mark.unit
def test_byok_llm_storage_prefers_the_legacy_gemini_key(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "gemini-key")
    monkeypatch.setenv("UC_GEMINI_API_KEY", "legacy-key")

    assert ec.byok_llm_storage()["geminiApiKey"] == "legacy-key"


@pytest.mark.unit
def test_byok_llm_storage_omits_gemini_for_other_providers(monkeypatch):
    monkeypatch.setenv("GROQ_API_KEY", "groq-key")

    document = ec.byok_llm_storage()

    assert "geminiApiKey" not in document


@pytest.mark.unit
def test_byok_llm_storage_carries_the_optional_extras(monkeypatch):
    monkeypatch.setenv("GROQ_API_KEY", "groq-key")
    monkeypatch.setenv("CLOUD_VISION_API_KEY", "vision-key")
    monkeypatch.setenv("UC_CLOUD_VISION_API_KEY", "vision-key")
    monkeypatch.setenv("CUSTOM_MODEL", "custom/model")

    document = ec.byok_llm_storage()

    assert document["cloudVisionApiKey"] == "vision-key"
    assert document["customModel"] == "custom/model"


# ── storage_expression ────────────────────────────────────────────────────


@pytest.mark.unit
def test_storage_expression_targets_the_matching_area():
    expression = ec.storage_expression("captcha helper", {"token": 1})

    assert "chrome.storage.local.set({\"token\": 1}" in expression
    assert expression.startswith("new Promise")


@pytest.mark.unit
def test_storage_expression_defaults_to_the_local_area():
    assert "chrome.storage.local.set(" in ec.storage_expression("unknown rule", {"a": 1})


@pytest.mark.unit
def test_storage_expression_rejects_with_the_runtime_error():
    expression = ec.storage_expression("raptor", {"settings": {"version": 20}})

    assert "chrome.runtime.lastError" in expression
    assert "reject(new Error(error.message))" in expression
    assert "resolve('OK')" in expression


# ── Toolbar pinning ───────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_pin_extensions_creates_the_preferences_document(tmp_path):
    prefs = tmp_path / "Preferences"

    ec.pin_extensions_in_preferences(str(prefs), ["aaa", "bbb"])

    document = json.loads(prefs.read_text(encoding="utf-8"))
    assert document == {"extensions": {"toolbar": ["aaa", "bbb"]}}


@pytest.mark.filesystem
def test_pin_extensions_merges_and_dedupes(tmp_path):
    prefs = tmp_path / "Preferences"
    prefs.write_text(
        json.dumps({"extensions": {"toolbar": ["aaa"], "other": True}, "profile": {"x": 1}}),
        encoding="utf-8",
    )

    ec.pin_extensions_in_preferences(str(prefs), ["aaa", "ccc", "ccc"])

    document = json.loads(prefs.read_text(encoding="utf-8"))
    assert document["extensions"]["toolbar"] == ["aaa", "ccc"]
    assert document["extensions"]["other"] is True
    assert document["profile"] == {"x": 1}


@pytest.mark.filesystem
def test_pin_extensions_survives_a_corrupt_document(tmp_path, caplog):
    prefs = tmp_path / "Preferences"
    prefs.write_text("{ broken", encoding="utf-8")

    ec.pin_extensions_in_preferences(str(prefs), ["aaa"])

    document = json.loads(prefs.read_text(encoding="utf-8"))
    assert document["extensions"]["toolbar"] == ["aaa"]
    assert "Could not read Preferences" in caplog.text


@pytest.mark.filesystem
def test_pin_extensions_is_a_noop_without_ids(tmp_path):
    prefs = tmp_path / "Preferences"

    ec.pin_extensions_in_preferences(str(prefs), [])

    assert not prefs.exists()


@pytest.mark.filesystem
def test_pin_extensions_reports_an_unwritable_path(tmp_path, caplog):
    target = tmp_path / "directory"
    target.mkdir()

    ec.pin_extensions_in_preferences(str(target), ["aaa"])

    assert "Could not write Preferences" in caplog.text


# ── Debug port probe ──────────────────────────────────────────────────────


class DebugDriver:
    def __init__(self, **attrs):
        for name, value in attrs.items():
            setattr(self, name, value)


@pytest.mark.unit
def test_debug_port_prefers_the_stamped_attribute():
    driver = DebugDriver(_cdp_debug_port=9222, _cdp_port=1111, capabilities={})

    assert ec._get_chrome_debug_port(driver) == 9222


@pytest.mark.unit
def test_debug_port_falls_back_to_the_legacy_attribute():
    driver = DebugDriver(_cdp_port=1111, capabilities={})

    assert ec._get_chrome_debug_port(driver) == 1111


@pytest.mark.unit
def test_debug_port_reads_the_debugger_address():
    driver = DebugDriver(
        capabilities={"goog:chromeOptions": {"debuggerAddress": "127.0.0.1:9333"}}
    )

    assert ec._get_chrome_debug_port(driver) == 9333


@pytest.mark.unit
def test_debug_port_reads_the_cdp_capability():
    driver = DebugDriver(capabilities={"se:cdp": "ws://127.0.0.1:9444/devtools/browser/1"})

    assert ec._get_chrome_debug_port(driver) == 9444


@pytest.mark.unit
def test_debug_port_is_none_without_any_source(caplog):
    driver = DebugDriver(capabilities={})

    assert ec._get_chrome_debug_port(driver) is None
    assert "Cannot determine Chrome debug port" in caplog.text


@pytest.mark.unit
def test_debug_port_survives_broken_capabilities():
    class _Broken:
        @property
        def capabilities(self):
            raise RuntimeError("session is gone")

    assert ec._get_chrome_debug_port(_Broken()) is None


# ── Extension ID derivation ───────────────────────────────────────────────


def _chrome_id(digest: bytes) -> str:
    return "".join(
        chr(ord("a") + ((byte >> 4) & 0xF)) + chr(ord("a") + (byte & 0xF)) for byte in digest[:16]
    )


@pytest.mark.filesystem
def test_collect_ext_ids_uses_the_manifest_key(tmp_path):
    extension = tmp_path / "with-key"
    extension.mkdir()
    key_bytes = b"a-real-public-key-der-blob"
    (extension / "manifest.json").write_text(
        json.dumps(
            {
                "name": "Raptor Turnstile",
                "key": base64.b64encode(key_bytes).decode("ascii"),
            }
        ),
        encoding="utf-8",
    )

    mapping = ec.collect_ext_ids_from_dirs([str(extension)])

    expected_id = _chrome_id(hashlib.sha256(key_bytes).digest())
    assert mapping == {expected_id: "Raptor Turnstile"}


@pytest.mark.filesystem
def test_collect_ext_ids_uses_verified_contents(tmp_path):
    extension = tmp_path / "verified"
    (extension / "_metadata").mkdir(parents=True)
    payload = base64.urlsafe_b64encode(
        json.dumps({"item_id": "abcdefghijklmnopabcdefghijklmnop"}).encode("utf-8")
    ).decode("ascii").rstrip("=")
    (extension / "_metadata" / "verified_contents.json").write_text(
        json.dumps([{"signed_content": {"payload": payload}}]), encoding="utf-8"
    )
    (extension / "manifest.json").write_text(
        json.dumps({"name": "CaptchaX"}), encoding="utf-8"
    )

    mapping = ec.collect_ext_ids_from_dirs([str(extension)])

    assert mapping == {"abcdefghijklmnopabcdefghijklmnop": "CaptchaX"}


@pytest.mark.filesystem
def test_collect_ext_ids_falls_back_to_the_directory_hash(tmp_path):
    extension = tmp_path / "unpacked"
    extension.mkdir()
    (extension / "manifest.json").write_text(
        json.dumps({"name": "BlazCaptcha"}), encoding="utf-8"
    )
    real = os.path.realpath(os.path.abspath(str(extension)))
    encoded = real.encode("utf-16-le") if platform.system() == "Windows" else real.encode("utf-8")
    expected = _chrome_id(hashlib.sha256(encoded).digest())

    mapping = ec.collect_ext_ids_from_dirs([str(extension)])

    assert mapping == {expected: "BlazCaptcha"}


@pytest.mark.filesystem
def test_collect_ext_ids_defaults_the_name_to_the_directory(tmp_path):
    extension = tmp_path / "nameless"
    extension.mkdir()
    (extension / "manifest.json").write_text(json.dumps({}), encoding="utf-8")

    mapping = ec.collect_ext_ids_from_dirs([str(extension)])

    assert list(mapping.values()) == ["nameless"]


@pytest.mark.filesystem
def test_collect_ext_ids_skips_unusable_directories(tmp_path):
    missing_manifest = tmp_path / "no-manifest"
    missing_manifest.mkdir()
    corrupt = tmp_path / "corrupt"
    corrupt.mkdir()
    (corrupt / "manifest.json").write_text("{ nope", encoding="utf-8")

    assert ec.collect_ext_ids_from_dirs([str(missing_manifest), str(corrupt)]) == {}


@pytest.mark.filesystem
def test_collect_ext_ids_ignores_an_invalid_manifest_key(tmp_path):
    extension = tmp_path / "bad-key"
    extension.mkdir()
    (extension / "manifest.json").write_text(
        json.dumps({"name": "Bad Key", "key": "!!!not-base64!!!"}), encoding="utf-8"
    )
    real = os.path.realpath(os.path.abspath(str(extension)))
    encoded = real.encode("utf-16-le") if platform.system() == "Windows" else real.encode("utf-8")

    mapping = ec.collect_ext_ids_from_dirs([str(extension)])

    assert mapping == {_chrome_id(hashlib.sha256(encoded).digest()): "Bad Key"}


# ── Post-launch entry point ───────────────────────────────────────────────


@pytest.mark.unit
def test_post_launch_is_a_success_without_any_rules(monkeypatch):
    monkeypatch.setattr(ec, "EXT_CONFIGS", {})

    assert ec.configure_extensions_post_launch(object()) is True


@pytest.mark.unit
def test_post_launch_reports_a_missing_debug_port(caplog):
    driver = DebugDriver(capabilities={})

    assert ec.configure_extensions_post_launch(driver, timeout=0.1) is False
    assert "extension config disabled" in caplog.text


@pytest.mark.unit
def test_post_launch_reports_an_unreachable_debug_port(caplog):
    driver = DebugDriver(_cdp_debug_port=1, capabilities={})

    assert ec.configure_extensions_post_launch(driver, timeout=0.1) is False
    assert "Failed to resolve browser WS URL" in caplog.text


@pytest.mark.unit
def test_post_launch_swallows_unexpected_errors(monkeypatch, caplog):
    def _explode(driver, ext_dirs, timeout):
        raise RuntimeError("socket layer is broken")

    monkeypatch.setattr(ec, "_configure_extensions", _explode)

    assert ec.configure_extensions_post_launch(object(), timeout=0.1) is False
    assert "Post-launch extension configuration failed" in caplog.text
