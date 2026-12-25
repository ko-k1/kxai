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
    /// Path from the folder the context names files from, always
    /// `/`-separated and without a trailing separator. Presentation (labels, ranking, a trailing `/`) is the
    /// client's concern.
    pub target: String,
    /// Whether the entry is a directory.
    pub is_directory: bool,
}

/// Read-only access to a project checkout, filtered by the agent-ignore policy.
pub struct ProjectContext {
    root: PathBuf,
    /// The folder below `root` that entries and attachments are named from;
    /// empty for `root` itself.
    named_from: PathBuf,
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
            named_from: PathBuf::new(),
            resolver,
            ignore_set,
            policy,
        }
    }

    /// Compose a context over `folder` in the project at `root`: it lists and
    /// attaches what lies in `folder`, named from there, as a turn that works
    /// in `folder` names it. The project's ignore rules still decide. The
    /// working tree's changes stay the whole project's.
    ///
    /// WHY a folder those rules hide is its own project: they would leave
    /// nothing of it, and it can be a checkout of its own, as a git worktree
    /// kept under `.claude/` is.
    pub fn in_folder(root: &Path, folder: &Path) -> Self {
        let project = Self::new(root);
        let Ok(below) = folder.strip_prefix(root) else {
            return Self::new(folder);
        };
        // INVARIANT: a policy that did not load hides everything, here too.
        let hidden = project.policy.is_ok()
            && (!project.policy_allows(below, true) || project.entry_ignored(below));
        if hidden {
            return Self::new(folder);
        }
        Self {
            named_from: below.to_path_buf(),
            ..project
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
        if let Some(files) = git_repository_files(&self.root.join(&self.named_from)) {
            for file in files {
                self.add_file_entry(&mut entries, &self.named_from.join(file));
            }
        } else if let Some(resolver) = &self.resolver {
            let mut files = 0;
            if let Err(error) = visit_repository(
                resolver,
                &Path::new(".").join(&self.named_from),
                &self.ignore_set,
                |relative, is_directory| {
                    if !self.policy_allows(relative, is_directory) {
                        return true;
                    }
                    if is_directory {
                        self.insert_entry(&mut entries, relative, true);
                        return true;
                    }
                    if files == MAX_FALLBACK_FILES {
                        return false;
                    }
                    files += 1;
                    self.insert_entry(&mut entries, relative, false);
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
        self.insert_entry(entries, relative, false);
        let mut parent = relative.parent();
        while let Some(path) = parent.filter(|path| !path.as_os_str().is_empty()) {
            if !self.policy_allows(path, true)
                || self.entry_ignored(path)
                || self.validated_repository_path(path).is_none()
            {
                break;
            }
            self.insert_entry(entries, path, true);
            parent = path.parent();
        }
    }

    /// Add `relative`, a path from the root, under its name from the folder
    /// the context names files from; that folder and what lies outside it
    /// have none.
    fn insert_entry(
        &self,
        entries: &mut BTreeSet<RepositoryEntry>,
        relative: &Path,
        is_directory: bool,
    ) {
        let Ok(named) = relative.strip_prefix(&self.named_from) else {
            return;
        };
        let target = slash_path(named);
        if target.is_empty() {
            return;
        }
        entries.insert(RepositoryEntry {
            target,
            is_directory,
        });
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

    /// I-104 S1: named as a turn that works in the folder names them, with
    /// and without git, under the project's own ignore rules.
    #[test]
    fn a_folders_entries_are_named_from_it_and_filtered_by_the_projects_rules() {
        for git in [false, true] {
            let root = project(&[
                (".agentignore", "sub/private.txt\nsub/hidden/\n"),
                ("top.txt", ""),
                ("sub/notes.txt", ""),
                ("sub/private.txt", ""),
                ("sub/hidden/far.txt", ""),
                ("sub/deep/far.txt", ""),
            ]);
            if git {
                let made = Command::new("git")
                    .args(["init", "-q"])
                    .current_dir(root.path())
                    .status()
                    .unwrap();
                assert!(made.success());
            }

            let context = ProjectContext::in_folder(root.path(), &root.path().join("sub"));
            assert_eq!(
                targets(&context),
                ["deep", "deep/far.txt", "notes.txt"],
                "git: {git}"
            );

            let whole = ProjectContext::in_folder(root.path(), root.path());
            assert_eq!(
                targets(&whole),
                targets(&ProjectContext::new(root.path())),
                "git: {git}"
            );
        }
    }

    #[test]
    fn a_folder_the_project_hides_is_a_project_of_its_own() {
        let root = project(&[
            (".agentignore", "*.txt\n"),
            ("top.rs", ""),
            // Hidden by the default rules, as a git worktree there is.
            (".claude/worktrees/one/src/lib.rs", "one"),
            (".claude/worktrees/one/notes.txt", ""),
            (".claude/worktrees/one/.env", ""),
        ]);
        let folder = root.path().join(".claude/worktrees/one");

        let context = ProjectContext::in_folder(root.path(), &folder);

        assert_eq!(targets(&context), ["notes.txt", "src", "src/lib.rs"]);
        let attachment = context.file_attachment("src/lib.rs", &mut 0);
        assert!(!attachment.is_metadata_only());
    }

    #[test]
    fn a_policy_that_does_not_load_hides_a_folder_too() {
        let root = project(&[("sub/notes.txt", "hello")]);
        // A policy that is no file is refused.
        std::fs::create_dir(root.path().join(".agentignore")).unwrap();

        let context = ProjectContext::in_folder(root.path(), &root.path().join("sub"));

        assert!(context.entries().is_empty());
        assert!(
            context
                .file_attachment("notes.txt", &mut 0)
                .is_metadata_only()
        );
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
