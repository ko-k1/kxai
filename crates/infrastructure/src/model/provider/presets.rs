//! Stable provider endpoint and model defaults.

/// Stable defaults for one named provider.
pub struct ProviderDefaults {
    pub base_url: &'static str,
    pub model: Option<&'static str>,
    pub needs_key: bool,
}

/// Built-in provider endpoint and model defaults.
pub const PROVIDER_PRESETS: &[(&str, ProviderDefaults)] = &[
    (
        "openai",
        ProviderDefaults {
            base_url: "https://api.openai.com/v1",
            model: None,
            needs_key: true,
        },
    ),
    (
        "anthropic",
        ProviderDefaults {
            base_url: "https://api.anthropic.com",
            model: None,
            needs_key: true,
        },
    ),
    (
        "gemini",
        ProviderDefaults {
            base_url: "https://generativelanguage.googleapis.com",
            model: None,
            needs_key: true,
        },
    ),
    (
        "deepseek",
        ProviderDefaults {
            base_url: "https://api.deepseek.com/v1",
            model: Some("deepseek-chat"),
            needs_key: true,
        },
    ),
    (
        "groq",
        ProviderDefaults {
            base_url: "https://api.groq.com/openai/v1",
            model: None,
            needs_key: true,
        },
    ),
    (
        "lm-studio",
        ProviderDefaults {
            base_url: "http://localhost:1234/v1",
            model: None,
            needs_key: false,
        },
    ),
    (
        "ollama",
        ProviderDefaults {
            base_url: "http://localhost:11434/v1",
            model: None,
            needs_key: false,
        },
    ),
    (
        "openrouter",
        ProviderDefaults {
            base_url: "https://openrouter.ai/api/v1",
            model: Some("auto"),
            needs_key: true,
        },
    ),
    (
        "z-ai",
        ProviderDefaults {
            base_url: "https://api.z.ai/api/paas/v4/",
            model: None,
            needs_key: true,
        },
    ),
    (
        "302-ai",
        ProviderDefaults {
            base_url: "https://api.302.ai/v1",
            model: None,
            needs_key: true,
        },
    ),
    (
        "opencode-proxy",
        ProviderDefaults {
            base_url: "http://localhost:18080/v1",
            model: None,
            needs_key: true,
        },
    ),
    (
        "opencode-zen",
        ProviderDefaults {
            base_url: "https://opencode.ai/zen/v1",
            model: Some("big-pickle"),
            needs_key: true,
        },
    ),
];

pub fn provider_defaults(provider: &str) -> Option<&'static ProviderDefaults> {
    PROVIDER_PRESETS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, defaults)| defaults)
}

pub fn provider_default_base_url(provider: &str) -> Option<&'static str> {
    provider_defaults(provider).map(|defaults| defaults.base_url)
}

pub fn provider_default_model(provider: &str) -> Option<&'static str> {
    provider_defaults(provider).and_then(|defaults| defaults.model)
}

/// Whether `provider` runs models on the user's own machine or network,
/// where a call is slower and costs nothing per token.
///
/// WHY (I-083 F31): a delegated task on such a provider gets a longer time
/// limit and token budget.
pub fn provider_runs_locally(provider: &str) -> bool {
    matches!(provider, "lm-studio" | "ollama")
}

/// Whether `provider` cannot be called without an API key.
///
/// WHY false for a provider with no preset: it is reached at the base URL
/// it was given, as a login stores it, and such a gateway may serve with no
/// key (Kilo's free models); one that needs a key answers 401 (I-083 R6).
/// Anthropic and Gemini have their own backends, not presets, and always
/// need one.
pub fn provider_needs_api_key(provider: &str) -> bool {
    match provider {
        "mock" => false,
        "anthropic" | "gemini" => true,
        _ => provider_defaults(provider).is_some_and(|defaults| defaults.needs_key),
    }
}
