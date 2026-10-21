//! The checked-out branch of the repository around a directory, read from
//! `HEAD` without running git, for the status bar.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a read `HEAD` stays current; a checkout made outside the TUI
/// shows within this.
const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

/// Characters of a commit id shown for a detached `HEAD`.
const SHORT_ID_LEN: usize = 7;

#[derive(Default)]
pub struct GitHead {
    label: Option<String>,
    read_at: Option<Instant>,
}

impl GitHead {
    /// The branch name, a short commit id when detached, or `None` outside a
    /// repository.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Read `dir`'s `HEAD` again once `REFRESH_INTERVAL` has passed since the
    /// last read; `true` when the label changed.
    pub fn refresh(&mut self, dir: &Path, now: Instant) -> bool {
        if self
            .read_at
            .is_some_and(|read_at| now.duration_since(read_at) < REFRESH_INTERVAL)
        {
            return false;
        }
        self.read_at = Some(now);
        let label = read_head_label(dir);
        let changed = label != self.label;
        self.label = label;
        changed
    }
}

/// The label of the repository `dir` sits in, found by walking up to the
/// nearest `.git`; a linked worktree's `.git` file names its own git dir.
fn read_head_label(dir: &Path) -> Option<String> {
    let git_dir = dir.ancestors().find_map(|ancestor| {
        let dot_git = ancestor.join(".git");
        if dot_git.is_dir() {
            Some(dot_git)
        } else if dot_git.is_file() {
            linked_git_dir(ancestor, &std::fs::read_to_string(&dot_git).ok()?)
        } else {
            None
        }
    })?;
    head_label(&std::fs::read_to_string(git_dir.join("HEAD")).ok()?)
}

/// The git dir a `.git` file in `worktree` points at (`gitdir: <path>`).
fn linked_git_dir(worktree: &Path, dot_git: &str) -> Option<PathBuf> {
    let path = Path::new(dot_git.trim().strip_prefix("gitdir:")?.trim());
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        worktree.join(path)
    })
}

/// A branch for a symbolic `HEAD`, a short id for a detached one.
fn head_label(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        return Some(
            reference
                .strip_prefix("refs/heads/")
                .unwrap_or(reference)
                .to_string(),
        );
    }
    (head.len() >= SHORT_ID_LEN && head.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| head[..SHORT_ID_LEN].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("koteli-git-head-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn head_label_reads_branches_and_detached_ids() {
        assert_eq!(
            head_label("ref: refs/heads/feat/status-bar\n").as_deref(),
            Some("feat/status-bar")
        );
        assert_eq!(
            head_label("9c1e0a4b2f7d3e5a6b8c9d0e1f2a3b4c5d6e7f8a\n").as_deref(),
            Some("9c1e0a4")
        );
        assert_eq!(head_label("garbage"), None);
    }

    #[test]
    fn a_nested_directory_finds_its_repository_and_a_worktree_its_git_dir() {
        let repo = temp_dir("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let nested = repo.join("apps/tui");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(read_head_label(&nested).as_deref(), Some("main"));

        let worktree = temp_dir("worktree");
        let linked = repo.join(".git/worktrees/side");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(linked.join("HEAD"), "ref: refs/heads/side\n").unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", linked.display()),
        )
        .unwrap();
        assert_eq!(read_head_label(&worktree).as_deref(), Some("side"));

        std::fs::remove_dir_all(&repo).ok();
        std::fs::remove_dir_all(&worktree).ok();
    }

    #[test]
    fn refresh_rereads_only_after_the_interval() {
        let repo = temp_dir("refresh");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let mut head = GitHead::default();
        let start = Instant::now();
        assert!(head.refresh(&repo, start));
        assert_eq!(head.label(), Some("main"));

        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/next\n").unwrap();
        assert!(!head.refresh(&repo, start + Duration::from_millis(500)));
        assert_eq!(head.label(), Some("main"));
        assert!(head.refresh(&repo, start + REFRESH_INTERVAL));
        assert_eq!(head.label(), Some("next"));

        std::fs::remove_dir_all(&repo).ok();
    }
}
