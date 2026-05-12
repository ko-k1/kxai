use async_trait::async_trait;

#[derive(Debug, Clone)]
pub enum MemoryLayer {
    Global,
    Domain(String),
    Task,
    Ephemeral,
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("Memory store error: {0}")]
    StoreError(String),
    #[error("Memory retrieve error: {0}")]
    RetrieveError(String),
    #[error("Memory contains check error: {0}")]
    ContainsError(String),
}

#[async_trait]
pub trait MemoryStore: Send + Sync {
    async fn store(&self, layer: MemoryLayer, key: &str, value: &str) -> Result<(), MemoryError>;
    async fn retrieve(&self, layer: MemoryLayer, key: &str) -> Result<Option<String>, MemoryError>;
    async fn contains(&self, layer: MemoryLayer, key: &str) -> Result<bool, MemoryError>;
}
