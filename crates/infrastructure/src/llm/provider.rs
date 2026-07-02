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

pub fn provider_defaults(provider: &str) -> Option<&'static ProviderDefaults> {
    PROVIDER_PRESETS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, defaults)| defaults)
}

pub fn provider_default_base_url(provider: &str) -> Option<&'static str> {
    if provider == "opencode" {
        return Some("http://localhost:4096");
    }
    provider_defaults(provider).map(|defaults| defaults.base_url)
}

pub fn provider_default_model(provider: &str) -> Option<&'static str> {
    if provider == "opencode" {
        return Some("default");
    }
    provider_defaults(provider).map(|defaults| defaults.model)
}

pub fn provider_needs_api_key(provider: &str) -> bool {
    if provider == "mock" {
        return false;
    }
    if provider == "opencode" {
        return true;
    }
    provider_defaults(provider)
        .map(|defaults| defaults.needs_key)
        .unwrap_or(true)
}

pub fn provider_env_var_names(provider: &str) -> Vec<String> {
    let upper = provider.to_uppercase();
    let underscore = upper.replace('-', "_");
    let compact = underscore.replace('_', "");
    let mut names = Vec::new();
    push_unique(&mut names, format!("{underscore}_API_KEY"));
    if underscore != upper {
        push_unique(&mut names, format!("{upper}_API_KEY"));
    }
    if compact != underscore {
        push_unique(&mut names, format!("{compact}_API_KEY"));
    }
    names
}

fn push_unique(names: &mut Vec<String>, name: String) {
    if !names.iter().any(|existing| existing == &name) {
        names.push(name);
    }
}

pub fn resolve_api_key_reference(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }

    if let Some(var_name) = key.strip_prefix("$env:") {
        let var_name = var_name.trim();
        if var_name.is_empty() {
            return None;
        }
        return std::env::var(var_name)
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                tracing::warn!(
                    "API key references environment variable '{var_name}', but it is not set"
                );
                None
            });
    }

    Some(key.to_string())
}

pub fn resolve_api_key(provider: &str, cli_key: Option<String>) -> Option<String> {
    let result = cli_key
        .and_then(|key| resolve_api_key_reference(&key))
        .or_else(|| {
            let var_names = provider_env_var_names(provider);
            for name in &var_names {
                if let Ok(val) = std::env::var(name)
                    && !val.is_empty()
                {
                    return Some(val);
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
        let resolved_base_url = base_url.unwrap_or("https://api.anthropic.com").to_string();
        return Ok((
            Box::new(AnthropicBackend::new(AnthropicConfig {
                base_url: resolved_base_url,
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
        let resolved_base_url = base_url
            .unwrap_or("https://generativelanguage.googleapis.com")
            .to_string();
        return Ok((
            Box::new(GeminiBackend::new(GeminiConfig {
                base_url: resolved_base_url,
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
            let var_names = provider_env_var_names(provider).join(", ");
            anyhow::anyhow!("API key required for '{provider}'. Provide --llm-api-key, set one of [{var_names}], or set KXAI_LLM_API_KEY")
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn provider_env_var_names_include_compact_alias() {
        let names = provider_env_var_names("opencode-zen");

        assert!(names.iter().any(|name| name == "OPENCODE_ZEN_API_KEY"));
        assert!(names.iter().any(|name| name == "OPENCODEZEN_API_KEY"));
    }

    #[test]
    fn resolve_api_key_resolves_env_reference() {
        let var_name = "KXAI_TEST_RESOLVE_API_KEY_REFERENCE";
        unsafe {
            std::env::set_var(var_name, "resolved-test-key");
        }

        let key = resolve_api_key("openai", Some(format!("$env:{var_name}")));

        unsafe {
            std::env::remove_var(var_name);
        }
        assert_eq!(key.as_deref(), Some("resolved-test-key"));
    }

    #[test]
    fn missing_key_fails_for_remote_providers() {
        for provider in [
            "openai",
            "anthropic",
            "gemini",
            "deepseek",
            "groq",
            "openrouter",
            "z-ai",
            "302-ai",
            "opencode",
            "opencode-proxy",
            "opencode-zen",
        ] {
            without_provider_env(provider, || {
                let err = match create_backend(provider, None, None, None, 0.7) {
                    Ok(_) => panic!("{provider} should require an API key"),
                    Err(err) => err,
                };
                assert!(
                    err.to_string().contains("API key required"),
                    "{provider}: {err}"
                );
            });
        }
    }

    #[test]
    fn ollama_accepts_empty_key() {
        without_provider_env("ollama", || {
            create_backend("ollama", None, None, None, 0.7)
                .expect("ollama should not require an API key");
        });
    }

    #[test]
    fn base_url_defaults_and_backend_configs_are_preserved() {
        assert_eq!(
            provider_default_base_url("anthropic"),
            Some("https://api.anthropic.com")
        );
        assert_eq!(
            provider_default_base_url("gemini"),
            Some("https://generativelanguage.googleapis.com")
        );
        assert_eq!(
            provider_default_base_url("opencode"),
            Some("http://localhost:4096")
        );

        let openai = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: "http://mock-openai/v1".into(),
            api_key: "key".into(),
            model: "model".into(),
            provider_name: "openai".into(),
            temperature: 0.7,
        })
        .unwrap();
        assert_eq!(openai.base_url(), "http://mock-openai/v1");

        let anthropic = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://mock-anthropic".into(),
            api_key: "key".into(),
            model: "claude-sonnet-4-20250514".into(),
            max_tokens: 1024,
            temperature: 0.7,
        })
        .unwrap();
        assert_eq!(anthropic.base_url(), "http://mock-anthropic");

        let gemini = GeminiBackend::new(GeminiConfig {
            base_url: "http://mock-gemini".into(),
            api_key: "key".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 1024,
            temperature: 0.7,
        })
        .unwrap();
        assert_eq!(gemini.base_url(), "http://mock-gemini");

        let opencode = OpencodeBackend::new(OpencodeConfig {
            base_url: "http://mock-opencode/".into(),
            password: "key".into(),
            model: "default".into(),
            max_tokens: 1024,
            temperature: 0.7,
        });
        assert_eq!(opencode.base_url(), "http://mock-opencode");
    }

    fn without_provider_env(provider: &str, f: impl FnOnce()) {
        let _guard = ENV_LOCK.lock().unwrap();
        let mut names = provider_env_var_names(provider);
        names.push("KXAI_LLM_API_KEY".into());
        if provider == "lm-studio" {
            names.push("LM_API_TOKEN".into());
        }
        names.sort();
        names.dedup();

        let saved: Vec<_> = names
            .iter()
            .map(|name| (name.clone(), std::env::var(name).ok()))
            .collect();

        unsafe {
            for name in &names {
                std::env::remove_var(name);
            }
        }

        f();

        unsafe {
            for (name, value) in saved {
                if let Some(value) = value {
                    std::env::set_var(name, value);
                } else {
                    std::env::remove_var(name);
                }
            }
        }
    }
}
