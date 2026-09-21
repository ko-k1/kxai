//! Public agent-profile DTOs.

use serde::{Deserialize, Serialize};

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
}
