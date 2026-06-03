use super::anthropic::AnthropicConfig;
use super::gemini::GeminiConfig;
use super::openai_compat::OpenAiCompatConfig;
use super::opencode::OpencodeConfig;
use super::{
    AnthropicBackend, GeminiBackend, MockBackend, OpenAiCompatibleBackend, OpencodeBackend,
    SamplingBackend,
};

pub struct ProviderDefaults {
    pub base_url: &'static str,
    pub model: &'static str,
    pub needs_key: bool,
}

pub const PROVIDER_PRESETS: &[(&str, ProviderDefaults)] = &[
    (
        "openai",
        ProviderDefaults {
            base_url: "https://api.openai.com/v1",
            model: "gpt-4o",
            needs_key: true,
        },
    ),
    (
        "anthropic",
        ProviderDefaults {
            base_url: "https://api.anthropic.com",
            model: "claude-sonnet-4-20250514",
            needs_key: true,
        },
    ),
    (
        "gemini",
        ProviderDefaults {
            base_url: "https://generativelanguage.googleapis.com",
            model: "gemini-2.5-flash",
            needs_key: true,
        },
    ),
    (
        "deepseek",
        ProviderDefaults {
            base_url: "https://api.deepseek.com/v1",
            model: "deepseek-chat",
            needs_key: true,
        },
    ),
    (
        "groq",
        ProviderDefaults {
            base_url: "https://api.groq.com/openai/v1",
            model: "mixtral-8x7b-32768",
            needs_key: true,
        },
    ),
    (
        "lm-studio",
        ProviderDefaults {
            base_url: "http://localhost:1234/v1",
            model: "local-model",
            needs_key: true,
        },
    ),
    (
        "ollama",
        ProviderDefaults {
            base_url: "http://localhost:11434/v1",
            model: "llama3.2",
            needs_key: false,
        },
    ),
    (
        "openrouter",
        ProviderDefaults {
            base_url: "https://openrouter.ai/api/v1",
            model: "auto",
            needs_key: true,
        },
    ),
    (
        "z-ai",
        ProviderDefaults {
            base_url: "https://api.z.ai/v1",
            model: "default",
            needs_key: true,
        },
    ),
    (
        "302-ai",
        ProviderDefaults {
            base_url: "https://api.302.ai/v1",
            model: "default",
            needs_key: true,
        },
    ),
    (
        "opencode-proxy",
        ProviderDefaults {
            base_url: "http://localhost:18080/v1",
            model: "default",
            needs_key: true,
        },
    ),
    (
        "opencode-zen",
        ProviderDefaults {
            base_url: "https://opencode.ai/zen/v1",
            model: "big-pickle",
            needs_key: true,
        },
    ),
];

pub fn provider_env_var_names(provider: &str) -> Vec<String> {
    let upper = provider.to_uppercase();
    let underscore = upper.replace('-', "_");
    let mut names = vec![format!("{underscore}_API_KEY")];
    if underscore != upper {
        names.push(format!("{}_API_KEY", &upper));
    }
    names
}

pub fn resolve_api_key(provider: &str, cli_key: Option<String>) -> Option<String> {
    let result = cli_key
        .filter(|k| !k.is_empty())
        .or_else(|| {
            let var_names = provider_env_var_names(provider);
            for name in &var_names {
                if let Ok(val) = std::env::var(name) {
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
            }
            None
        });
    if result.is_some() {
        return result;
    }
    match provider {
        "lm-studio" => std::env::var("LM_API_TOKEN").ok().filter(|k| !k.is_empty()),
        _ => None,
    }
}

pub fn create_backend(
    provider: &str,
    api_key: Option<String>,
    model: Option<&str>,
    base_url: Option<&str>,
    temperature: f64,
) -> anyhow::Result<(Box<dyn SamplingBackend>, String)> {
    if provider == "mock" {
        return Ok((Box::new(MockBackend), "mock-backend".into()));
    }

    if provider == "opencode" {
        let password = resolve_api_key("opencode", api_key).ok_or_else(|| {
            anyhow::anyhow!("API key required for 'opencode'. Provide --llm-api-key, set OPENCODE_API_KEY, or set KXAI_LLM_API_KEY")
        })?;
        let model = model.unwrap_or("default").to_string();
        return Ok((
            Box::new(OpencodeBackend::new(OpencodeConfig {
                base_url: base_url.unwrap_or("http://localhost:4096").to_string(),
                password,
                model: model.clone(),
                max_tokens: 4000,
                temperature,
            })),
            model,
        ));
    }

    if provider == "anthropic" {
        let key = resolve_api_key("anthropic", api_key).ok_or_else(|| {
            anyhow::anyhow!("API key required for 'anthropic'. Provide --llm-api-key, set ANTHROPIC_API_KEY, or set KXAI_LLM_API_KEY")
        })?;
        let model = model.unwrap_or("claude-sonnet-4-20250514").to_string();
        return Ok((
            Box::new(AnthropicBackend::new(AnthropicConfig {
                api_key: key,
                model: model.clone(),
                max_tokens: 4000,
                temperature,
            })?),
            model,
        ));
    }

    if provider == "gemini" {
        let key = resolve_api_key("gemini", api_key).ok_or_else(|| {
            anyhow::anyhow!("API key required for 'gemini'. Provide --llm-api-key, set GEMINI_API_KEY, or set KXAI_LLM_API_KEY")
        })?;
        let model = model.unwrap_or("gemini-2.5-flash").to_string();
        return Ok((
            Box::new(GeminiBackend::new(GeminiConfig {
                api_key: key,
                model: model.clone(),
                max_tokens: 4000,
                temperature,
            })?),
            model,
        ));
    }

    let preset = PROVIDER_PRESETS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, defaults)| defaults);

    let preset_base_url = preset
        .map(|p| p.base_url)
        .unwrap_or("https://api.openai.com/v1");
    let preset_model = preset.map(|p| p.model).unwrap_or("gpt-4o");

    let resolved_model = model.unwrap_or(preset_model).to_string();
    let resolved_base_url = base_url.unwrap_or(preset_base_url).to_string();
    let needs_key = preset.map(|p| p.needs_key).unwrap_or(true);
    let resolved_key = if needs_key {
        resolve_api_key(provider, api_key).ok_or_else(|| {
            let var_name = format!("{}_API_KEY", provider.to_uppercase().replace('-', "_"));
            anyhow::anyhow!("API key required for '{provider}'. Provide --llm-api-key, set {var_name}, or set KXAI_LLM_API_KEY")
        })?
    } else {
        resolve_api_key(provider, api_key).unwrap_or_default()
    };

    Ok((
        Box::new(OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: resolved_base_url,
            api_key: resolved_key,
            model: resolved_model.clone(),
            provider_name: provider.to_string(),
            temperature,
        })?),
        resolved_model,
    ))
}
