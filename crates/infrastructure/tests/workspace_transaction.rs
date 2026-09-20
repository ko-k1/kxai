use std::path::Path;
use std::sync::Arc;

use koteli_core::repository::{Repository, WorkspaceRepository, WorkspaceTurnTransaction};
use koteli_core::tool::TurnTransaction;
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_shared::id::{AgentId, TaskId};

fn workspace(
    root: &Path,
) -> (
    Arc<FilesystemRepository>,
    Arc<WorkspaceRepository>,
    WorkspaceTurnTransaction,
) {
    let base = Arc::new(FilesystemRepository::try_create(root.to_path_buf(), None).unwrap());
    let repository: Arc<dyn Repository> = base.clone();
    let workspace = Arc::new(WorkspaceRepository::new(repository));
    let transaction =
        WorkspaceTurnTransaction::new(workspace.clone(), TaskId::new(), AgentId::new());
    (base, workspace, transaction)
}

#[tokio::test]
async fn overlay_reads_its_writes_and_tombstones_then_commits_atomically() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("old.txt"), b"old").unwrap();
    let (base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();

    workspace
        .write_file(Path::new("new.txt"), b"new")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("old.txt"), b"changed")
        .await
        .unwrap();
    workspace.delete_file(Path::new("old.txt")).await.unwrap();

    assert_eq!(
        workspace.read_file(Path::new("new.txt")).await.unwrap(),
        b"new"
    );
    assert!(!workspace.exists(Path::new("old.txt")).await.unwrap());
    assert_eq!(std::fs::read(root.path().join("old.txt")).unwrap(), b"old");
    assert!(!root.path().join("new.txt").exists());

    transaction.commit().await.unwrap();

    assert!(!base.exists(Path::new("old.txt")).await.unwrap());
    assert_eq!(base.read_file(Path::new("new.txt")).await.unwrap(), b"new");
}

#[tokio::test]
async fn rollback_discards_every_staged_change() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("value.txt"), b"before").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("value.txt"), b"after")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("created.txt"), b"created")
        .await
        .unwrap();

    transaction.rollback().await.unwrap();

    assert_eq!(
        workspace.read_file(Path::new("value.txt")).await.unwrap(),
        b"before"
    );
    assert!(!workspace.exists(Path::new("created.txt")).await.unwrap());
    assert_eq!(
        std::fs::read(root.path().join("value.txt")).unwrap(),
        b"before"
    );
}

#[tokio::test]
async fn optimistic_conflict_leaves_all_real_files_unchanged() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"original").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"agent")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("b.txt"), b"created")
        .await
        .unwrap();
    std::fs::write(root.path().join("a.txt"), b"concurrent").unwrap();

    let error = transaction.commit().await.unwrap_err();

    assert!(error.contains("a.txt"), "{error}");
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).unwrap(),
        b"concurrent"
    );
    assert!(!root.path().join("b.txt").exists());
    transaction.rollback().await.unwrap();
}
