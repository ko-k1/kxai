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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::SystemTime;

use ignore::gitignore::Gitignore;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::repository::in_git_repository;
use crate::tools::build_matcher;

/// The largest file a snapshot takes in when it holds no earlier content of
/// it: 16 MiB, the largest file validation's copy of a project takes.
///
/// WHY a cap (ADR-0025 Consequences): measured on I-098 S4b, one untracked
/// 1 GiB file made the first snapshot take 19.8 s and store 1,024 MiB,
/// against 0.007 s and 0.03 MiB without it.
pub const SNAPSHOT_NEW_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// How long a snapshot's objects outlive their use before a prune removes
/// them: a day.
///
/// WHY a day and not at once: a command another conversation runs now in
/// the same project holds its before-snapshot outside the index, and needs
/// it until the command ends; WHY at all: nothing else ever removes them
/// (`gc.auto=0`), and each turn's undo record holds what its `/undo` needs.
pub const SNAPSHOT_PRUNE_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// One snapshot of the project's files: a git tree id, the files over
/// [`SNAPSHOT_NEW_FILE_BYTES`] it left out, and the project's directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotTree {
    id: String,
    left_out: BTreeMap<PathBuf, LeftOut>,
    /// WHY listed apart: git records no directory, so one a command made
    /// could not be told from the user's own (T-509).
    dirs: Arc<BTreeSet<PathBuf>>,
    /// Each file's modification date, which git does not record either;
    /// empty in a git repository ([`in_git_repository`], T-511).
    dates: Arc<BTreeMap<PathBuf, SystemTime>>,
}

/// What a snapshot saw of a file it left out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LeftOut {
    len: u64,
    modified: Option<SystemTime>,
}

impl SnapshotTree {
    /// The tree id, as git names it.
    pub fn as_str(&self) -> &str {
        &self.id
    }

    /// Whether this snapshot left `path` out for its size.
    pub fn left_out(&self, path: &Path) -> bool {
        self.left_out.contains_key(path)
    }

    /// The directories of this snapshot that `earlier` did not have.
    pub fn dirs_made_since(&self, earlier: &SnapshotTree) -> Vec<PathBuf> {
        self.dirs.difference(&earlier.dirs).cloned().collect()
    }

    /// The modification date the file at `path` had, if it was kept.
    pub fn date_of(&self, path: &Path) -> Option<SystemTime> {
        self.dates.get(path).copied()
    }

    /// The files left out of this snapshot or of `earlier` that differ
    /// between the two: changes no snapshot holds.
    pub fn left_out_since(&self, earlier: &SnapshotTree) -> Vec<PathBuf> {
        let changed = self
            .left_out
            .iter()
            .filter(|(path, seen)| earlier.left_out.get(*path) != Some(*seen))
            .map(|(path, _)| path.clone());
        let gone = earlier
            .left_out
            .keys()
            .filter(|path| !self.left_out.contains_key(*path))
            .cloned();
        changed
            .chain(gone)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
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
    /// of one project snapshot through the same index. It holds the excludes
    /// as the agent policy matches them.
    index: tokio::sync::Mutex<Gitignore>,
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
            index: tokio::sync::Mutex::new(Gitignore::empty()),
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
        snapshots.forget_excluded().await?;
        Ok(snapshots)
    }

    /// Drop from the index each file that the excludes name.
    ///
    /// WHY: git leaves out only files it does not hold yet, so one recorded
    /// before a rule named it would be recorded on. WHY only as the snapshots
    /// are opened: between two snapshots a turn compares, a file dropped
    /// would read as deleted.
    async fn forget_excluded(&self) -> Result<(), SnapshotError> {
        let _index = self.index.lock().await;
        let excludes = self.git_dir.join("info/exclude");
        let from = format!("--exclude-from={}", excludes.to_string_lossy());
        let held = self
            .git(
                "ls-files",
                &["ls-files", "--cached", "--ignored", &from, "-z"],
                None,
            )
            .await?;
        if held.is_empty() {
            return Ok(());
        }
        self.git(
            "update-index",
            &["update-index", "--force-remove", "-z", "--stdin"],
            Some(&held),
        )
        .await
        .map(|_| ())
    }

    /// Replace what snapshots leave out, as the agent policy says now.
    pub async fn set_excludes(&self, excludes: &str) -> Result<(), SnapshotError> {
        // WHY under the index lock: a snapshot reading a half-written
        // exclude file would record what the policy hides.
        let mut excluded = self.index.lock().await;
        let info = self.git_dir.join("info");
        tokio::fs::create_dir_all(&info).await?;
        // WHY `.koteli/` always: the project's koteli state is the user's
        // configuration and koteli's own, never a turn's change to undo.
        let text = format!("{excludes}\n/.koteli/\n");
        *excluded = build_matcher(&self.work_tree, &text)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let path = info.join("exclude");
        if tokio::fs::read_to_string(&path).await.ok().as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        tokio::fs::write(path, text).await?;
        Ok(())
    }

    /// Record the project's files as they are now, but each file over
    /// [`SNAPSHOT_NEW_FILE_BYTES`] the snapshots hold nothing of.
    pub async fn snapshot(&self) -> Result<SnapshotTree, SnapshotError> {
        let excluded = self.index.lock().await;
        // WHY beside git: walking the project takes about as long as git's
        // own walk, and nothing changes the project while either runs.
        let listing = {
            let (work_tree, excluded) = (self.work_tree.clone(), excluded.clone());
            tokio::task::spawn_blocking(move || {
                let dated = !in_git_repository(&work_tree);
                listing(&work_tree, excluded, dated)
            })
        };
        // WHY the untracked files only: a file the snapshots already hold
        // has earlier content to restore, and git stores only what changed.
        let untracked = self
            .git(
                "ls-files",
                &["ls-files", "--others", "--exclude-standard", "-z"],
                None,
            )
            .await?;
        let mut left_out = BTreeMap::new();
        let mut pathspecs = b".\0".to_vec();
        for name in untracked
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
        {
            let mut leave_out = || {
                pathspecs.extend_from_slice(b":(exclude,literal)");
                pathspecs.extend_from_slice(name);
                pathspecs.push(0);
            };
            let path = path_of(name);
            // WHY asked again: git heeds the project's `.gitignore` files over
            // the excludes, so a `!` line there would record what the policy
            // hides.
            if excluded
                .matched_path_or_any_parents(&path, name.ends_with(b"/"))
                .is_ignore()
            {
                leave_out();
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(self.work_tree.join(&path)) else {
                continue;
            };
            if meta.is_file() && meta.len() > SNAPSHOT_NEW_FILE_BYTES {
                leave_out();
                left_out.insert(
                    path,
                    LeftOut {
                        len: meta.len(),
                        modified: meta.modified().ok(),
                    },
                );
            }
        }
        self.git(
            "add",
            &[
                "add",
                "--all",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            Some(&pathspecs),
        )
        .await?;
        let tree = self.git("write-tree", &["write-tree"], None).await?;
        let tree = String::from_utf8_lossy(&tree).trim().to_owned();
        if tree.is_empty() || !tree.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(SnapshotError::Git {
                operation: "write-tree".into(),
                detail: format!("not a tree id: {tree:?}"),
            });
        }
        let (dirs, dates) = listing.await.map_err(std::io::Error::other)?;
        Ok(SnapshotTree {
            id: tree,
            left_out,
            dirs: Arc::new(dirs),
            dates: Arc::new(dates),
        })
    }

    /// Remove the objects older than `age` that the index does not hold:
    /// snapshots no running command needs any more (I-098 S7).
    pub async fn prune(&self, age: std::time::Duration) -> Result<(), SnapshotError> {
        let _index = self.index.lock().await;
        let expire = format!("--expire={}.seconds.ago", age.as_secs());
        self.git("prune", &["prune", &expire], None)
            .await
            .map(|_| ())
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
                None,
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
        self.git("cat-file", &["cat-file", "blob", &object], None)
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

    /// Run git with `args`, `input` on its standard input.
    async fn git(
        &self,
        operation: &str,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, SnapshotError> {
        let mut command = self.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        if input.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command
            .spawn()
            .map_err(|error| SnapshotError::Unavailable(error.to_string()))?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input).await?;
        }
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            return Err(SnapshotError::Git {
                operation: operation.into(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(output.stdout)
    }
}

/// The project-relative path git names with `name`'s bytes.
fn path_of(name: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(name))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(name).into_owned())
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// The directories under `root` and, when `dated`, each file's modification
/// date, by their path in it, but what the project's `.gitignore` files or
/// `excluded` hide; a directory that cannot be read has nothing in it.
fn listing(
    root: &Path,
    excluded: Gitignore,
    dated: bool,
) -> (BTreeSet<PathBuf>, BTreeMap<PathBuf, SystemTime>) {
    let base = root.to_path_buf();
    let entries = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .git_ignore(true)
        .require_git(false)
        .filter_entry(move |entry| {
            let Ok(path) = entry.path().strip_prefix(&base) else {
                return false;
            };
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            path.as_os_str().is_empty()
                || ((is_dir || dated)
                    && entry.file_name() != ".git"
                    && !excluded
                        .matched_path_or_any_parents(path, is_dir)
                        .is_ignore())
        })
        .build()
        .filter_map(Result::ok);
    let (mut dirs, mut dates) = (BTreeSet::new(), BTreeMap::new());
    for entry in entries {
        let Ok(path) = entry.path().strip_prefix(root) else {
            continue;
        };
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && !path.as_os_str().is_empty() {
            dirs.insert(path.to_path_buf());
        } else if kind.is_file()
            && let Some(date) = entry.metadata().ok().and_then(|meta| meta.modified().ok())
        {
            dates.insert(path.to_path_buf(), date);
        }
    }
    (dirs, dates)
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

    /// Make `path` under `root` a sparse file of `len` bytes.
    fn sized(root: &Path, path: &str, len: u64) {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(path))
            .unwrap()
            .set_len(len)
            .unwrap();
    }

    /// I-098 S7 (F4): a prune removes what the index no longer holds once
    /// it is older than the age given, and keeps what is newer.
    #[tokio::test]
    async fn a_prune_removes_old_snapshots_the_index_no_longer_holds() {
        let (project, state, snapshots) = opened("").await;
        std::fs::write(project.path().join("a.txt"), "one").unwrap();
        let first = snapshots.snapshot().await.unwrap();
        std::fs::write(project.path().join("a.txt"), "two").unwrap();
        let second = snapshots.snapshot().await.unwrap();
        let objects = || {
            walk_files(&state.path().join("snapshots/objects"))
                .into_iter()
                .filter(|path| !path.to_string_lossy().contains("/info/"))
                .count()
        };
        let before = objects();

        snapshots.prune(SNAPSHOT_PRUNE_AGE).await.unwrap();
        assert_eq!(objects(), before, "a day keeps what was made just now");
        assert_eq!(
            snapshots.read(&first, Path::new("a.txt")).await.unwrap(),
            Some(b"one".to_vec())
        );

        snapshots.prune(std::time::Duration::ZERO).await.unwrap();
        assert!(objects() < before, "nothing was pruned");
        assert_eq!(
            snapshots.read(&first, Path::new("a.txt")).await.unwrap(),
            None,
            "the first snapshot is gone"
        );
        assert_eq!(
            snapshots.read(&second, Path::new("a.txt")).await.unwrap(),
            Some(b"two".to_vec()),
            "what the index holds stays"
        );
        let third = snapshots.snapshot().await.unwrap();
        assert_eq!(third, second, "the next snapshot still works");
    }

    fn walk_files(path: &Path) -> Vec<PathBuf> {
        match std::fs::read_dir(path) {
            Ok(entries) => entries
                .flatten()
                .flat_map(|entry| walk_files(&entry.path()))
                .collect(),
            Err(_) if path.is_file() => vec![path.to_path_buf()],
            Err(_) => Vec::new(),
        }
    }

    /// The cap (ADR-0025 Consequences): a file over it that no snapshot
    /// holds is left out, and a change to it is named; a file the
    /// snapshots hold is kept whatever it grows to.
    #[tokio::test]
    async fn a_new_file_over_the_cap_is_left_out_and_its_change_named() {
        let (project, _state, snapshots) = opened("").await;
        let over = SNAPSHOT_NEW_FILE_BYTES + 1;
        std::fs::write(project.path().join("held.txt"), "held\n").unwrap();
        sized(project.path(), "data.bin", over);

        let first = snapshots.snapshot().await.unwrap();

        assert!(first.left_out(Path::new("data.bin")));
        assert_eq!(
            snapshots.read(&first, Path::new("data.bin")).await.unwrap(),
            None
        );
        assert_eq!(
            snapshots.read(&first, Path::new("held.txt")).await.unwrap(),
            Some(b"held\n".to_vec())
        );
        let unchanged = snapshots.snapshot().await.unwrap();
        assert!(unchanged.left_out_since(&first).is_empty());

        sized(project.path(), "data.bin", over + 1);
        sized(project.path(), "held.txt", over);
        let grown = snapshots.snapshot().await.unwrap();

        assert_eq!(
            grown.left_out_since(&unchanged),
            [PathBuf::from("data.bin")]
        );
        assert_eq!(
            snapshots
                .read(&grown, Path::new("held.txt"))
                .await
                .unwrap()
                .map(|bytes| bytes.len() as u64),
            Some(over),
            "a held file is kept past the cap"
        );

        std::fs::remove_file(project.path().join("data.bin")).unwrap();
        let removed = snapshots.snapshot().await.unwrap();
        assert_eq!(removed.left_out_since(&grown), [PathBuf::from("data.bin")]);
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

    /// I-104 S5: git ranks a project's `.gitignore` above the excludes, so a
    /// `!` line there, as a list of what is allowed has, showed it a file
    /// the agent policy hides.
    #[tokio::test]
    async fn a_gitignore_exception_records_nothing_the_excludes_name() {
        let (project, _state, snapshots) = opened("private.txt\n.env\n!kept.log\n").await;
        for (path, text) in [
            (".gitignore", "*\n!*/\n!*.txt\n!.env\n"),
            (".env", "SECRET=1"),
            ("private.txt", "hidden"),
            ("sub/private.txt", "hidden"),
            ("sub/shown.txt", "shown"),
            // An exception of the excludes shows nothing git ignores either.
            ("kept.log", "ignored"),
        ] {
            let full = project.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        let tree = snapshots.snapshot().await.unwrap();
        let held = snapshots
            .git("ls-files", &["ls-files", "--cached"], None)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(held).unwrap(), "sub/shown.txt\n");
        assert!(!tree.left_out(Path::new("private.txt")));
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
