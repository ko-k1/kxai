//! Fault and behavior tests for the filesystem repository adapter.

use std::path::PathBuf;
use std::sync::Arc;

use koteli_core::repository::Repository;
use koteli_shared::capability::{Action, Capability, ResourcePattern};
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
use koteli_shared::id::{AgentId, ProposalId, TaskId};

use crate::repository::CapabilityEnforcer;
use crate::repository::store::{ContentStore, FsContentStore, FsSnapshotStore, FsTreeStore};

use super::*;

fn test_repo() -> (tempfile::TempDir, FilesystemRepository) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join(".koteli");
    std::fs::create_dir_all(&data_dir).unwrap();
    let base = dir.path().join("repo");
    std::fs::create_dir_all(&base).unwrap();

    let cs: Arc<dyn ContentStore> =
        Arc::new(FsContentStore::new(data_dir.join("blobs"), None).unwrap());
    let ts: Arc<dyn TreeStore> = Arc::new(FsTreeStore::new(data_dir.join("trees")).unwrap());
    let ss: Arc<dyn SnapshotStore> =
        Arc::new(FsSnapshotStore::new(data_dir, cs.clone(), ts.clone()).unwrap());

    let repo = FilesystemRepository::try_new(base, ss, ts, cs).unwrap();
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
async fn targeted_rollback_preserves_unrelated_files() {
    let (_dir, repo) = test_repo();
    let target = PathBuf::from("target.txt");
    let unrelated = PathBuf::from("unrelated.txt");

    repo.write_file(&target, b"target-before").await.unwrap();
    repo.write_file(&unrelated, b"unrelated-before")
        .await
        .unwrap();
    let snapshot = repo.snapshot(std::slice::from_ref(&target)).await.unwrap();

    repo.write_file(&target, b"target-after").await.unwrap();
    repo.write_file(&unrelated, b"unrelated-after")
        .await
        .unwrap();
    repo.rollback(snapshot).await.unwrap();

    assert_eq!(repo.read_file(&target).await.unwrap(), b"target-before");
    assert_eq!(
        repo.read_file(&unrelated).await.unwrap(),
        b"unrelated-after"
    );
}

#[tokio::test]
async fn targeted_rollback_removes_new_file_in_scope_only() {
    let (_dir, repo) = test_repo();
    let target = PathBuf::from("new-target.txt");
    let unrelated = PathBuf::from("unrelated.txt");
    let snapshot = repo.snapshot(std::slice::from_ref(&target)).await.unwrap();

    repo.write_file(&target, b"new").await.unwrap();
    repo.write_file(&unrelated, b"keep").await.unwrap();
    repo.rollback(snapshot).await.unwrap();

    assert!(!repo.exists(&target).await.unwrap());
    assert_eq!(repo.read_file(&unrelated).await.unwrap(), b"keep");
}

#[tokio::test]
async fn rollback_uses_repository_snapshot_not_caller_supplied_files() {
    let (dir, repo) = test_repo();
    let target = PathBuf::from("target.txt");
    repo.write_file(&target, b"before").await.unwrap();
    let mut snapshot = repo.snapshot(std::slice::from_ref(&target)).await.unwrap();
    repo.write_file(&target, b"after").await.unwrap();

    snapshot.files.insert(
        "../escaped.txt".into(),
        koteli_shared::event::FileEntry {
            hash: blake3::hash(b"attacker content").to_hex().to_string(),
            size: 16,
        },
    );
    repo.rollback(snapshot).await.unwrap();

    assert_eq!(repo.read_file(&target).await.unwrap(), b"before");
    assert!(!dir.path().join("escaped.txt").exists());
}

#[tokio::test]
async fn rollback_preflight_failure_leaves_repository_unchanged() {
    let (dir, repo) = test_repo();
    let target = PathBuf::from("target.txt");
    let created = PathBuf::from("created.txt");
    repo.write_file(&target, b"before").await.unwrap();
    let snapshot = repo.snapshot(&[]).await.unwrap();
    repo.write_file(&target, b"after").await.unwrap();
    repo.write_file(&created, b"keep-on-failure").await.unwrap();

    let original_hash = blake3::hash(b"before").to_hex().to_string();
    std::fs::write(
        dir.path()
            .join(".koteli/blobs/blobs")
            .join(format!("{original_hash}.blob")),
        b"corrupt",
    )
    .unwrap();

    let error = repo.rollback(snapshot).await.unwrap_err();

    assert!(matches!(error, RepoError::RollbackFailed { .. }));
    assert_eq!(repo.read_file(&target).await.unwrap(), b"after");
    assert_eq!(repo.read_file(&created).await.unwrap(), b"keep-on-failure");
}

#[tokio::test]
async fn repository_rejects_parent_traversal_for_missing_paths() {
    let (dir, repo) = test_repo();
    let path = PathBuf::from("missing/../../escaped.txt");

    let error = repo.write_file(&path, b"escape").await.unwrap_err();

    assert!(matches!(error, RepoError::InvalidPath { .. }));
    assert!(!dir.path().join("escaped.txt").exists());
}

#[tokio::test]
async fn repository_rejects_root_as_a_file_path() {
    let (_dir, repo) = test_repo();

    let error = repo
        .write_file(Path::new("."), b"invalid")
        .await
        .unwrap_err();

    assert!(matches!(error, RepoError::InvalidPath { .. }));
}

#[tokio::test]
async fn commit_rejects_parent_traversal_before_writing() {
    let (dir, repo) = test_repo();
    let proposal = ChangeProposal {
        id: ProposalId::new(),
        task_id: TaskId::new(),
        agent_id: AgentId::new(),
        based_on_snapshot: koteli_shared::id::SnapshotId::new(),
        changes: vec![FileChange {
            path: "missing/../../escaped.txt".into(),
            old_hash: None,
            new_content: b"escape".to_vec(),
            change_type: ChangeType::Create,
        }],
        reasoning: "test".into(),
    };

    let error = repo.propose_change(proposal).await.unwrap_err();

    assert!(matches!(error, RepoError::InvalidPath { .. }));
    assert!(!dir.path().join("escaped.txt").exists());
}

#[tokio::test]
async fn proposal_rejects_unsupported_change_before_mutating_files() {
    let (_dir, repo) = test_repo();
    let target = PathBuf::from("target.txt");
    repo.write_file(&target, b"before").await.unwrap();
    let proposal_id = ProposalId::new();
    let error = repo
        .propose_change(ChangeProposal {
            id: proposal_id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: koteli_shared::id::SnapshotId::new(),
            changes: vec![
                FileChange {
                    path: "target.txt".into(),
                    old_hash: Some(blake3::hash(b"before").to_hex().to_string()),
                    new_content: b"after".to_vec(),
                    change_type: ChangeType::Modify,
                },
                FileChange {
                    path: "renamed.txt".into(),
                    old_hash: None,
                    new_content: vec![],
                    change_type: ChangeType::Rename,
                },
            ],
            reasoning: "test".into(),
        })
        .await
        .unwrap_err();

    assert!(matches!(error, RepoError::InvalidPath { .. }));
    assert_eq!(repo.read_file(&target).await.unwrap(), b"before");
}

#[tokio::test]
async fn commit_preflight_failure_is_atomic_across_multiple_changes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(
        dir.path().to_path_buf(),
        Some(crate::repository::RepositoryStoreConfig {
            max_blob_size: Some(4),
        }),
    )
    .unwrap();
    let target = PathBuf::from("target.txt");
    repo.write_file(&target, b"old").await.unwrap();
    let proposal_id = ProposalId::new();
    repo.propose_change(ChangeProposal {
        id: proposal_id,
        task_id: TaskId::new(),
        agent_id: AgentId::new(),
        based_on_snapshot: koteli_shared::id::SnapshotId::new(),
        changes: vec![
            FileChange {
                path: "target.txt".into(),
                old_hash: Some(blake3::hash(b"old").to_hex().to_string()),
                new_content: b"okay".to_vec(),
                change_type: ChangeType::Modify,
            },
            FileChange {
                path: "new.txt".into(),
                old_hash: None,
                new_content: b"too long".to_vec(),
                change_type: ChangeType::Create,
            },
        ],
        reasoning: "test".into(),
    })
    .await
    .unwrap();

    let error = repo.commit(proposal_id).await.unwrap_err();

    assert!(matches!(error, RepoError::BlobTooLarge { .. }));
    assert_eq!(repo.read_file(&target).await.unwrap(), b"old");
    assert!(!repo.exists(Path::new("new.txt")).await.unwrap());
}

#[tokio::test]
async fn commit_install_failure_restores_every_mutated_file() {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(dir.path().to_path_buf(), None).unwrap();
    repo.write_file(Path::new("original.txt"), b"before")
        .await
        .unwrap();
    repo.write_file(Path::new("blocked"), b"parent-is-a-file")
        .await
        .unwrap();
    let proposal_id = ProposalId::new();
    repo.propose_change(ChangeProposal {
        id: proposal_id,
        task_id: TaskId::new(),
        agent_id: AgentId::new(),
        based_on_snapshot: koteli_shared::id::SnapshotId::new(),
        changes: vec![
            FileChange {
                path: "original.txt".into(),
                old_hash: Some(blake3::hash(b"before").to_hex().to_string()),
                new_content: b"after".to_vec(),
                change_type: ChangeType::Modify,
            },
            FileChange {
                path: "blocked/child.txt".into(),
                old_hash: None,
                new_content: b"cannot install".to_vec(),
                change_type: ChangeType::Create,
            },
        ],
        reasoning: "force an installation failure after the first rename".into(),
    })
    .await
    .unwrap();

    let error = repo.commit(proposal_id).await.unwrap_err();

    assert!(matches!(error, RepoError::Io { .. }));
    assert_eq!(
        repo.read_file(Path::new("original.txt")).await.unwrap(),
        b"before"
    );
    assert_eq!(
        repo.read_file(Path::new("blocked")).await.unwrap(),
        b"parent-is-a-file"
    );
    let transaction_root = dir.path().join(".koteli/store/transactions");
    assert!(
        !transaction_root.exists()
            || std::fs::read_dir(transaction_root)
                .unwrap()
                .next()
                .is_none()
    );
}

#[test]
fn repository_open_reports_interrupted_transaction_state() {
    let dir = tempfile::tempdir().unwrap();
    let interrupted = dir
        .path()
        .join(".koteli/store/transactions/interrupted-commit");
    std::fs::create_dir_all(&interrupted).unwrap();
    std::fs::write(interrupted.join("backup-0"), b"preserved bytes").unwrap();
    let canonical_interrupted = std::fs::canonicalize(&interrupted).unwrap();

    let result = FilesystemRepository::try_create(dir.path().to_path_buf(), None);

    assert!(matches!(
        result,
        Err(RepoError::InterruptedTransaction { path }) if path == canonical_interrupted
    ));
    assert!(interrupted.join("backup-0").exists());
}

#[tokio::test]
async fn full_snapshot_excludes_internal_store() {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(dir.path().to_path_buf(), None).unwrap();
    repo.write_file(Path::new("source.txt"), b"source")
        .await
        .unwrap();

    let snapshot = repo.snapshot(&[]).await.unwrap();

    assert!(snapshot.files.contains_key("source.txt"));
    assert!(
        snapshot
            .files
            .keys()
            .all(|path| !path.starts_with(".koteli/store"))
    );
}

#[tokio::test]
async fn repository_reserves_internal_storage_case_insensitively() {
    let (_dir, repo) = test_repo();

    let error = repo
        .write_file(Path::new(".KOTELI/STORE/secret"), b"blocked")
        .await
        .unwrap_err();

    assert!(matches!(error, RepoError::InvalidPath { .. }));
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

#[tokio::test]
async fn reading_a_missing_file_reports_file_not_found() {
    // WHY: workers tell a target they may create apart from a broken read by
    // this variant, as the `Repository` contract and the in-memory adapter do.
    let (_dir, repo) = test_repo();
    repo.write_file(&PathBuf::from("present.txt"), b"here")
        .await
        .unwrap();

    assert_eq!(
        repo.read_file(&PathBuf::from("present.txt")).await.unwrap(),
        b"here"
    );
    assert!(matches!(
        repo.read_file(&PathBuf::from("src/missing.txt")).await,
        Err(RepoError::FileNotFound(path)) if path == std::path::Path::new("src/missing.txt")
    ));
}
