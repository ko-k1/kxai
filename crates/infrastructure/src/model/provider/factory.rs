//! Provider backend construction behind the core sampling port.

use super::credentials::{provider_env_var_names, resolve_api_key};
use super::presets::PROVIDER_PRESETS;
use crate::model::anthropic::{AnthropicBackend, AnthropicConfig};
use crate::model::gemini::{GeminiBackend, GeminiConfig};
use crate::model::http::RetryPolicy;
use crate::model::openai_compat::{OpenAiCompatConfig, OpenAiCompatibleBackend};
use crate::model::{OfflineBackend, SamplingBackend};

/// [`create_backend_with_retries`] under the default [`RetryPolicy`].
pub fn create_backend(
    provider: &str,
    api_key: Option<String>,
    model: Option<&str>,
    base_url: Option<&str>,
    temperature: Option<f64>,
) -> anyhow::Result<(Box<dyn SamplingBackend>, String)> {
    create_backend_with_retries(
        provider,
        api_key,
        model,
        base_url,
        temperature,
        RetryPolicy::default(),
    )
}

/// The backend for `provider`, and the model it calls, retrying its calls
/// under `retries`.
pub fn create_backend_with_retries(
    provider: &str,
    api_key: Option<String>,
    model: Option<&str>,
    base_url: Option<&str>,
    temperature: Option<f64>,
    retries: RetryPolicy,
) -> anyhow::Result<(Box<dyn SamplingBackend>, String)> {
    if provider == "mock" {
        return Ok((Box::new(OfflineBackend), "mock-backend".into()));
    }

    if provider == "opencode" {
        anyhow::bail!(
            "provider 'opencode' is disabled: its server API is an agent endpoint, not a sampling backend; use 'opencode-zen' with model 'big-pickle'"
        );
    }

    if provider == "anthropic" {
        let key = resolve_api_key("anthropic", api_key).ok_or_else(|| {
            anyhow::anyhow!(
                "API key required for 'anthropic'. Provide --llm-api-key, set ANTHROPIC_API_KEY, or set KOTELI_LLM_API_KEY"
            )
        })?;
        let model = required_model(provider, model, None)?.to_string();
        let resolved_base_url = base_url.unwrap_or("https://api.anthropic.com").to_string();
        return Ok((
            Box::new(
                AnthropicBackend::new(AnthropicConfig {
                    base_url: resolved_base_url,
                    api_key: key,
                    model: model.clone(),
                    max_tokens: 4000,
                    temperature,
                })?
                .with_retries(retries),
            ),
            model,
        ));
    }

    if provider == "gemini" {
        let key = resolve_api_key("gemini", api_key).ok_or_else(|| {
            anyhow::anyhow!(
                "API key required for 'gemini'. Provide --llm-api-key, set GEMINI_API_KEY, or set KOTELI_LLM_API_KEY"
            )
        })?;
        let model = required_model(provider, model, None)?.to_string();
        let resolved_base_url = base_url
            .unwrap_or("https://generativelanguage.googleapis.com")
            .to_string();
        return Ok((
            Box::new(
                GeminiBackend::new(GeminiConfig {
                    base_url: resolved_base_url,
                    api_key: key,
                    model: model.clone(),
                    max_tokens: 4000,
                    temperature,
                })?
                .with_retries(retries),
            ),
            model,
        ));
    }

    let preset = PROVIDER_PRESETS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, defaults)| defaults);

    if preset.is_none() && base_url.is_none() {
        anyhow::bail!("unknown provider '{provider}' requires an explicit base URL and model");
    }
    let resolved_model =
        required_model(provider, model, preset.and_then(|preset| preset.model))?.to_string();
    if provider == "opencode-zen" && resolved_model != "big-pickle" {
        anyhow::bail!(
            "opencode-zen currently supports only model 'big-pickle'; other Zen models require different provider protocols"
        );
    }
    let resolved_base_url = base_url
        .or_else(|| preset.map(|preset| preset.base_url))
        .ok_or_else(|| anyhow::anyhow!("provider '{provider}' requires an explicit base URL"))?
        .to_string();
    // WHY no key for a provider with no preset: it always names its base
    // URL (refused above otherwise), as a login does, and such a gateway may
    // serve with no key; one that needs a key answers 401 (I-083 R6).
    let needs_key = preset.is_some_and(|preset| preset.needs_key);
    let resolved_key = if needs_key {
        resolve_api_key(provider, api_key).ok_or_else(|| {
            let var_names = provider_env_var_names(provider).join(", ");
            anyhow::anyhow!(
                "API key required for '{provider}'. Provide --llm-api-key, set one of [{var_names}], or set KOTELI_LLM_API_KEY"
            )
        })?
    } else {
        resolve_api_key(provider, api_key).unwrap_or_default()
    };

    Ok((
        Box::new(
            OpenAiCompatibleBackend::new(OpenAiCompatConfig {
                base_url: resolved_base_url,
                api_key: resolved_key,
                model: resolved_model.clone(),
                provider_name: provider.to_string(),
                temperature,
            })?
            .with_retries(retries),
        ),
        resolved_model,
    ))
}

fn required_model<'a>(
    provider: &str,
    configured: Option<&'a str>,
    stable_alias: Option<&'a str>,
) -> anyhow::Result<&'a str> {
    configured
        .filter(|model| !model.trim().is_empty())
        .or(stable_alias)
        .ok_or_else(|| anyhow::anyhow!("provider '{provider}' requires an explicit model"))
}
