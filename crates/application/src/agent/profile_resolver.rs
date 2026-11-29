//! Named agent-profile selection without provider construction.

use std::collections::HashMap;

use koteli_core::agent::AgentProfile;

#[derive(Debug, thiserror::Error)]
pub enum ProfileResolutionError {
    #[error("agent profile {0:?} is not configured")]
    UnknownProfile(String),
}

#[derive(Clone)]
pub(crate) struct ResolvedProfile<'a> {
    pub(crate) name: Option<&'a str>,
    pub(crate) profile: Option<&'a AgentProfile>,
    pub(crate) prompt: Option<&'a str>,
    pub(crate) context_window: Option<u64>,
}

pub(crate) struct AgentProfileResolver {
    profiles: HashMap<String, AgentProfile>,
    default_context_window: Option<u64>,
}

impl AgentProfileResolver {
    pub(crate) fn new(
        profiles: HashMap<String, AgentProfile>,
        default_context_window: Option<u64>,
    ) -> Self {
        Self {
            profiles,
            default_context_window,
        }
    }

    pub(crate) fn profiles(&self) -> &HashMap<String, AgentProfile> {
        &self.profiles
    }

    pub(crate) fn resolve<'a>(
        &'a self,
        profile_name: Option<&str>,
    ) -> Result<ResolvedProfile<'a>, ProfileResolutionError> {
        // WHY `auto` as no profile: auto mode runs on the daemon's own model
        // with no role, and a completion or task naming it must not fail as
        // an unknown profile.
        let Some(profile_name) = profile_name.filter(|name| *name != koteli_protocol::AUTO_AGENT)
        else {
            return Ok(ResolvedProfile {
                name: None,
                profile: None,
                prompt: None,
                context_window: self.default_context_window,
            });
        };
        let (configured_name, profile) = self
            .profiles
            .get_key_value(profile_name)
            .ok_or_else(|| ProfileResolutionError::UnknownProfile(profile_name.to_string()))?;
        let prompt = (!profile.prompt.trim().is_empty()).then_some(profile.prompt.as_str());
        let context_window = profile.context_window.or(self.default_context_window);
        Ok(ResolvedProfile {
            name: Some(configured_name.as_str()),
            profile: Some(profile),
            prompt,
            context_window,
        })
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::task::ToolPermissions;

    use super::*;

    fn profile() -> AgentProfile {
        AgentProfile {
            consistency: None,
            name: "build".into(),
            description: String::new(),
            provider: "mock".into(),
            model: "offline".into(),
            api_key: String::new(),
            base_url: None,
            temperature: None,
            context_window: None,
            prompt: String::new(),
            tool_permissions: ToolPermissions::default(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
        }
    }

    #[test]
    fn unknown_profile_is_a_typed_error_instead_of_default_fallback() {
        let resolver =
            AgentProfileResolver::new(HashMap::from([("build".into(), profile())]), Some(32_000));

        let error = match resolver.resolve(Some("missing")) {
            Ok(_) => panic!("unknown profile unexpectedly resolved"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            ProfileResolutionError::UnknownProfile(name) if name == "missing"
        ));
    }

    #[test]
    fn empty_profile_prompt_uses_default_worker_prompt() {
        let resolver =
            AgentProfileResolver::new(HashMap::from([("build".into(), profile())]), Some(32_000));

        let resolved = resolver.resolve(Some("build")).unwrap();

        assert!(resolved.prompt.is_none());
        assert_eq!(resolved.context_window, Some(32_000));
    }

    #[test]
    fn auto_names_no_role_profile_and_a_named_one_still_resolves() {
        let resolver =
            AgentProfileResolver::new(HashMap::from([("build".into(), profile())]), Some(32_000));

        let auto = resolver.resolve(Some(koteli_protocol::AUTO_AGENT)).unwrap();
        assert!(auto.name.is_none() && auto.profile.is_none() && auto.prompt.is_none());
        assert_eq!(auto.context_window, Some(32_000));
        assert_eq!(resolver.resolve(Some("build")).unwrap().name, Some("build"));
    }
}
