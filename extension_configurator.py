"""
extension_configurator.py — Post-launch extension setup engine.

Responsibilities:
  1. PIN all loaded extensions to the Chrome toolbar by writing the
     `extensions.toolbar` list into the profile Preferences BEFORE Chrome
     starts (pre-launch pinning via Preferences seeding).
  2. CONFIGURE extension-specific settings AFTER Chrome attaches, via CDP:
     - rektCaptcha: enable recaptcha_auto_open + recaptcha_auto_solve
     - The replacement Web Store solvers (Raptor Turnstile, Captcha Helper,
       CaptchaX and BlazCaptcha): write their autonomous defaults into
       chrome.storage.local.
     - Each solver is its own EXT_CONFIGS rule; only one solver extension is
       loaded per session (see engine/kernel/solver_rotation.py and the Rust
       uc-captcha rotation), so a pass only requires the rules whose extension
       is actually present.

Usage (called from browser_factory.py after successful uc.Chrome() attach):
    from extension_configurator import configure_extensions_post_launch
    configure_extensions_post_launch(driver, ext_dirs)
"""

from __future__ import annotations
import json
import logging
import os
import time
from typing import Optional

try:  # The catalogue is optional: a bare checkout still resolves from defaults.
    from engine.utils import ai_models as _ai_models
except Exception:  # pragma: no cover - import path differs when run as a script
    try:
        from utils import ai_models as _ai_models  # type: ignore
    except Exception:
        _ai_models = None

logger = logging.getLogger(__name__)
logger.setLevel(logging.DEBUG)

if not logger.handlers:
    # 1. Console stream handler
    try:
        import sys
        sh = logging.StreamHandler(sys.stdout)
        sh.setLevel(logging.INFO)
        sh.setFormatter(logging.Formatter("[ExtConfig] [%(levelname)s] %(message)s"))
        logger.addHandler(sh)
    except Exception:
        pass

    # 2. File handler in project root
    try:
        log_file = os.path.normpath(
            os.path.join(os.path.dirname(os.path.abspath(__file__)), "extension_configurator.log")
        )
        fh = logging.FileHandler(log_file, encoding="utf-8")
        fh.setLevel(logging.DEBUG)
        fh.setFormatter(logging.Formatter("%(asctime)s [%(levelname)s] %(message)s"))
        logger.addHandler(fh)
    except Exception:
        pass


# ─── Universal BYOK (mirrors rust/crates/uc-core/src/ai.rs) ─────────────────
# Provider table is generated from the Rust registry so both runtimes
# resolve the same providers, endpoints, models, and variables.
CAPTCHA_PROMPT = (
    "Read the text shown in this CAPTCHA image. Return only the characters, "
    "without quotes or explanation."
)

BYOK_PROVIDERS: dict[str, dict] = {
    "openai": {
        "name": "OpenAI",
        "protocol": "openai_chat",
        "base": "https://api.openai.com/v1/chat/completions",
        "model": "gpt-6.1-terra",
        "keys": ("UC_OPENAI_API_KEY", "OPENAI_API_KEY"),
        "base_env": "OPENAI_BASE_URL",
        "model_env": "OPENAI_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "anthropic": {
        "name": "Anthropic Claude",
        "protocol": "anthropic_messages",
        "base": "https://api.anthropic.com/v1/messages",
        "model": "claude-haiku-5-5",
        "keys": ("UC_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY", "CLAUDE_API_KEY"),
        "base_env": "ANTHROPIC_BASE_URL",
        "model_env": "ANTHROPIC_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "gemini": {
        "name": "Google Gemini (AI Studio / v1beta)",
        "protocol": "gemini_generate_content",
        "base": "https://generativelanguage.googleapis.com/v1beta/models",
        "model": "gemini-3.5-flash-lite",
        "keys": ("UC_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GENERATIVE_AI_API_KEY"),
        "base_env": "GEMINI_BASE_URL",
        "model_env": "GEMINI_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "openrouter": {
        "name": "OpenRouter",
        "protocol": "openai_chat",
        "base": "https://openrouter.ai/api/v1/chat/completions",
        "model": "google/gemini-3.5-flash-lite",
        "keys": ("UC_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"),
        "base_env": "OPENROUTER_BASE_URL",
        "model_env": "OPENROUTER_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "xai": {
        "name": "xAI Grok",
        "protocol": "openai_chat",
        "base": "https://api.x.ai/v1/chat/completions",
        "model": "grok-4.7",
        "keys": ("UC_XAI_API_KEY", "XAI_API_KEY", "GROK_API_KEY"),
        "base_env": "XAI_BASE_URL",
        "model_env": "XAI_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "azure-openai": {
        "name": "Azure OpenAI",
        "protocol": "openai_chat",
        "base": "",
        "model": "",
        "keys": ("UC_AZURE_OPENAI_API_KEY", "AZURE_OPENAI_API_KEY"),
        "base_env": "AZURE_OPENAI_ENDPOINT",
        "model_env": "AZURE_OPENAI_MODEL",
        "vision": True,
        "requires_base": True,
        "local": False,
    },
    "vertex": {
        "name": "Google Vertex AI",
        "protocol": "gemini_generate_content",
        "base": "https://aiplatform.googleapis.com/v1/projects/{project}/locations/{location}/publishers/google/models",
        "model": "gemini-helium",
        "keys": ("UC_VERTEX_API_KEY", "VERTEX_API_KEY", "GOOGLE_API_KEY"),
        "base_env": "VERTEX_BASE_URL",
        "model_env": "VERTEX_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "groq": {
        "name": "Groq",
        "protocol": "openai_chat",
        "base": "https://api.groq.com/openai/v1/chat/completions",
        "model": "openai/gpt-oss-120b",
        "keys": ("UC_GROQ_API_KEY", "GROQ_API_KEY"),
        "base_env": "GROQ_BASE_URL",
        "model_env": "GROQ_MODEL",
        "vision": False,
        "requires_base": False,
        "local": False,
    },
    "mistral": {
        "name": "Mistral AI",
        "protocol": "openai_chat",
        "base": "https://api.mistral.ai/v1/chat/completions",
        "model": "mistral-large-4",
        "keys": ("UC_MISTRAL_API_KEY", "MISTRAL_API_KEY"),
        "base_env": "MISTRAL_BASE_URL",
        "model_env": "MISTRAL_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "cohere": {
        "name": "Cohere",
        "protocol": "cohere_chat",
        "base": "https://api.cohere.com",
        "model": "command-a-vision-07-2025",
        "keys": ("UC_COHERE_API_KEY", "COHERE_API_KEY", "CO_API_KEY"),
        "base_env": "COHERE_BASE_URL",
        "model_env": "COHERE_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "deepseek": {
        "name": "DeepSeek",
        "protocol": "openai_chat",
        "base": "https://api.deepseek.com/v1/chat/completions",
        "model": "deepseek-chat",
        "keys": ("UC_DEEPSEEK_API_KEY", "DEEPSEEK_API_KEY"),
        "base_env": "DEEPSEEK_BASE_URL",
        "model_env": "DEEPSEEK_MODEL",
        "vision": False,
        "requires_base": False,
        "local": False,
    },
    "together": {
        "name": "Together AI",
        "protocol": "openai_chat",
        "base": "https://api.together.xyz/v1/chat/completions",
        "model": "Qwen/Qwen3-VL-235B-A22B-Instruct",
        "keys": ("UC_TOGETHER_API_KEY", "TOGETHER_API_KEY", "TOGETHER_AI_API_KEY"),
        "base_env": "TOGETHER_BASE_URL",
        "model_env": "TOGETHER_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "fireworks": {
        "name": "Fireworks AI",
        "protocol": "openai_chat",
        "base": "https://api.fireworks.ai/inference/v1/chat/completions",
        "model": "accounts/fireworks/models/qwen3-vl-235b-a22b-instruct",
        "keys": ("UC_FIREWORKS_API_KEY", "FIREWORKS_API_KEY"),
        "base_env": "FIREWORKS_BASE_URL",
        "model_env": "FIREWORKS_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "perplexity": {
        "name": "Perplexity",
        "protocol": "openai_chat",
        "base": "https://api.perplexity.ai/chat/completions",
        "model": "sonar-pro",
        "keys": ("UC_PERPLEXITY_API_KEY", "PERPLEXITY_API_KEY", "PPLX_API_KEY"),
        "base_env": "PERPLEXITY_BASE_URL",
        "model_env": "PERPLEXITY_MODEL",
        "vision": False,
        "requires_base": False,
        "local": False,
    },
    "cerebras": {
        "name": "Cerebras",
        "protocol": "openai_chat",
        "base": "https://api.cerebras.ai/v1/chat/completions",
        "model": "llama-3.3-70b",
        "keys": ("UC_CEREBRAS_API_KEY", "CEREBRAS_API_KEY"),
        "base_env": "CEREBRAS_BASE_URL",
        "model_env": "CEREBRAS_MODEL",
        "vision": False,
        "requires_base": False,
        "local": False,
    },
    "sambanova": {
        "name": "SambaNova",
        "protocol": "openai_chat",
        "base": "https://api.sambanova.ai/v1/chat/completions",
        "model": "Llama-4-Maverick-17B-128E-Instruct",
        "keys": ("UC_SAMBANOVA_API_KEY", "SAMBANOVA_API_KEY"),
        "base_env": "SAMBANOVA_BASE_URL",
        "model_env": "SAMBANOVA_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "hyperbolic": {
        "name": "Hyperbolic",
        "protocol": "openai_chat",
        "base": "https://api.hyperbolic.xyz/v1/chat/completions",
        "model": "Qwen/Qwen2.5-VL-72B-Instruct",
        "keys": ("UC_HYPERBOLIC_API_KEY", "HYPERBOLIC_API_KEY"),
        "base_env": "HYPERBOLIC_BASE_URL",
        "model_env": "HYPERBOLIC_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "novita": {
        "name": "Novita AI",
        "protocol": "openai_chat",
        "base": "https://api.novita.ai/v3/openai/chat/completions",
        "model": "qwen/qwen2.5-vl-72b-instruct",
        "keys": ("UC_NOVITA_API_KEY", "NOVITA_API_KEY"),
        "base_env": "NOVITA_BASE_URL",
        "model_env": "NOVITA_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "cloudflare": {
        "name": "Cloudflare Workers AI",
        "protocol": "openai_chat",
        "base": "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1/chat/completions",
        "model": "@cf/meta/llama-4-scout-17b-16e-instruct",
        "keys": ("UC_CLOUDFLARE_API_TOKEN", "CLOUDFLARE_API_TOKEN", "CF_API_TOKEN"),
        "base_env": "CLOUDFLARE_AI_BASE_URL",
        "model_env": "CLOUDFLARE_AI_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "bedrock": {
        "name": "AWS Bedrock",
        "protocol": "bedrock_converse",
        "base": "https://bedrock-runtime.{region}.amazonaws.com",
        "model": "anthropic.claude-haiku-5-5",
        "keys": ("UC_BEDROCK_API_KEY", "AWS_BEARER_TOKEN_BEDROCK", "BEDROCK_API_KEY"),
        "base_env": "BEDROCK_BASE_URL",
        "model_env": "BEDROCK_MODEL",
        "vision": True,
        "requires_base": False,
        "local": False,
    },
    "ollama": {
        "name": "Ollama (local)",
        "protocol": "openai_chat",
        "base": "http://127.0.0.1:11434/v1/chat/completions",
        "model": "qwen3-vl:8b",
        "keys": ("UC_OLLAMA_API_KEY", "OLLAMA_API_KEY"),
        "base_env": "OLLAMA_BASE_URL",
        "model_env": "OLLAMA_MODEL",
        "vision": True,
        "requires_base": False,
        "local": True,
    },
    "lmstudio": {
        "name": "LM Studio (local)",
        "protocol": "openai_chat",
        "base": "http://127.0.0.1:1234/v1/chat/completions",
        "model": "local-model",
        "keys": ("UC_LMSTUDIO_API_KEY", "LMSTUDIO_API_KEY"),
        "base_env": "LMSTUDIO_BASE_URL",
        "model_env": "LMSTUDIO_MODEL",
        "vision": True,
        "requires_base": False,
        "local": True,
    },
    "custom": {
        "name": "Custom OpenAI-compatible endpoint",
        "protocol": "openai_chat",
        "base": "",
        "model": "",
        "keys": ("UC_AI_API_KEY", "AI_API_KEY"),
        "base_env": "UC_AI_BASE_URL",
        "model_env": "UC_AI_MODEL",
        "vision": True,
        "requires_base": True,
        "local": False,
    },
}

BYOK_PROVIDER_ALIASES = {
    "open-router": "openrouter",
    "grok": "xai",
    "fireworks-ai": "fireworks",
    "cf": "cloudflare",
    "cloudflare-workers-ai": "cloudflare",
    "aws": "bedrock",
    "aws-bedrock": "bedrock",
    "openai-compatible": "custom",
    "openai-compatible-endpoint": "custom",
}


def _byok_env(name: str) -> str:
    return (os.environ.get(name) or "").strip()


def _byok_first(names) -> str:
    for name in names:
        value = _byok_env(name)
        if value:
            return value
    return ""


def _byok_selected_provider() -> str:
    raw = _byok_env("UC_AI_PROVIDER").lower()
    return BYOK_PROVIDER_ALIASES.get(raw, raw)


_AI_MODEL_CATALOG = None


def _ai_model_catalog():
    """The discovered model catalogue, read once per process."""
    global _AI_MODEL_CATALOG
    if _AI_MODEL_CATALOG is None:
        _AI_MODEL_CATALOG = _ai_models.load_catalog() if _ai_models else {"providers": []}
    return _AI_MODEL_CATALOG


def _resolve_catalogue_model(provider_id: str, model: str, static_default: str) -> str:
    """Replace an ``auto`` or untouched default with the discovered model.

    Mirrors ``uc_core::ai_catalog::ModelCatalog::resolve`` so a dashboard-written
    storage document pins the same model the CLI would send.
    """
    if not _ai_models:
        return model
    resolved, source = _ai_models.resolve_model(
        provider_id,
        configured_model=model,
        static_default=static_default,
        catalog=_ai_model_catalog(),
    )
    if source == _ai_models.SOURCE_DISCOVERED:
        logger.info(
            "[ExtConfig] %s model resolved from the catalogue: %s", provider_id, resolved
        )
    return resolved


def _byok_config(provider_id: str):
    """Resolve one provider from the environment, or ``None`` when unconfigured."""
    provider = BYOK_PROVIDERS.get(provider_id)
    if not provider:
        return None
    selected = _byok_selected_provider() == provider_id
    api_key = _byok_first(provider["keys"])
    if not api_key and (selected or provider_id == "custom"):
        api_key = _byok_first(["UC_AI_API_KEY"])
    if not api_key and not provider["local"]:
        return None

    # Precedence mirrors `uc_core::ai::ByokConfig::from_env_provider`:
    # the generic UC_AI_MODEL / UC_AI_BASE_URL overrides apply to every
    # provider, and the provider-specific variable wins for the endpoint.
    model = _byok_first(["UC_AI_MODEL"])
    if not model and provider["model_env"]:
        model = _byok_first([provider["model_env"]])
    model = model or provider["model"]
    model = _resolve_catalogue_model(provider_id, model, provider["model"])

    base = _byok_first([provider["base_env"]]) if provider["base_env"] else ""
    if not base:
        base = _byok_first(["UC_AI_BASE_URL"])
    base = base or provider["base"]

    region = _byok_first(["AWS_REGION", "AWS_DEFAULT_REGION"]) or "us-east-1"
    account = _byok_first(["CLOUDFLARE_ACCOUNT_ID", "CF_ACCOUNT_ID"])
    project = _byok_first(["GOOGLE_CLOUD_PROJECT", "GCLOUD_PROJECT", "VERTEX_PROJECT"])
    location = _byok_first(["VERTEX_LOCATION", "GOOGLE_CLOUD_LOCATION"]) or "us-central1"

    if provider_id == "azure-openai":
        endpoint = _byok_first(["AZURE_OPENAI_ENDPOINT", "AZURE_OPENAI_BASE_URL"])
        deployment = _byok_first(["AZURE_OPENAI_DEPLOYMENT", "AZURE_OPENAI_MODEL_NAME"]) or model
        if endpoint:
            if "/chat/completions" in endpoint:
                base = endpoint
            elif deployment:
                version = _byok_first(["AZURE_OPENAI_API_VERSION", "OPENAI_API_VERSION"]) or "2024-10-21"
                base = f"{endpoint.rstrip('/')}/openai/deployments/{deployment}/chat/completions?api-version={version}"

    base = (
        base.replace("{account_id}", account)
        .replace("{region}", region)
        .replace("{project}", project)
        .replace("{location}", location)
        .replace("{model}", model)
    )
    if "{" in base or "}" in base:
        return None
    if provider_id == "cloudflare" and not account:
        return None
    if provider_id == "vertex" and not project:
        return None
    if provider["requires_base"] and not base:
        return None
    if provider["local"] and not api_key and not (selected or _byok_env(provider["base_env"])):
        return None
    return {
        "provider": provider_id,
        "apiKey": api_key,
        "baseUrl": base,
        "model": model,
        "protocol": provider["protocol"],
    }


def byok_chain():
    """Every configured provider, explicit selection first."""
    selected = _byok_selected_provider()
    chain = []
    if selected:
        config = _byok_config(selected)
        if config:
            chain.append(config)
    for provider_id in BYOK_PROVIDERS:
        if provider_id == selected:
            continue
        config = _byok_config(provider_id)
        if config and all(entry["provider"] != provider_id for entry in chain):
            chain.append(config)
    return chain


def byok_llm_storage() -> dict:
    """``chrome.storage.local`` document for Auto CAPTCHA with LLM."""
    chain = byok_chain()
    if not chain:
        return {}
    primary = chain[0]
    document = {
        "ucProvider": primary["provider"],
        "ucApiKey": primary["apiKey"],
        "ucBaseUrl": primary["baseUrl"],
        "ucModel": primary["model"],
        "ucProtocol": primary["protocol"],
        "ucPrompt": CAPTCHA_PROMPT,
        "ucProviderChain": chain,
    }
    legacy_gemini = _byok_first(["UC_GEMINI_API_KEY", "GEMINI_API_KEY"])
    if not legacy_gemini and primary["provider"] in ("gemini", "vertex"):
        legacy_gemini = primary["apiKey"]
    if legacy_gemini:
        document["geminiApiKey"] = legacy_gemini
    cloud_vision = _byok_first(["UC_CLOUD_VISION_API_KEY", "GOOGLE_CLOUD_VISION_API_KEY"])
    if cloud_vision:
        document["cloudVisionApiKey"] = cloud_vision
    custom_model = _byok_first(["UC_CUSTOM_MODEL", "CUSTOM_MODEL"])
    if custom_model:
        document["customModel"] = custom_model
    return document


# ─── Extension-specific storage configuration registry ────────────────────────
# Key   = canonical name fragment (matched against extension manifest 'name',
#         case-insensitive substring match, OR against the chrome-extension URL).
# Value = dict of chrome.storage.local key → value to set on every launch.
EXT_CONFIGS: dict[str, dict] = {
    # rektCaptcha: reCaptcha Solver  (Reviews-rektCaptcha-reCaptcha-Solver.crx)
    # Screenshot shows: Auto-Open ON, Auto-Solve ON
    # Storage keys confirmed from CRX source: background.js defaults +
    # recaptcha.js reads: n.recaptcha_auto_open / n.recaptcha_auto_solve
    "rektcaptcha": {
        "recaptcha_auto_open":  True,
        "recaptcha_auto_solve": True,
    },
    # Raptor Turnstile solver (ijmhjekchmipnifjiahkapifokdffffo).
    # `background.js` migrates `settings` to version 19 and rebuilds the object
    # from defaults when the stored version differs, so the version and every
    # auto-solve field must be present.
    "turnstile": {
        "settings": {
            "version": 19,
            "key": "",
            "keys": [],
            "enabled": True,
            "disabled_hosts": [],
            "turnstile_auto_solve": True,
            "turnstile_solve_delay_time": 2000,
            "turnstile_solve_delay": True,
        },
    },
    # Raptor reCAPTCHA solver (iomcoelgdkghlligeempdbfcaobodacg), now listed as
    # "Free AI ReCaptcha Solver by Raptor (Captcha Plugin)".
    # Settings version 20; auto-open and auto-solve are the two flags the
    # content script reads before touching a challenge.
    "raptor": {
        "settings": {
            "version": 20,
            "key": "",
            "keys": [],
            "enabled": True,
            "disabled_hosts": [],
            "recaptcha_auto_open": True,
            "recaptcha_auto_solve": True,
            "recaptcha_delay_between_clicks": 300,
            "recaptcha_delay_dynamic_reveal": 850,
            "recaptcha_delay_before_verify": 850,
        },
    },
    # Captcha Helper (jdpjgicecfidnfbpfdnihpjhpjcahada). Version 9 document;
    # `accessMode: all` removes the per-site middle-click gate, `directFill`
    # submits the recognised text without a confirmation prompt.
    "captcha helper": {
        "captcha-settings": {
            "version": 9,
            "accessMode": "all",
            "disabledHosts": [],
            "selectedSites": [],
            "siteRecognitionModes": [],
            "sliderEnabledHosts": [],
            "sliderDisabledHosts": [],
            "sliderAccessMode": "all",
            "lastSeenUpgradeGuide": None,
            "copyOnNoField": True,
            "autoFill": True,
            "directFill": True,
            "recognitionShortcut": "middle",
            "interfaceLocale": "system",
            "onboardingComplete": True,
        },
    },
    # CaptchaX (chfieifmclkhjakoadihfkiengbokicf): OCR defaults from its popup.
    "captchax": {
        "lang": "eng",
        "theme": "system",
        "textCase": "original",
        "blacklistDoc": [],
        "history": [],
    },
    # BlazCaptcha (gkmfeoalfalpfokmllngkdolbahpjjba): autoDetect drives its
    # content script; history is the popup's result list.
    "blazcaptcha": {
        "autoDetect": True,
        "history": [],
    },
    # Auto CAPTCHA with LLM: universal BYOK document built from the environment.
    # Empty when no provider is configured, so the rule writes nothing.
    "auto captcha with llm": byok_llm_storage(),
    # Deliberately absent:
    #   * "universal captcha detector" stores no settings (detection only).
    #   * "rea extractor" is configured by the switchboard with the target host
    #     and path, never a credential-free default.
    #   * "hcaptcha solver by nonecap" solves out of the box with its own
    #     defaults and keeps no operator-settable document.
}

# chrome.storage area per rule; every rule here targets local storage.
EXT_STORAGE_AREAS: dict[str, str] = {
    "auto captcha with llm": "local",
    "rektcaptcha": "local",
    "turnstile": "local",
    "raptor": "local",
    "captcha helper": "local",
    "captchax": "local",
    "blazcaptcha": "local",
}


def storage_expression(fragment_key: str, storage_vals: dict) -> str:
    """Promise expression writing `storage_vals` into the rule's storage area."""
    area = EXT_STORAGE_AREAS.get(fragment_key.lower(), "local")
    storage_json = json.dumps(storage_vals)
    return (
        "new Promise((resolve, reject) => {"
        f"  chrome.storage.{area}.set({storage_json}, () => {{"
        "    const error = chrome.runtime.lastError;"
        "    error ? reject(new Error(error.message)) : resolve('OK');"
        "  });"
        "})"
    )


# ─── Pre-launch: Toolbar Pinning ─────────────────────────────────────────────

def pin_extensions_in_preferences(
    prefs_path: str,
    ext_ids: list[str],
) -> None:
    """
    Writes (or merges) the `extensions.toolbar` key in a Chrome Preferences
    file so all provided extension IDs are pinned to the toolbar.

    This must be called BEFORE Chrome launches.  If the file doesn't exist yet
    it will be created with a minimal scaffold; if it does exist the toolbar
    list is merged non-destructively.

    Parameters
    ----------
    prefs_path : str
        Absolute path to the Chrome profile's Preferences JSON file.
    ext_ids : list[str]
        Extension IDs to pin.  Duplicates are removed automatically.
    """
    if not ext_ids:
        return

    prefs: dict = {}
    if os.path.isfile(prefs_path):
        try:
            with open(prefs_path, "r", encoding="utf-8") as f:
                prefs = json.load(f)
        except Exception as e:
            logger.warning(f"[ExtConfig] Could not read Preferences for pinning: {e}")

    # Merge existing toolbar list with our ext IDs (no duplicates)
    existing_toolbar: list = (
        prefs.get("extensions", {}).get("toolbar", [])
    )
    merged = list(dict.fromkeys(existing_toolbar + ext_ids))  # preserves order, dedupes

    prefs.setdefault("extensions", {})["toolbar"] = merged

    try:
        with open(prefs_path, "w", encoding="utf-8") as f:
            json.dump(prefs, f, indent=2)
        logger.info(
            f"[ExtConfig] Pinned {len(merged)} extension(s) to toolbar in {prefs_path}"
        )
    except Exception as e:
        logger.warning(f"[ExtConfig] Could not write Preferences for pinning: {e}")


# ─── Post-launch: Extension Storage Configuration ────────────────────────────

def configure_extensions_post_launch(
    driver,
    ext_dirs: Optional[list[str]] = None,
    timeout: float = 20.0,
) -> bool:
    """
    Called AFTER uc.Chrome() successfully attaches.  Uses CDP to:
      1. Enumerate all extension service worker targets (active + dormant).
      2. For each extension matching a rule in EXT_CONFIGS, execute
         chrome.storage.local.set({...}) in the extension's context.

    Parameters
    ----------
    driver
        The active Selenium/uc.Chrome() instance.
    ext_dirs : list[str], optional
        Unpacked extension directories (used to correlate extensions to configs).
    timeout : float
        Maximum seconds to wait/retry for extension targets.

    Returns
    -------
    bool
        True if ALL expected extensions were configured successfully.
    """
    if not EXT_CONFIGS:
        return True  # nothing to configure = success
    try:
        return _configure_extensions(driver, ext_dirs, timeout)
    except Exception as e:
        logger.warning(f"[ExtConfig] Post-launch extension configuration failed: {e}")
        return False


def _get_chrome_debug_port(driver) -> Optional[int]:
    """
    Resolve Chrome's REMOTE DEBUGGING port from the driver object.

    CRITICAL: driver._cdp_debug_port  = Chrome's --remote-debugging-port (what we need)
              driver.service.service_url port = ChromeDriver's own port  (WRONG — gives no extension info)
    """
    # Primary: stamped by browser_factory.py after attach
    port = getattr(driver, "_cdp_debug_port", None)
    if port:
        logger.debug(f"[ExtConfig] Chrome debug port from _cdp_debug_port: {port}")
        return int(port)

    # Secondary: some uc.Chrome builds expose it differently
    port = getattr(driver, "_cdp_port", None)
    if port:
        logger.debug(f"[ExtConfig] Chrome debug port from _cdp_port: {port}")
        return int(port)

    # Tertiary: parse from Selenium capabilities (set when attaching via debuggerAddress)
    try:
        caps = driver.capabilities or {}
        # Selenium 4 stores the debuggerAddress in caps
        debugger_addr = caps.get("goog:chromeOptions", {}).get("debuggerAddress", "")
        if not debugger_addr:
            debugger_addr = caps.get("se:cdp", "")
        if debugger_addr:
            import re
            m = re.search(r":(\d+)", debugger_addr)
            if m:
                port = int(m.group(1))
                logger.debug(f"[ExtConfig] Chrome debug port from caps debuggerAddress: {port}")
                return port
    except Exception:
        pass

    logger.warning("[ExtConfig] Cannot determine Chrome debug port — extension config disabled")
    return None


def _get_browser_ws_url(base_url: str) -> Optional[str]:
    """
    Retrieves the browser-level CDP WebSocket URL from /json/version.
    This browser-level WS is required for Target.getTargets which enumerates
    ALL targets including dormant service workers not listed in /json.
    """
    try:
        import requests
        resp = requests.get(f"{base_url}/json/version", timeout=4)
        ws = resp.json().get("webSocketDebuggerUrl", "")
        if ws:
            logger.debug(f"[ExtConfig] Browser WS URL: {ws}")
        return ws or None
    except Exception as e:
        logger.debug(f"[ExtConfig] Could not get browser WS URL: {e}")
        return None


def _get_all_targets(base_url: str, browser_ws_url: Optional[str]) -> list[dict]:
    """
    Enumerate ALL CDP targets (including dormant service workers) using two methods:
    1. GET /json  (active inspectable targets only)
    2. Target.getTargets via browser-level WebSocket  (ALL targets including dormant)
    Results are merged and deduplicated by target ID.
    """
    import requests
    seen_ids: set = set()
    all_targets: list[dict] = []

    # Method 1: /json HTTP endpoint
    try:
        resp = requests.get(f"{base_url}/json", timeout=3)
        for t in resp.json():
            tid = t.get("id") or t.get("targetId", "")
            if tid and tid not in seen_ids:
                seen_ids.add(tid)
                all_targets.append(t)
    except Exception as e:
        logger.debug(f"[ExtConfig] /json fetch failed: {e}")

    # Method 2: Target.getTargets via browser WebSocket (catches dormant service workers)
    if browser_ws_url:
        try:
            import websocket
            ws = websocket.create_connection(browser_ws_url, timeout=5)
            try:
                ws.send(json.dumps({"id": 1, "method": "Target.getTargets"}))
                raw = ws.recv()
                result = json.loads(raw).get("result", {})
                for t in result.get("targetInfos", []):
                    # Normalize field names to match /json format
                    tid = t.get("targetId", "")
                    if tid and tid not in seen_ids:
                        seen_ids.add(tid)
                        # Remap targetId → id for consistent access
                        normalized = dict(t)
                        normalized["id"] = tid
                        normalized["type"] = t.get("type", "")
                        normalized["url"]  = t.get("url", "")
                        all_targets.append(normalized)
            finally:
                ws.close()
        except Exception as e:
            logger.debug(f"[ExtConfig] Target.getTargets via browser WS failed: {e}")

    logger.debug(f"[ExtConfig] Total targets discovered: {len(all_targets)}")
    return all_targets


def _activate_service_worker(browser_ws_url: str, target_id: str) -> bool:
    """
    Send Target.activateTarget to wake up a dormant service worker.
    Returns True if the command was sent successfully.
    """
    try:
        import websocket
        ws = websocket.create_connection(browser_ws_url, timeout=5)
        try:
            ws.send(json.dumps({
                "id": 1,
                "method": "Target.activateTarget",
                "params": {"targetId": target_id}
            }))
            ws.recv()
            return True
        finally:
            ws.close()
    except Exception as e:
        logger.debug(f"[ExtConfig] Failed to activate target {target_id}: {e}")
        return False


def _inject_storage(target_ws_url: str, storage_vals: dict, ext_name: str) -> bool:
    """
    Executes chrome.storage.local.set({...}) in an extension's CDP target
    context via WebSocket Runtime.evaluate.
    Returns True on success.
    """
    import websocket
    storage_json = json.dumps(storage_vals)
    script = (
        f"new Promise((resolve) => {{"
        f"  chrome.storage.local.set({storage_json}, () => {{"
        f"    resolve('OK');"
        f"  }});"
        f"}})"
    )
    try:
        ws = websocket.create_connection(target_ws_url, timeout=8)
        try:
            # Enable Runtime
            ws.send(json.dumps({"id": 1, "method": "Runtime.enable"}))
            ws.recv()

            # Execute storage set
            ws.send(json.dumps({
                "id": 2,
                "method": "Runtime.evaluate",
                "params": {
                    "expression": script,
                    "awaitPromise": True,
                    "returnByValue": True,
                }
            }))
            raw = ws.recv()
            resp = json.loads(raw)
            exc = resp.get("result", {}).get("exceptionDetails")
            if exc:
                logger.warning(f"[ExtConfig] CDP exception setting storage for {ext_name}: {exc}")
                return False

            logger.info(f"[ExtConfig] ✓ {ext_name}: set {storage_json}")
            return True
        finally:
            ws.close()
    except Exception as e:
        logger.debug(f"[ExtConfig] Storage inject failed for {ext_name}: {e}")
        return False


def _get_or_create_target_ws(base_url: str, target_id: str, existing_ws_url: str) -> Optional[str]:
    """
    Returns a usable webSocketDebuggerUrl for a target, creating an attached
    session via Target.attachToTarget if the target doesn't have one directly.
    """
    if existing_ws_url:
        return existing_ws_url
    # Try /json/{id} to get the debugger URL
    try:
        import requests
        resp = requests.get(f"{base_url}/json/{target_id}", timeout=3)
        ws = resp.json().get("webSocketDebuggerUrl", "")
        if ws:
            return ws
    except Exception:
        pass
    # Fallback: construct URL directly (Chrome ≥112 pattern)
    return f"ws://127.0.0.1:{base_url.split(':')[-1]}/devtools/page/{target_id}"


def _configure_extensions(driver, ext_dirs: Optional[list[str]], timeout: float) -> bool:
    """
    Main implementation: finds all loaded custom extensions, opens their popup.html
    context via Target.createTarget in the background, matches their manifest names
    to EXT_CONFIGS rules, and injects chrome.storage.local settings.
    """
    cdp_port = _get_chrome_debug_port(driver)
    if not cdp_port:
        logger.warning("[ExtConfig] Could not resolve Chrome debug port — extension config disabled")
        return False

    base_url = f"http://127.0.0.1:{cdp_port}"
    browser_ws_url = _get_browser_ws_url(base_url)
    if not browser_ws_url:
        logger.warning(f"[ExtConfig] Failed to resolve browser WS URL on port {cdp_port}")
        return False

    # Standard default extensions to ignore
    KNOWN_DEFAULT_IDS = {
        "nkeimhogjdpnpccoofpliimaahmaaome",  # Hangouts
        "ghbmnnjooekpmoececmjdhcglbbiedgo",  # Docs Offline
        "kmendcjcdodibsnmapjdcljacifnldbh",  # Chrome Media Router
        "mhjfbmdgcfveolhkjoiocececjoanbpx",  # Chrome PDF Viewer
        "pkedcjkdefgpdelpbcmbmeomcjbeemog",  # Cast
        "neomcjblgonhookdggmefgniidhaiapc",  # Web Store
    }

    # Pre-map extension IDs using collect_ext_ids_from_dirs if ext_dirs is provided
    ext_id_to_config = {}
    if ext_dirs:
        try:
            id_to_name = collect_ext_ids_from_dirs(ext_dirs)
            for eid, name in id_to_name.items():
                name_lower = name.lower()
                for key_frag, storage_vals in EXT_CONFIGS.items():
                    if key_frag.lower() in name_lower:
                        ext_id_to_config[eid] = (storage_vals, key_frag)
            logger.info(f"[ExtConfig] Pre-mapped extension IDs from directories: {ext_id_to_config}")
        except Exception as pe:
            logger.warning(f"[ExtConfig] Pre-matching by directory paths failed: {pe}")

    configured: set[str] = set()
    configured_fragments: set[str] = set()
    expected_fragments: set[str] = {
        fragment for (_storage, fragment) in ext_id_to_config.values()
    }
    if not expected_fragments:
        # No extension directory was supplied (for example a profile-recovered
        # launch). rektCaptcha is the baseline that is always present, so keep
        # matching by manifest name and give the pass the usual deadline.
        logger.info(
            "[ExtConfig] No extension directories supplied; falling back to "
            "manifest-name matching for rektCaptcha."
        )
        expected_fragments = {"rektcaptcha"}
    deadline = time.time() + timeout
    import websocket

    logger.info(
        f"[ExtConfig] Starting extension configuration via background popup injection "
        f"(timeout={timeout}s, expected rules={sorted(expected_fragments)})"
    )

    while time.time() < deadline and configured_fragments < expected_fragments:
        # 1. Connect to browser websocket to get targets
        try:
            ws = websocket.create_connection(browser_ws_url, timeout=5)
            ws.send(json.dumps({"id": 1, "method": "Target.getTargets"}))
            res = json.loads(ws.recv())
            ws.close()
        except Exception as e:
            logger.debug(f"[ExtConfig] Failed to get targets via browser WS: {e}")
            time.sleep(2)
            continue

        targets = res.get("result", {}).get("targetInfos", [])
        
        # 2. Find all unique custom extension IDs
        custom_ext_ids = set()
        for t in targets:
            url = t.get("url", "")
            if "chrome-extension://" in url:
                try:
                    ext_id = url.split("chrome-extension://")[1].split("/")[0]
                    if ext_id not in KNOWN_DEFAULT_IDS:
                        custom_ext_ids.add(ext_id)
                except IndexError:
                    continue

        if not custom_ext_ids:
            logger.debug("[ExtConfig] No custom extensions discovered yet, waiting...")
            time.sleep(2)
            continue

        for ext_id in custom_ext_ids:
            if ext_id in configured:
                continue

            popup_url = f"chrome-extension://{ext_id}/popup.html"
            logger.info(f"[ExtConfig] Discovered custom extension: {ext_id}. Opening background context...")

            target_id = None
            try:
                # 3. Create a background target for popup.html
                ws = websocket.create_connection(browser_ws_url, timeout=5)
                ws.send(json.dumps({
                    "id": 10,
                    "method": "Target.createTarget",
                    "params": {"url": popup_url}
                }))
                create_res = json.loads(ws.recv())
                target_id = create_res.get("result", {}).get("targetId")
                ws.close()
            except Exception as e:
                logger.debug(f"[ExtConfig] Failed to create target for {popup_url}: {e}")
                continue

            if not target_id:
                continue

            # Give a brief moment for the page target to initialize
            time.sleep(1.5)

            # 4. Resolve the target's webSocketDebuggerUrl
            target_ws_url = None
            try:
                import requests
                resp_json = requests.get(f"{base_url}/json", timeout=3).json()
                for t in resp_json:
                    if t.get("id") == target_id:
                        target_ws_url = t.get("webSocketDebuggerUrl")
                        break
            except Exception:
                pass

            if not target_ws_url:
                target_ws_url = f"ws://127.0.0.1:{cdp_port}/devtools/page/{target_id}"

            # 5. Connect to the page target, get its name, and inject configurations
            success = False
            try:
                t_ws = websocket.create_connection(
                    target_ws_url,
                    timeout=5,
                    header={"Origin": f"http://127.0.0.1:{cdp_port}"}
                )
                t_ws.send(json.dumps({"id": 20, "method": "Runtime.enable"}))
                t_ws.recv()

                # Try pre-matched config by ID first
                matched_config = None
                matched_name = None
                if ext_id in ext_id_to_config:
                    matched_config, matched_name = ext_id_to_config[ext_id]
                    logger.info(f"[ExtConfig] Matched target ID '{ext_id}' via ext_dirs -> '{matched_name}' storage config")
                else:
                    # Fallback: Evaluate manifest name
                    t_ws.send(json.dumps({
                        "id": 21,
                        "method": "Runtime.evaluate",
                        "params": {
                            "expression": "chrome.runtime.getManifest().name",
                            "returnByValue": True
                        }
                    }))
                    eval_res = json.loads(t_ws.recv())
                    manifest_name = eval_res.get("result", {}).get("result", {}).get("value", "").lower()
                    manifest_desc = ""

                    # Try to evaluate description as well just in case
                    try:
                        t_ws.send(json.dumps({
                            "id": 22,
                            "method": "Runtime.evaluate",
                            "params": {
                                "expression": "chrome.runtime.getManifest().description",
                                "returnByValue": True
                            }
                        }))
                        eval_desc_res = json.loads(t_ws.recv())
                        manifest_desc = eval_desc_res.get("result", {}).get("result", {}).get("value", "").lower()
                    except Exception:
                        pass

                    # Match against configs
                    for key_frag, storage_vals in EXT_CONFIGS.items():
                        key_frag_lower = key_frag.lower()
                        if key_frag_lower in manifest_name or key_frag_lower in manifest_desc:
                            matched_config = storage_vals
                            matched_name = key_frag
                            break

                if matched_config:
                    logger.info(f"[ExtConfig] Injecting settings for '{matched_name}'...")
                    script = storage_expression(matched_name, matched_config)
                    t_ws.send(json.dumps({
                        "id": 23,
                        "method": "Runtime.evaluate",
                        "params": {
                            "expression": script,
                            "awaitPromise": True,
                            "returnByValue": True
                        }
                    }))
                    inject_res = json.loads(t_ws.recv())
                    exc = inject_res.get("result", {}).get("exceptionDetails")
                    if exc:
                        logger.warning(f"[ExtConfig] Inject exception for {matched_name}: {exc}")
                    else:
                        logger.info(f"[ExtConfig] [OK] {matched_name} configured successfully!")
                        configured_fragments.add(matched_name)
                        success = True
                else:
                    logger.debug(f"[ExtConfig] Extension target '{manifest_name}' did not match any config rule")
                    # If it did not match any config, we treat it as skipped/success so we don't block
                    success = True

                t_ws.close()
            except Exception as e:
                logger.warning(f"[ExtConfig] Failed to inject settings for target {target_id}: {e}")

            # 6. Close the popup.html target tab
            try:
                ws = websocket.create_connection(browser_ws_url, timeout=5)
                ws.send(json.dumps({
                    "id": 30,
                    "method": "Target.closeTarget",
                    "params": {"targetId": target_id}
                }))
                ws.recv()
                ws.close()
            except Exception as e:
                logger.debug(f"[ExtConfig] Failed to close target {target_id}: {e}")

            if success:
                configured.add(ext_id)

        if configured_fragments < expected_fragments:
            time.sleep(2)

    success = configured_fragments >= expected_fragments
    if configured:
        logger.info(f"[ExtConfig] [SUCCESS] Done — configured {len(configured)} extension(s): {configured}")
    else:
        logger.warning(
            f"[ExtConfig] ✗ No extensions configured within {timeout}s (debug port={cdp_port}). "
            "The loaded solver keeps its bundled defaults; rektCaptcha stays at "
            "Auto-Open=OFF, Auto-Solve=OFF."
        )
    return success



def collect_ext_ids_from_dirs(ext_dirs: list[str]) -> dict[str, str]:
    """
    Returns a mapping of {extension_id: canonical_name} for all valid unpacked
    extension directories.

    Extension ID derivation priority:
    1. manifest 'key' field  (CRX-style, most reliable)
    2. _metadata/verified_contents.json  (Web Store unpacked)
    3. SHA256 of the absolute directory path (Windows: UTF-16LE, other: UTF-8)
       This matches exactly how Chrome computes IDs for --load-extension dirs.
    """
    import hashlib
    import platform

    def _path_to_ext_id(abs_path: str) -> str:
        """Compute Chrome's extension ID from an unpacked extension directory path."""
        # Chrome on Windows encodes the path as UTF-16LE (no BOM) before hashing.
        # On other platforms it uses UTF-8.
        if platform.system() == "Windows":
            path_bytes = abs_path.encode("utf-16-le")
        else:
            path_bytes = abs_path.encode("utf-8")
        digest = hashlib.sha256(path_bytes).digest()
        return "".join(
            chr(ord("a") + ((b >> 4) & 0xF)) + chr(ord("a") + (b & 0xF))
            for b in digest[:16]
        )

    result: dict[str, str] = {}
    for ext_path in ext_dirs:
        manifest_path = os.path.join(ext_path, "manifest.json")
        if not os.path.isfile(manifest_path):
            continue
        try:
            with open(manifest_path, "r", encoding="utf-8") as f:
                manifest = json.load(f)
        except Exception:
            continue

        name = manifest.get("name", os.path.basename(ext_path))
        ext_id: Optional[str] = None

        # Method 1: derive from manifest 'key'
        key = manifest.get("key")
        if key:
            try:
                import base64
                raw = base64.b64decode(key)
                digest = hashlib.sha256(raw).digest()
                ext_id = "".join(
                    chr(ord("a") + ((b >> 4) & 0xF)) + chr(ord("a") + (b & 0xF))
                    for b in digest[:16]
                )
            except Exception:
                pass

        # Method 2: parse _metadata/verified_contents.json
        if not ext_id:
            vc_path = os.path.join(ext_path, "_metadata", "verified_contents.json")
            if os.path.isfile(vc_path):
                try:
                    import base64 as _b64
                    with open(vc_path, "r", encoding="utf-8") as vf:
                        vdata = json.load(vf)
                    payload_b64 = vdata[0]["signed_content"]["payload"]
                    pad = 4 - len(payload_b64) % 4
                    if pad < 4:
                        payload_b64 += "=" * pad
                    payload = json.loads(
                        _b64.urlsafe_b64decode(payload_b64).decode("utf-8")
                    )
                    ext_id = payload.get("item_id")
                except Exception:
                    pass

        # Method 3: SHA256 of absolute path (matches Chrome's --load-extension ID generation)
        if not ext_id:
            try:
                abs_path = os.path.realpath(os.path.abspath(ext_path))
                ext_id = _path_to_ext_id(abs_path)
                logger.debug(
                    f"[ExtConfig] Derived ext ID from path for '{name}': {ext_id}"
                )
            except Exception as pe:
                logger.debug(f"[ExtConfig] Path-based ID derivation failed for {ext_path}: {pe}")

        if ext_id:
            result[ext_id] = name

    return result

