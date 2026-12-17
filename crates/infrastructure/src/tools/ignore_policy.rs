use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use koteli_core::repository::Repository;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::project_path::ProjectPathResolver;

const MAX_POLICY_BYTES: u64 = 256 * 1024;
const POLICY_PATHS: [&str; 2] = [".koteli/.agentignore", ".agentignore"];

pub const DEFAULT_AGENTIGNORE: &str = "\
# Local environment and secrets
/env
.env
.env.*
.envrc
!.env.example
!.env.sample

# Private keys
*.pem
*.key

# Generated dependencies and build output
target/
node_modules/

# Agent tool state
.claude/
.direnv/
__pycache__/
";

#[derive(Debug, thiserror::Error)]
pub enum AgentIgnoreError {
    #[error("agent access policy is unavailable")]
    Unavailable,
    #[error("invalid agent access policy")]
    Invalid,
}

/// Git-compatible project access boundary shared by every agent surface.
pub struct AgentIgnorePolicy {
    project_root: PathBuf,
    matcher: RwLock<Gitignore>,
}

impl AgentIgnorePolicy {
    pub fn load(project_root: &Path) -> Result<Self, AgentIgnoreError> {
        let matcher = build_matcher(project_root)?;
        Ok(Self {
            project_root: project_root.to_path_buf(),
            matcher: RwLock::new(matcher),
        })
    }

    /// The directory the policy's paths are relative to.
    pub fn root(&self) -> &Path {
        &self.project_root
    }

    pub fn reload(&self) -> Result<(), AgentIgnoreError> {
        let matcher = build_matcher(&self.project_root)?;
        *self
            .matcher
            .write()
            .map_err(|_| AgentIgnoreError::Unavailable)? = matcher;
        Ok(())
    }

    pub fn allows(&self, path: &Path, is_dir: bool) -> bool {
        !reserved(path)
            && self.matcher.read().is_ok_and(|matcher| {
                // Directory rules such as `secrets/` must also hide nested files.
                // The parent-aware matcher panics outside its root, so rooted
                // paths keep direct matching and are rejected by path validation.
                let matched = if path.has_root()
                    || path
                        .components()
                        .any(|component| matches!(component, Component::Prefix(_)))
                {
                    matcher.matched(path, is_dir)
                } else {
                    matcher.matched_path_or_any_parents(path, is_dir)
                };
                !matched.is_ignore()
            })
    }

    pub fn require(&self, path: &Path, is_dir: bool) -> Result<(), RepoError> {
        if self.allows(path, is_dir) {
            Ok(())
        } else {
            Err(unavailable_path())
        }
    }
}

fn build_matcher(project_root: &Path) -> Result<Gitignore, AgentIgnoreError> {
    let mut builder = GitignoreBuilder::new(project_root);
    for line in policy_text(project_root)?.lines() {
        builder
            .add_line(None, line)
            .map_err(|_| AgentIgnoreError::Invalid)?;
    }
    builder.build().map_err(|_| AgentIgnoreError::Invalid)
}

/// The agent policy of `project_root` as gitignore lines: the defaults, then
/// each policy file the project has, in the order the policy applies them.
///
/// WHY one text for the policy and for snapshots: a snapshot must leave out
/// exactly what the agent may not touch (ADR-0025 Decision 3), so both are
/// built from the same lines.
pub fn policy_text(project_root: &Path) -> Result<String, AgentIgnoreError> {
    let resolver =
        ProjectPathResolver::new(project_root).map_err(|_| AgentIgnoreError::Unavailable)?;
    // WHY: the documented defaults must hold even before a project runs
    // `/init`, otherwise `.env`, keys and build output are readable and every
    // turn snapshots them. A project ignore file can still negate a rule.
    let mut text = String::from(DEFAULT_AGENTIGNORE);
    for relative in POLICY_PATHS {
        let candidate = project_root.join(relative);
        match std::fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(AgentIgnoreError::Unavailable),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(AgentIgnoreError::Unavailable),
        }
        let path = resolver
            .resolve_file(relative)
            .map_err(|_| AgentIgnoreError::Unavailable)?;
        resolver
            .enforce_file_size(&path, MAX_POLICY_BYTES)
            .map_err(|_| AgentIgnoreError::Unavailable)?;
        let contents = std::fs::read_to_string(path).map_err(|_| AgentIgnoreError::Unavailable)?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&contents);
    }
    Ok(text)
}

fn reserved(path: &Path) -> bool {
    let mut names = path.components().filter_map(|component| match component {
        Component::Normal(value) => value.to_str(),
        _ => None,
    });
    let first = names.next();
    // WHY: git metadata is reserved at any depth (I-083 F27): a nested
    // repository's hooks run on git commands, and a `.git` file written into
    // a subdirectory breaks git there.
    first.is_some_and(|name| {
        name.eq_ignore_ascii_case(".git")
            || name.eq_ignore_ascii_case(".koteli")
            || name.eq_ignore_ascii_case(".agentignore")
    }) || names.any(|name| name.eq_ignore_ascii_case(".git"))
}

fn unavailable_path() -> RepoError {
    RepoError::InvalidPath {
        path: PathBuf::from("<unavailable>"),
        reason: "path is unavailable".into(),
    }
}

/// Repository decorator that applies [`AgentIgnorePolicy`] to explicit access,
/// discovery, proposals, and commits.
pub struct AgentIgnoreRepository {
    inner: Arc<dyn Repository>,
    policy: Arc<AgentIgnorePolicy>,
}

impl AgentIgnoreRepository {
    pub fn new(inner: Arc<dyn Repository>, policy: Arc<AgentIgnorePolicy>) -> Self {
        Self { inner, policy }
    }
}

#[async_trait]
impl Repository for AgentIgnoreRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.policy.require(path, false)?;
        self.inner.read_file(path).await
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.policy.require(path, false)?;
        self.inner.file_len(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.policy.require(path, false)?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        // WHY expand an empty scope: `snapshot(&[])` means the whole project,
        // and the inner store would otherwise read and persist every ignored
        // file (`.env`, `target/`, large binaries) before this decorator can
        // filter the returned entries. Hand it the allowed file list instead.
        let expanded;
        let effective_scope = if scope.is_empty() {
            expanded = self
                .inner
                .glob("**/*")
                .await?
                .into_iter()
                .filter(|path| self.policy.allows(path, false))
                .collect::<Vec<_>>();
            // WHY: an empty list must not reach the inner store, where it means
            // "the whole project" and would read every ignored file again. The
            // inner store still registers a real empty snapshot for the commit.
            if expanded.is_empty() {
                return self.inner.empty_snapshot().await;
            }
            expanded.as_slice()
        } else {
            for path in scope {
                self.policy.require(path, path.extension().is_none())?;
            }
            scope
        };
        let mut snapshot = self.inner.snapshot(effective_scope).await?;
        snapshot
            .files
            .retain(|path, _| self.policy.allows(Path::new(path), false));
        Ok(snapshot)
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.inner.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        for change in &proposal.changes {
            self.policy.require(Path::new(&change.path), false)?;
        }
        self.inner.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.inner.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        if snapshot
            .files
            .keys()
            .any(|path| !self.policy.allows(Path::new(path), false))
        {
            return Err(unavailable_path());
        }
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.policy.require(path, false)?;
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        Ok(self
            .inner
            .glob(pattern)
            .await?
            .into_iter()
            .filter(|path| self.policy.allows(path, false))
            .collect())
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        Ok(self
            .inner
            .diff(from, to)
            .await?
            .into_iter()
            .filter(|change| self.policy.allows(Path::new(&change.path), false))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_rules_override_legacy_rules_with_git_negation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".koteli")).unwrap();
        std::fs::write(root.path().join(".koteli/.agentignore"), "*.txt\n").unwrap();
        std::fs::write(root.path().join(".agentignore"), "!visible.txt\n/build/\n").unwrap();

        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        assert!(policy.allows(Path::new("visible.txt"), false));
        assert!(!policy.allows(Path::new("hidden.txt"), false));
        assert!(!policy.allows(Path::new("build"), true));
    }

    #[test]
    fn directory_rules_hide_nested_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".agentignore"), "secrets/\n/build/\n").unwrap();

        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        assert!(!policy.allows(Path::new("secrets/api.txt"), false));
        assert!(!policy.allows(Path::new("app/secrets/deep/api.txt"), false));
        assert!(!policy.allows(Path::new("build/out/bundle.js"), false));
        assert!(policy.allows(Path::new("src/build/mod.rs"), false));
        // Rooted paths must not panic the parent-aware matcher.
        let _ = policy.allows(Path::new("/etc/passwd"), false);
        let _ = policy.allows(&root.path().join("secrets/api.txt"), false);
    }

    #[test]
    fn reserved_paths_and_policy_files_are_always_hidden() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        for path in [
            ".git/config",
            ".koteli/koteli.toml",
            ".koteli/koteli.toml",
            ".agentignore",
        ] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
    }

    #[test]
    fn git_metadata_below_the_root_is_hidden_and_unwritable() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        // WHY (I-083 F27): live, a step targeting `proj/.git` merged an empty
        // `.git` file, and a nested repository's hooks run on git commands.
        for path in ["proj/.git", "proj/.git/hooks/pre-commit", "a/b/.GIT/config"] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
        for path in [
            "proj/.gitignore",
            "proj/.github/workflows/ci.yml",
            "proj/git/x.rs",
        ] {
            assert!(policy.allows(Path::new(path), false), "{path}");
        }
    }

    #[test]
    fn invalid_or_oversized_policy_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".agentignore"), [0xff, 0xfe]).unwrap();
        assert!(AgentIgnorePolicy::load(root.path()).is_err());

        std::fs::write(
            root.path().join(".agentignore"),
            vec![b'a'; MAX_POLICY_BYTES as usize + 1],
        )
        .unwrap();
        assert!(AgentIgnorePolicy::load(root.path()).is_err());
    }

    #[test]
    fn documented_defaults_apply_without_a_policy_file() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        for path in [
            "env",
            ".env",
            ".env.local",
            ".envrc",
            "target/debug/app",
            "node_modules/pkg/index.js",
            ".claude/worktrees/wt/src/main.rs",
            ".direnv/flake-profile",
            "__pycache__/x.pyc",
            "secret.pem",
            "secret.key",
        ] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
        for path in [
            "src/main.rs",
            "docs/readme.md",
            "src/env/mod.rs",
            ".env.example",
            ".env.sample",
        ] {
            assert!(policy.allows(Path::new(path), false), "{path}");
        }
    }

    /// I-099 S3: a size is told only for a file the policy lets the agent
    /// read; a hidden file's is refused as its read is.
    #[tokio::test]
    async fn a_hidden_file_size_is_refused_as_its_read_is() {
        use crate::repository::WorkingTreeRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();
        std::fs::write(root.path().join("src/a.rs"), b"fn a() {}").unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        assert_eq!(
            repository.file_len(Path::new("src/a.rs")).await.unwrap(),
            Some(9)
        );
        let read = repository.read_file(Path::new(".env")).await.unwrap_err();
        let size = repository.file_len(Path::new(".env")).await.unwrap_err();
        assert_eq!(size.to_string(), read.to_string());
    }

    #[tokio::test]
    async fn a_snapshot_of_only_ignored_files_is_empty() {
        use crate::repository::FilesystemRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("target")).unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();
        std::fs::write(root.path().join("target/out.bin"), b"build output").unwrap();

        let base =
            Arc::new(FilesystemRepository::try_create(root.path().to_path_buf(), None).unwrap());
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        let snapshot = repository.snapshot(&[]).await.unwrap();

        assert!(snapshot.files.is_empty(), "{:?}", snapshot.files);

        // An empty snapshot still lets the turn create a new allowed file.
        use koteli_shared::event::ChangeType;
        use koteli_shared::id::{AgentId, TaskId};

        let proposal_id = ProposalId::new();
        repository
            .propose_change(ChangeProposal {
                id: proposal_id,
                task_id: TaskId::new(),
                agent_id: AgentId::new(),
                based_on_snapshot: snapshot.id,
                changes: vec![FileChange {
                    path: "notes.txt".into(),
                    old_hash: None,
                    new_content: b"kept".to_vec(),
                    change_type: ChangeType::Create,
                }],
                reasoning: "test".into(),
            })
            .await
            .unwrap();
        repository.commit(proposal_id).await.unwrap();
        assert_eq!(
            repository.read_file(Path::new("notes.txt")).await.unwrap(),
            b"kept"
        );
    }

    #[tokio::test]
    async fn a_snapshot_does_not_read_or_store_ignored_files() {
        use crate::repository::FilesystemRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::create_dir_all(root.path().join(".git")).unwrap();
        std::fs::create_dir_all(root.path().join("target")).unwrap();
        std::fs::write(root.path().join("src/main.rs"), b"fn main() {}").unwrap();
        std::fs::write(root.path().join("notes.txt"), b"kept").unwrap();
        std::fs::write(root.path().join(".git/config"), b"vcs metadata").unwrap();
        std::fs::write(root.path().join("target/out.bin"), b"build output").unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();

        let base =
            Arc::new(FilesystemRepository::try_create(root.path().to_path_buf(), None).unwrap());
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        let snapshot = repository.snapshot(&[]).await.unwrap();

        for path in [
            ".env",
            "target/out.bin",
            ".git/config",
            ".agentignore",
            ".koteli/store",
        ] {
            assert!(!snapshot.files.contains_key(path), "{path}");
        }
        assert!(snapshot.files.contains_key("src/main.rs"));

        let tree_dir = root.path().join(".koteli/store/trees/trees");
        let tree = std::fs::read_dir(tree_dir)
            .unwrap()
            .next()
            .expect("the snapshot wrote a tree")
            .unwrap()
            .path();
        let tree = std::fs::read_to_string(tree).unwrap();
        for path in [".env", "target/out.bin", ".git/config"] {
            assert!(!tree.contains(path), "{path} was stored in {tree}");
        }
        assert!(tree.contains("src/main.rs"), "{tree}");
        assert!(tree.contains("notes.txt"), "{tree}");
    }
}
