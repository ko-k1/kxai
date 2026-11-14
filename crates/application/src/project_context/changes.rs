//! Working-tree changes and per-file diffs for an interactive client's
//! changes view.
//!
//! WHY here: like the mention list, a client needs git's view of the user's
//! checkout without owning process or path handling. The agent-ignore
//! policy that hides a path from mentions hides it from this view too, and
//! a diff is only ever produced for a path git itself just reported, so no
//! client-supplied string reaches git as a path or an option.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{ProjectContext, slash_path};

/// Largest diff text returned for one file.
///
/// WHY: a generated or vendored file can change by megabytes; the client
/// renders the diff in a sidebar, where the first screens are what matter.
pub const MAX_DIFF_BYTES: usize = 256 * 1024;

/// Most changed paths reported.
///
/// WHY: a checkout with a fresh build directory that is not git-ignored can
/// report hundreds of thousands of untracked files.
pub const MAX_CHANGES: usize = 10_000;

/// How a path differs from `HEAD`, from `git status`'s two status letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    /// Unmerged: both sides changed it during a merge or rebase.
    Conflicted,
    Untracked,
}

impl ChangeKind {
    /// The one- or two-letter marker `git status --short` shows.
    pub fn marker(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::TypeChanged => "T",
            Self::Conflicted => "U",
            Self::Untracked => "??",
        }
    }
}

/// One changed path below the context's root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkingTreeChange {
    /// Path relative to the context's root, `/`-separated.
    pub target: String,
    pub kind: ChangeKind,
}

/// A file's diff against `HEAD` (an untracked file's against nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub target: String,
    /// Unified diff text, at most `MAX_DIFF_BYTES`, cut at a line end.
    pub text: String,
    /// The diff was longer than `MAX_DIFF_BYTES`.
    pub truncated: bool,
}

/// Why changes or a diff could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChangesError {
    /// The root is not inside a git work tree.
    #[error("not a git repository")]
    NotARepository,
    /// The path is not among the current changes (or is agent-ignored).
    #[error("{0} is not a changed file")]
    NotChanged(String),
    /// git could not be run or failed.
    #[error("git failed: {0}")]
    Git(String),
}

impl ProjectContext {
    /// Every changed path below the root that the agent-ignore policy
    /// allows, sorted by path; at most `MAX_CHANGES`.
    pub fn working_tree_changes(&self) -> Result<Vec<WorkingTreeChange>, ChangesError> {
        let prefix = self.repository_prefix()?;
        // WHY porcelain v1 with -z: its paths are always relative to the
        // repository root and NUL-separated, so names with spaces, quotes,
        // or newlines parse without unquoting.
        let output = self.git_output(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--",
            ".",
        ])?;
        let mut changes = Vec::new();
        for record in output.split(|byte| *byte == 0) {
            if record.len() < 4 {
                continue;
            }
            let Ok(record) = std::str::from_utf8(record) else {
                continue;
            };
            let (status, path) = record.split_at(3);
            let Some(relative) = path.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let relative = Path::new(relative);
            if !self.policy_allows(relative, false) || self.entry_ignored(relative) {
                continue;
            }
            let target = slash_path(relative);
            if target.is_empty() {
                continue;
            }
            changes.push(WorkingTreeChange {
                target,
                kind: change_kind(&status[..2]),
            });
            if changes.len() == MAX_CHANGES {
                break;
            }
        }
        changes.sort();
        changes.dedup_by(|a, b| a.target == b.target);
        Ok(changes)
    }

    /// The diff of `target`, which must be one of `working_tree_changes`.
    pub fn file_diff(&self, target: &str) -> Result<FileDiff, ChangesError> {
        let change = self
            .working_tree_changes()?
            .into_iter()
            .find(|change| change.target == target)
            .ok_or_else(|| ChangesError::NotChanged(target.to_string()))?;
        // WHY the reported target, not the argument: it is git's own path,
        // re-joined from normal components, and always follows `--`.
        let path = change.target.as_str();
        let (bytes, truncated) = match change.kind {
            ChangeKind::Untracked => {
                // `--no-index` exits 1 when the files differ, which they do.
                self.git_bounded(
                    &["diff", "--no-color", "--no-ext-diff", "--no-index", "--"],
                    &[null_device(), path],
                    &[0, 1],
                )?
            }
            _ if self.has_head() => self.git_bounded(
                &["diff", "--no-color", "--no-ext-diff", "HEAD", "--"],
                &[path],
                &[0],
            )?,
            // A repository with no commit yet: the staged content is the
            // whole change.
            _ => self.git_bounded(
                &["diff", "--no-color", "--no-ext-diff", "--cached", "--"],
                &[path],
                &[0],
            )?,
        };
        Ok(FileDiff {
            target: change.target,
            text: String::from_utf8_lossy(&bytes).into_owned(),
            truncated,
        })
    }

    /// The root's path below the repository root, `/`-terminated or empty.
    fn repository_prefix(&self) -> Result<String, ChangesError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["rev-parse", "--show-prefix"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| ChangesError::Git(error.to_string()))?;
        if !output.status.success() {
            return Err(ChangesError::NotARepository);
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string())
    }

    fn has_head(&self) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn git_output(&self, args: &[&str]) -> Result<Vec<u8>, ChangesError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| ChangesError::Git(error.to_string()))?;
        if !output.status.success() {
            return Err(ChangesError::Git(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        Ok(output.stdout)
    }

    /// Run git and read at most `MAX_DIFF_BYTES` of its output, stopping it
    /// once the cap is passed; `true` when output was cut.
    fn git_bounded(
        &self,
        args: &[&str],
        paths: &[&str],
        ok_codes: &[i32],
    ) -> Result<(Vec<u8>, bool), ChangesError> {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .args(paths)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| ChangesError::Git(error.to_string()))?;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .map(|stdout| {
                stdout
                    .take(MAX_DIFF_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .transpose();
        let truncated = bytes.len() > MAX_DIFF_BYTES;
        if truncated {
            // WHY kill: git may still be writing a huge diff into a pipe no
            // one reads; waiting would block forever.
            if let Err(error) = child.kill() {
                tracing::debug!(%error, "git diff exited before it was stopped");
            }
        }
        let status = child
            .wait()
            .map_err(|error| ChangesError::Git(error.to_string()))?;
        read.map_err(|error| ChangesError::Git(error.to_string()))?;
        if !truncated && !status.code().is_some_and(|code| ok_codes.contains(&code)) {
            return Err(ChangesError::Git(format!("git diff exited with {status}")));
        }
        if truncated {
            bytes.truncate(MAX_DIFF_BYTES);
            if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
                bytes.truncate(end + 1);
            }
        }
        Ok((bytes, truncated))
    }
}

fn change_kind(status: &str) -> ChangeKind {
    let mut letters = status.chars();
    let (index, worktree) = (letters.next().unwrap_or(' '), letters.next().unwrap_or(' '));
    match (index, worktree) {
        ('?', _) => ChangeKind::Untracked,
        ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => ChangeKind::Conflicted,
        ('D', _) | (_, 'D') => ChangeKind::Deleted,
        ('A', _) => ChangeKind::Added,
        ('R', _) => ChangeKind::Renamed,
        ('C', _) => ChangeKind::Copied,
        ('T', _) | (_, 'T') => ChangeKind::TypeChanged,
        _ => ChangeKind::Modified,
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=koteli-test",
                "-c",
                "user.email=koteli-test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(root: &Path, path: &str, contents: &str) {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, contents).unwrap();
    }

    /// A repository with one commit of `keep.txt`, `gone.txt`, and
    /// `sub/inner.txt`.
    fn repository() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q"]);
        write(root.path(), "keep.txt", "one\ntwo\n");
        write(root.path(), "gone.txt", "bye\n");
        write(root.path(), "sub/inner.txt", "inner\n");
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-q", "-m", "init"]);
        root
    }

    fn change(target: &str, kind: ChangeKind) -> WorkingTreeChange {
        WorkingTreeChange {
            target: target.into(),
            kind,
        }
    }

    #[test]
    fn changes_report_modified_added_deleted_and_untracked_paths() {
        let root = repository();
        write(root.path(), "keep.txt", "one\nTWO\n");
        std::fs::remove_file(root.path().join("gone.txt")).unwrap();
        write(root.path(), "staged.txt", "new\n");
        git(root.path(), &["add", "staged.txt"]);
        write(root.path(), "fresh dir/new file.txt", "hello\n");

        let changes = ProjectContext::new(root.path())
            .working_tree_changes()
            .unwrap();

        assert_eq!(
            changes,
            vec![
                change("fresh dir/new file.txt", ChangeKind::Untracked),
                change("gone.txt", ChangeKind::Deleted),
                change("keep.txt", ChangeKind::Modified),
                change("staged.txt", ChangeKind::Added),
            ]
        );
    }

    #[test]
    fn changes_are_relative_to_a_root_below_the_repository_root() {
        let root = repository();
        write(root.path(), "keep.txt", "changed\n");
        write(root.path(), "sub/inner.txt", "changed\n");

        let changes = ProjectContext::new(root.path().join("sub"))
            .working_tree_changes()
            .unwrap();

        assert_eq!(changes, vec![change("inner.txt", ChangeKind::Modified)]);
    }

    #[test]
    fn agent_ignored_paths_are_left_out() {
        let root = repository();
        write(root.path(), ".koteli/.agentignore", "secret.txt\n");
        write(root.path(), "secret.txt", "token\n");
        write(root.path(), "keep.txt", "changed\n");

        let targets: Vec<String> = ProjectContext::new(root.path())
            .working_tree_changes()
            .unwrap()
            .into_iter()
            .map(|change| change.target)
            .collect();

        assert!(targets.contains(&"keep.txt".to_string()), "{targets:?}");
        assert!(!targets.contains(&"secret.txt".to_string()), "{targets:?}");
    }

    #[test]
    fn a_directory_outside_git_is_not_a_repository() {
        let root = tempfile::tempdir().unwrap();
        let context = ProjectContext::new(root.path());

        assert_eq!(
            context.working_tree_changes(),
            Err(ChangesError::NotARepository)
        );
    }

    #[test]
    fn file_diff_shows_the_change_against_head() {
        let root = repository();
        write(root.path(), "keep.txt", "one\nTWO\n");

        let diff = ProjectContext::new(root.path())
            .file_diff("keep.txt")
            .unwrap();

        assert!(!diff.truncated);
        assert!(diff.text.contains("-two\n+TWO\n"), "{}", diff.text);
    }

    #[test]
    fn file_diff_of_an_untracked_file_adds_every_line() {
        let root = repository();
        write(root.path(), "new.txt", "a\nb\n");

        let diff = ProjectContext::new(root.path())
            .file_diff("new.txt")
            .unwrap();

        assert!(diff.text.contains("+a\n+b\n"), "{}", diff.text);
    }

    #[test]
    fn file_diff_refuses_a_path_that_is_not_a_change() {
        let root = repository();
        write(root.path(), "keep.txt", "changed\n");
        let context = ProjectContext::new(root.path());

        for target in ["sub/inner.txt", "../outside.txt", "--output=/tmp/x"] {
            assert_eq!(
                context.file_diff(target),
                Err(ChangesError::NotChanged(target.to_string())),
                "{target}"
            );
        }
    }

    #[test]
    fn a_large_diff_is_cut_at_a_line_end_and_marked_truncated() {
        let root = repository();
        let line = "x".repeat(99) + "\n";
        write(
            root.path(),
            "keep.txt",
            &line.repeat(MAX_DIFF_BYTES / 100 + 100),
        );

        let diff = ProjectContext::new(root.path())
            .file_diff("keep.txt")
            .unwrap();

        assert!(diff.truncated);
        assert!(diff.text.len() <= MAX_DIFF_BYTES);
        assert!(diff.text.ends_with('\n'));
    }

    #[test]
    fn status_letters_map_to_change_kinds() {
        for (status, kind) in [
            (" M", ChangeKind::Modified),
            ("M ", ChangeKind::Modified),
            ("MM", ChangeKind::Modified),
            ("A ", ChangeKind::Added),
            ("AM", ChangeKind::Added),
            (" D", ChangeKind::Deleted),
            ("D ", ChangeKind::Deleted),
            ("R ", ChangeKind::Renamed),
            ("C ", ChangeKind::Copied),
            (" T", ChangeKind::TypeChanged),
            ("UU", ChangeKind::Conflicted),
            ("AA", ChangeKind::Conflicted),
            ("DD", ChangeKind::Conflicted),
            ("??", ChangeKind::Untracked),
        ] {
            assert_eq!(change_kind(status), kind, "{status:?}");
        }
    }
}
