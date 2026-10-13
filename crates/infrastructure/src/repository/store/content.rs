//! Bounded content-addressed blob storage.

use std::path::PathBuf;

use async_trait::async_trait;
use blake3::Hash;
use koteli_shared::error::RepoError;
use koteli_shared::id::SnapshotId;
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
        // WHY: the directory is created by the first blob, not by opening the
        // store. A daemon that only answers questions leaves no trace in a
        // project it was merely started in.
        let blobs_path = data_dir.join("blobs");
        Ok(Self {
            blobs_path,
            max_blob_size,
        })
    }

    fn blob_path(&self, id: &BlobId) -> Result<PathBuf, RepoError> {
        if id.0.len() != 64 || !id.0.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(RepoError::InvalidPath {
                path: PathBuf::from(&id.0),
                reason: "content blob ID must be a 64-character hexadecimal hash".into(),
            });
        }
        Ok(self.blobs_path.join(format!("{}.blob", id.0)))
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
        let path = self.blob_path(&id)?;
        if path.exists() {
            self.load_blob(&id).await?;
        } else {
            tokio::fs::create_dir_all(&self.blobs_path)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "creating content store".into(),
                    path: self.blobs_path.clone(),
                    reason: error.to_string(),
                })?;
            let temporary = self.blobs_path.join(format!(".{}.tmp", SnapshotId::new()));
            crate::repository::write_durable(&temporary, data)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "writing temporary content blob".into(),
                    path: temporary.clone(),
                    reason: error.to_string(),
                })?;
            if let Err(error) = tokio::fs::rename(&temporary, &path).await {
                let destination_exists = tokio::fs::symlink_metadata(&path).await.is_ok();
                let _ = tokio::fs::remove_file(&temporary).await;
                if destination_exists {
                    self.load_blob(&id).await?;
                } else {
                    return Err(RepoError::Io {
                        operation: "installing content blob".into(),
                        path,
                        reason: error.to_string(),
                    });
                }
            }
        }
        Ok(id)
    }

    async fn load_blob(&self, id: &BlobId) -> Result<Vec<u8>, RepoError> {
        let path = self.blob_path(id)?;
        let content = tokio::fs::read(&path).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                RepoError::FileNotFound(path.clone())
            } else {
                RepoError::Io {
                    operation: "reading content blob".into(),
                    path: path.clone(),
                    reason: error.to_string(),
                }
            }
        })?;
        let actual = BlobId::new(&content).0;
        if actual != id.0 {
            return Err(RepoError::CorruptBlob {
                id: id.0.clone(),
                actual,
            });
        }
        Ok(content)
    }

    async fn blob_exists(&self, id: &BlobId) -> Result<bool, RepoError> {
        Ok(self.blob_path(id)?.exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_malformed_blob_id_before_filesystem_access() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsContentStore::new(dir.path().to_path_buf(), None).unwrap();

        let error = store
            .load_blob(&BlobId("../outside".into()))
            .await
            .unwrap_err();

        assert!(matches!(error, RepoError::InvalidPath { .. }));
    }

    #[tokio::test]
    async fn detects_corrupt_blob_content() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsContentStore::new(dir.path().to_path_buf(), None).unwrap();
        let id = store.store_blob(b"original").await.unwrap();
        std::fs::write(
            dir.path().join("blobs").join(format!("{}.blob", id.0)),
            b"corrupt",
        )
        .unwrap();

        let error = store.load_blob(&id).await.unwrap_err();

        assert!(matches!(error, RepoError::CorruptBlob { .. }));
    }
}
