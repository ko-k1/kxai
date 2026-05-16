use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SandboxConfig {
    pub max_blob_size: Option<u64>,
}
