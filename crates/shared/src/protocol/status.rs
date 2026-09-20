use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::ProviderStatus;

/// Public daemon status snapshot.
///
/// Process-local API keys, provider endpoints, and sampling parameters are not
/// representable by this DTO.
///
/// ```compile_fail
/// use koteli_shared::protocol::DaemonStatusResult;
/// let mut status: DaemonStatusResult = serde_json::from_str("{}").unwrap();
/// status.llm_api_key = Some("secret".into());
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatusResult {
    #[serde(default)]
    pub total_tasks: usize,
    pub running_tasks: usize,
    pub queued_tasks: usize,
    pub total_events: usize,
    pub uptime_secs: u64,
    #[serde(default)]
    pub subscriber_count: usize,
    #[serde(default)]
    pub project_root: Option<String>,
    #[serde(default)]
    pub llm_provider: Option<String>,
    #[serde(default)]
    pub llm_model: Option<String>,
    #[serde(default)]
    pub provider_status: Option<ProviderStatus>,
    #[serde(default)]
    pub provider_statuses: HashMap<String, ProviderStatus>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub auto_compact: bool,
    #[serde(default)]
    pub auto_compact_threshold: Option<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_secret_fields_decode_as_unknown_and_cannot_reencode() {
        let status: DaemonStatusResult = serde_json::from_value(serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0,
            "llm_provider": "test",
            "llm_api_key": "super-secret",
            "llm_base_url": "https://private.example",
            "llm_temperature": 1.2,
            "provider_status": {
                "provider": "test",
                "model": "test-model",
                "base_url": "https://provider-private.example",
                "state": "configured",
                "updated_at": "now"
            }
        }))
        .unwrap();

        let serialized = serde_json::to_string(&status).unwrap();
        assert!(!serialized.contains("super-secret"));
        assert!(!serialized.contains("llm_api_key"));
        assert!(!serialized.contains("llm_base_url"));
        assert!(!serialized.contains("llm_temperature"));
        assert!(!serialized.contains("private.example"));
        assert!(!serialized.contains("base_url"));
    }
}
