//! The signed grant issued for each task's worker (I-058 S2), kept so the
//! task's sub-processes can be handed it and clients can check one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use koteli_core::authority::{GrantTokens, SignedGrant};
use koteli_infrastructure::node_identity::NodeIdentity;
use koteli_shared::id::TaskId;

/// The most tasks whose grant is kept; the oldest goes first.
const KEPT: usize = 1000;

/// Each task's token, and the tasks in the order they were first recorded.
type Tokens = (HashMap<TaskId, String>, Vec<TaskId>);

/// Each task's latest grant token.
#[derive(Clone, Default)]
pub struct GrantRegistry {
    tokens: Arc<Mutex<Tokens>>,
}

impl GrantRegistry {
    /// Keep `token` as `task`'s grant.
    pub fn record(&self, task: TaskId, token: String) {
        // WHY recovered from poison: a token map holds no invariant a
        // panicked writer could have broken.
        let mut guard = self
            .tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (tokens, order) = &mut *guard;
        if tokens.insert(task, token).is_none() {
            order.push(task);
        }
        while order.len() > KEPT {
            let oldest = order.remove(0);
            tokens.remove(&oldest);
        }
    }
}

impl GrantTokens for GrantRegistry {
    fn token_for(&self, task: TaskId) -> Option<String> {
        let guard = self
            .tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.0.get(&task).cloned()
    }
}

/// Whether `token` is a grant `node` issued and still honors, as clients read
/// it.
pub fn verify_token(token: &str, node: &NodeIdentity) -> koteli_protocol::GrantVerifyResult {
    let grant = match SignedGrant::from_token(token) {
        Ok(grant) => grant,
        Err(reason) => {
            return koteli_protocol::GrantVerifyResult {
                valid: false,
                reason: Some(reason),
                ..Default::default()
            };
        }
    };
    let refusal = grant
        .verify(&node.node_id, node.key(), chrono::Utc::now())
        .err()
        .map(|refusal| refusal.to_string());
    koteli_protocol::GrantVerifyResult {
        valid: refusal.is_none(),
        reason: refusal,
        node: grant.node,
        agent: grant.agent,
        task: grant.task,
        grants: grant.grants,
        expires_at: grant.expires_at.to_rfc3339(),
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::authority::{Authority, Grant, Role};
    use koteli_shared::capability::ResourcePattern;
    use koteli_shared::id::AgentId;

    use super::*;

    fn issued(node: &NodeIdentity) -> SignedGrant {
        let authority = Authority {
            agent: AgentId::new(),
            task: TaskId::new(),
            role: Role::Implementer,
            grants: vec![Grant::Write(ResourcePattern("src/a.rs".into()))],
            expires_at: None,
        };
        SignedGrant::issue(&authority, &node.node_id, node.key(), chrono::Utc::now())
    }

    #[test]
    fn a_token_is_checked_and_a_changed_one_is_refused_with_why() {
        let node = NodeIdentity::ephemeral(0).unwrap();
        let grant = issued(&node);

        let valid = verify_token(&grant.token(), &node);
        assert!(valid.valid, "{valid:?}");
        assert_eq!(valid.grants, ["write:src/a.rs"]);
        assert_eq!(valid.task, grant.task);

        let mut widened = grant.clone();
        widened.grants.push("write:**".into());
        let refused = verify_token(&widened.token(), &node);
        assert!(!refused.valid);
        assert_eq!(refused.reason.as_deref(), Some("mac does not match"));

        let elsewhere = NodeIdentity::ephemeral(0).unwrap();
        let foreign = verify_token(&grant.token(), &elsewhere);
        assert_eq!(foreign.reason, Some(format!("issued by {}", node.node_id)));
        assert!(!verify_token("not-a-token", &node).valid);
    }

    #[test]
    fn the_registry_hands_out_each_task_s_latest_token() {
        let registry = GrantRegistry::default();
        let task = TaskId::new();
        assert_eq!(registry.token_for(task), None);
        registry.record(task, "first".into());
        registry.record(task, "second".into());
        assert_eq!(registry.token_for(task).as_deref(), Some("second"));
    }
}
