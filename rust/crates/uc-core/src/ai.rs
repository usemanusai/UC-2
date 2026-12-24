//! Bring-your-own-key AI provider registry, adapters, and env resolution.
//!
//! One universal surface for every provider the validator can talk to. Three
//! wire protocols cover the ecosystem:
//!
//! * OpenAI-compatible chat completions — OpenAI, Azure OpenAI, OpenRouter,
//!   Groq, Mistral, xAI, DeepSeek, Together, Fireworks, Perplexity, Cerebras,
//!   SambaNova, Hyperbolic, Novita, Cloudflare Workers AI, Ollama, LM Studio,
//!   and any custom gateway (`UC_AI_BASE_URL`).
//! * Anthropic Messages — Claude.
//! * Google Gemini `generateContent` — AI Studio/`v1beta`, Vertex AI.
//! * Cohere v2 Chat — Command A Vision.
//! * Bedrock Converse — AWS Bedrock bearer-token API keys.
//!
//! Keys are resolved from the process environment with a `UC_`-prefixed
//! override first, then the provider's conventional variables. A `.env`-style
//! file is not required: any variable set in the launching shell or machine
//! setup is visible. The model is resolved the same way (`UC_AI_MODEL`, then
//! the provider's `*_MODEL`, then the verified default); `auto` asks the
//! provider's `/models` endpoint and picks a vision-capable model at run time,
//! so a stale default can never silently pin an obsolete model.
//!
//! The registry data was verified against the providers' published catalogues
//! on 2026-12-20 (Claude Opus 5.5 / Fable 5.2 / Sonnet 5.5 / Haiku 5.5,
//! GPT-6.3 Astra / 6.2 Sol / 6.1 Terra / 6 Luna, Gemini Helium / 4 Carbon /
//! 4 Neon / 3.5 Flash-Lite, Grok 4.7, Mistral 5, Command A Vision). Models are
//! expected to move; [`ByokConfig::list_models`] is the live escape hatch.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Maximum characters of an error body echoed back in an [`AiError`].
pub const MAX_ERROR_BODY: usize = 600;

/// Default per-request timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(90);

/// Environment variable selecting the provider (`UC_AI_PROVIDER`).
pub const PROVIDER_ENV: &str = "UC_AI_PROVIDER";

/// Environment variable overriding the model for every provider.
pub const MODEL_ENV: &str = "UC_AI_MODEL";

/// Environment variable overriding the endpoint for every provider.
pub const BASE_URL_ENV: &str = "UC_AI_BASE_URL";

/// Environment variable overriding the API key for every provider.
pub const API_KEY_ENV: &str = "UC_AI_API_KEY";

/// Wire protocol a provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireProtocol {
    /// `POST <base>/chat/completions` with OpenAI's message schema.
    OpenAiChat,
    /// `POST <base>/messages` with Anthropic's content-block schema.
    AnthropicMessages,
    /// `POST <base>/<model>:generateContent` with Gemini parts.
    GeminiGenerateContent,
    /// `POST <base>/v2/chat` with Cohere's v2 message schema.
    CohereChat,
    /// `POST <base>/model/<model>/converse` with Bedrock's Converse schema.
    BedrockConverse,
}

impl WireProtocol {
    /// Stable token used by the extension adapter and CLI output.
    pub fn as_str(self) -> &'static str {
        match self {
            WireProtocol::OpenAiChat => "openai_chat",
            WireProtocol::AnthropicMessages => "anthropic_messages",
            WireProtocol::GeminiGenerateContent => "gemini_generate_content",
            WireProtocol::CohereChat => "cohere_chat",
            WireProtocol::BedrockConverse => "bedrock_converse",
        }
    }
}

/// One provider definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiProvider {
    /// Stable id (`openai`, `anthropic`, `gemini`, ...).
    pub id: &'static str,
    /// Human name.
    pub name: &'static str,
    /// Wire protocol.
    pub protocol: WireProtocol,
    /// Full default endpoint, optionally with `{account_id}`, `{region}`,
    /// `{project}`, `{location}`, `{deployment}`, `{model}` placeholders.
    pub default_base_url: &'static str,
    /// Verified default model.
    pub default_model: &'static str,
    /// Conventional API-key variables, highest precedence first.
    pub env_keys: &'static [&'static str],
    /// Provider-specific endpoint variable.
    pub env_base_url: &'static str,
    /// Provider-specific model variable.
    pub env_model: &'static str,
    /// Whether the provider accepts image input on at least one model.
    pub supports_vision: bool,
    /// Whether an endpoint must be supplied by the operator.
    pub requires_base_url: bool,
    /// Whether an account id must be supplied (Cloudflare).
    pub requires_account_id: bool,
    /// Documentation URL.
    pub docs_url: &'static str,
}

impl AiProvider {
    /// True when this provider needs no operator key (local runtimes).
    pub fn allows_empty_key(&self) -> bool {
        matches!(self.id, "ollama" | "lmstudio")
    }

    /// Conventional model variable when the provider defines one.
    pub fn model_env(&self) -> &'static str {
        self.env_model
    }
}

macro_rules! provider {
    (
        id: $id:expr, name: $name:expr, protocol: $protocol:expr,
        base: $base:expr, model: $model:expr,
        keys: [$($key:expr),* $(,)?], base_env: $base_env:expr, model_env: $model_env:expr,
        vision: $vision:expr, requires_base: $requires_base:expr,
        requires_account: $requires_account:expr, docs: $docs:expr
    ) => {
        AiProvider {
            id: $id,
            name: $name,
            protocol: $protocol,
            default_base_url: $base,
            default_model: $model,
            env_keys: &[$($key),*],
            env_base_url: $base_env,
            env_model: $model_env,
            supports_vision: $vision,
            requires_base_url: $requires_base,
            requires_account_id: $requires_account,
            docs_url: $docs,
        }
    };
}

/// Every supported provider, in auto-detection priority order.
pub const PROVIDERS: [AiProvider; 23] = [
    provider! {
        id: "openai", name: "OpenAI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.openai.com/v1/chat/completions",
        model: "gpt-6.1-terra",
        keys: ["UC_OPENAI_API_KEY", "OPENAI_API_KEY"],
        base_env: "OPENAI_BASE_URL", model_env: "OPENAI_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://developers.openai.com/api/docs/models"
    },
    provider! {
        id: "anthropic", name: "Anthropic Claude", protocol: WireProtocol::AnthropicMessages,
        base: "https://api.anthropic.com/v1/messages",
        model: "claude-haiku-5-5",
        keys: ["UC_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY", "CLAUDE_API_KEY"],
        base_env: "ANTHROPIC_BASE_URL", model_env: "ANTHROPIC_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://platform.claude.com/docs/en/models/overview"
    },
    provider! {
        id: "gemini", name: "Google Gemini (AI Studio / v1beta)", protocol: WireProtocol::GeminiGenerateContent,
        base: "https://generativelanguage.googleapis.com/v1beta/models",
        model: "gemini-3.5-flash-lite",
        keys: ["UC_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GENERATIVE_AI_API_KEY"],
        base_env: "GEMINI_BASE_URL", model_env: "GEMINI_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://aistudio.google.com/docs/latest-model"
    },
    provider! {
        id: "openrouter", name: "OpenRouter", protocol: WireProtocol::OpenAiChat,
        base: "https://openrouter.ai/api/v1/chat/completions",
        model: "google/gemini-3.5-flash-lite",
        keys: ["UC_OPENROUTER_API_KEY", "OPENROUTER_API_KEY"],
        base_env: "OPENROUTER_BASE_URL", model_env: "OPENROUTER_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://openrouter.ai/docs/api_reference/models"
    },
    provider! {
        id: "xai", name: "xAI Grok", protocol: WireProtocol::OpenAiChat,
        base: "https://api.x.ai/v1/chat/completions",
        model: "grok-4.7",
        keys: ["UC_XAI_API_KEY", "XAI_API_KEY", "GROK_API_KEY"],
        base_env: "XAI_BASE_URL", model_env: "XAI_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.grok.com/developers/models"
    },
    provider! {
        id: "azure-openai", name: "Azure OpenAI", protocol: WireProtocol::OpenAiChat,
        base: "",
        model: "",
        keys: ["UC_AZURE_OPENAI_API_KEY", "AZURE_OPENAI_API_KEY"],
        base_env: "AZURE_OPENAI_ENDPOINT", model_env: "AZURE_OPENAI_MODEL",
        vision: true, requires_base: true, requires_account: false,
        docs: "https://learn.microsoft.com/azure/ai-services/openai/"
    },
    provider! {
        id: "vertex", name: "Google Vertex AI", protocol: WireProtocol::GeminiGenerateContent,
        base: "https://aiplatform.googleapis.com/v1/projects/{project}/locations/{location}/publishers/google/models",
        model: "gemini-helium",
        keys: ["UC_VERTEX_API_KEY", "VERTEX_API_KEY", "GOOGLE_API_KEY"],
        base_env: "VERTEX_BASE_URL", model_env: "VERTEX_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://cloud.google.com/vertex-ai/generative-ai/docs"
    },
    provider! {
        id: "groq", name: "Groq", protocol: WireProtocol::OpenAiChat,
        base: "https://api.groq.com/openai/v1/chat/completions",
        model: "openai/gpt-oss-120b",
        keys: ["UC_GROQ_API_KEY", "GROQ_API_KEY"],
        base_env: "GROQ_BASE_URL", model_env: "GROQ_MODEL",
        vision: false, requires_base: false, requires_account: false,
        docs: "https://console.groq.com/docs/models"
    },
    provider! {
        id: "mistral", name: "Mistral AI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.mistral.ai/v1/chat/completions",
        model: "mistral-large-4",
        keys: ["UC_MISTRAL_API_KEY", "MISTRAL_API_KEY"],
        base_env: "MISTRAL_BASE_URL", model_env: "MISTRAL_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.mistral.ai/models"
    },
    provider! {
        id: "cohere", name: "Cohere", protocol: WireProtocol::CohereChat,
        base: "https://api.cohere.com",
        model: "command-a-vision-07-2025",
        keys: ["UC_COHERE_API_KEY", "COHERE_API_KEY", "CO_API_KEY"],
        base_env: "COHERE_BASE_URL", model_env: "COHERE_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.cohere.com/docs/models"
    },
    provider! {
        id: "deepseek", name: "DeepSeek", protocol: WireProtocol::OpenAiChat,
        base: "https://api.deepseek.com/v1/chat/completions",
        model: "deepseek-chat",
        keys: ["UC_DEEPSEEK_API_KEY", "DEEPSEEK_API_KEY"],
        base_env: "DEEPSEEK_BASE_URL", model_env: "DEEPSEEK_MODEL",
        vision: false, requires_base: false, requires_account: false,
        docs: "https://api-docs.deepseek.com/"
    },
    provider! {
        id: "together", name: "Together AI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.together.xyz/v1/chat/completions",
        model: "Qwen/Qwen3-VL-235B-A22B-Instruct",
        keys: ["UC_TOGETHER_API_KEY", "TOGETHER_API_KEY", "TOGETHER_AI_API_KEY"],
        base_env: "TOGETHER_BASE_URL", model_env: "TOGETHER_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.together.ai/docs/serverless-models"
    },
    provider! {
        id: "fireworks", name: "Fireworks AI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.fireworks.ai/inference/v1/chat/completions",
        model: "accounts/fireworks/models/qwen3-vl-235b-a22b-instruct",
        keys: ["UC_FIREWORKS_API_KEY", "FIREWORKS_API_KEY"],
        base_env: "FIREWORKS_BASE_URL", model_env: "FIREWORKS_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.fireworks.ai/models"
    },
    provider! {
        id: "perplexity", name: "Perplexity", protocol: WireProtocol::OpenAiChat,
        base: "https://api.perplexity.ai/chat/completions",
        model: "sonar-pro",
        keys: ["UC_PERPLEXITY_API_KEY", "PERPLEXITY_API_KEY", "PPLX_API_KEY"],
        base_env: "PERPLEXITY_BASE_URL", model_env: "PERPLEXITY_MODEL",
        vision: false, requires_base: false, requires_account: false,
        docs: "https://docs.perplexity.ai/getting-started/models"
    },
    provider! {
        id: "cerebras", name: "Cerebras", protocol: WireProtocol::OpenAiChat,
        base: "https://api.cerebras.ai/v1/chat/completions",
        model: "llama-3.3-70b",
        keys: ["UC_CEREBRAS_API_KEY", "CEREBRAS_API_KEY"],
        base_env: "CEREBRAS_BASE_URL", model_env: "CEREBRAS_MODEL",
        vision: false, requires_base: false, requires_account: false,
        docs: "https://inference-docs.cerebras.ai/models/overview"
    },
    provider! {
        id: "sambanova", name: "SambaNova", protocol: WireProtocol::OpenAiChat,
        base: "https://api.sambanova.ai/v1/chat/completions",
        model: "Llama-4-Maverick-17B-128E-Instruct",
        keys: ["UC_SAMBANOVA_API_KEY", "SAMBANOVA_API_KEY"],
        base_env: "SAMBANOVA_BASE_URL", model_env: "SAMBANOVA_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.sambanova.ai/cloud/docs/get-started/supported-models"
    },
    provider! {
        id: "hyperbolic", name: "Hyperbolic", protocol: WireProtocol::OpenAiChat,
        base: "https://api.hyperbolic.xyz/v1/chat/completions",
        model: "Qwen/Qwen2.5-VL-72B-Instruct",
        keys: ["UC_HYPERBOLIC_API_KEY", "HYPERBOLIC_API_KEY"],
        base_env: "HYPERBOLIC_BASE_URL", model_env: "HYPERBOLIC_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.hyperbolic.xyz/docs/getting-started"
    },
    provider! {
        id: "novita", name: "Novita AI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.novita.ai/v3/openai/chat/completions",
        model: "qwen/qwen2.5-vl-72b-instruct",
        keys: ["UC_NOVITA_API_KEY", "NOVITA_API_KEY"],
        base_env: "NOVITA_BASE_URL", model_env: "NOVITA_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://novita.ai/model-api/product/llm-api"
    },
    provider! {
        id: "cloudflare", name: "Cloudflare Workers AI", protocol: WireProtocol::OpenAiChat,
        base: "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1/chat/completions",
        model: "@cf/meta/llama-4-scout-17b-16e-instruct",
        keys: ["UC_CLOUDFLARE_API_TOKEN", "CLOUDFLARE_API_TOKEN", "CF_API_TOKEN"],
        base_env: "CLOUDFLARE_AI_BASE_URL", model_env: "CLOUDFLARE_AI_MODEL",
        vision: true, requires_base: false, requires_account: true,
        docs: "https://developers.cloudflare.com/workers-ai/"
    },
    provider! {
        id: "bedrock", name: "AWS Bedrock", protocol: WireProtocol::BedrockConverse,
        base: "https://bedrock-runtime.{region}.amazonaws.com",
        model: "anthropic.claude-haiku-5-5",
        keys: ["UC_BEDROCK_API_KEY", "AWS_BEARER_TOKEN_BEDROCK", "BEDROCK_API_KEY"],
        base_env: "BEDROCK_BASE_URL", model_env: "BEDROCK_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.aws.amazon.com/bedrock/latest/userguide/models-supported.html"
    },
    provider! {
        id: "ollama", name: "Ollama (local)", protocol: WireProtocol::OpenAiChat,
        base: "http://127.0.0.1:11434/v1/chat/completions",
        model: "qwen3-vl:8b",
        keys: ["UC_OLLAMA_API_KEY", "OLLAMA_API_KEY"],
        base_env: "OLLAMA_BASE_URL", model_env: "OLLAMA_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://docs.ollama.com/api/openai-compatibility"
    },
    provider! {
        id: "lmstudio", name: "LM Studio (local)", protocol: WireProtocol::OpenAiChat,
        base: "http://127.0.0.1:1234/v1/chat/completions",
        model: "local-model",
        keys: ["UC_LMSTUDIO_API_KEY", "LMSTUDIO_API_KEY"],
        base_env: "LMSTUDIO_BASE_URL", model_env: "LMSTUDIO_MODEL",
        vision: true, requires_base: false, requires_account: false,
        docs: "https://lmstudio.ai/docs/app/api/endpoints/openai"
    },
    provider! {
        id: "custom", name: "Custom OpenAI-compatible endpoint", protocol: WireProtocol::OpenAiChat,
        base: "",
        model: "",
        keys: ["UC_AI_API_KEY", "AI_API_KEY"],
        base_env: "UC_AI_BASE_URL", model_env: "UC_AI_MODEL",
        vision: true, requires_base: true, requires_account: false,
        docs: "https://platform.openai.com/docs/api-reference/chat"
    },
];

/// Look a provider up by id (aliases included).
pub fn provider_by_id(id: &str) -> Option<&'static AiProvider> {
    let id = id.trim().to_ascii_lowercase().replace('_', "-");
    let canonical = match id.as_str() {
        "claude" => "anthropic",
        "google" | "google-ai" | "google-gemini" | "gemini-beta" | "google-gemini-beta" => "gemini",
        "google-vertex" | "vertex-ai" => "vertex",
        "azure" | "azure-open-ai" => "azure-openai",
        "open-router" => "openrouter",
        "grok" => "xai",
        "fireworks-ai" => "fireworks",
        "cf" | "cloudflare-workers-ai" => "cloudflare",
        "aws" | "aws-bedrock" => "bedrock",
        "openai-compatible" | "openai-compatible-endpoint" => "custom",
        other => other,
    };
    PROVIDERS.iter().find(|provider| provider.id == canonical)
}

/// First non-blank environment variable from `names`.
pub fn first_env(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(value) = std::env::var(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// BYOK settings for one provider.
#[derive(Clone, PartialEq, Eq)]
pub struct ByokConfig {
    /// Provider definition.
    pub provider: &'static AiProvider,
    /// API key (may be empty for local runtimes).
    pub api_key: String,
    /// Resolved endpoint.
    pub base_url: String,
    /// Resolved model (may be `auto`).
    pub model: String,
    /// Azure API version, when relevant.
    pub api_version: Option<String>,
    /// Cloudflare account id, when relevant.
    pub account_id: Option<String>,
    /// AWS region for Bedrock.
    pub region: Option<String>,
}

impl std::fmt::Debug for ByokConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ByokConfig")
            .field("provider", &self.provider.id)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    "<unset>"
                } else {
                    "<set>"
                },
            )
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_version", &self.api_version)
            .field("account_id", &self.account_id)
            .field("region", &self.region)
            .finish()
    }
}

impl ByokConfig {
    /// Build a configuration for `provider` from the environment.
    pub fn from_env_provider(provider: &'static AiProvider) -> Option<Self> {
        let explicitly_selected = std::env::var(PROVIDER_ENV)
            .ok()
            .and_then(|id| provider_by_id(&id))
            .map(|selected| selected.id == provider.id)
            .unwrap_or(false);
        let generic_key = if explicitly_selected || provider.id == "custom" {
            first_env(&[API_KEY_ENV])
        } else {
            None
        };
        let api_key = first_env(provider.env_keys)
            .or(generic_key)
            .unwrap_or_default();
        if api_key.is_empty() && !provider.allows_empty_key() {
            return None;
        }
        let region = first_env(&["AWS_REGION", "AWS_DEFAULT_REGION"])
            .unwrap_or_else(|| "us-east-1".to_string());
        let account_id = first_env(&["CLOUDFLARE_ACCOUNT_ID", "CF_ACCOUNT_ID"]);
        let project = first_env(&["GOOGLE_CLOUD_PROJECT", "GCLOUD_PROJECT", "VERTEX_PROJECT"]);
        let location = first_env(&["VERTEX_LOCATION", "GOOGLE_CLOUD_LOCATION"])
            .unwrap_or_else(|| "us-central1".to_string());
        let model = first_env(&[MODEL_ENV])
            .or_else(|| first_env(&[provider.env_model]))
            .unwrap_or_else(|| provider.default_model.to_string());
        let api_version = first_env(&["AZURE_OPENAI_API_VERSION", "OPENAI_API_VERSION"]);

        let mut base_url = first_env(&[provider.env_base_url, BASE_URL_ENV])
            .unwrap_or_else(|| provider.default_base_url.to_string());
        if provider.id == "azure-openai" {
            let endpoint = first_env(&["AZURE_OPENAI_ENDPOINT", "AZURE_OPENAI_BASE_URL"]);
            let deployment = first_env(&["AZURE_OPENAI_DEPLOYMENT", "AZURE_OPENAI_MODEL_NAME"])
                .or_else(|| (!model.is_empty()).then(|| model.clone()));
            if let Some(endpoint) = endpoint {
                if endpoint.contains("/chat/completions") {
                    base_url = endpoint;
                } else if let Some(deployment) = deployment {
                    let version = api_version
                        .clone()
                        .unwrap_or_else(|| "2024-10-21".to_string());
                    base_url = format!(
                        "{}/openai/deployments/{}/chat/completions?api-version={}",
                        endpoint.trim_end_matches('/'),
                        deployment,
                        version
                    );
                }
            }
        }
        if base_url.trim().is_empty() {
            return None;
        }
        base_url = base_url
            .replace("{account_id}", account_id.as_deref().unwrap_or(""))
            .replace("{region}", &region)
            .replace("{project}", project.as_deref().unwrap_or(""))
            .replace("{location}", &location)
            .replace("{model}", &model);
        if provider.id == "cloudflare" && account_id.is_none() {
            return None;
        }
        if provider.id == "vertex" && project.is_none() {
            return None;
        }
        if base_url.contains('{') || base_url.contains('}') {
            return None;
        }
        if provider.requires_base_url && base_url.trim().is_empty() {
            return None;
        }
        Some(ByokConfig {
            provider,
            api_key,
            base_url,
            model,
            api_version,
            account_id,
            region: Some(region),
        })
    }

    /// Resolve the environment's preferred provider, or the first configured.
    pub fn from_env() -> Option<Self> {
        if let Ok(explicit) = std::env::var(PROVIDER_ENV) {
            if let Some(provider) = provider_by_id(&explicit) {
                if let Some(config) = Self::from_env_provider(provider) {
                    return Some(config);
                }
                tracing::warn!(
                    "[BYOK] {} selects '{}' but its key/endpoint is not configured",
                    PROVIDER_ENV,
                    explicit
                );
            } else {
                tracing::warn!(
                    "[BYOK] {} names unknown provider '{}'",
                    PROVIDER_ENV,
                    explicit
                );
            }
        }
        PROVIDERS.iter().find_map(Self::auto_config)
    }

    /// Configuration for auto-detection: local runtimes must be opted in.
    fn auto_config(provider: &'static AiProvider) -> Option<Self> {
        let config = Self::from_env_provider(provider)?;
        if provider.allows_empty_key() && config.api_key.is_empty() {
            let opted_in = std::env::var(PROVIDER_ENV)
                .ok()
                .and_then(|id| provider_by_id(&id))
                .map(|selected| selected.id == provider.id)
                .unwrap_or(false)
                || first_env(&[provider.env_base_url]).is_some();
            if !opted_in {
                return None;
            }
        }
        Some(config)
    }

    /// Every configured provider, in priority order, for fallback chains.
    pub fn chain_from_env() -> Vec<Self> {
        let explicit = std::env::var(PROVIDER_ENV)
            .ok()
            .and_then(|id| provider_by_id(&id));
        let mut chain: Vec<Self> = Vec::new();
        if let Some(provider) = explicit {
            if let Some(config) = Self::from_env_provider(provider) {
                chain.push(config);
            }
        }
        for provider in PROVIDERS.iter() {
            if explicit.map(|preferred| preferred.id) == Some(provider.id) {
                continue;
            }
            if let Some(config) = Self::auto_config(provider) {
                if !chain
                    .iter()
                    .any(|existing| existing.provider.id == config.provider.id)
                {
                    chain.push(config);
                }
            }
        }
        chain
    }

    /// Stable provider id.
    pub fn provider_id(&self) -> &'static str {
        self.provider.id
    }

    /// Endpoint used for model discovery.
    pub fn models_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        match self.provider.protocol {
            WireProtocol::OpenAiChat => {
                if let Some(prefix) = base.strip_suffix("/chat/completions") {
                    format!("{prefix}/models")
                } else {
                    format!("{base}/models")
                }
            }
            WireProtocol::AnthropicMessages => {
                if let Some(prefix) = base.strip_suffix("/messages") {
                    format!("{prefix}/models")
                } else {
                    format!("{base}/v1/models")
                }
            }
            WireProtocol::GeminiGenerateContent => format!("{base}?key={}", self.api_key),
            WireProtocol::CohereChat => {
                let root = base.strip_suffix("/v2/chat").unwrap_or(base);
                format!("{root}/v1/models")
            }
            WireProtocol::BedrockConverse => String::new(),
        }
    }

    /// List model ids from the provider's live catalogue.
    pub async fn list_models(&self, http: &reqwest::Client) -> Result<Vec<String>, AiError> {
        let url = self.models_url();
        if url.is_empty() {
            return Err(AiError::Unsupported(
                "this provider exposes no model-listing endpoint".to_string(),
            ));
        }
        let mut request = http.get(&url).timeout(DEFAULT_TIMEOUT);
        match self.provider.protocol {
            WireProtocol::AnthropicMessages | WireProtocol::OpenAiChat => {
                request = request.header("authorization", format!("Bearer {}", self.api_key));
                if self.provider.protocol == WireProtocol::AnthropicMessages {
                    request = request
                        .header("x-api-key", &self.api_key)
                        .header("anthropic-version", "2023-06-01");
                }
            }
            WireProtocol::CohereChat => {
                request = request.header("authorization", format!("Bearer {}", self.api_key));
            }
            WireProtocol::GeminiGenerateContent => {
                request = request.header("x-goog-api-key", &self.api_key);
            }
            WireProtocol::BedrockConverse => {}
        }
        let response = request.send().await.map_err(AiError::Http)?;
        let status = response.status();
        let body = response.text().await.map_err(AiError::Http)?;
        if !status.is_success() {
            return Err(AiError::Status {
                provider: self.provider.id,
                status: status.as_u16(),
                body: truncate(&body, MAX_ERROR_BODY),
            });
        }
        let value: Value = serde_json::from_str(&body)?;
        let mut models = Vec::new();
        match self.provider.protocol {
            WireProtocol::GeminiGenerateContent => {
                if let Some(items) = value.get("models").and_then(Value::as_array) {
                    for item in items {
                        if let Some(name) = item.get("name").and_then(Value::as_str) {
                            models.push(name.trim_start_matches("models/").to_string());
                        }
                    }
                }
            }
            WireProtocol::CohereChat => {
                if let Some(items) = value.get("models").and_then(Value::as_array) {
                    for item in items {
                        if let Some(name) = item.get("name").and_then(Value::as_str) {
                            models.push(name.to_string());
                        }
                    }
                }
            }
            _ => {
                if let Some(items) = value.get("data").and_then(Value::as_array) {
                    for item in items {
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            models.push(id.to_string());
                        }
                    }
                }
            }
        }
        Ok(models)
    }

    /// Resolve `auto` to a concrete model by asking the live catalogue.
    ///
    /// Selection is [`crate::ai_catalog::rank_models`]: vision-capable chat models
    /// first, then the newest version tuple, then the id. Callers that keep a
    /// [`crate::ai_catalog::ModelCatalog`] resolve from the cached document
    /// instead, so a run pays for discovery once rather than once per call.
    pub async fn effective_model(&self, http: &reqwest::Client) -> Result<String, AiError> {
        if !self.model.eq_ignore_ascii_case("auto") {
            return Ok(self.model.clone());
        }
        let ids = self.list_models(http).await?;
        if ids.is_empty() {
            return Err(AiError::Unsupported(format!(
                "{} returned no models for auto-selection",
                self.provider.id
            )));
        }
        let models: Vec<crate::ai_catalog::ModelEntry> = ids
            .into_iter()
            .map(|id| crate::ai_catalog::ModelEntry::new(id, None))
            .collect();
        let picked = crate::ai_catalog::rank_models(&models, true)
            .into_iter()
            .next()
            .or_else(|| {
                crate::ai_catalog::rank_models(&models, false)
                    .into_iter()
                    .next()
            })
            .map(|entry| entry.id.clone());
        picked.ok_or_else(|| AiError::Unsupported("no chat model available".to_string()))
    }

    /// Run a vision prompt against the provider.
    ///
    /// `image_png_base64` is the raw base64 payload (no data-URL prefix).
    pub async fn vision_completion(
        &self,
        http: &reqwest::Client,
        prompt: &str,
        image_png_base64: &str,
        max_tokens: u32,
    ) -> Result<String, AiError> {
        if !self.provider.supports_vision {
            return Err(AiError::Unsupported(format!(
                "{} does not document image input; use a vision provider or override the model",
                self.provider.id
            )));
        }
        let model = self.effective_model(http).await?;
        let prepared = self.build_vision_request(&model, prompt, image_png_base64, max_tokens);
        self.send(http, prepared).await
    }

    /// Run a text chat against the provider.
    pub async fn chat(
        &self,
        http: &reqwest::Client,
        messages: &[ChatMessage],
        json_mode: bool,
    ) -> Result<String, AiError> {
        let model = self.effective_model(http).await?;
        let prepared = self.build_chat_request(&model, messages, json_mode);
        self.send(http, prepared).await
    }

    /// Request description for one vision call (exposed for tests and the CLI
    /// `uc ai providers --explain` path).
    pub fn build_vision_request(
        &self,
        model: &str,
        prompt: &str,
        image_png_base64: &str,
        max_tokens: u32,
    ) -> PreparedRequest {
        let data_url = format!("data:image/png;base64,{image_png_base64}");
        match self.provider.protocol {
            WireProtocol::OpenAiChat => PreparedRequest {
                url: self.base_url.clone(),
                headers: self.headers(true),
                body: json!({
                    "model": model,
                    "messages": [{
                        "role": "user",
                        "content": [
                            {"type": "text", "text": prompt},
                            {"type": "image_url", "image_url": {"url": data_url}}
                        ]
                    }],
                    "max_tokens": max_tokens,
                    "temperature": 0
                }),
            },
            WireProtocol::AnthropicMessages => PreparedRequest {
                url: self.base_url.clone(),
                headers: self.headers(false),
                body: json!({
                    "model": model,
                    "max_tokens": max_tokens,
                    "temperature": 0,
                    "messages": [{
                        "role": "user",
                        "content": [
                            {"type": "image", "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": image_png_base64
                            }},
                            {"type": "text", "text": prompt}
                        ]
                    }]
                }),
            },
            WireProtocol::GeminiGenerateContent => PreparedRequest {
                url: self.gemini_url(model),
                headers: self.headers(false),
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [
                            {"text": prompt},
                            {"inline_data": {"mime_type": "image/png", "data": image_png_base64}}
                        ]
                    }],
                    "generationConfig": {"maxOutputTokens": max_tokens, "temperature": 0}
                }),
            },
            WireProtocol::CohereChat => PreparedRequest {
                url: format!("{}/v2/chat", self.base_url.trim_end_matches('/')),
                headers: self.headers(false),
                body: json!({
                    "model": model,
                    "messages": [{
                        "role": "user",
                        "content": [
                            {"type": "text", "text": prompt},
                            {"type": "image_url", "image_url": {"url": data_url}}
                        ]
                    }],
                    "max_tokens": max_tokens,
                    "temperature": 0
                }),
            },
            WireProtocol::BedrockConverse => PreparedRequest {
                url: format!(
                    "{}/model/{}/converse",
                    self.base_url.trim_end_matches('/'),
                    model
                ),
                headers: self.headers(false),
                body: json!({
                    "messages": [{
                        "role": "user",
                        "content": [
                            {"image": {"format": "png", "source": {"bytes": image_png_base64}}},
                            {"text": prompt}
                        ]
                    }],
                    "inferenceConfig": {"maxTokens": max_tokens, "temperature": 0}
                }),
            },
        }
    }

    fn build_chat_request(
        &self,
        model: &str,
        messages: &[ChatMessage],
        json_mode: bool,
    ) -> PreparedRequest {
        match self.provider.protocol {
            WireProtocol::OpenAiChat => {
                let mut body = json!({
                    "model": model,
                    "messages": messages
                        .iter()
                        .map(|message| json!({"role": message.role, "content": message.content}))
                        .collect::<Vec<_>>()
                });
                if json_mode {
                    body["response_format"] = json!({"type": "json_object"});
                }
                PreparedRequest {
                    url: self.base_url.clone(),
                    headers: self.headers(true),
                    body,
                }
            }
            WireProtocol::AnthropicMessages => {
                let system: Vec<&str> = messages
                    .iter()
                    .filter(|message| message.role == "system")
                    .map(|message| message.content.as_str())
                    .collect();
                let mut body = json!({
                    "model": model,
                    "max_tokens": 4096,
                    "messages": messages
                        .iter()
                        .filter(|message| message.role != "system")
                        .map(|message| json!({"role": message.role, "content": message.content}))
                        .collect::<Vec<_>>()
                });
                if !system.is_empty() {
                    body["system"] = Value::String(system.join("\n"));
                }
                PreparedRequest {
                    url: self.base_url.clone(),
                    headers: self.headers(false),
                    body,
                }
            }
            WireProtocol::GeminiGenerateContent => {
                let system: Vec<&str> = messages
                    .iter()
                    .filter(|message| message.role == "system")
                    .map(|message| message.content.as_str())
                    .collect();
                let contents: Vec<Value> = messages
                    .iter()
                    .filter(|message| message.role != "system")
                    .map(|message| {
                        let role = if message.role == "assistant" {
                            "model"
                        } else {
                            "user"
                        };
                        json!({"role": role, "parts": [{"text": message.content}]})
                    })
                    .collect();
                let mut body = json!({"contents": contents});
                if !system.is_empty() {
                    body["systemInstruction"] = json!({"parts": [{"text": system.join("\n")}]});
                }
                if json_mode {
                    body["generationConfig"] = json!({"responseMimeType": "application/json"});
                }
                PreparedRequest {
                    url: self.gemini_url(model),
                    headers: self.headers(false),
                    body,
                }
            }
            WireProtocol::CohereChat => PreparedRequest {
                url: format!("{}/v2/chat", self.base_url.trim_end_matches('/')),
                headers: self.headers(false),
                body: json!({
                    "model": model,
                    "messages": messages
                        .iter()
                        .map(|message| json!({"role": message.role, "content": message.content}))
                        .collect::<Vec<_>>()
                }),
            },
            WireProtocol::BedrockConverse => PreparedRequest {
                url: format!(
                    "{}/model/{}/converse",
                    self.base_url.trim_end_matches('/'),
                    model
                ),
                headers: self.headers(false),
                body: json!({
                    "messages": messages
                        .iter()
                        .filter(|message| message.role != "system")
                        .map(|message| json!({
                            "role": if message.role == "assistant" { "assistant" } else { "user" },
                            "content": [{"text": message.content}]
                        }))
                        .collect::<Vec<_>>()
                }),
            },
        }
    }

    fn headers(&self, openai_auth: bool) -> Vec<(&'static str, String)> {
        let mut headers: Vec<(&'static str, String)> = Vec::new();
        match self.provider.protocol {
            WireProtocol::OpenAiChat => {
                if self.provider.id == "azure-openai" {
                    headers.push(("api-key", self.api_key.clone()));
                } else if openai_auth {
                    headers.push(("authorization", format!("Bearer {}", self.api_key)));
                }
                if self.provider.id == "openrouter" {
                    headers.push((
                        "http-referer",
                        "https://github.com/usemanusai/UC-2".to_string(),
                    ));
                    headers.push(("x-title", "UC - Undetected Checker".to_string()));
                }
            }
            WireProtocol::AnthropicMessages => {
                headers.push(("x-api-key", self.api_key.clone()));
                headers.push(("anthropic-version", "2023-06-01".to_string()));
            }
            WireProtocol::GeminiGenerateContent => {
                headers.push(("x-goog-api-key", self.api_key.clone()));
            }
            WireProtocol::CohereChat => {
                headers.push(("authorization", format!("Bearer {}", self.api_key)));
            }
            WireProtocol::BedrockConverse => {
                headers.push(("authorization", format!("Bearer {}", self.api_key)));
            }
        }
        headers.push(("content-type", "application/json".to_string()));
        headers
    }

    fn gemini_url(&self, model: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        let model = model.trim_start_matches("models/");
        format!("{base}/{model}:generateContent")
    }

    async fn send(
        &self,
        http: &reqwest::Client,
        prepared: PreparedRequest,
    ) -> Result<String, AiError> {
        let mut request = http.post(&prepared.url).timeout(DEFAULT_TIMEOUT);
        for (name, value) in &prepared.headers {
            request = request.header(*name, value);
        }
        let response = request
            .json(&prepared.body)
            .send()
            .await
            .map_err(AiError::Http)?;
        let status = response.status();
        let body = response.text().await.map_err(AiError::Http)?;
        if !status.is_success() {
            return Err(AiError::Status {
                provider: self.provider.id,
                status: status.as_u16(),
                body: truncate(&body, MAX_ERROR_BODY),
            });
        }
        let value: Value = serde_json::from_str(&body)?;
        extract_text(self.provider.protocol, &value).ok_or_else(|| {
            AiError::Shape(format!(
                "{} returned no text (body: {})",
                self.provider.id,
                truncate(&body, MAX_ERROR_BODY)
            ))
        })
    }
}

/// One prepared HTTP request.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRequest {
    /// Endpoint.
    pub url: String,
    /// Header pairs.
    pub headers: Vec<(&'static str, String)>,
    /// JSON body.
    pub body: Value,
}

/// A chat message in provider-neutral form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// `system`, `user`, or `assistant`.
    pub role: String,
    /// Message text.
    pub content: String,
}

impl ChatMessage {
    /// System message.
    pub fn system(content: impl Into<String>) -> Self {
        ChatMessage {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    /// User message.
    pub fn user(content: impl Into<String>) -> Self {
        ChatMessage {
            role: "user".to_string(),
            content: content.into(),
        }
    }
}

/// Failure modes of a BYOK call.
#[derive(Debug, thiserror::Error)]
pub enum AiError {
    /// The provider or model does not support the operation.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// HTTP transport failed.
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    /// Response JSON could not be parsed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// The provider returned a non-success status.
    #[error("{provider} returned HTTP {status}: {body}")]
    Status {
        /// Provider id.
        provider: &'static str,
        /// HTTP status.
        status: u16,
        /// Truncated body.
        body: String,
    },
    /// The provider response did not contain text.
    #[error("unexpected response: {0}")]
    Shape(String),
}

/// Extract the assistant text from a provider response.
pub fn extract_text(protocol: WireProtocol, value: &Value) -> Option<String> {
    let text = match protocol {
        WireProtocol::OpenAiChat => value
            .get("choices")?
            .get(0)?
            .get("message")?
            .get("content")
            .and_then(|content| match content {
                Value::String(text) => Some(text.clone()),
                Value::Array(parts) => Some(
                    parts
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join(""),
                ),
                _ => None,
            })?,
        WireProtocol::AnthropicMessages => value
            .get("content")?
            .as_array()?
            .iter()
            .find_map(|block| block.get("text").and_then(Value::as_str))?
            .to_string(),
        WireProtocol::GeminiGenerateContent => value
            .get("candidates")?
            .get(0)?
            .get("content")?
            .get("parts")?
            .as_array()?
            .iter()
            .find_map(|part| part.get("text").and_then(Value::as_str))?
            .to_string(),
        WireProtocol::CohereChat => value
            .get("message")?
            .get("content")?
            .as_array()?
            .iter()
            .find_map(|block| block.get("text").and_then(Value::as_str))?
            .to_string(),
        WireProtocol::BedrockConverse => value
            .get("output")?
            .get("message")?
            .get("content")?
            .as_array()?
            .iter()
            .find_map(|block| block.get("text").and_then(Value::as_str))?
            .to_string(),
    };
    Some(text.trim().to_string()).filter(|text| !text.is_empty())
}

pub(crate) fn looks_like_vision_model(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    if ["gpt-oss", "gpt-3.5"]
        .iter()
        .any(|needle| model.contains(needle))
    {
        return false;
    }
    [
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
    ]
    .iter()
    .any(|needle| model.contains(needle))
}

pub(crate) fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_string();
    }
    let truncated: String = value.chars().take(limit).collect();
    format!("{truncated}…")
}

/// Default prompt for reading a CAPTCHA image.
pub const CAPTCHA_PROMPT: &str = "Read the text shown in this CAPTCHA image. Return only the characters, without quotes or explanation.";

/// One-line summary of a configuration for logs and CLI output.
pub fn describe(config: &ByokConfig) -> String {
    format!(
        "{} model={} endpoint={}",
        config.provider.id, config.model, config.base_url
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_table_is_unique_and_complete() {
        let mut ids: Vec<&str> = PROVIDERS.iter().map(|provider| provider.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PROVIDERS.len());
        for provider in PROVIDERS.iter() {
            assert!(!provider.env_keys.is_empty(), "{}", provider.id);
            assert!(!provider.docs_url.is_empty(), "{}", provider.id);
            if !provider.requires_base_url {
                assert!(!provider.default_base_url.is_empty(), "{}", provider.id);
            }
        }
        assert_eq!(provider_by_id("claude").map(|p| p.id), Some("anthropic"));
        assert_eq!(provider_by_id("gemini beta").map(|p| p.id), None);
        assert_eq!(provider_by_id("gemini-beta").map(|p| p.id), Some("gemini"));
        assert_eq!(provider_by_id("google").map(|p| p.id), Some("gemini"));
        assert_eq!(provider_by_id("grok").map(|p| p.id), Some("xai"));
        assert_eq!(
            provider_by_id("openai-compatible").map(|p| p.id),
            Some("custom")
        );
    }

    #[test]
    fn vision_markers_exclude_text_only_families() {
        assert!(looks_like_vision_model("qwen/qwen3.8-27b"));
        assert!(looks_like_vision_model("gemini-4-carbon"));
        assert!(!looks_like_vision_model("openai/gpt-oss-20b"));
        assert!(!looks_like_vision_model("gpt-3.5-turbo"));
    }

    #[test]
    fn current_default_models_are_the_verified_catalogue() {
        assert_eq!(
            provider_by_id("openai").expect("openai").default_model,
            "gpt-6.1-terra"
        );
        assert_eq!(
            provider_by_id("anthropic")
                .expect("anthropic")
                .default_model,
            "claude-haiku-5-5"
        );
        assert_eq!(
            provider_by_id("gemini").expect("gemini").default_model,
            "gemini-3.5-flash-lite"
        );
        assert_eq!(
            provider_by_id("openrouter")
                .expect("openrouter")
                .default_model,
            "google/gemini-3.5-flash-lite"
        );
        assert_eq!(
            provider_by_id("xai").expect("xai").default_model,
            "grok-4.7"
        );
        assert_eq!(
            provider_by_id("cohere").expect("cohere").default_model,
            "command-a-vision-07-2025"
        );
        assert_eq!(
            provider_by_id("azure-openai").expect("azure").default_model,
            ""
        );
    }

    fn with_env<T>(vars: &[(&str, Option<&str>)], run: impl FnOnce() -> T) -> T {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut names: Vec<String> = vec![
            PROVIDER_ENV.to_string(),
            MODEL_ENV.to_string(),
            BASE_URL_ENV.to_string(),
            API_KEY_ENV.to_string(),
            "AWS_REGION".to_string(),
            "AWS_DEFAULT_REGION".to_string(),
            "CLOUDFLARE_ACCOUNT_ID".to_string(),
            "CF_ACCOUNT_ID".to_string(),
            "GOOGLE_CLOUD_PROJECT".to_string(),
            "GCLOUD_PROJECT".to_string(),
            "VERTEX_PROJECT".to_string(),
            "VERTEX_LOCATION".to_string(),
            "GOOGLE_CLOUD_LOCATION".to_string(),
            "AZURE_OPENAI_API_VERSION".to_string(),
            "OPENAI_API_VERSION".to_string(),
            "AZURE_OPENAI_ENDPOINT".to_string(),
            "AZURE_OPENAI_BASE_URL".to_string(),
            "AZURE_OPENAI_DEPLOYMENT".to_string(),
            "AZURE_OPENAI_MODEL_NAME".to_string(),
        ];
        for provider in PROVIDERS.iter() {
            names.extend(provider.env_keys.iter().map(|name| name.to_string()));
            names.push(provider.env_base_url.to_string());
            names.push(provider.env_model.to_string());
        }
        names.extend(vars.iter().map(|(name, _)| name.to_string()));
        names.sort();
        names.dedup();
        let previous: Vec<(String, Option<String>)> = names
            .iter()
            .map(|name| (name.clone(), std::env::var(name).ok()))
            .collect();
        for name in &names {
            std::env::remove_var(name);
        }
        for (name, value) in vars {
            if let Some(value) = value {
                std::env::set_var(name, value);
            }
        }
        let result = run();
        for (name, value) in previous {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        result
    }

    #[test]
    fn env_resolution_prefers_explicit_provider_and_uc_overrides() {
        with_env(
            &[
                ("UC_AI_PROVIDER", Some("anthropic")),
                ("ANTHROPIC_API_KEY", Some("sk-ant-test")),
                ("UC_AI_MODEL", Some("claude-opus-5-5")),
                ("OPENAI_API_KEY", Some("sk-openai-test")),
                ("GEMINI_API_KEY", None),
                ("GOOGLE_API_KEY", None),
            ],
            || {
                let config = ByokConfig::from_env().expect("config");
                assert_eq!(config.provider.id, "anthropic");
                assert_eq!(config.model, "claude-opus-5-5");
                assert_eq!(config.base_url, "https://api.anthropic.com/v1/messages");
                let chain = ByokConfig::chain_from_env();
                assert_eq!(chain.len(), 2);
                assert_eq!(chain[0].provider.id, "anthropic");
                assert_eq!(chain[1].provider.id, "openai");
            },
        );
    }

    #[test]
    fn custom_provider_requires_a_base_url_and_uses_uc_key() {
        with_env(
            &[
                ("UC_AI_PROVIDER", Some("custom")),
                ("UC_AI_API_KEY", Some("gateway-key")),
                ("UC_AI_BASE_URL", None),
            ],
            || assert!(ByokConfig::from_env().is_none()),
        );
        with_env(
            &[
                ("UC_AI_PROVIDER", Some("custom")),
                ("UC_AI_API_KEY", Some("gateway-key")),
                (
                    "UC_AI_BASE_URL",
                    Some("https://gateway.internal/v1/chat/completions"),
                ),
                ("UC_AI_MODEL", Some("vision-model")),
            ],
            || {
                let config = ByokConfig::from_env().expect("config");
                assert_eq!(config.provider.id, "custom");
                assert_eq!(
                    config.base_url,
                    "https://gateway.internal/v1/chat/completions"
                );
                assert_eq!(config.models_url(), "https://gateway.internal/v1/models");
            },
        );
    }

    #[test]
    fn azure_and_cloudflare_build_their_endpoints() {
        with_env(
            &[
                ("AZURE_OPENAI_API_KEY", Some("azure-key")),
                (
                    "AZURE_OPENAI_ENDPOINT",
                    Some("https://resource.openai.azure.com"),
                ),
                ("AZURE_OPENAI_DEPLOYMENT", Some("captcha-vision")),
                ("AZURE_OPENAI_API_VERSION", Some("2025-01-01")),
            ],
            || {
                let provider = provider_by_id("azure-openai").expect("azure");
                let config = ByokConfig::from_env_provider(provider).expect("config");
                assert_eq!(
                    config.base_url,
                    "https://resource.openai.azure.com/openai/deployments/captcha-vision/chat/completions?api-version=2025-01-01"
                );
                let headers = config.headers(true);
                assert!(headers
                    .iter()
                    .any(|(name, value)| *name == "api-key" && value == "azure-key"));
            },
        );
        with_env(
            &[
                ("CLOUDFLARE_API_TOKEN", Some("cf-token")),
                ("CLOUDFLARE_ACCOUNT_ID", Some("acct-123")),
            ],
            || {
                let provider = provider_by_id("cloudflare").expect("cloudflare");
                let config = ByokConfig::from_env_provider(provider).expect("config");
                assert!(config.base_url.contains("accounts/acct-123/ai/v1"));
            },
        );
    }

    #[test]
    fn vision_requests_have_the_provider_shape() {
        let config = ByokConfig {
            provider: provider_by_id("anthropic").expect("anthropic"),
            api_key: "k".to_string(),
            base_url: "https://api.anthropic.com/v1/messages".to_string(),
            model: "claude-haiku-5-5".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let request = config.build_vision_request("claude-haiku-5-5", "read", "QUJD", 64);
        assert_eq!(request.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(request.body["messages"][0]["content"][0]["type"], "image");
        assert_eq!(
            request.body["messages"][0]["content"][0]["source"]["data"],
            "QUJD"
        );
        assert!(request
            .headers
            .iter()
            .any(|(name, value)| *name == "x-api-key" && value == "k"));
        assert!(request
            .headers
            .iter()
            .any(|(name, _)| *name == "anthropic-version"));

        let gemini = ByokConfig {
            provider: provider_by_id("gemini").expect("gemini"),
            api_key: "g".to_string(),
            base_url: "https://generativelanguage.googleapis.com/v1beta/models".to_string(),
            model: "gemini-helium".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let request = gemini.build_vision_request("gemini-helium", "read", "QUJD", 64);
        assert_eq!(
            request.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-helium:generateContent"
        );
        assert_eq!(
            request.body["contents"][0]["parts"][1]["inline_data"]["data"],
            "QUJD"
        );

        let openai = ByokConfig {
            provider: provider_by_id("openai").expect("openai"),
            api_key: "o".to_string(),
            base_url: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "gpt-6.1-terra".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let request = openai.build_vision_request("gpt-6.1-terra", "read", "QUJD", 64);
        assert_eq!(
            request.body["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,QUJD"
        );

        let cohere = ByokConfig {
            provider: provider_by_id("cohere").expect("cohere"),
            api_key: "c".to_string(),
            base_url: "https://api.cohere.com".to_string(),
            model: "command-a-vision-07-2025".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let request = cohere.build_vision_request("command-a-vision-07-2025", "read", "QUJD", 64);
        assert_eq!(request.url, "https://api.cohere.com/v2/chat");

        let bedrock = ByokConfig {
            provider: provider_by_id("bedrock").expect("bedrock"),
            api_key: "b".to_string(),
            base_url: "https://bedrock-runtime.eu-central-1.amazonaws.com".to_string(),
            model: "anthropic.claude-haiku-5-5".to_string(),
            api_version: None,
            account_id: None,
            region: Some("eu-central-1".to_string()),
        };
        let request =
            bedrock.build_vision_request("anthropic.claude-haiku-5-5", "read", "QUJD", 64);
        assert_eq!(
            request.url,
            "https://bedrock-runtime.eu-central-1.amazonaws.com/model/anthropic.claude-haiku-5-5/converse"
        );
        assert_eq!(
            request.body["messages"][0]["content"][0]["image"]["source"]["bytes"],
            "QUJD"
        );
    }

    #[test]
    fn text_requests_and_extraction_cover_every_protocol() {
        let messages = vec![ChatMessage::system("sys"), ChatMessage::user("hi")];
        for provider in PROVIDERS.iter() {
            let config = ByokConfig {
                provider,
                api_key: "k".to_string(),
                base_url: if provider.default_base_url.is_empty() {
                    "https://example.com/v1/chat/completions".to_string()
                } else {
                    provider.default_base_url.to_string()
                },
                model: provider.default_model.to_string(),
                api_version: None,
                account_id: None,
                region: None,
            };
            let request = config.build_chat_request(&config.model, &messages, true);
            assert!(!request.url.is_empty(), "{}", provider.id);
        }
        assert_eq!(
            extract_text(
                WireProtocol::OpenAiChat,
                &json!({"choices": [{"message": {"content": "abc"}}]})
            )
            .as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_text(
                WireProtocol::AnthropicMessages,
                &json!({"content": [{"type": "text", "text": "abc"}]})
            )
            .as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_text(
                WireProtocol::GeminiGenerateContent,
                &json!({"candidates": [{"content": {"parts": [{"text": "abc"}]}}]})
            )
            .as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_text(
                WireProtocol::CohereChat,
                &json!({"message": {"content": [{"text": "abc"}]}})
            )
            .as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_text(
                WireProtocol::BedrockConverse,
                &json!({"output": {"message": {"content": [{"text": "abc"}]}}})
            )
            .as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn debug_output_redacts_the_key() {
        let config = ByokConfig {
            provider: provider_by_id("openai").expect("openai"),
            api_key: "super-secret".to_string(),
            base_url: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "gpt-6.1-terra".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("super-secret"));
        assert!(rendered.contains("<set>"));
        assert!(!describe(&config).contains("super-secret"));
    }

    #[test]
    fn models_urls_are_protocol_specific() {
        let cases = [
            ("openai", "https://api.openai.com/v1/models"),
            ("anthropic", "https://api.anthropic.com/v1/models"),
            ("cohere", "https://api.cohere.com/v1/models"),
        ];
        for (id, expected) in cases {
            let provider = provider_by_id(id).expect("provider");
            let config = ByokConfig {
                provider,
                api_key: "k".to_string(),
                base_url: provider.default_base_url.to_string(),
                model: provider.default_model.to_string(),
                api_version: None,
                account_id: None,
                region: None,
            };
            assert_eq!(config.models_url(), expected, "{id}");
        }
        let gemini = provider_by_id("gemini").expect("gemini");
        let config = ByokConfig {
            provider: gemini,
            api_key: "key".to_string(),
            base_url: gemini.default_base_url.to_string(),
            model: gemini.default_model.to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        assert!(config.models_url().contains("?key=key"));
    }

    #[test]
    fn local_providers_need_no_key() {
        with_env(
            &[("OLLAMA_API_KEY", None), ("UC_OLLAMA_API_KEY", None)],
            || {
                let provider = provider_by_id("ollama").expect("ollama");
                let config = ByokConfig::from_env_provider(provider).expect("config");
                assert!(config.api_key.is_empty());
                assert_eq!(
                    config.base_url,
                    "http://127.0.0.1:11434/v1/chat/completions"
                );
            },
        );
    }
}
