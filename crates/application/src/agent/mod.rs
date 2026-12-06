//! Application-owned agent composition.

mod backend_registry;
mod factory;
mod non_rust_structure;
mod plan_log;
mod policy_gateway;
mod profile_resolver;
mod public_items;
mod repository_scope;
mod resumes;
#[cfg(test)]
pub(crate) use resumes::tests as resume_fakes;
mod retry_measure;
mod reviewer;
mod spend;

pub use backend_registry::BackendResolutionError;
pub use factory::{
    ApplicationBehaviorCreationError, ApplicationBehaviorFactory, ChatBackendResolutionError,
    ResolvedChatBackend, RuntimeInstallError,
};
pub(crate) use factory::{TargetCoupling, lib_name, package_name, renamed_dependencies};
pub use plan_log::{PLAN_LOG_CAPACITY, PlanKeepingStore, PlanLog, PlanRecord};
pub use profile_resolver::ProfileResolutionError;
pub use public_items::RustPublicItems;
pub use resumes::{ResumePlan, Resumes};
pub(crate) use reviewer::reviews;
pub use reviewer::{
    REVIEW_WAIT, REVIEWER_PROFILE, ReviewModel, ReviewModels, ReviewSpend, ReviewingPipeline,
};
