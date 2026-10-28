//! Application-owned agent composition.

mod backend_registry;
mod factory;
mod policy_gateway;
mod profile_resolver;
mod repository_scope;
mod reviewer;

pub use backend_registry::BackendResolutionError;
pub use factory::{
    ApplicationBehaviorCreationError, ApplicationBehaviorFactory, ChatBackendResolutionError,
    ResolvedChatBackend, RuntimeInstallError,
};
pub use profile_resolver::ProfileResolutionError;
pub use reviewer::{REVIEW_WAIT, REVIEWER_PROFILE, ReviewModel, ReviewModels, ReviewingPipeline};
