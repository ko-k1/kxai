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
# Local secrets
.env
.env.*
!.env.example
!.env.sample

# Private keys
*.pem
*.key

# Generated dependencies and build output
target/
node_modules/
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
    let resolver =
        ProjectPathResolver::new(project_root).map_err(|_| AgentIgnoreError::Unavailable)?;
    let mut builder = GitignoreBuilder::new(project_root);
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
        for line in contents.lines() {
            builder
                .add_line(None, line)
                .map_err(|_| AgentIgnoreError::Invalid)?;
        }
    }
    builder.build().map_err(|_| AgentIgnoreError::Invalid)
}

fn reserved(path: &Path) -> bool {
    let first = path.components().find_map(|component| match component {
        Component::Normal(value) => value.to_str(),
        _ => None,
    });
    first.is_some_and(|name| {
        name.eq_ignore_ascii_case(".git")
            || name.eq_ignore_ascii_case(".koteli")
            || name.eq_ignore_ascii_case(".koteli")
            || name.eq_ignore_ascii_case(".agentignore")
    })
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

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.policy.require(path, false)?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        for path in scope {
            self.policy.require(path, path.extension().is_none())?;
        }
        let mut snapshot = self.inner.snapshot(scope).await?;
        snapshot
            .files
            .retain(|path, _| self.policy.allows(Path::new(path), false));
        Ok(snapshot)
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
}
