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

    assert!(matches!(error, RepoError::PathRefused { .. }));
    assert!(!dir.path().join("escaped.txt").exists());
}

#[tokio::test]
async fn repository_rejects_root_as_a_file_path() {
    let (_dir, repo) = test_repo();

    let error = repo
        .write_file(Path::new("."), b"invalid")
        .await
        .unwrap_err();

    assert!(matches!(error, RepoError::PathRefused { .. }));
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

    assert!(matches!(error, RepoError::PathRefused { .. }));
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

/// I-099 S3: the store tells a file's size from its metadata, and refuses a
/// missing file as `read_file` does.
#[tokio::test]
async fn a_file_size_is_told_from_its_metadata() {
    let (_dir, repo) = test_repo();
    repo.write_file(&PathBuf::from("src/a.rs"), b"12345")
        .await
        .unwrap();

    assert_eq!(
        repo.file_len(&PathBuf::from("src/a.rs")).await.unwrap(),
        Some(5)
    );
    assert!(matches!(
        repo.file_len(&PathBuf::from("src/missing.txt")).await,
        Err(RepoError::FileNotFound(path)) if path == std::path::Path::new("src/missing.txt")
    ));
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

// ---- Recovering an interrupted commit (I-013) ----

/// Every file and directory under `base` outside the internal store, with
/// file bytes; directories end in `/`.
fn project_tree(base: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut tree = std::collections::BTreeMap::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if relative == ".koteli" {
                continue;
            }
            if path.is_dir() {
                tree.insert(format!("{relative}/"), Vec::new());
                stack.push(path);
            } else {
                tree.insert(relative, std::fs::read(&path).unwrap());
            }
        }
    }
    tree
}

fn transactions(base: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(base.join(".koteli/store/transactions")) {
        Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
        Err(_) => Vec::new(),
    }
}

/// A commit of a modify, a delete, and a create in new directories, stopped
/// at `point` as a crash would. Returns the project and its tree before and
/// as it would be after the commit.
async fn interrupted_commit(
    point: Option<&str>,
) -> (
    tempfile::TempDir,
    std::collections::BTreeMap<String, Vec<u8>>,
    std::collections::BTreeMap<String, Vec<u8>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(dir.path().to_path_buf(), None).unwrap();
    let (before, after) = commit_stopped_at(&repo, point).await;
    (dir, before, after)
}

/// The same commit in a project whose store is outside it. Returns the
/// directory holding `project` and `state/store`.
async fn interrupted_commit_with_store_outside(
    point: Option<&str>,
) -> (
    tempfile::TempDir,
    std::collections::BTreeMap<String, Vec<u8>>,
    std::collections::BTreeMap<String, Vec<u8>>,
) {
    let (dir, repo) = repo_with_store_outside();
    let (before, after) = commit_stopped_at(&repo, point).await;
    (dir, before, after)
}

/// A repository over `<dir>/project` whose store is `<dir>/state/store`.
fn repo_with_store_outside() -> (tempfile::TempDir, FilesystemRepository) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("project")).unwrap();
    let repo = FilesystemRepository::try_create_with_store(
        dir.path().join("project"),
        dir.path().join("state/store"),
        None,
    )
    .unwrap();
    (dir, repo)
}

/// The names directly inside `dir`, sorted; empty when it does not exist.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

async fn commit_stopped_at(
    repo: &FilesystemRepository,
    point: Option<&str>,
) -> (
    std::collections::BTreeMap<String, Vec<u8>>,
    std::collections::BTreeMap<String, Vec<u8>>,
) {
    for (path, bytes) in [
        ("a.txt", "a before"),
        ("b.txt", "b before"),
        ("keep.txt", "untouched"),
    ] {
        repo.write_file(Path::new(path), bytes.as_bytes())
            .await
            .unwrap();
    }
    let before = project_tree(repo.base_path());
    let mut after = before.clone();
    after.insert("a.txt".into(), b"a after".to_vec());
    after.remove("b.txt");
    after.insert("new/".into(), Vec::new());
    after.insert("new/deep/".into(), Vec::new());
    after.insert("new/deep/c.txt".into(), b"c created".to_vec());

    let proposal_id = ProposalId::new();
    repo.propose_change(ChangeProposal {
        id: proposal_id,
        task_id: TaskId::new(),
        agent_id: AgentId::new(),
        based_on_snapshot: koteli_shared::id::SnapshotId::new(),
        changes: vec![
            FileChange {
                path: "a.txt".into(),
                old_hash: Some(blake3::hash(b"a before").to_hex().to_string()),
                new_content: b"a after".to_vec(),
                change_type: ChangeType::Modify,
            },
            FileChange {
                path: "b.txt".into(),
                old_hash: Some(blake3::hash(b"b before").to_hex().to_string()),
                new_content: Vec::new(),
                change_type: ChangeType::Delete,
            },
            FileChange {
                path: "new/deep/c.txt".into(),
                old_hash: None,
                new_content: b"c created".to_vec(),
                change_type: ChangeType::Create,
            },
        ],
        reasoning: "a commit a crash interrupts".into(),
    })
    .await
    .unwrap();
    *repo.crash_at.lock().unwrap() = point.map(str::to_owned);

    let result = repo.commit(proposal_id).await;
    match point {
        Some(point) => assert!(
            matches!(&result, Err(RepoError::Io { operation, reason, .. })
                if operation == "simulated crash" && reason == point),
            "{point}: {result:?}"
        ),
        None => assert!(result.is_ok(), "{result:?}"),
    }
    (before, after)
}

#[tokio::test]
async fn a_commit_without_a_crash_leaves_no_transaction_behind() {
    let (dir, _, after) = interrupted_commit(None).await;
    assert_eq!(project_tree(dir.path()), after);
    assert!(transactions(dir.path()).is_empty());
}

#[tokio::test]
async fn recovery_undoes_a_commit_stopped_at_any_step_before_it_was_recorded() {
    for point in [
        "manifest",
        "staged",
        "backup-0",
        "backup-1",
        "install-0",
        "install-1",
        "installed",
    ] {
        let (dir, before, _) = interrupted_commit(Some(point)).await;
        assert!(
            matches!(
                FilesystemRepository::try_create(dir.path().to_path_buf(), None),
                Err(RepoError::InterruptedTransaction { .. })
            ),
            "{point}: residue must block a plain open"
        );

        let recovered = FilesystemRepository::recover_interrupted(dir.path())
            .await
            .unwrap();

        assert_eq!(recovered.len(), 1, "{point}");
        assert!(
            matches!(recovered[0].outcome, RecoveryOutcome::RolledBack { .. }),
            "{point}: {recovered:?}"
        );
        assert_eq!(project_tree(dir.path()), before, "{point}");
        assert!(transactions(dir.path()).is_empty(), "{point}");
        assert!(
            FilesystemRepository::recover_interrupted(dir.path())
                .await
                .unwrap()
                .is_empty(),
            "{point}: a second recovery is a no-op"
        );
        assert!(
            FilesystemRepository::try_create(dir.path().to_path_buf(), None).is_ok(),
            "{point}"
        );
    }
}

#[tokio::test]
async fn recovery_keeps_a_commit_stopped_after_it_was_recorded() {
    for point in ["recorded", "done"] {
        let (dir, _, after) = interrupted_commit(Some(point)).await;

        let recovered = FilesystemRepository::recover_interrupted(dir.path())
            .await
            .unwrap();

        assert!(
            matches!(
                recovered.as_slice(),
                [RecoveredTransaction {
                    outcome: RecoveryOutcome::AlreadyCommitted { .. },
                    ..
                }]
            ),
            "{point}: {recovered:?}"
        );
        assert_eq!(project_tree(dir.path()), after, "{point}");
        assert!(transactions(dir.path()).is_empty(), "{point}");
    }
}

#[tokio::test]
async fn recovery_refuses_and_changes_nothing_when_a_file_was_edited_after_the_crash() {
    let (dir, _, _) = interrupted_commit(Some("install-0")).await;
    std::fs::write(dir.path().join("a.txt"), b"edited by hand").unwrap();
    let tree = project_tree(dir.path());
    let residue = transactions(dir.path());

    let error = FilesystemRepository::recover_interrupted(dir.path())
        .await
        .unwrap_err();

    assert!(
        matches!(&error, RepoError::Io { path, reason, .. }
            if path == Path::new("a.txt") && reason.contains("changed after")),
        "{error:?}"
    );
    assert_eq!(project_tree(dir.path()), tree);
    assert_eq!(transactions(dir.path()), residue);
}

#[tokio::test]
async fn recovery_refuses_residue_without_a_manifest_and_removes_an_empty_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(".koteli/store/transactions");
    std::fs::create_dir_all(root.join("empty")).unwrap();
    let recovered = FilesystemRepository::recover_interrupted(dir.path())
        .await
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].outcome, RecoveryOutcome::Empty);
    assert!(!root.join("empty").exists());

    std::fs::create_dir_all(root.join("older")).unwrap();
    std::fs::write(root.join("older/backup-0"), b"original").unwrap();
    let error = FilesystemRepository::recover_interrupted(dir.path())
        .await
        .unwrap_err();
    assert!(matches!(error, RepoError::InterruptedTransaction { .. }));
    assert!(root.join("older/backup-0").exists());
}

#[tokio::test]
async fn recovery_refuses_an_unknown_manifest_version_or_an_escaping_name() {
    for (case, manifest) in [
        (
            "version",
            r#"{"version":2,"operation":"commit","proposal":"p","entries":[],"created_dirs":[]}"#,
        ),
        (
            "backup name",
            r#"{"version":1,"operation":"commit","proposal":"p","entries":[{"path":"a.txt","change":"modify","old_hash":"x","new_hash":"y","stage":"stage-0","backup":"../../a.txt"}],"created_dirs":[]}"#,
        ),
        (
            "path",
            r#"{"version":1,"operation":"commit","proposal":"p","entries":[{"path":"../outside.txt","change":"create","old_hash":null,"new_hash":"y","stage":"stage-0","backup":null}],"created_dirs":[]}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"kept").unwrap();
        let transaction = dir.path().join(".koteli/store/transactions/t");
        std::fs::create_dir_all(&transaction).unwrap();
        std::fs::write(transaction.join("manifest.json"), manifest).unwrap();

        let result = FilesystemRepository::recover_interrupted(dir.path()).await;

        assert!(result.is_err(), "{case}: {result:?}");
        assert!(transaction.join("manifest.json").exists(), "{case}");
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"kept");
    }
}

#[tokio::test]
async fn a_store_outside_the_project_leaves_nothing_beside_the_files() {
    let (dir, repo) = repo_with_store_outside();
    let project = dir.path().join("project");
    let store = dir.path().join("state/store");

    assert!(names_in(&project).is_empty(), "opening writes nothing");
    assert!(!store.exists(), "opening writes nothing");

    repo.write_file(Path::new("a.txt"), b"a").await.unwrap();
    repo.snapshot(&[]).await.unwrap();
    assert_eq!(names_in(&project), ["a.txt"], "a snapshot stores elsewhere");
    assert!(!names_in(&store.join("blobs")).is_empty());
    assert!(!names_in(&store.join("trees")).is_empty());

    let (_, after) = commit_stopped_at(&repo, None).await;
    assert_eq!(project_tree(&project), after);
    assert!(
        !project.join(".koteli").exists(),
        "a commit removes the staging directories it created: {:?}",
        names_in(&project)
    );
    assert!(store.join("commits.jsonl").is_file());
}

#[tokio::test]
async fn a_commit_keeps_the_configuration_beside_its_staging_directory() {
    let (dir, repo) = repo_with_store_outside();
    let project = dir.path().join("project");
    std::fs::create_dir(project.join(".koteli")).unwrap();
    std::fs::write(
        project.join(".koteli/koteli.toml"),
        b"auto_compact = true\n",
    )
    .unwrap();

    commit_stopped_at(&repo, None).await;

    assert_eq!(names_in(&project.join(".koteli")), ["koteli.toml"]);
}

#[tokio::test]
async fn a_failed_install_and_a_rollback_leave_no_staging_directory() {
    let (dir, repo) = repo_with_store_outside();
    let project = dir.path().join("project");
    repo.write_file(Path::new("original.txt"), b"before")
        .await
        .unwrap();
    repo.write_file(Path::new("blocked"), b"parent-is-a-file")
        .await
        .unwrap();
    let snapshot = repo.snapshot(&[]).await.unwrap();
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

    assert!(repo.commit(proposal_id).await.is_err());
    assert_eq!(names_in(&project), ["blocked", "original.txt"]);

    repo.write_file(Path::new("original.txt"), b"edited")
        .await
        .unwrap();
    repo.rollback(snapshot).await.unwrap();
    assert_eq!(
        repo.read_file(Path::new("original.txt")).await.unwrap(),
        b"before"
    );
    assert_eq!(names_in(&project), ["blocked", "original.txt"]);
}

#[tokio::test]
async fn a_store_beside_the_files_stays_where_it_is() {
    let (dir, _, after) = interrupted_commit(None).await;

    assert_eq!(project_tree(dir.path()), after);
    let store = dir.path().join(".koteli/store");
    assert!(store.join("commits.jsonl").is_file());
    assert!(!names_in(&store.join("blobs")).is_empty());
    assert!(
        !store.join("transactions").exists(),
        "the empty staging directory is removed, the store is not"
    );
}

#[tokio::test]
async fn recovery_with_a_store_outside_the_project_undoes_or_keeps_as_before() {
    for point in ["manifest", "backup-1", "install-1", "installed"] {
        let (dir, before, _) = interrupted_commit_with_store_outside(Some(point)).await;
        let project = dir.path().join("project");

        let recovered = FilesystemRepository::recover_interrupted_with_store(
            &project,
            &dir.path().join("state/store"),
        )
        .await
        .unwrap();

        assert!(
            matches!(
                recovered.as_slice(),
                [RecoveredTransaction {
                    outcome: RecoveryOutcome::RolledBack { .. },
                    ..
                }]
            ),
            "{point}: {recovered:?}"
        );
        assert_eq!(project_tree(&project), before, "{point}");
        assert!(!project.join(".koteli").exists(), "{point}");
    }

    // WHY "recorded": the done marker is not written yet, so only the commit
    // log, which now lives outside the project, says the commit happened.
    let (dir, _, after) = interrupted_commit_with_store_outside(Some("recorded")).await;
    let project = dir.path().join("project");

    let recovered = FilesystemRepository::recover_interrupted_with_store(
        &project,
        &dir.path().join("state/store"),
    )
    .await
    .unwrap();

    assert!(
        matches!(
            recovered.as_slice(),
            [RecoveredTransaction {
                outcome: RecoveryOutcome::AlreadyCommitted { .. },
                ..
            }]
        ),
        "{recovered:?}"
    );
    assert_eq!(project_tree(&project), after);
    assert!(!project.join(".koteli").exists());
}

#[tokio::test]
async fn recovery_recognizes_a_commit_the_old_layout_recorded_beside_the_files() {
    // A daemon from before the store moved was stopped after it recorded the
    // commit in `<project>/.koteli/store/commits.jsonl`.
    let (dir, _, after) = interrupted_commit(Some("recorded")).await;
    let new_store = tempfile::tempdir().unwrap();

    let recovered =
        FilesystemRepository::recover_interrupted_with_store(dir.path(), new_store.path())
            .await
            .unwrap();

    assert!(
        matches!(
            recovered.as_slice(),
            [RecoveredTransaction {
                outcome: RecoveryOutcome::AlreadyCommitted { .. },
                ..
            }]
        ),
        "{recovered:?}"
    );
    assert_eq!(project_tree(dir.path()), after);
    assert!(
        dir.path().join(".koteli/store/commits.jsonl").is_file(),
        "the old store is left as it is"
    );
}

/// A repository over `<dir>/project/sub` that stages its commits at
/// `<dir>/project` and keeps its store in `<dir>/state/store`, as the daemon
/// opens a chat turn rooted in a subdirectory.
fn subdirectory_repo(dir: &Path) -> Result<FilesystemRepository, RepoError> {
    std::fs::create_dir_all(dir.join("project/sub")).unwrap();
    FilesystemRepository::try_create_with_store(
        dir.join("project/sub"),
        dir.join("state/store"),
        None,
    )?
    .with_staging_root(&dir.join("project"))
}

#[tokio::test]
async fn recovery_at_the_staging_root_undoes_a_subdirectory_commit_stopped_before_it_was_recorded()
{
    for point in [
        "manifest",
        "staged",
        "backup-0",
        "backup-1",
        "install-0",
        "install-1",
        "installed",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let sub = project.join("sub");
        let repo = subdirectory_repo(dir.path()).unwrap();
        let (before, _) = commit_stopped_at(&repo, Some(point)).await;
        drop(repo);
        assert!(!sub.join(".koteli").exists(), "{point}: staged in sub/");
        assert_eq!(transactions(&project).len(), 1, "{point}");
        assert!(
            matches!(
                subdirectory_repo(dir.path()),
                Err(RepoError::InterruptedTransaction { .. })
            ),
            "{point}: residue at the staging root must block the open"
        );

        let recovered = FilesystemRepository::recover_interrupted_with_store(
            &project,
            &dir.path().join("state/store"),
        )
        .await
        .unwrap();

        match recovered.as_slice() {
            [
                RecoveredTransaction {
                    outcome: RecoveryOutcome::RolledBack { restored, .. },
                    ..
                },
            ] => assert!(
                restored.iter().all(|path| path.starts_with("sub")),
                "{point}: {restored:?}"
            ),
            other => panic!("{point}: {other:?}"),
        }
        assert_eq!(project_tree(&sub), before, "{point}");
        assert!(!project.join(".koteli").exists(), "{point}");
        assert!(subdirectory_repo(dir.path()).is_ok(), "{point}");
    }
}

#[tokio::test]
async fn recovery_at_the_staging_root_keeps_a_recorded_subdirectory_commit() {
    for point in ["recorded", "done"] {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let sub = project.join("sub");
        let repo = subdirectory_repo(dir.path()).unwrap();
        let (_, after) = commit_stopped_at(&repo, Some(point)).await;
        drop(repo);

        let recovered = FilesystemRepository::recover_interrupted_with_store(
            &project,
            &dir.path().join("state/store"),
        )
        .await
        .unwrap();

        assert!(
            matches!(
                recovered.as_slice(),
                [RecoveredTransaction {
                    outcome: RecoveryOutcome::AlreadyCommitted { .. },
                    ..
                }]
            ),
            "{point}: {recovered:?}"
        );
        assert_eq!(project_tree(&sub), after, "{point}");
        assert!(!sub.join(".koteli").exists(), "{point}");
        assert!(!project.join(".koteli").exists(), "{point}");
    }
}

#[tokio::test]
async fn a_subdirectory_commit_and_rollback_stage_nothing_in_the_subdirectory() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let sub = project.join("sub");
    let repo = subdirectory_repo(dir.path()).unwrap();
    let snapshot = repo.snapshot(&[]).await.unwrap();
    let (_, after) = commit_stopped_at(&repo, None).await;
    assert_eq!(project_tree(&sub), after);

    repo.rollback(snapshot).await.unwrap();

    // WHY files only: a rollback leaves the directories a commit created.
    let tree = project_tree(&sub);
    assert!(tree.keys().all(|path| path.ends_with('/')), "{tree:?}");
    assert!(!sub.join(".koteli").exists());
    assert!(!project.join(".koteli").exists());
}

#[tokio::test]
async fn residue_an_older_build_left_in_the_subdirectory_still_refuses_the_open() {
    let dir = tempfile::tempdir().unwrap();
    let residue = dir
        .path()
        .join("project/sub/.koteli/store/transactions/0192-residue");
    std::fs::create_dir_all(&residue).unwrap();

    let error = subdirectory_repo(dir.path()).err();

    assert!(
        matches!(&error, Some(RepoError::InterruptedTransaction { path }) if path.ends_with("0192-residue")),
        "{error:?}"
    );
}

#[test]
fn a_staging_root_that_does_not_hold_the_repository_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("project")).unwrap();
    std::fs::create_dir_all(dir.path().join("elsewhere")).unwrap();

    let error = FilesystemRepository::try_create_with_store(
        dir.path().join("project"),
        dir.path().join("state/store"),
        None,
    )
    .unwrap()
    .with_staging_root(&dir.path().join("elsewhere"))
    .err();

    assert!(
        matches!(&error, Some(RepoError::InvalidPath { reason, .. }) if reason.contains("not inside")),
        "{error:?}"
    );
}

#[test]
fn manifest_field_names_are_pinned() {
    use super::recovery::{
        ManifestChange, ManifestEntry, TransactionManifest, TransactionOperation,
    };
    let manifest = TransactionManifest {
        version: 1,
        operation: TransactionOperation::Commit,
        proposal: "p".into(),
        snapshot: None,
        entries: vec![ManifestEntry {
            path: "src/a.rs".into(),
            change: ManifestChange::Modify,
            old_hash: Some("old".into()),
            new_hash: Some("new".into()),
            stage: Some("stage-0".into()),
            backup: Some("backup-0".into()),
        }],
        created_dirs: vec!["src".into()],
    };
    assert_eq!(
        serde_json::to_string(&manifest).unwrap(),
        r#"{"version":1,"operation":"commit","proposal":"p","entries":[{"path":"src/a.rs","change":"modify","old_hash":"old","new_hash":"new","stage":"stage-0","backup":"backup-0"}],"created_dirs":["src"]}"#
    );
    for change in [ManifestChange::Create, ManifestChange::Delete] {
        let json = serde_json::to_string(&change).unwrap();
        assert_eq!(
            serde_json::from_str::<ManifestChange>(&json).unwrap(),
            change
        );
    }
    assert!(
        serde_json::from_str::<TransactionManifest>(
            r#"{"version":1,"operation":"commit","proposal":"p","entries":[],"created_dirs":[],"extra":1}"#
        )
        .is_err(),
        "unknown fields are refused"
    );
}

/// A rollback stopped at `point` as a crash would. The project holds a
/// snapshot's files, then a commit modifies `a.txt`, deletes `b.txt`, and
/// creates `new/deep/c.txt`; the rollback restores `a.txt`, recreates
/// `b.txt`, and deletes `c.txt`. Returns the project and its tree before the
/// rollback (the commit's result) and as it would be after it (the
/// snapshot's files, with the directories the commit created).
async fn interrupted_rollback(
    point: Option<&str>,
) -> (
    tempfile::TempDir,
    std::collections::BTreeMap<String, Vec<u8>>,
    std::collections::BTreeMap<String, Vec<u8>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(dir.path().to_path_buf(), None).unwrap();
    for (path, bytes) in [
        ("a.txt", "a before"),
        ("b.txt", "b before"),
        ("keep.txt", "untouched"),
    ] {
        repo.write_file(Path::new(path), bytes.as_bytes())
            .await
            .unwrap();
    }
    let snapshot = repo.snapshot(&[]).await.unwrap();
    let mut after = project_tree(dir.path());
    after.insert("new/".into(), Vec::new());
    after.insert("new/deep/".into(), Vec::new());
    commit_stopped_at(&repo, None).await;
    let before = project_tree(dir.path());

    *repo.crash_at.lock().unwrap() = point.map(str::to_owned);
    let result = repo.rollback(snapshot).await;
    match point {
        Some(point) => assert!(
            matches!(&result, Err(RepoError::Io { operation, reason, .. })
                if operation == "simulated crash" && reason == point),
            "{point}: {result:?}"
        ),
        None => assert!(result.is_ok(), "{result:?}"),
    }
    (dir, before, after)
}

#[tokio::test]
async fn a_rollback_without_a_crash_leaves_no_transaction_behind() {
    let (dir, _, after) = interrupted_rollback(None).await;
    assert_eq!(project_tree(dir.path()), after);
    assert!(transactions(dir.path()).is_empty());
}

#[tokio::test]
async fn recovery_undoes_a_rollback_stopped_at_any_step_before_it_finished() {
    for point in [
        "manifest",
        "staged",
        "backup-0",
        "backup-1",
        "install-0",
        "install-1",
        "installed",
    ] {
        let (dir, before, _) = interrupted_rollback(Some(point)).await;
        assert!(
            matches!(
                FilesystemRepository::try_create(dir.path().to_path_buf(), None),
                Err(RepoError::InterruptedTransaction { .. })
            ),
            "{point}: residue must block a plain open"
        );

        let recovered = FilesystemRepository::recover_interrupted(dir.path())
            .await
            .unwrap();

        assert!(
            matches!(
                recovered.as_slice(),
                [RecoveredTransaction {
                    outcome: RecoveryOutcome::RollbackUndone { .. },
                    ..
                }]
            ),
            "{point}: {recovered:?}"
        );
        assert_eq!(project_tree(dir.path()), before, "{point}");
        assert!(transactions(dir.path()).is_empty(), "{point}");
        assert!(
            FilesystemRepository::recover_interrupted(dir.path())
                .await
                .unwrap()
                .is_empty(),
            "{point}: a second recovery is a no-op"
        );
        assert!(
            FilesystemRepository::try_create(dir.path().to_path_buf(), None).is_ok(),
            "{point}"
        );
    }
}

#[tokio::test]
async fn recovery_keeps_a_rollback_stopped_after_it_finished() {
    let (dir, _, after) = interrupted_rollback(Some("done")).await;

    let recovered = FilesystemRepository::recover_interrupted(dir.path())
        .await
        .unwrap();

    assert!(
        matches!(
            recovered.as_slice(),
            [RecoveredTransaction {
                outcome: RecoveryOutcome::RollbackFinished { .. },
                ..
            }]
        ),
        "{recovered:?}"
    );
    assert_eq!(project_tree(dir.path()), after);
    assert!(transactions(dir.path()).is_empty());
}

#[tokio::test]
async fn recovery_refuses_a_rollback_whose_file_was_edited_or_whose_backup_is_gone() {
    for (case, point) in [("edited", "install-0"), ("backup", "backup-1")] {
        let (dir, _, _) = interrupted_rollback(Some(point)).await;
        let [residue] = transactions(dir.path()).try_into().unwrap();
        let expected = match case {
            "edited" => {
                std::fs::write(dir.path().join("a.txt"), b"edited by hand").unwrap();
                "changed after"
            }
            _ => {
                for name in names_in(&residue) {
                    if name.starts_with("backup-") {
                        std::fs::remove_file(residue.join(name)).unwrap();
                    }
                }
                "neither its original bytes nor a backup"
            }
        };
        let tree = project_tree(dir.path());
        let names = names_in(&residue);

        let error = FilesystemRepository::recover_interrupted(dir.path())
            .await
            .unwrap_err();

        assert!(
            matches!(&error, RepoError::Io { reason, .. } if reason.contains(expected)),
            "{case}: {error:?}"
        );
        assert_eq!(project_tree(dir.path()), tree, "{case}");
        assert_eq!(names_in(&residue), names, "{case}");
    }
}

#[tokio::test]
async fn a_rollback_that_replaces_a_directory_stays_refused() {
    let dir = tempfile::tempdir().unwrap();
    let repo = FilesystemRepository::try_create(dir.path().to_path_buf(), None).unwrap();
    repo.write_file(Path::new("x"), b"a file").await.unwrap();
    let snapshot = repo.snapshot(&[]).await.unwrap();
    std::fs::remove_file(dir.path().join("x")).unwrap();
    std::fs::create_dir(dir.path().join("x")).unwrap();
    std::fs::write(dir.path().join("x/y.txt"), b"inside").unwrap();
    *repo.crash_at.lock().unwrap() = Some("staged".into());
    assert!(repo.rollback(snapshot).await.is_err());

    let error = FilesystemRepository::recover_interrupted(dir.path())
        .await
        .unwrap_err();

    assert!(
        matches!(error, RepoError::InterruptedTransaction { .. }),
        "{error:?}"
    );
    assert_eq!(transactions(dir.path()).len(), 1);
}

#[test]
fn a_rollback_manifest_names_its_snapshot_and_no_proposal() {
    use super::recovery::{
        ManifestChange, ManifestEntry, TransactionManifest, TransactionOperation,
    };
    let manifest = TransactionManifest {
        version: 1,
        operation: TransactionOperation::Rollback,
        proposal: String::new(),
        snapshot: Some("s".into()),
        entries: vec![ManifestEntry {
            path: "a.txt".into(),
            change: ManifestChange::Delete,
            old_hash: Some("old".into()),
            new_hash: None,
            stage: None,
            backup: Some("backup-0".into()),
        }],
        created_dirs: Vec::new(),
    };
    let json = r#"{"version":1,"operation":"rollback","snapshot":"s","entries":[{"path":"a.txt","change":"delete","old_hash":"old","new_hash":null,"stage":null,"backup":"backup-0"}],"created_dirs":[]}"#;
    assert_eq!(serde_json::to_string(&manifest).unwrap(), json);
    assert_eq!(
        serde_json::from_str::<TransactionManifest>(json).unwrap(),
        manifest
    );
}
