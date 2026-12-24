"""Live AI model catalogue (Python parity layer).

The canonical discovery, ranking, and cache live in Rust (``uc-core::ai_catalog``).
The dashboard path still builds an extension storage document from the
environment, so it must resolve the same model the CLI resolves — otherwise the
Python dashboard would pin a stale default that the engine has already replaced.

This module reads and writes the *same* document
(``engine/registry/ai_models.json``) with the same field names and applies the
same rules:

* ranking — non-chat families removed, vision-capable entries first when the
  caller needs vision, gateway priority when the listing reports it, then the
  newest version tuple, then the id;
* precedence — explicit model, then the provider's environment override, then a
  fresh catalogue entry, then the provider's static default;
* freshness — entries older than ``DEFAULT_TTL`` are ignored until refreshed;
* failure handling — a failed refresh keeps the previous models and records the
  error, so an outage degrades to the last known catalogue.

A gateway listing (OpenProxy and similar) carries routing metadata —
``live_targets``, ``priority`` and ``health`` — on each entry. When that
metadata is present only ids the gateway reports as live are ranked, highest
priority first, so a resolver picks a model that is actually served instead of
an obscure fine-tune from the long tail.

Run it directly to refresh or inspect from the Python side::

    python -m engine.utils.ai_models --refresh --json
"""

from __future__ import annotations

import functools
import json
import os
import time
import urllib.error
import urllib.request
from typing import Any, Iterable, Optional

CATALOG_VERSION = 1
CATALOG_FILE = os.path.join("engine", "registry", "ai_models.json")
CATALOG_PATH_ENV = "UC_AI_MODELS_PATH"
DEFAULT_TTL_SECONDS = 6 * 60 * 60

#: Model families that are never chat or vision models.
NON_CHAT_MARKERS = (
    "embed",
    "embedding",
    "tts",
    "whisper",
    "transcribe",
    "speech",
    "audio",
    "realtime",
    "dall-e",
    "dalle",
    "image",
    "stable-diffusion",
    "moderation",
    "rerank",
    "guard",
    "classify",
    "similarity",
    "clip",
    "bge-",
    "e5-",
    "voyage",
    "text-search",
    "codex-mini",
)

#: Ids that suggest the model accepts image input, mirroring
#: ``uc_core::ai::looks_like_vision_model``.
VISION_MARKERS = (
    "vision",
    "vl",
    "multimodal",
    "omni",
    "gemini",
    "claude",
    "gpt-",
    "grok",
    "qwen",
    "llama-4",
    "pixtral",
    "command-a-vision",
    "llava",
    "mistral-large",
)

#: Ids that match a vision marker but are known text-only families.
NON_VISION_MARKERS = (
    "gpt-oss",
    "gpt-3.5",
)

#: Catalogue provider ids for the two OpenAI-compatible endpoints the CAPTCHA
#: bridge talks to. They are not BYOK providers: each is refreshed from its own
#: `/v1/models` listing and resolved the same way.
OCR_CONFIRM_PROVIDER = "ocr-confirm"
CLAUDE_PROXY_PROVIDER = "claude-proxy"

SOURCE_EXPLICIT = "explicit"
SOURCE_ENVIRONMENT = "environment"
SOURCE_DISCOVERED = "discovered"
SOURCE_DEFAULT = "default"


def catalogue_path(project_root: Optional[str] = None) -> str:
    """Resolve the catalogue path: environment override, then the project root."""
    override = (os.environ.get(CATALOG_PATH_ENV) or "").strip()
    if override:
        return override
    root = project_root or os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
    return os.path.join(root, CATALOG_FILE)


def looks_like_vision_model(model: str) -> bool:
    lowered = model.lower()
    if any(marker in lowered for marker in NON_VISION_MARKERS):
        return False
    return any(marker in lowered for marker in VISION_MARKERS)


def is_chat_model(model: str) -> bool:
    lowered = model.lower()
    if not lowered:
        return False
    return not any(marker in lowered for marker in NON_CHAT_MARKERS)


def _is_snapshot_group(group: str) -> bool:
    return len(group) >= 4 or (len(group) >= 3 and group.startswith("0"))


def version_tuple(model: str) -> list:
    """Numeric groups in an id, ignoring snapshot and date suffixes."""
    groups: list = []
    current = ""
    for character in model:
        if character.isdigit():
            current += character
        elif current:
            if not _is_snapshot_group(current):
                groups.append(int(current))
            current = ""
    if current and not _is_snapshot_group(current):
        groups.append(int(current))
    return groups[:4]


def make_entry(
    model_id: str,
    created: Optional[int] = None,
    *,
    live_targets: Optional[int] = None,
    priority: Optional[int] = None,
    health: Optional[str] = None,
) -> dict:
    entry = {
        "id": model_id,
        "created": created,
        "vision": looks_like_vision_model(model_id),
    }
    if live_targets is not None:
        entry["live_targets"] = live_targets
    if priority is not None:
        entry["priority"] = priority
    if health is not None:
        entry["health"] = health
    return entry


def is_live(entry: dict) -> bool:
    """Whether a gateway listing reports the id as currently servable."""
    if not entry.get("live_targets"):
        return False
    health = str(entry.get("health") or "").lower()
    return health not in ("degraded", "down", "unhealthy", "offline")


def _compare_entries(left: dict, right: dict) -> int:
    """Total order of `uc_core::ai_catalog::rank_models`.

    Gateway priority first (higher wins), then the newer version tuple, then the
    longer id (a more specific variant), then the id itself. Comparing the tuples
    directly — rather than negated keys — keeps ``[4, 1]`` ahead of ``[4]``
    exactly as the Rust `Vec<u32>` ordering does.
    """
    left_priority = left.get("priority")
    right_priority = right.get("priority")
    left_priority = -(10**9) if left_priority is None else int(left_priority)
    right_priority = -(10**9) if right_priority is None else int(right_priority)
    if left_priority != right_priority:
        return -1 if left_priority > right_priority else 1
    left_version = version_tuple(left.get("id", ""))
    right_version = version_tuple(right.get("id", ""))
    if left_version != right_version:
        return -1 if left_version > right_version else 1
    left_id = left.get("id", "")
    right_id = right.get("id", "")
    if len(left_id) != len(right_id):
        return -1 if len(left_id) > len(right_id) else 1
    if left_id != right_id:
        return -1 if left_id < right_id else 1
    return 0


def rank_models(models: Iterable[dict], vision_required: bool = False) -> list:
    """Rank entries best-first with the same total order the Rust engine uses."""
    models = list(models)
    gateway_listing = any(entry.get("live_targets") is not None for entry in models)
    candidates = [
        entry
        for entry in models
        if is_chat_model(entry.get("id", ""))
        and (not vision_required or entry.get("vision", False))
        and (not gateway_listing or is_live(entry))
    ]
    candidates.sort(key=functools.cmp_to_key(_compare_entries))
    return candidates


def best_model(models: Iterable[dict], vision_required: bool = False) -> Optional[str]:
    ranked = rank_models(models, vision_required)
    return ranked[0]["id"] if ranked else None


def load_catalog(path: Optional[str] = None) -> dict:
    """Read the catalogue, falling back to the rotated backup then to empty."""
    path = path or catalogue_path()
    for candidate in (path, path + ".bak"):
        try:
            with open(candidate, "r", encoding="utf-8") as handle:
                document = json.load(handle)
        except (OSError, json.JSONDecodeError):
            continue
        if isinstance(document, dict):
            document.setdefault("version", CATALOG_VERSION)
            document.setdefault("providers", [])
            return document
    return {"version": CATALOG_VERSION, "providers": []}


def save_catalog(catalog: dict, path: Optional[str] = None) -> None:
    """Write the catalogue atomically, rotating the previous document to `.bak`."""
    path = path or catalogue_path()
    directory = os.path.dirname(path)
    if directory:
        os.makedirs(directory, exist_ok=True)
    if os.path.exists(path):
        try:
            with open(path, "r", encoding="utf-8") as handle:
                previous = handle.read()
            with open(path + ".bak", "w", encoding="utf-8") as handle:
                handle.write(previous)
        except OSError:
            pass
    temporary = path + ".tmp"
    with open(temporary, "w", encoding="utf-8") as handle:
        json.dump(catalog, handle, indent=2, sort_keys=True)
        handle.write("\n")
    os.replace(temporary, path)


def entry_for(catalog: dict, provider_id: str) -> Optional[dict]:
    for entry in catalog.get("providers", []):
        if entry.get("provider") == provider_id:
            return entry
    return None


def is_fresh(entry: Optional[dict], now: Optional[int] = None, ttl: int = DEFAULT_TTL_SECONDS) -> bool:
    if not entry or not entry.get("models"):
        return False
    now = int(time.time()) if now is None else now
    return now - int(entry.get("fetched_at", 0)) <= ttl


def resolve_model(
    provider_id: str,
    *,
    configured_model: str,
    static_default: str,
    catalog: Optional[dict] = None,
    explicit: Optional[str] = None,
    vision_required: bool = True,
    now: Optional[int] = None,
    ttl: int = DEFAULT_TTL_SECONDS,
) -> tuple:
    """Return ``(model, source)`` following the documented precedence."""
    if explicit:
        candidate = explicit.strip()
        if candidate and candidate.lower() != "auto":
            return candidate, SOURCE_EXPLICIT
    configured = (configured_model or "").strip()
    if configured and configured.lower() != "auto" and configured != static_default:
        return configured, SOURCE_ENVIRONMENT
    catalog = load_catalog() if catalog is None else catalog
    entry = entry_for(catalog, provider_id)
    if is_fresh(entry, now, ttl):
        picked = best_model(entry.get("models", []), vision_required) or best_model(
            entry.get("models", []), False
        )
        if picked:
            return picked, SOURCE_DISCOVERED
    return static_default, SOURCE_DEFAULT


def resolve_live_model(
    provider_id: str,
    *,
    base_url: str,
    api_key: str = "",
    explicit: Optional[str] = None,
    catalog: Optional[dict] = None,
    vision_required: bool = True,
    now: Optional[int] = None,
    ttl: int = DEFAULT_TTL_SECONDS,
    refresh: bool = True,
    timeout: float = 20.0,
) -> Optional[str]:
    """
    Resolve a model for an OpenAI-compatible endpoint from its live listing.

    Precedence: an explicit pin (``explicit``, anything but empty or ``auto``),
    then a fresh catalogue entry whose ``source`` matches the endpoint, then a
    refresh from ``{base_url}/v1/models``. Returns ``None`` when nothing
    resolves — callers with no static default decline instead of sending a
    retired id.
    """
    pin = (explicit or "").strip()
    if pin and pin.lower() != "auto":
        return pin
    source = models_url_for_base(base_url)
    catalog = load_catalog() if catalog is None else catalog
    now = int(time.time()) if now is None else now
    entry = entry_for(catalog, provider_id)
    if entry is not None and entry.get("source") != source:
        catalog = {
            **catalog,
            "providers": [
                current
                for current in catalog.get("providers", [])
                if current.get("provider") != provider_id
            ],
        }
        entry = None
    if not is_fresh(entry, now, ttl):
        if not refresh:
            return None
        entry = refresh_provider(
            {"id": provider_id, "protocol": "openai_chat"},
            api_key=api_key,
            base_url=chat_completions_url(base_url),
            catalog=catalog,
            now=now,
            timeout=timeout,
        )
        catalog["providers"] = [
            current
            for current in catalog.get("providers", [])
            if current.get("provider") != provider_id
        ]
        catalog["providers"].append(entry)
        catalog["providers"].sort(key=lambda current: current.get("provider", ""))
        try:
            save_catalog(catalog)
        except OSError:
            pass
    if entry is None or entry.get("source") != source or not is_fresh(entry, now, ttl):
        return None
    return best_model(entry.get("models", []), vision_required=vision_required)


def provider_static_default(provider_id: str) -> str:
    """
    Static default model for ``provider_id``.

    The table lives in ``extension_configurator.BYOK_PROVIDERS``, which is
    generated from the Rust registry (``uc_core::ai``); reading it here keeps a
    single Python source of truth instead of restating model ids at each call
    site, where they drift from the engine.
    """
    try:
        from extension_configurator import BYOK_PROVIDERS
    except ImportError:  # pragma: no cover - the module ships with the app
        return ""
    provider = BYOK_PROVIDERS.get(provider_id) or {}
    return str(provider.get("model") or "")


def default_chat_model(
    provider_id: str = "openrouter",
    *,
    configured_model: str = "",
    catalog: Optional[dict] = None,
    vision_required: bool = True,
    now: Optional[int] = None,
) -> str:
    """
    Model a Python caller should use for ``provider_id``.

    Applies the same precedence as :func:`resolve_model` — explicit setting,
    then a fresh catalogue entry, then the registry's static default — so the
    dashboard never pins a model the engine has already retired.
    """
    model, _source = resolve_model(
        provider_id,
        configured_model=configured_model,
        static_default=provider_static_default(provider_id),
        catalog=catalog,
        vision_required=vision_required,
        now=now,
    )
    return model


def suggested_models(
    provider_id: str = "openrouter",
    limit: int = 8,
    *,
    catalog: Optional[dict] = None,
    vision_required: Optional[bool] = None,
    now: Optional[int] = None,
    ttl: int = DEFAULT_TTL_SECONDS,
) -> list:
    """
    Ranked model ids to offer in a picker for ``provider_id``.

    A picker must never advertise a retired id, so the list comes from the fresh
    catalogue entry; when no fresh entry exists it falls back to the provider's
    registry default rather than to a frozen list of names.
    """
    catalog = load_catalog() if catalog is None else catalog
    entry = entry_for(catalog, provider_id)
    choices: list = []
    if is_fresh(entry, now, ttl):
        models = entry.get("models", [])
        if vision_required is not None:
            models = [model for model in models if bool(model.get("vision", False)) == vision_required]
        choices = [model["id"] for model in rank_models(models, vision_required=bool(vision_required))[:limit]]
    if not choices:
        fallback = provider_static_default(provider_id)
        choices = [fallback] if fallback else []
    return choices


def models_url(protocol: str, base_url: str, api_key: str) -> str:
    """Listing endpoint for a protocol, mirroring ``ByokConfig::models_url``."""
    base = (base_url or "").rstrip("/")
    if protocol == "openai_chat":
        if base.endswith("/chat/completions"):
            return base[: -len("/chat/completions")] + "/models"
        return base + "/models"
    if protocol == "anthropic_messages":
        if base.endswith("/messages"):
            return base[: -len("/messages")] + "/models"
        return base + "/v1/models"
    if protocol == "gemini_generate_content":
        return base
    if protocol == "cohere_chat":
        if base.endswith("/v2/chat"):
            base = base[: -len("/v2/chat")]
        return base + "/v1/models"
    return ""


def chat_completions_url(base_url: str) -> str:
    """Chat-completions endpoint for a base URL or a full endpoint."""
    trimmed = (base_url or "").strip().rstrip("/")
    if trimmed.endswith("/chat/completions"):
        return trimmed
    if trimmed.endswith("/v1"):
        return trimmed + "/chat/completions"
    return trimmed + "/v1/chat/completions"


def models_url_for_base(base_url: str) -> str:
    """Listing endpoint for an OpenAI-compatible base URL or full endpoint."""
    trimmed = (base_url or "").strip().rstrip("/")
    if trimmed.endswith("/chat/completions"):
        return trimmed[: -len("/chat/completions")] + "/models"
    if trimmed.endswith("/v1"):
        return trimmed + "/models"
    return trimmed + "/v1/models"


def _request_headers(protocol: str, api_key: str) -> dict:
    headers = {"accept": "application/json"}
    if protocol in ("openai_chat", "anthropic_messages", "cohere_chat"):
        headers["authorization"] = "Bearer " + api_key
    if protocol == "anthropic_messages":
        headers["x-api-key"] = api_key
        headers["anthropic-version"] = "2023-06-01"
    if protocol == "gemini_generate_content":
        headers["x-goog-api-key"] = api_key
    return headers


def parse_model_entries(protocol: str, payload: Any) -> list:
    """Extract model entries, keeping gateway routing metadata when present."""
    entries: list = []
    if protocol in ("gemini_generate_content", "cohere_chat"):
        items = payload.get("models") if isinstance(payload, dict) else None
        for item in items or []:
            name = item.get("name") if isinstance(item, dict) else None
            if isinstance(name, str) and name:
                model_id = name[len("models/"):] if name.startswith("models/") else name
                entries.append(make_entry(model_id))
        return entries
    items = payload.get("data") if isinstance(payload, dict) else None
    for item in items or []:
        if not isinstance(item, dict):
            continue
        identifier = item.get("id")
        if not isinstance(identifier, str) or not identifier:
            continue
        created = item.get("created")
        live_targets = item.get("live_targets")
        priority = item.get("priority")
        health = item.get("health")
        entries.append(
            make_entry(
                identifier,
                created if isinstance(created, int) and not isinstance(created, bool) else None,
                live_targets=(
                    live_targets
                    if isinstance(live_targets, int) and not isinstance(live_targets, bool)
                    else None
                ),
                priority=(
                    priority
                    if isinstance(priority, int) and not isinstance(priority, bool)
                    else None
                ),
                health=health if isinstance(health, str) else None,
            )
        )
    return entries


def parse_models(protocol: str, payload: Any) -> list:
    """Extract model ids from a listing payload."""
    return [entry["id"] for entry in parse_model_entries(protocol, payload)]


def _redact(text: str, api_key: str = "") -> str:
    text = (text or "").replace("\n", " ")
    if api_key and len(api_key) >= 8:
        text = text.replace(api_key, "<key>")
    return text[:200]


def refresh_provider(
    provider: dict,
    *,
    api_key: str,
    base_url: str,
    catalog: dict,
    now: Optional[int] = None,
    timeout: float = 20.0,
) -> dict:
    """Fetch one provider's catalogue entry, recording failures on the entry."""
    now = int(time.time()) if now is None else now
    provider_id = provider["id"]
    protocol = provider.get("protocol", "")
    url = models_url(protocol, base_url, api_key)
    previous = entry_for(catalog, provider_id)
    if not url:
        entry = dict(previous or {"provider": provider_id, "fetched_at": 0, "source": "", "models": []})
        entry["error"] = "this provider exposes no model-listing endpoint"
        return entry
    request = urllib.request.Request(url, headers=_request_headers(protocol, api_key))
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            payload = json.loads(response.read().decode("utf-8"))
    except (urllib.error.URLError, OSError, ValueError) as error:
        entry = dict(
            previous
            or {"provider": provider_id, "fetched_at": 0, "source": url, "models": []}
        )
        entry["error"] = _redact(str(error), api_key)
        return entry
    models = [
        entry
        for entry in parse_model_entries(protocol, payload)
        if is_chat_model(entry["id"])
    ]
    seen = set()
    unique = []
    for entry in models:
        if entry["id"] in seen:
            continue
        seen.add(entry["id"])
        unique.append(entry)
    models = rank_models(unique, False)
    return {
        "provider": provider_id,
        "fetched_at": now,
        "source": url,
        "models": models,
        "error": None,
    }


def refresh_catalog(configs: Iterable[dict], *, catalog: Optional[dict] = None) -> dict:
    """Refresh every supplied provider configuration and persist the result."""
    catalog = load_catalog() if catalog is None else catalog
    now = int(time.time())
    for config in configs:
        provider = config.get("provider_definition")
        if not provider:
            continue
        entry = refresh_provider(
            provider,
            api_key=config.get("apiKey", ""),
            base_url=config.get("baseUrl", ""),
            catalog=catalog,
            now=now,
        )
        catalog["providers"] = [
            current for current in catalog.get("providers", []) if current.get("provider") != entry["provider"]
        ]
        catalog["providers"].append(entry)
    catalog["providers"].sort(key=lambda entry: entry.get("provider", ""))
    save_catalog(catalog)
    return catalog


def summarise(catalog: Optional[dict] = None) -> dict:
    """JSON-friendly summary for ``python -m engine.utils.ai_models --json``."""
    catalog = load_catalog() if catalog is None else catalog
    now = int(time.time())
    providers = []
    for entry in catalog.get("providers", []):
        providers.append(
            {
                "provider": entry.get("provider"),
                "fetched_at": entry.get("fetched_at"),
                "fresh": is_fresh(entry, now),
                "models": [model.get("id") for model in entry.get("models", [])],
                "error": entry.get("error"),
                "best_vision": best_model(entry.get("models", []), True),
            }
        )
    return {"path": catalogue_path(), "ttl_seconds": DEFAULT_TTL_SECONDS, "providers": providers}


def main(argv: Optional[list] = None) -> int:
    import argparse

    parser = argparse.ArgumentParser(description="AI model catalogue (Python parity layer)")
    parser.add_argument("--refresh", action="store_true", help="re-query every configured provider")
    parser.add_argument("--json", action="store_true", help="emit JSON")
    arguments = parser.parse_args(argv)

    catalog = load_catalog()
    if arguments.refresh:
        from extension_configurator import BYOK_PROVIDERS, byok_chain

        configs = []
        for config in byok_chain():
            provider = dict(BYOK_PROVIDERS.get(config["provider"], {}))
            if not provider:
                continue
            provider["id"] = config["provider"]
            provider["protocol"] = config.get("protocol", provider.get("protocol", ""))
            configs.append({**config, "provider_definition": provider})
        catalog = refresh_catalog(configs, catalog=catalog)

    summary = summarise(catalog)
    if arguments.json:
        print(json.dumps(summary, indent=2))
        return 0
    print("catalogue: " + summary["path"])
    for entry in summary["providers"]:
        state = "fresh" if entry["fresh"] else "stale"
        print(f"{entry['provider']:<14} {len(entry['models']):>3} model(s)  {state}")
        if entry["best_vision"]:
            print(f"    best vision: {entry['best_vision']}")
        if entry["error"]:
            print(f"    error: {entry['error']}")
    return 0


if __name__ == "__main__":  # pragma: no cover - manual entry point
    raise SystemExit(main())
