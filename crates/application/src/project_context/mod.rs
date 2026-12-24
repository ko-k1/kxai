//! Repository context for interactive clients: traversal, path containment,
//! and prompt attachments.
//!
//! WHY: a chat client needs the user's project on disk (mention autocomplete,
//! `@file` attachments) but must not own the adapters that reach it. This
//! module composes the infrastructure resolver and ignore policy so a client
//! names the capability instead of assembling it, and so the byte budgets that
//! keep an attachment inside the context window live next to the reads they
//! bound rather than in one client's view layer.

mod attachment;
mod changes;

pub use attachment::Attachment;
pub(crate) use attachment::attached_file;
pub use changes::{
    ChangeKind, ChangesError, FileDiff, MAX_CHANGES, MAX_DIFF_BYTES, WorkingTreeChange,
};

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use globset::GlobSet;
use koteli_infrastructure::project_path::ProjectPathResolver;
use koteli_infrastructure::tools::{
    AgentIgnoreError, AgentIgnorePolicy, load_agentignore, visit_repository,
};

/// Upper bound on files reported by the traversal fallback.
///
/// WHY: the git fast path is already bounded by the index, but a bare
/// directory walk is not; without this a mention list in a generated or
/// vendored tree would grow until the client ran out of memory.
const MAX_FALLBACK_FILES: usize = 100_000;

/// A repository path a client may offer for completion or attach to a turn.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RepositoryEntry {
    /// Repository-relative path, always `/`-separated and without a trailing
    /// separator. Presentation (labels, ranking, a trailing `/`) is the
    /// client's concern.
    pub target: String,
    /// Whether the entry is a directory.
    pub is_directory: bool,
}

/// Read-only access to a project checkout, filtered by the agent-ignore policy.
pub struct ProjectContext {
    root: PathBuf,
    resolver: Option<ProjectPathResolver>,
    ignore_set: Option<GlobSet>,
    policy: Result<AgentIgnorePolicy, AgentIgnoreError>,
}

impl ProjectContext {
    /// Compose a context over `root`.
    ///
    /// A root that cannot be resolved or a policy that fails to load leaves the
    /// context usable but empty rather than failing construction: an
    /// unreadable project must not stop a chat client from starting.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let resolver = ProjectPathResolver::new(&root).ok();
        let ignore_set = load_agentignore(&root);
        let policy = AgentIgnorePolicy::load(&root);
        Self {
            root,
            resolver,
            ignore_set,
            policy,
        }
    }

    /// Every allowed file and directory, deduplicated and deterministically
    /// ordered.
    ///
    /// Prefers `git ls-files` because it already applies the repository's own
    /// ignore rules; falls back to a bounded walk when the root is not a git
    /// checkout.
    pub fn entries(&self) -> Vec<RepositoryEntry> {
        let mut entries = BTreeSet::new();
        if let Some(files) = git_repository_files(&self.root) {
            for relative in files {
                self.add_file_entry(&mut entries, &relative);
            }
        } else if let Some(resolver) = &self.resolver {
            let mut files = 0;
            if let Err(error) = visit_repository(
                resolver,
                Path::new("."),
                &self.ignore_set,
                |relative, is_directory| {
                    if !self.policy_allows(relative, is_directory) {
                        return true;
                    }
                    if is_directory {
                        insert_entry(&mut entries, relative, true);
                        return true;
                    }
                    if files == MAX_FALLBACK_FILES {
                        return false;
                    }
                    files += 1;
                    insert_entry(&mut entries, relative, false);
                    true
                },
            ) {
                tracing::debug!(%error, "repository traversal stopped");
            }
        }
        entries.into_iter().collect()
    }

    /// Add a git-reported file and each ancestor directory that is still
    /// allowed, stopping at the first ancestor the policy or resolver rejects.
    fn add_file_entry(&self, entries: &mut BTreeSet<RepositoryEntry>, relative: &Path) {
        if !self.policy_allows(relative, false)
            || self.entry_ignored(relative)
            || self.validated_repository_path(relative).is_none()
        {
            return;
        }
        insert_entry(entries, relative, false);
        let mut parent = relative.parent();
        while let Some(path) = parent.filter(|path| !path.as_os_str().is_empty()) {
            if !self.policy_allows(path, true)
                || self.entry_ignored(path)
                || self.validated_repository_path(path).is_none()
            {
                break;
            }
            insert_entry(entries, path, true);
            parent = path.parent();
        }
    }

    fn validated_repository_path(&self, relative: &Path) -> Option<PathBuf> {
        if !self.policy_allows(relative, false) {
            return None;
        }
        self.resolver.as_ref()?.resolve_existing(relative).ok()
    }

    fn policy_allows(&self, relative: &Path, is_directory: bool) -> bool {
        self.policy
            .as_ref()
            .is_ok_and(|policy| policy.allows(relative, is_directory))
    }

    /// Hide agent-ignored paths plus the directories that hold koteli's own
    /// state, which are noise in a mention list and never useful as context.
    fn entry_ignored(&self, relative: &Path) -> bool {
        if relative.starts_with(".git")
            || relative.starts_with(Path::new(".koteli/store"))
            || relative.starts_with(Path::new(".koteli/session"))
        {
            return true;
        }
        relative.ancestors().any(|path| {
            self.ignore_set.as_ref().is_some_and(|set| {
                set.is_match(path) || set.is_match(format!("{}/", slash_path(path)))
            })
        })
    }
}

fn insert_entry(entries: &mut BTreeSet<RepositoryEntry>, relative: &Path, is_directory: bool) {
    let target = slash_path(relative);
    if target.is_empty() {
        return;
    }
    entries.insert(RepositoryEntry {
        target,
        is_directory,
    });
}

fn git_repository_files(root: &Path) -> Option<Vec<PathBuf>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output()
        .ok()?;
    output.status.success().then(|| {
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .filter_map(|path| std::str::from_utf8(path).ok())
            .map(PathBuf::from)
            .collect()
    })
}

/// Normalize to `/`-separated form, dropping non-`Normal` components so a
/// traversal artifact such as `./` or `..` can never reach a prompt.
fn slash_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, contents) in files {
            let full = root.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, contents).unwrap();
        }
        root
    }

    fn targets(context: &ProjectContext) -> Vec<String> {
        context
            .entries()
            .into_iter()
            .map(|entry| entry.target)
            .collect()
    }

    #[test]
    fn entries_report_files_and_their_ancestor_directories() {
        let root = project(&[("src/app/main.rs", "fn main() {}")]);
        let context = ProjectContext::new(root.path());

        let targets = targets(&context);

        assert!(targets.contains(&"src/app/main.rs".to_string()));
        assert!(targets.contains(&"src".to_string()));
        assert!(targets.contains(&"src/app".to_string()));
    }

    #[test]
    fn directories_are_marked_and_files_are_not() {
        let root = project(&[("src/lib.rs", "")]);
        let context = ProjectContext::new(root.path());

        let entries = context.entries();

        assert!(
            entries
                .iter()
                .any(|entry| entry.target == "src" && entry.is_directory)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.target == "src/lib.rs" && !entry.is_directory)
        );
    }

    #[test]
    fn koteli_state_directories_never_reach_a_mention_list() {
        let root = project(&[
            ("src/lib.rs", ""),
            (".koteli/store/blob", "x"),
            (".koteli/session/turn.json", "{}"),
        ]);
        let context = ProjectContext::new(root.path());

        let targets = targets(&context);

        assert!(targets.contains(&"src/lib.rs".to_string()));
        assert!(
            !targets
                .iter()
                .any(|target| target.starts_with(".koteli/store"))
        );
        assert!(
            !targets
                .iter()
                .any(|target| target.starts_with(".koteli/session"))
        );
    }

    #[test]
    fn agentignore_patterns_and_git_internals_are_hidden_from_entries() {
        let root = project(&[
            ("visible dir/file name.rs", "ok"),
            ("ignored/no.rs", "no"),
            (".git/secret", "no"),
            (".koteli/.agentignore", "ignored/\n"),
        ]);
        let context = ProjectContext::new(root.path());

        let targets = targets(&context);

        // Spaces survive normalization; they are ordinary path characters.
        assert!(targets.contains(&"visible dir/file name.rs".to_string()));
        assert!(!targets.iter().any(|target| target.starts_with("ignored")));
        assert!(!targets.iter().any(|target| target.starts_with(".git")));
    }

    #[test]
    fn an_unreadable_root_yields_no_entries_instead_of_failing() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("does-not-exist");

        let context = ProjectContext::new(&missing);

        assert!(context.entries().is_empty());
    }

    #[test]
    fn traversal_artifacts_are_dropped_from_normalized_targets() {
        assert_eq!(
            slash_path(Path::new("./src/../src/lib.rs")),
            "src/src/lib.rs"
        );
        assert_eq!(slash_path(Path::new(".")), "");
    }
}
