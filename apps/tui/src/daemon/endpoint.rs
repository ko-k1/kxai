use std::sync::{Arc, RwLock};

use koteli_protocol::DaemonEndpoint;

use super::ChatSessionLedger;

/// Thread-safe endpoint slot shared by long-lived chat backends.
///
/// The TUI replaces the endpoint after each successful daemon connection and
/// clears it immediately on disconnect. Backends clone the complete endpoint
/// just before opening a request, so host information is never reduced to a
/// port-only global. It also carries the process-wide record of the chat
/// sessions those backends started, which the live monitor must skip.
#[derive(Debug, Clone, Default)]
pub struct SharedDaemonEndpoint {
    inner: Arc<RwLock<Option<DaemonEndpoint>>>,
    sessions: ChatSessionLedger,
}

impl SharedDaemonEndpoint {
    pub fn sessions(&self) -> &ChatSessionLedger {
        &self.sessions
    }

    pub fn current(&self) -> Option<DaemonEndpoint> {
        self.inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace(&self, endpoint: Option<DaemonEndpoint>) {
        *self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = endpoint;
    }

    pub fn clear(&self) {
        self.replace(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_retains_host_and_port() {
        let slot = SharedDaemonEndpoint::default();
        let endpoint = DaemonEndpoint::new("192.0.2.8", 42137);

        slot.replace(Some(endpoint.clone()));

        assert_eq!(slot.current(), Some(endpoint));
        slot.clear();
        assert!(slot.current().is_none());
    }
}
