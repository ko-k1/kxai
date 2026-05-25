use std::path::PathBuf;
use std::sync::Arc;

use kxai_shared::capability::{Action, Capability, ResourcePattern};
use kxai_shared::id::AgentId;

use crate::capability::CapabilityEnforcer;
use crate::repository::Repository;
use crate::sandbox::content_store::{ContentStore, FsContentStore};
use crate::sandbox::snapshot_store::FsSnapshotStore;
use crate::sandbox::tree_store::FsTreeStore;

use super::*;

fn test_repo() -> (tempfile::TempDir, FilesystemRepository) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join(".kxai");
    std::fs::create_dir_all(&data_dir).unwrap();
    let base = dir.path().join("repo");
    std::fs::create_dir_all(&base).unwrap();

    let cs: Arc<dyn ContentStore> =
        Arc::new(FsContentStore::new(data_dir.join("blobs"), None).unwrap());
    let ts: Arc<dyn TreeStore> = Arc::new(FsTreeStore::new(data_dir.join("trees")).unwrap());
    let ss: Arc<dyn SnapshotStore> =
        Arc::new(FsSnapshotStore::new(data_dir, cs.clone(), ts.clone()).unwrap());

    let repo = FilesystemRepository::new(base, ss, ts, cs);
    (dir, repo)
}

#[tokio::test]
async fn snapshot_and_rollback_restores_files() {
    let (_dir, repo) = test_repo();
    let path = PathBuf::from("test.txt");

    repo.write_file(&path, b"original").await.unwrap();
    let snap = repo.snapshot(std::slice::from_ref(&path)).await.unwrap();

    repo.write_file(&path, b"modified").await.unwrap();

    let content_after_mod = repo.read_file(&path).await.unwrap();
    assert_eq!(content_after_mod, b"modified");

    repo.rollback(snap).await.unwrap();
    let content_after_rollback = repo.read_file(&path).await.unwrap();
    assert_eq!(content_after_rollback, b"original");
}

#[tokio::test]
async fn write_and_read_file_roundtrip() {
    let (_dir, repo) = test_repo();
    let path = PathBuf::from("hello.txt");

    repo.write_file(&path, b"Hello, world!").await.unwrap();
    let content = repo.read_file(&path).await.unwrap();

    assert_eq!(content, b"Hello, world!");
}

#[tokio::test]
async fn exists_returns_true_for_existing_file() {
    let (_dir, repo) = test_repo();
    let path = PathBuf::from("existing.txt");

    repo.write_file(&path, b"data").await.unwrap();
    assert!(repo.exists(&path).await.unwrap());
}

#[tokio::test]
async fn exists_returns_false_for_missing_file() {
    let (_dir, repo) = test_repo();
    let path = PathBuf::from("missing.txt");

    assert!(!repo.exists(&path).await.unwrap());
}

#[tokio::test]
async fn glob_matches_files_by_pattern() {
    let (_dir, repo) = test_repo();

    repo.write_file(&PathBuf::from("a.rs"), b"").await.unwrap();
    repo.write_file(&PathBuf::from("b.rs"), b"").await.unwrap();
    repo.write_file(&PathBuf::from("c.md"), b"").await.unwrap();

    let rs_files = repo.glob("*.rs").await.unwrap();
    assert_eq!(rs_files.len(), 2);
}

#[tokio::test]
async fn nested_directory_writes_create_parents() {
    let (_dir, repo) = test_repo();
    let path = PathBuf::from("sub/dir/file.txt");

    repo.write_file(&path, b"nested").await.unwrap();
    assert!(repo.exists(&path).await.unwrap());
}

#[tokio::test]
async fn cap_enforcer_rejects_unauthorized_write() {
    let (_dir, repo) = test_repo();
    let agent_id = AgentId::new();
    let caps = vec![Capability {
        resource: ResourcePattern("/readonly/*".into()),
        actions: vec![Action::Read],
    }];
    let enforcer = CapabilityEnforcer::new(Arc::new(repo), agent_id, caps);

    let path = PathBuf::from("/readonly/test.txt");
    enforcer.write_file(&path, b"hack").await.unwrap_err();
}

#[tokio::test]
async fn cap_enforcer_allows_read_write_with_proper_cap() {
    let (_dir, repo) = test_repo();
    let agent_id = AgentId::new();
    let caps = vec![Capability {
        resource: ResourcePattern("*".into()),
        actions: vec![Action::Read, Action::Write],
    }];
    let enforcer = CapabilityEnforcer::new(Arc::new(repo), agent_id, caps);

    let path = PathBuf::from("allowed.txt");
    enforcer.write_file(&path, b"allowed").await.unwrap();
    let content = enforcer.read_file(&path).await.unwrap();
    assert_eq!(content, b"allowed");
}
