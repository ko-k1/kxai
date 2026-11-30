//! `model.list`: the models each usable provider serves (I-082 S7).
//!
//! A provider is usable when it is the offline `mock`, the daemon's own
//! provider, one the user logged in to (`koteli-cli login`), or a preset
//! whose key is in the daemon's environment. Endpoints and keys stay in the
//! daemon: an entry names a provider and its model ids only.

use serde::{Deserialize, Serialize};

/// `model.list` parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelListParams {
    /// Only this provider; every usable provider when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Ask the providers again instead of answering from the daemon's cache.
    #[serde(default)]
    pub refresh: bool,
}

/// Why a provider is usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSource {
    /// The offline provider, always present.
    Builtin,
    /// The daemon's own provider (`--llm-provider` or `koteli.toml`).
    Daemon,
    /// Stored by `koteli-cli login`.
    Login,
    /// A preset whose key is in the daemon's environment.
    Environment,
}

/// Where a provider's model list came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelListOrigin {
    /// The provider's own list, asked now or within the cache's lifetime.
    Provider,
    /// The provider could not be asked; only the models koteli already
    /// knows for it (its preset default, the daemon's configured model).
    Known,
}

/// One usable provider and its models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModels {
    pub provider: String,
    pub source: ProviderSource,
    /// Whether this is the provider the daemon's own turns run on.
    #[serde(default)]
    pub default: bool,
    /// Model ids, sorted.
    pub models: Vec<String>,
    pub origin: ModelListOrigin,
    /// Why the provider's own list could not be read, without a URL or key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `model.list` result: providers sorted by name, `mock` included.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelListResult {
    pub providers: Vec<ProviderModels>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shape_is_pinned() {
        let result = ModelListResult {
            providers: vec![ProviderModels {
                provider: "groq".into(),
                source: ProviderSource::Login,
                default: false,
                models: vec!["llama".into()],
                origin: ModelListOrigin::Known,
                error: Some("the server could not be reached".into()),
            }],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({"providers": [{
                "provider": "groq",
                "source": "login",
                "default": false,
                "models": ["llama"],
                "origin": "known",
                "error": "the server could not be reached"
            }]})
        );
        let params: ModelListParams = serde_json::from_str("{}").unwrap();
        assert_eq!(params, ModelListParams::default());
    }
}
