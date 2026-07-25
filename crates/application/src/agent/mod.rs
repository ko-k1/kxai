//! Application-owned agent composition.

mod backend_registry;
mod factory;
mod profile_resolver;
mod repository_scope;

pub use backend_registry::BackendResolutionError;
pub use factory::{
    ApplicationBehaviorCreationError, ApplicationBehaviorFactory, ChatBackendResolutionError,
    ResolvedChatBackend, RuntimeInstallError,
};
pub use profile_resolver::ProfileResolutionError;
