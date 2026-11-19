//! Public agent-profile DTOs.

use serde::{Deserialize, Serialize};

use koteli_shared::reasoning::ReasoningEffort;
use koteli_shared::task::ToolPermissions;

/// Public agent-profile entry returned by the daemon.
///
/// Credentials, provider endpoints, temperature, and private prompt text are
/// process-local configuration and cannot be represented by this DTO.
///
/// ```compile_fail
/// use koteli_shared::protocol::AgentProfileEntry;
/// let mut profile: AgentProfileEntry = serde_json::from_str("{}").unwrap();
/// profile.api_key = "secret".into();
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentProfileEntry {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub context_window: Option<u64>,
    pub tool_permissions: ToolPermissions,
    /// Thinking levels the profile's model accepts beyond `off`.
    ///
    /// WHY an `Option`: a daemon that honors `ChatAgentStartParams::
    /// model_profile` and `reasoning_effort` always sends it, an empty list
    /// included; one from before I-043 never does. `None` is how a client
    /// knows not to offer a model or level choice the daemon would ignore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Vec<ReasoningEffort>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_private_fields_are_discarded_and_cannot_reencode() {
        let profile: AgentProfileEntry = serde_json::from_value(serde_json::json!({
            "name": "test",
            "description": "test",
            "provider": "test",
            "model": "test",
            "api_key": "profile-secret",
            "base_url": "https://private.example",
            "temperature": 0.7,
            "prompt": "private prompt",
            "tool_permissions": {
                "read": true,
                "write": false,
                "execute": false
            }
        }))
        .unwrap();

        let serialized = serde_json::to_string(&profile).unwrap();
        assert!(!serialized.contains("profile-secret"));
        assert!(!serialized.contains("api_key"));
        assert!(!serialized.contains("base_url"));
        assert!(!serialized.contains("temperature"));
        assert!(!serialized.contains("private prompt"));
        assert!(!serialized.contains("prompt"));
    }

    #[test]
    fn reasoning_tells_an_override_capable_daemon_from_an_older_one() {
        let base = serde_json::json!({
            "name": "fast",
            "description": "fast",
            "provider": "openai",
            "model": "small",
            "tool_permissions": { "read": true, "write": false, "execute": false }
        });
        let older: AgentProfileEntry = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(older.reasoning, None);

        let mut none_declared = base.clone();
        none_declared["reasoning"] = serde_json::json!([]);
        let none_declared: AgentProfileEntry = serde_json::from_value(none_declared).unwrap();
        assert_eq!(none_declared.reasoning, Some(Vec::new()));
        // An empty list still crosses the wire: it is the capability signal.
        assert_eq!(
            serde_json::to_value(&none_declared).unwrap()["reasoning"],
            serde_json::json!([])
        );

        let mut declared = base;
        declared["reasoning"] = serde_json::json!(["low", "high"]);
        let declared: AgentProfileEntry = serde_json::from_value(declared).unwrap();
        assert_eq!(
            declared.reasoning,
            Some(vec![ReasoningEffort::Low, ReasoningEffort::High])
        );
    }
}
