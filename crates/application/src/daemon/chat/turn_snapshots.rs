//! The snapshots that turns writing in place share, one per turn root
//! (ADR-0025 Decision 3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use koteli_infrastructure::repository::{ProjectSnapshots, SnapshotError};
use koteli_infrastructure::tools::policy_text_in;
use tokio::sync::OnceCell;
use tracing::{info, warn};

use crate::daemon::state::StateRoot;

/// Each turn root's snapshots, opened at its first turn.
///
/// WHY shared: every conversation's turns in one directory snapshot through
/// one git index, and two openers of it would race on git's `index.lock`.
#[derive(Clone, Default)]
pub(crate) struct TurnSnapshots(Arc<Mutex<HashMap<PathBuf, Opening>>>);

/// One root's snapshots, opened once by whichever turn gets there first.
type Opening = Arc<OnceCell<Arc<ProjectSnapshots>>>;

impl TurnSnapshots {
    /// The snapshots of `root`, leaving out what the agent policy of the
    /// project at `project_root` hides there, as that policy is now; `None` without `git`, or when they cannot be
    /// opened, which a log line says.
    pub(crate) async fn for_root(
        &self,
        state: &StateRoot,
        project_root: &Path,
        root: &Path,
    ) -> Option<Arc<ProjectSnapshots>> {
        let excludes = match policy_text_in(project_root, root) {
            Ok(excludes) => excludes,
            Err(error) => {
                warn!(root = %root.display(), %error, "no snapshots for this turn: the agent policy cannot be read; /undo takes back only its file tools' writes");
                return None;
            }
        };
        // WHY a cell per root under a short lock: opening runs `git`, and no
        // lock is held across a subprocess.
        let cell = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(root.to_path_buf())
            .or_default()
            .clone();
        let opened = cell
            .get_or_try_init(|| async {
                let directory = state
                    .open_snapshots_dir(root)
                    .map_err(|error| SnapshotError::Io(std::io::Error::other(error.to_string())))?;
                ProjectSnapshots::open(root, &directory, &excludes)
                    .await
                    .map(Arc::new)
            })
            .await;
        let snapshots = match opened {
            Ok(snapshots) => snapshots.clone(),
            Err(SnapshotError::Unavailable(error)) => {
                info!(%error, "git is not available: /undo takes back only a turn's file tools' writes");
                return None;
            }
            Err(error) => {
                warn!(root = %root.display(), %error, "no snapshots for this turn; /undo takes back only its file tools' writes");
                return None;
            }
        };
        if let Err(error) = snapshots.set_excludes(&excludes).await {
            warn!(root = %root.display(), %error, "no snapshots for this turn: its policy could not be applied");
            return None;
        }
        Some(snapshots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn turns_of_one_root_share_its_snapshots_kept_outside_the_project() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let state = StateRoot::home(home.path());
        let snapshots = TurnSnapshots::default();

        let first = snapshots
            .for_root(&state, project.path(), project.path())
            .await
            .expect("git is available");
        let second = snapshots
            .for_root(&state, project.path(), project.path())
            .await
            .unwrap();

        assert!(Arc::ptr_eq(&first, &second), "one index per root");
        assert!(
            !project.path().join(".git").exists(),
            "nothing in the project"
        );
        let directory = state.open_snapshots_dir(project.path()).unwrap();
        assert!(directory.starts_with(home.path()));
        assert!(directory.join("HEAD").is_file());
        let excludes = std::fs::read_to_string(directory.join("info/exclude")).unwrap();
        assert!(
            excludes.contains(".env") && excludes.contains("target/"),
            "the agent policy is what snapshots leave out: {excludes}"
        );
    }

    /// I-104 S2: a turn's snapshots hold no file its tools may not read, one
    /// an earlier build's snapshots held included.
    #[tokio::test]
    async fn snapshots_of_a_folder_leave_out_what_the_project_hides() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let state = StateRoot::home(home.path());
        let sub = project.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        for name in ["note.md", "private.txt"] {
            std::fs::write(sub.join(name), name).unwrap();
        }
        let held = |snapshots: Arc<ProjectSnapshots>| async move {
            let tree = snapshots.snapshot().await.unwrap();
            let mut held = Vec::new();
            for name in ["note.md", "private.txt"] {
                let content = snapshots.read(&tree, Path::new(name)).await.unwrap();
                held.extend(content.map(|_| name));
            }
            held
        };
        let open = || async {
            TurnSnapshots::default()
                .for_root(&state, project.path(), &sub)
                .await
                .expect("git is available")
        };
        assert_eq!(held(open().await).await, ["note.md", "private.txt"]);

        std::fs::write(project.path().join(".agentignore"), "/sub/private.txt\n").unwrap();

        assert_eq!(held(open().await).await, ["note.md"]);
    }
}
