use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::repository::{
    Repository, WorkspaceRepository, WorkspaceTurnTransaction, content_hash,
};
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
async fn a_read_only_turn_takes_no_snapshot() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"a").unwrap();
    let (_base, workspace, _transaction) = workspace(root.path());
    let transaction =
        WorkspaceTurnTransaction::new(workspace.clone(), TaskId::new(), AgentId::new())
            .without_begin_snapshot();

    transaction.begin().await.unwrap();

    assert!(
        !root.path().join(".koteli/store").exists(),
        "a read-only turn must not create snapshot blobs or trees"
    );
    transaction.commit().await.unwrap();
    assert!(!root.path().join(".koteli/store").exists());
}

#[tokio::test]
async fn a_read_only_turn_cannot_commit_a_write_without_a_snapshot() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"a").unwrap();
    let (_base, workspace, _transaction) = workspace(root.path());
    let transaction =
        WorkspaceTurnTransaction::new(workspace.clone(), TaskId::new(), AgentId::new())
            .without_begin_snapshot();

    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"b")
        .await
        .unwrap();

    let error = transaction.commit().await.unwrap_err();
    assert!(error.contains("not begun"), "{error}");
}

#[tokio::test]
async fn staged_paths_name_every_write_and_delete_until_cleared() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("kept.txt"), b"same").unwrap();
    std::fs::write(root.path().join("gone.txt"), b"doomed").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    assert!(workspace.staged_paths().unwrap().is_empty());

    workspace
        .write_file(Path::new("src/new.rs"), b"new")
        .await
        .unwrap();
    // Rewriting the original bytes is no pending change, but the overlay
    // still answers reads of this path itself.
    workspace
        .write_file(Path::new("kept.txt"), b"same")
        .await
        .unwrap();
    workspace.delete_file(Path::new("gone.txt")).await.unwrap();

    let staged = workspace.staged_paths().unwrap();
    assert_eq!(
        staged,
        vec![
            PathBuf::from("gone.txt"),
            PathBuf::from("kept.txt"),
            Path::new("src").join("new.rs"),
        ]
    );
    assert!(
        workspace
            .pending_changes()
            .unwrap()
            .iter()
            .all(|change| change.path != "kept.txt"),
        "an unchanged rewrite is staged but not pending"
    );

    transaction.rollback().await.unwrap();
    assert!(workspace.staged_paths().unwrap().is_empty());
}

#[tokio::test]
async fn a_commit_underneath_an_unstaged_file_reaches_the_turn_and_its_commit() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("shared.txt"), b"before").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("mine.txt"), b"mine")
        .await
        .unwrap();

    // Another writer — a delegated task — commits a file this turn only read.
    std::fs::write(root.path().join("shared.txt"), b"after").unwrap();

    assert_eq!(
        workspace.read_file(Path::new("shared.txt")).await.unwrap(),
        b"after",
        "an unstaged path reads through to the committed file"
    );
    transaction.commit().await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("shared.txt")).unwrap(),
        b"after"
    );
    assert_eq!(
        std::fs::read(root.path().join("mine.txt")).unwrap(),
        b"mine"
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

async fn apply(
    base: &FilesystemRepository,
    changes: Vec<koteli_shared::event::FileChange>,
) -> Result<(), koteli_shared::error::RepoError> {
    let snapshot = base.snapshot(&[]).await?;
    let id = koteli_shared::id::ProposalId::new();
    base.propose_change(koteli_shared::event::ChangeProposal {
        id,
        task_id: TaskId::new(),
        agent_id: AgentId::new(),
        based_on_snapshot: snapshot.id,
        changes,
        reasoning: "undo".into(),
    })
    .await?;
    base.commit(id).await.map(|_| ())
}

#[tokio::test]
async fn the_inverse_of_a_committed_turn_restores_every_file() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("kept.txt"), b"before").unwrap();
    std::fs::write(root.path().join("gone.txt"), b"deleted bytes").unwrap();
    let (base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("kept.txt"), b"after")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("new/made.txt"), b"made")
        .await
        .unwrap();
    workspace.delete_file(Path::new("gone.txt")).await.unwrap();

    let inverse = workspace.inverse_of_pending().await.unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("kept.txt")).unwrap(),
        b"after"
    );

    apply(&base, inverse).await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("kept.txt")).unwrap(),
        b"before"
    );
    assert_eq!(
        std::fs::read(root.path().join("gone.txt")).unwrap(),
        b"deleted bytes"
    );
    assert!(!root.path().join("new/made.txt").exists());
}

#[tokio::test]
async fn an_inverse_conflicts_once_a_file_moved_on_and_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"a0").unwrap();
    std::fs::write(root.path().join("b.txt"), b"b0").unwrap();
    let (base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"a1")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("b.txt"), b"b1")
        .await
        .unwrap();
    let inverse = workspace.inverse_of_pending().await.unwrap();
    transaction.commit().await.unwrap();

    std::fs::write(root.path().join("b.txt"), b"edited by hand").unwrap();
    let error = apply(&base, inverse).await.unwrap_err();
    assert!(error.to_string().contains("b.txt"), "{error}");
    assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"a1");
    assert_eq!(
        std::fs::read(root.path().join("b.txt")).unwrap(),
        b"edited by hand"
    );
}

#[tokio::test]
async fn the_inverse_refuses_a_base_that_changed_under_the_overlay() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"a0").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"a1")
        .await
        .unwrap();
    std::fs::write(root.path().join("a.txt"), b"someone else").unwrap();
    assert!(workspace.inverse_of_pending().await.is_err());
}

#[tokio::test]
async fn a_rewrite_from_a_stale_read_conflicts_instead_of_erasing_the_newer_edit() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"seen").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    assert_eq!(
        workspace.read_file(Path::new("a.txt")).await.unwrap(),
        b"seen"
    );
    std::fs::write(root.path().join("a.txt"), b"edited by hand").unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"rewritten from what the turn saw")
        .await
        .unwrap();

    let error = transaction.commit().await.unwrap_err();
    assert!(error.contains("a.txt"), "{error}");
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).unwrap(),
        b"edited by hand"
    );
}

#[tokio::test]
async fn a_turn_that_reads_again_edits_the_newer_version() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"seen").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    workspace.read_file(Path::new("a.txt")).await.unwrap();
    std::fs::write(root.path().join("a.txt"), b"committed by a delegated task").unwrap();
    assert_eq!(
        workspace.read_file(Path::new("a.txt")).await.unwrap(),
        b"committed by a delegated task"
    );
    workspace
        .write_file(Path::new("a.txt"), b"edited after reading again")
        .await
        .unwrap();
    // A read of the staged path returns the overlay and keeps the original.
    workspace.read_file(Path::new("a.txt")).await.unwrap();

    transaction.commit().await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).unwrap(),
        b"edited after reading again"
    );
}

#[tokio::test]
async fn a_write_without_a_read_is_based_on_the_file_at_the_write() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"before").unwrap();
    let (_base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();
    std::fs::write(root.path().join("a.txt"), b"edited before the write").unwrap();
    workspace
        .write_file(Path::new("a.txt"), b"blind write")
        .await
        .unwrap();

    transaction.commit().await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("a.txt")).unwrap(),
        b"blind write"
    );
}

#[tokio::test]
async fn unstaged_reads_are_the_files_read_and_left_unchanged_at_their_last_read() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        "read.txt",
        "reread.txt",
        "written.txt",
        "deleted.txt",
        "copied.txt",
    ] {
        std::fs::write(root.path().join(name), name.as_bytes()).unwrap();
    }
    let (_base, workspace, _transaction) = workspace(root.path());

    workspace.read_file(Path::new("read.txt")).await.unwrap();
    workspace.read_file(Path::new("reread.txt")).await.unwrap();
    std::fs::write(root.path().join("reread.txt"), b"newer").unwrap();
    workspace.read_file(Path::new("reread.txt")).await.unwrap();
    workspace.read_file(Path::new("written.txt")).await.unwrap();
    workspace
        .write_file(Path::new("written.txt"), b"edit")
        .await
        .unwrap();
    workspace.read_file(Path::new("deleted.txt")).await.unwrap();
    workspace
        .delete_file(Path::new("deleted.txt"))
        .await
        .unwrap();
    // Not shown to the model, and not there to read.
    workspace
        .read_unrecorded(Path::new("copied.txt"))
        .await
        .unwrap();
    assert!(
        workspace
            .delete_file(Path::new("missing.txt"))
            .await
            .is_err()
    );

    let reads: Vec<_> = workspace
        .unstaged_reads()
        .unwrap()
        .into_iter()
        .map(|read| (read.path, read.hash))
        .collect();
    assert_eq!(
        reads,
        [
            ("read.txt".to_owned(), content_hash(b"read.txt")),
            ("reread.txt".to_owned(), content_hash(b"newer")),
        ]
    );
}

fn staged(path: &str, old: Option<&[u8]>, new: &[u8]) -> koteli_shared::event::FileChange {
    koteli_shared::event::FileChange {
        path: path.into(),
        old_hash: old.map(content_hash),
        new_content: new.to_vec(),
        change_type: if old.is_some() {
            koteli_shared::event::ChangeType::Modify
        } else {
            koteli_shared::event::ChangeType::Create
        },
    }
}

#[tokio::test]
async fn a_staged_sub_task_change_reads_back_and_lands_with_the_overlay_commit() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"before").unwrap();
    let (base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();

    workspace
        .stage(&[
            staged("a.txt", Some(b"before"), b"from child"),
            staged("b.txt", None, b"new from child"),
        ])
        .unwrap();

    assert_eq!(
        workspace.read_file(Path::new("a.txt")).await.unwrap(),
        b"from child"
    );
    assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"before");
    assert!(!root.path().join("b.txt").exists());
    let pending = workspace.pending_changes().unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].old_hash, Some(content_hash(b"before")));

    transaction.commit().await.unwrap();

    assert_eq!(
        base.read_file(Path::new("a.txt")).await.unwrap(),
        b"from child"
    );
    assert_eq!(
        base.read_file(Path::new("b.txt")).await.unwrap(),
        b"new from child"
    );
}

#[tokio::test]
async fn a_staged_change_keeps_the_version_the_sub_task_changed_so_a_moved_file_conflicts() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), b"moved on").unwrap();
    let (base, workspace, transaction) = workspace(root.path());
    transaction.begin().await.unwrap();

    // The sub-task changed "before"; the project holds "moved on" now.
    workspace
        .stage(&[staged("a.txt", Some(b"before"), b"from child")])
        .unwrap();

    assert_eq!(
        workspace.pending_changes().unwrap()[0].old_hash,
        Some(content_hash(b"before"))
    );
    assert!(transaction.commit().await.is_err());
    assert_eq!(
        base.read_file(Path::new("a.txt")).await.unwrap(),
        b"moved on"
    );
}

#[tokio::test]
async fn staging_refuses_a_path_outside_the_project() {
    let root = tempfile::tempdir().unwrap();
    let (_base, workspace, _transaction) = workspace(root.path());

    assert!(
        workspace
            .stage(&[staged("../escape.txt", None, b"x")])
            .is_err()
    );
    assert!(workspace.pending_changes().unwrap().is_empty());
}

#[tokio::test]
async fn an_overlay_keeps_the_version_each_modified_file_was_changed_from() {
    let root = tempfile::tempdir().unwrap();
    let big = vec![b'x'; koteli_core::repository::MERGE_BASE_MAX_BYTES + 1];
    std::fs::write(root.path().join("read_first.txt"), b"v1").unwrap();
    std::fs::write(root.path().join("written_blind.txt"), b"blind").unwrap();
    std::fs::write(root.path().join("big.txt"), &big).unwrap();
    std::fs::write(root.path().join("staged.txt"), b"sub-task base").unwrap();
    std::fs::write(root.path().join("deleted.txt"), b"gone").unwrap();
    std::fs::write(root.path().join("only_read.txt"), b"read").unwrap();
    let (_base, workspace, _transaction) = workspace(root.path());

    // Read at v1; the file moves on outside the overlay before the write.
    workspace
        .read_file(Path::new("read_first.txt"))
        .await
        .unwrap();
    std::fs::write(root.path().join("read_first.txt"), b"v2").unwrap();
    workspace
        .write_file(Path::new("read_first.txt"), b"mine")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("written_blind.txt"), b"mine")
        .await
        .unwrap();
    workspace.read_file(Path::new("big.txt")).await.unwrap();
    workspace
        .write_file(Path::new("big.txt"), b"mine")
        .await
        .unwrap();
    workspace
        .write_file(Path::new("created.txt"), b"new")
        .await
        .unwrap();
    workspace.read_file(Path::new("deleted.txt")).await.unwrap();
    workspace
        .delete_file(Path::new("deleted.txt"))
        .await
        .unwrap();
    workspace
        .read_file(Path::new("only_read.txt"))
        .await
        .unwrap();
    workspace.read_file(Path::new("staged.txt")).await.unwrap();
    workspace
        .stage(&[staged(
            "staged.txt",
            Some(b"sub-task base"),
            b"sub-task edit",
        )])
        .unwrap();

    let bases: Vec<(String, Vec<u8>)> = workspace.change_bases().unwrap().into_iter().collect();
    assert_eq!(
        bases,
        [
            ("read_first.txt".to_owned(), b"v1".to_vec()),
            ("written_blind.txt".to_owned(), b"blind".to_vec()),
        ],
        "the version the change was made from, for modified files that fit"
    );
}
