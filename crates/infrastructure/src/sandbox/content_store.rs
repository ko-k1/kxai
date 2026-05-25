use std::path::PathBuf;

use async_trait::async_trait;
use blake3::Hash;
use kxai_shared::error::RepoError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlobId(pub String);

impl BlobId {
    pub fn new(data: &[u8]) -> Self {
        Self(blake3::hash(data).to_hex().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<Hash> for BlobId {
    fn from(h: Hash) -> Self {
        Self(h.to_hex().to_string())
    }
}

#[async_trait]
pub trait ContentStore: Send + Sync {
    async fn store_blob(&self, data: &[u8]) -> Result<BlobId, RepoError>;
    async fn load_blob(&self, id: &BlobId) -> Result<Vec<u8>, RepoError>;
    async fn blob_exists(&self, id: &BlobId) -> Result<bool, RepoError>;
}

pub struct FsContentStore {
    blobs_path: PathBuf,
    max_blob_size: Option<u64>,
}

impl FsContentStore {
    pub fn new(data_dir: PathBuf, max_blob_size: Option<u64>) -> std::io::Result<Self> {
        let blobs_path = data_dir.join("blobs");
        std::fs::create_dir_all(&blobs_path)?;
        Ok(Self {
            blobs_path,
            max_blob_size,
        })
    }

    fn blob_path(&self, id: &BlobId) -> PathBuf {
        self.blobs_path.join(format!("{}.blob", id.0))
    }
}

#[async_trait]
impl ContentStore for FsContentStore {
    async fn store_blob(&self, data: &[u8]) -> Result<BlobId, RepoError> {
        if let Some(max) = self.max_blob_size
            && data.len() as u64 > max
        {
            return Err(RepoError::BlobTooLarge {
                size: data.len() as u64,
                max,
            });
        }
        let id = BlobId::new(data);
        let path = self.blob_path(&id);
        if !path.exists() {
            tokio::fs::write(&path, data)
                .await
                .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
        }
        Ok(id)
    }

    async fn load_blob(&self, id: &BlobId) -> Result<Vec<u8>, RepoError> {
        let path = self.blob_path(id);
        tokio::fs::read(&path)
            .await
            .map_err(|_| RepoError::FileNotFound(path))
    }

    async fn blob_exists(&self, id: &BlobId) -> Result<bool, RepoError> {
        Ok(self.blob_path(id).exists())
    }
}
