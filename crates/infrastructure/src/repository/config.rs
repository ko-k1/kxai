//! Configuration for repository content-addressed stores.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RepositoryStoreConfig {
    pub max_blob_size: Option<u64>,
}
