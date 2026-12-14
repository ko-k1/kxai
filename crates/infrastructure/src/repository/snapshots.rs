//! Snapshots of a project's files in a git directory of koteli's own
//! (ADR-0025 Decision 3), so a turn that writes in place can be taken back.
//!
//! WHY git and not koteli's content store: git's index skips a file whose
//! size and time have not changed, so an unchanged snapshot costs a few
//! milliseconds (9 ms on this repository's 1,148 files, against 0.55 s for
//! the first). opencode and Kilo snapshot the same way.
//!
//! WHY a directory of its own: the project's `.git` is the user's, and the
//! project need not be a repository at all. The work tree is the project; the
//! git directory, its index, and its objects live under koteli's runtime.
//!
//! WHY no user or system git configuration: a clean filter (Git LFS) would
//! store pointers instead of the bytes to restore, and `core.autocrlf` would
//! store other bytes than the file holds.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

/// One snapshot of the project's files: a git tree id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotTree(String);

impl SnapshotTree {
    /// The tree id, as git names it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How a path differs between two snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SnapshotChange {
    Added,
    Modified,
    Deleted,
}

/// Why snapshots could not be taken or read.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    /// `git` could not be started: snapshots are unavailable on this host.
    #[error("git is not available: {0}")]
    Unavailable(String),
    #[error("git {operation} failed: {detail}")]
    Git { operation: String, detail: String },
    #[error("snapshot directory: {0}")]
    Io(#[from] std::io::Error),
}

/// The project's snapshots: `work_tree` recorded into `git_dir`.
#[derive(Debug)]
pub struct ProjectSnapshots {
    git_dir: PathBuf,
    work_tree: PathBuf,
    /// INVARIANT: one git command over the index at a time, since two turns
    /// of one project snapshot through the same index.
    index: tokio::sync::Mutex<()>,
}

impl ProjectSnapshots {
    /// Open, creating if needed, the snapshots of `work_tree` in `git_dir`,
    /// leaving out what `excludes` names (gitignore syntax) besides what the
    /// project's own `.gitignore` files do.
    pub async fn open(
        work_tree: &Path,
        git_dir: &Path,
        excludes: &str,
    ) -> Result<Self, SnapshotError> {
        let snapshots = Self {
            git_dir: git_dir.to_path_buf(),
            work_tree: work_tree.to_path_buf(),
            index: tokio::sync::Mutex::new(()),
        };
        if !git_dir.join("HEAD").is_file() {
            tokio::fs::create_dir_all(git_dir).await?;
            // WHY without the work tree: `git init` refuses `--work-tree`.
            let output = Command::new("git")
                .args(["init", "--bare", "--quiet"])
                .arg(git_dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", null_device())
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .stdin(Stdio::null())
                .output()
                .await
                .map_err(|error| SnapshotError::Unavailable(error.to_string()))?;
            if !output.status.success() {
                return Err(SnapshotError::Git {
                    operation: "init".into(),
                    detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
        }
        snapshots.set_excludes(excludes).await?;
        Ok(snapshots)
    }

    /// Replace what snapshots leave out, as the agent policy says now.
    pub async fn set_excludes(&self, excludes: &str) -> Result<(), SnapshotError> {
        // WHY under the index lock: a snapshot reading a half-written
        // exclude file would record what the policy hides.
        let _index = self.index.lock().await;
        let info = self.git_dir.join("info");
        tokio::fs::create_dir_all(&info).await?;
        // WHY `.koteli/` always: the project's koteli state is the user's
        // configuration and koteli's own, never a turn's change to undo.
        let text = format!("{excludes}\n/.koteli/\n");
        let path = info.join("exclude");
        if tokio::fs::read_to_string(&path).await.ok().as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        tokio::fs::write(path, text).await?;
        Ok(())
    }

    /// Record the project's files as they are now.
    pub async fn snapshot(&self) -> Result<SnapshotTree, SnapshotError> {
        let _index = self.index.lock().await;
        self.git("add", &["add", "--all", "."]).await?;
        let tree = self.git("write-tree", &["write-tree"]).await?;
        let tree = String::from_utf8_lossy(&tree).trim().to_owned();
        if tree.is_empty() || !tree.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(SnapshotError::Git {
                operation: "write-tree".into(),
                detail: format!("not a tree id: {tree:?}"),
            });
        }
        Ok(SnapshotTree(tree))
    }

    /// Each path that differs between `from` and `to`, project-relative.
    pub async fn changes(
        &self,
        from: &SnapshotTree,
        to: &SnapshotTree,
    ) -> Result<Vec<(PathBuf, SnapshotChange)>, SnapshotError> {
        if from == to {
            return Ok(Vec::new());
        }
        let out = self
            .git(
                "diff-tree",
                &[
                    "diff-tree",
                    "-r",
                    "-z",
                    "--no-renames",
                    "--name-status",
                    from.as_str(),
                    to.as_str(),
                ],
            )
            .await?;
        let mut fields = out
            .split(|byte| *byte == 0)
            .filter(|field| !field.is_empty());
        let mut changes = Vec::new();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            let change = match status.first() {
                Some(b'A') => SnapshotChange::Added,
                Some(b'D') => SnapshotChange::Deleted,
                // WHY modified for a type change too: a file that became a
                // link is restored by writing its earlier bytes back.
                _ => SnapshotChange::Modified,
            };
            changes.push((
                PathBuf::from(String::from_utf8_lossy(path).into_owned()),
                change,
            ));
        }
        Ok(changes)
    }

    /// The content `path` held in `tree`, or `None` when it held no file there.
    pub async fn read(
        &self,
        tree: &SnapshotTree,
        path: &Path,
    ) -> Result<Option<Vec<u8>>, SnapshotError> {
        let path = path.to_string_lossy().replace('\\', "/");
        let object = format!("{}:{path}", tree.as_str());
        let exists = self
            .command(&["cat-file", "-e", &object])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|error| SnapshotError::Unavailable(error.to_string()))?;
        if !exists.success() {
            return Ok(None);
        }
        self.git("cat-file", &["cat-file", "blob", &object])
            .await
            .map(Some)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.work_tree)
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.safecrlf=false",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.quotepath=false",
                "-c",
                "gc.auto=0",
            ])
            .args(args)
            .current_dir(&self.work_tree)
            .env("GIT_INDEX_FILE", self.git_dir.join("index"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }

    async fn git(&self, operation: &str, args: &[&str]) -> Result<Vec<u8>, SnapshotError> {
        let output = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|error| SnapshotError::Unavailable(error.to_string()))?;
        if !output.status.success() {
            return Err(SnapshotError::Git {
                operation: operation.into(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(output.stdout)
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn opened(excludes: &str) -> (tempfile::TempDir, tempfile::TempDir, ProjectSnapshots) {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let snapshots =
            ProjectSnapshots::open(project.path(), &state.path().join("snapshots"), excludes)
                .await
                .unwrap();
        (project, state, snapshots)
    }

    #[tokio::test]
    async fn a_snapshot_names_what_changed_and_keeps_what_each_file_held() {
        let (project, _state, snapshots) = opened("").await;
        std::fs::write(project.path().join("kept.txt"), "one").unwrap();
        std::fs::write(project.path().join("gone.txt"), "old").unwrap();
        let before = snapshots.snapshot().await.unwrap();
        assert_eq!(
            snapshots.snapshot().await.unwrap(),
            before,
            "nothing changed"
        );

        std::fs::write(project.path().join("kept.txt"), "two").unwrap();
        std::fs::remove_file(project.path().join("gone.txt")).unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        std::fs::write(project.path().join("src/new.rs"), "fn new() {}").unwrap();
        let after = snapshots.snapshot().await.unwrap();

        let mut changes = snapshots.changes(&before, &after).await.unwrap();
        changes.sort();
        assert_eq!(
            changes,
            [
                (PathBuf::from("gone.txt"), SnapshotChange::Deleted),
                (PathBuf::from("kept.txt"), SnapshotChange::Modified),
                (PathBuf::from("src/new.rs"), SnapshotChange::Added),
            ]
        );
        let kept = Path::new("kept.txt");
        assert_eq!(
            snapshots.read(&before, kept).await.unwrap().as_deref(),
            Some(&b"one"[..])
        );
        assert_eq!(
            snapshots.read(&after, kept).await.unwrap().as_deref(),
            Some(&b"two"[..])
        );
        assert_eq!(
            snapshots.read(&after, Path::new("gone.txt")).await.unwrap(),
            None
        );
        assert_eq!(
            snapshots
                .read(&before, Path::new("src/new.rs"))
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn excluded_and_gitignored_files_are_never_recorded() {
        let (project, _state, snapshots) = opened(".env\ntarget/\n").await;
        std::fs::write(project.path().join(".gitignore"), "/build/\n").unwrap();
        let before = snapshots.snapshot().await.unwrap();
        for (path, text) in [
            (".env", "SECRET=1"),
            ("target/debug/out", "built"),
            ("build/out", "built"),
            (".koteli/koteli.toml", "[router]"),
            ("src/lib.rs", "pub fn f() {}"),
        ] {
            let full = project.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        let after = snapshots.snapshot().await.unwrap();
        let changes = snapshots.changes(&before, &after).await.unwrap();
        assert_eq!(
            changes,
            [(PathBuf::from("src/lib.rs"), SnapshotChange::Added)]
        );
        assert_eq!(
            snapshots.read(&after, Path::new(".env")).await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn the_projects_own_git_repository_is_left_as_it_was() {
        let (project, _state, snapshots) = opened("").await;
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(project.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", null_device())
                .output()
                .unwrap()
        };
        git(&["init", "--quiet"]);
        std::fs::write(project.path().join("a.txt"), "a").unwrap();
        snapshots.snapshot().await.unwrap();
        let status = git(&["status", "--porcelain"]);
        assert_eq!(
            String::from_utf8_lossy(&status.stdout),
            "?? a.txt\n",
            "nothing staged in the user's index"
        );
    }

    #[tokio::test]
    async fn a_snapshot_directory_is_reopened_with_what_it_held() {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("snapshots");
        std::fs::write(project.path().join("a.txt"), "first").unwrap();
        let first = ProjectSnapshots::open(project.path(), &dir, "")
            .await
            .unwrap();
        let tree = first.snapshot().await.unwrap();
        drop(first);
        std::fs::write(project.path().join("a.txt"), "second").unwrap();
        let again = ProjectSnapshots::open(project.path(), &dir, "")
            .await
            .unwrap();
        assert_eq!(
            again
                .read(&tree, Path::new("a.txt"))
                .await
                .unwrap()
                .as_deref(),
            Some(&b"first"[..])
        );
    }
}
