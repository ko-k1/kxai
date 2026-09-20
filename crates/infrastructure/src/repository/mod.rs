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

pub use capability::CapabilityEnforcer;
pub use config::RepositoryStoreConfig;
pub use filesystem::FilesystemRepository;
pub use memory::InMemoryRepository;
