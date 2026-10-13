//! Repository adapters.
//!
//! Repository ports and workspace invariants are owned by `koteli-core`; this
//! module exposes only concrete infrastructure implementations and their store
//! configuration.

mod capability;
mod config;
mod filesystem;
mod memory;
pub mod store;
mod transaction;
mod working_tree;

pub use capability::CapabilityEnforcer;
pub use config::RepositoryStoreConfig;
pub use filesystem::FilesystemRepository;
pub use memory::InMemoryRepository;
pub use working_tree::WorkingTreeRepository;

/// A filesystem failure during `operation` on `path`, as a repository error.
pub(crate) fn io_error(
    operation: &str,
    path: &std::path::Path,
    error: std::io::Error,
) -> koteli_shared::error::RepoError {
    koteli_shared::error::RepoError::Io {
        operation: operation.into(),
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

/// Map a poisoned lock named `lock` to [`RepoError::LockPoisoned`].
///
/// WHY: repositories run inside the daemon event loop; a lock poisoned by a
/// panic elsewhere must surface as a typed error, never a second panic.
///
/// [`RepoError::LockPoisoned`]: koteli_shared::error::RepoError::LockPoisoned
pub(crate) fn poisoned<E: std::fmt::Display>(
    lock: &'static str,
) -> impl FnOnce(E) -> koteli_shared::error::RepoError {
    move |error| {
        koteli_shared::error::RepoError::LockPoisoned(format!("{lock} lock poisoned: {error}"))
    }
}
