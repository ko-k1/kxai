//! Provider configuration and backend construction.

mod catalog;
mod credential_store;
mod credentials;
mod factory;
mod presets;

pub use catalog::{
    MAX_MODELS_PER_PROVIDER, MODEL_LIST_TIMEOUT, ModelListError, ModelListRequest,
    list_context_windows, list_models,
};
pub use credential_store::{
    CREDENTIALS_FILE, CREDENTIALS_VERSION, CredentialStore, CredentialStoreError, StoredProvider,
};
pub use credentials::{provider_env_var_names, resolve_api_key, resolve_api_key_reference};
pub use factory::{create_backend, create_backend_with_retries};
pub use presets::{
    PROVIDER_PRESETS, ProviderDefaults, provider_default_base_url, provider_default_model,
    provider_defaults, provider_needs_api_key, provider_runs_locally,
};

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::model::anthropic::{AnthropicBackend, AnthropicConfig};
    use crate::model::gemini::{GeminiBackend, GeminiConfig};
    use crate::model::openai_compat::{OpenAiCompatConfig, OpenAiCompatibleBackend};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn provider_env_var_names_include_compact_alias() {
        let names = provider_env_var_names("opencode-zen");

        assert!(names.iter().any(|name| name == "OPENCODE_ZEN_API_KEY"));
        assert!(names.iter().any(|name| name == "OPENCODEZEN_API_KEY"));
    }

    #[test]
    fn resolve_api_key_resolves_env_reference() {
        let _guard = ENV_LOCK.lock().unwrap();
        let var_name = "KOTELI_TEST_RESOLVE_API_KEY_REFERENCE";
        let previous = std::env::var(var_name).ok();
        unsafe {
            std::env::set_var(var_name, "resolved-test-key");
        }

        let key = resolve_api_key("openai", Some(format!("$env:{var_name}")));

        unsafe {
            if let Some(previous) = previous {
                std::env::set_var(var_name, previous);
            } else {
                std::env::remove_var(var_name);
            }
        }
        assert_eq!(key.as_deref(), Some("resolved-test-key"));
    }

    #[test]
    fn missing_key_fails_for_remote_providers() {
        for (provider, model) in [
            ("openai", Some("gpt-test")),
            ("anthropic", Some("claude-test")),
            ("gemini", Some("gemini-test")),
            ("deepseek", None),
            ("groq", Some("groq-test")),
            ("openrouter", None),
            ("z-ai", Some("glm-test")),
            ("302-ai", Some("test")),
            ("opencode-proxy", Some("test")),
            ("opencode-zen", None),
        ] {
            without_provider_env(provider, || {
                let error = create_backend(provider, None, model, None, Some(0.7))
                    .err()
                    .unwrap_or_else(|| panic!("{provider} should require an API key"));
                assert!(
                    error.to_string().contains("API key required"),
                    "{provider}: {error}"
                );
            });
        }
    }

    #[test]
    fn ollama_accepts_empty_key() {
        without_provider_env("ollama", || {
            create_backend("ollama", None, Some("llama-test"), None, None)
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
        assert_eq!(provider_default_base_url("opencode"), None);

        let openai = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: "http://example-openai/v1".into(),
            api_key: "key".into(),
            model: "model".into(),
            provider_name: "openai".into(),
            temperature: Some(0.7),
        })
        .unwrap();
        assert_eq!(openai.base_url(), "http://example-openai/v1");

        let anthropic = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://example-anthropic".into(),
            api_key: "key".into(),
            model: "claude-sonnet-4-20250514".into(),
            max_tokens: 1024,
            temperature: Some(0.7),
        })
        .unwrap();
        assert_eq!(anthropic.base_url(), "http://example-anthropic");

        let gemini = GeminiBackend::new(GeminiConfig {
            base_url: "http://example-gemini".into(),
            api_key: "key".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 1024,
            temperature: Some(0.7),
        })
        .unwrap();
        assert_eq!(gemini.base_url(), "http://example-gemini");
    }

    #[test]
    fn explicit_models_custom_urls_and_zen_protocol_are_enforced() {
        assert!(
            create_backend("openai", Some("key".into()), None, None, None)
                .err()
                .unwrap()
                .to_string()
                .contains("explicit model")
        );
        assert!(
            create_backend("custom", Some("key".into()), Some("model"), None, None)
                .err()
                .unwrap()
                .to_string()
                .contains("explicit base URL")
        );
        assert!(
            create_backend(
                "opencode-zen",
                Some("key".into()),
                Some("gpt-5"),
                None,
                None,
            )
            .err()
            .unwrap()
            .to_string()
            .contains("only model 'big-pickle'")
        );
        assert!(
            create_backend("opencode", Some("key".into()), None, None, None)
                .err()
                .unwrap()
                .to_string()
                .contains("use 'opencode-zen'")
        );
        assert_eq!(
            provider_default_base_url("z-ai"),
            Some("https://api.z.ai/api/paas/v4/")
        );
        assert!(!provider_needs_api_key("lm-studio"));
    }

    /// I-083 R6: `login kilo --base-url …` with no key succeeded, then every
    /// model was refused "API key required for 'kilo'", though the gateway
    /// serves its free models with no key. A provider koteli has no preset
    /// for always comes with its base URL, and its key is optional.
    #[test]
    fn a_provider_with_no_preset_and_a_base_url_needs_no_key() {
        without_provider_env("kilo", || {
            let built = create_backend(
                "kilo",
                None,
                Some("nvidia/nemotron-3.5-super-vl:free"),
                Some("https://api.kilo.ai/api/gateway"),
                None,
            );
            assert!(built.is_ok(), "{:?}", built.err().map(|e| e.to_string()));
            assert!(!provider_needs_api_key("kilo"));
        });
        assert!(
            provider_needs_api_key("openai"),
            "a preset that needs a key still does"
        );
    }

    fn without_provider_env(provider: &str, operation: impl FnOnce()) {
        let _guard = ENV_LOCK.lock().unwrap();
        let mut names = provider_env_var_names(provider);
        names.push("KOTELI_LLM_API_KEY".into());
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

        operation();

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
