use std::path::{Path, PathBuf};

use koteli_core::repository::{is_reserved_repository_path, validate_workspace_path};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectPathError {
    #[error("project root {path} is unavailable: {reason}")]
    InvalidRoot { path: PathBuf, reason: String },
    #[error("invalid project-relative path {path}: {reason}")]
    InvalidPath { path: PathBuf, reason: String },
    #[error("project path {path} is unavailable: {reason}")]
    Unavailable { path: PathBuf, reason: String },
    #[error("project path {path} escapes the canonical project root")]
    EscapesRoot { path: PathBuf },
    #[error("project file {path} exceeds the {limit}-byte size limit")]
    Oversized { path: PathBuf, limit: u64 },
}

#[derive(Debug, Clone)]
pub struct ProjectPathResolver {
    root: PathBuf,
}

impl ProjectPathResolver {
    pub fn new(root: impl AsRef<Path>) -> Result<Self, ProjectPathError> {
        let requested = root.as_ref();
        let root = requested
            .canonicalize()
            .map_err(|error| ProjectPathError::InvalidRoot {
                path: requested.to_path_buf(),
                reason: error.to_string(),
            })?;
        if !root.is_dir() {
            return Err(ProjectPathError::InvalidRoot {
                path: root.clone(),
                reason: "root is not a directory".into(),
            });
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn resolve_file(&self, relative: impl AsRef<Path>) -> Result<PathBuf, ProjectPathError> {
        let path = self.resolve_existing(relative)?;
        if !path.is_file() {
            return Err(ProjectPathError::Unavailable {
                path,
                reason: "path is not a file".into(),
            });
        }
        Ok(path)
    }

    pub fn resolve_directory(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<PathBuf, ProjectPathError> {
        let relative = relative.as_ref();
        let path = if relative.as_os_str().is_empty() || relative == Path::new(".") {
            self.root.clone()
        } else {
            self.resolve_existing(relative)?
        };
        if !path.is_dir() {
            return Err(ProjectPathError::Unavailable {
                path,
                reason: "path is not a directory".into(),
            });
        }
        Ok(path)
    }

    pub fn resolve_existing(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<PathBuf, ProjectPathError> {
        let normalized = normalize_relative(relative.as_ref())?;
        let candidate = self.root.join(&normalized);
        let canonical =
            candidate
                .canonicalize()
                .map_err(|error| ProjectPathError::Unavailable {
                    path: normalized.clone(),
                    reason: error.to_string(),
                })?;
        self.ensure_within_root(&canonical, &normalized)?;
        Ok(canonical)
    }

    pub fn resolve_write(&self, relative: impl AsRef<Path>) -> Result<PathBuf, ProjectPathError> {
        let normalized = normalize_relative(relative.as_ref())?;
        let candidate = self.root.join(&normalized);
        if candidate.exists() {
            let canonical =
                candidate
                    .canonicalize()
                    .map_err(|error| ProjectPathError::Unavailable {
                        path: normalized.clone(),
                        reason: error.to_string(),
                    })?;
            self.ensure_within_root(&canonical, &normalized)?;
            return Ok(canonical);
        }

        let mut ancestor = candidate.parent();
        while let Some(path) = ancestor {
            if path.exists() {
                let canonical =
                    path.canonicalize()
                        .map_err(|error| ProjectPathError::Unavailable {
                            path: normalized.clone(),
                            reason: error.to_string(),
                        })?;
                self.ensure_within_root(&canonical, &normalized)?;
                return Ok(candidate);
            }
            ancestor = path.parent();
        }

        Err(ProjectPathError::Unavailable {
            path: normalized,
            reason: "no existing parent directory".into(),
        })
    }

    /// Resolves a repository path while rejecting every symbolic-link or
    /// reparse-point component, including links that happen to target another
    /// location inside the project. Repository mutation and traversal use this
    /// stricter form so their rename/rollback semantics cannot cross aliases.
    pub fn resolve_without_links(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<PathBuf, ProjectPathError> {
        let normalized = normalize_relative(relative.as_ref())?;
        let mut candidate = self.root.clone();
        for component in normalized.iter() {
            candidate.push(component);
            match std::fs::symlink_metadata(&candidate) {
                Ok(metadata)
                    if metadata.file_type().is_symlink() || is_reparse_point(&metadata) =>
                {
                    return Err(ProjectPathError::InvalidPath {
                        path: normalized,
                        reason: format!(
                            "symbolic links and reparse points are not allowed ({})",
                            candidate.display()
                        ),
                    });
                }
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => {
                    return Err(ProjectPathError::Unavailable {
                        path: normalized,
                        reason: error.to_string(),
                    });
                }
            }
        }
        Ok(candidate)
    }

    pub fn enforce_file_size(&self, path: &Path, limit: u64) -> Result<(), ProjectPathError> {
        let size = path
            .metadata()
            .map_err(|error| ProjectPathError::Unavailable {
                path: path.to_path_buf(),
                reason: error.to_string(),
            })?
            .len();
        if size > limit {
            return Err(ProjectPathError::Oversized {
                path: path.to_path_buf(),
                limit,
            });
        }
        Ok(())
    }

    pub fn relative<'a>(&self, path: &'a Path) -> Result<&'a Path, ProjectPathError> {
        path.strip_prefix(&self.root)
            .map_err(|_| ProjectPathError::EscapesRoot {
                path: path.to_path_buf(),
            })
    }

    fn ensure_within_root(
        &self,
        canonical: &Path,
        requested: &Path,
    ) -> Result<(), ProjectPathError> {
        let relative =
            canonical
                .strip_prefix(&self.root)
                .map_err(|_| ProjectPathError::EscapesRoot {
                    path: requested.to_path_buf(),
                })?;
        if is_reserved_repository_path(relative) {
            return Err(ProjectPathError::InvalidPath {
                path: requested.to_path_buf(),
                reason: "path resolves into repository-internal storage".into(),
            });
        }
        Ok(())
    }
}

fn normalize_relative(path: &Path) -> Result<PathBuf, ProjectPathError> {
    validate_workspace_path(path).map_err(|error| ProjectPathError::InvalidPath {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

impl ProjectPathError {
    /// The refused path and the audit reason when the path policy refused
    /// it (invalid, or escaping the root through a link), or `None` when
    /// the path was valid but unavailable, oversized, or the root broken.
    ///
    /// WHY only these two: they are decisions about what a project path may
    /// be; the others are the state of the filesystem.
    pub fn policy_refusal(&self) -> Option<(&Path, String)> {
        match self {
            Self::InvalidPath { path, reason } => Some((path, reason.clone())),
            Self::EscapesRoot { path } => Some((path, "the path escapes the project root".into())),
            Self::InvalidRoot { .. } | Self::Unavailable { .. } | Self::Oversized { .. } => None,
        }
    }
}

impl From<ProjectPathError> for koteli_shared::error::RepoError {
    /// A policy refusal surfaces as `PathRefused` with the policy's reason;
    /// every other resolver failure as an invalid path carrying the
    /// offending path and the resolver's message.
    fn from(error: ProjectPathError) -> Self {
        if let Some((path, reason)) = error.policy_refusal() {
            return Self::PathRefused {
                path: path.to_path_buf(),
                reason,
            };
        }
        let path = match &error {
            ProjectPathError::InvalidRoot { path, .. }
            | ProjectPathError::InvalidPath { path, .. }
            | ProjectPathError::Unavailable { path, .. }
            | ProjectPathError::EscapesRoot { path }
            | ProjectPathError::Oversized { path, .. } => path.clone(),
        };
        Self::InvalidPath {
            path,
            reason: error.to_string(),
        }
    }
}

/// Whether `metadata` describes a Windows reparse point (junction, mount
/// point, or symlink); always `false` elsewhere.
#[cfg(windows)]
pub(crate) fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs;

    /// Policy refusals reach repository callers as `PathRefused` with the
    /// policy's reason; the state of the filesystem stays `InvalidPath`.
    #[test]
    fn policy_refusals_become_path_refused_and_the_rest_invalid_path() {
        use koteli_shared::error::RepoError;
        use std::path::PathBuf;
        let path = PathBuf::from("docs/link/secret");
        let cases = [
            (
                ProjectPathError::InvalidPath {
                    path: path.clone(),
                    reason: "symbolic links and reparse points are not allowed (x)".into(),
                },
                true,
            ),
            (ProjectPathError::EscapesRoot { path: path.clone() }, true),
            (
                ProjectPathError::Unavailable {
                    path: path.clone(),
                    reason: "gone".into(),
                },
                false,
            ),
            (
                ProjectPathError::Oversized {
                    path: path.clone(),
                    limit: 1,
                },
                false,
            ),
            (
                ProjectPathError::InvalidRoot {
                    path: path.clone(),
                    reason: "missing".into(),
                },
                false,
            ),
        ];
        for (error, refused) in cases {
            let expected_reason = error.policy_refusal().map(|(_, reason)| reason);
            let shown = error.to_string();
            match (RepoError::from(error), refused) {
                (RepoError::PathRefused { path: got, reason }, true) => {
                    assert_eq!(got, path);
                    assert_eq!(Some(reason), expected_reason);
                }
                (RepoError::InvalidPath { path: got, reason }, false) => {
                    assert_eq!(got, path);
                    assert_eq!(reason, shown);
                }
                (other, refused) => panic!("refused={refused}: {other:?}"),
            }
        }
    }

    use super::{ProjectPathError, ProjectPathResolver};

    #[test]
    fn rejects_traversal_absolute_and_reserved_paths() {
        let root = tempfile::tempdir().unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_write("../outside"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
        assert!(matches!(
            resolver.resolve_write(root.path().join("absolute")),
            Err(ProjectPathError::InvalidPath { .. })
        ));
        assert!(matches!(
            resolver.resolve_write(".koteli/store/secret"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
        assert!(matches!(
            resolver.resolve_write(".KOTELI/STORE/secret"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
    }

    #[test]
    fn rejects_oversized_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("large"), b"12345").unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();
        let path = resolver.resolve_file("large").unwrap();

        assert!(matches!(
            resolver.enforce_file_size(&path, 4),
            Err(ProjectPathError::Oversized { .. })
        ));
    }

    #[test]
    fn strict_resolution_allows_a_descendant_of_a_file() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("blocked"), b"not a directory").unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert_eq!(
            resolver.resolve_without_links("blocked/child.txt").unwrap(),
            resolver.root().join("blocked/child.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symbolic_links_that_escape_root() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), b"secret").unwrap();
        symlink(
            outside.path().join("secret"),
            root.path().join("outside-link"),
        )
        .unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_file("outside-link"),
            Err(ProjectPathError::EscapesRoot { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_reparse_links_that_escape_root_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_file;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), b"secret").unwrap();
        if let Err(error) = symlink_file(
            outside.path().join("secret"),
            root.path().join("outside-link"),
        ) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test symlink: {error}");
        }
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_file(std::path::Path::new("outside-link")),
            Err(ProjectPathError::EscapesRoot { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn strict_resolution_rejects_links_even_when_they_stay_inside_root() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("target"), b"content").unwrap();
        symlink(root.path().join("target"), root.path().join("link")).unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_without_links("link"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn canonical_resolution_rejects_link_aliases_into_internal_storage() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".koteli/store")).unwrap();
        fs::write(root.path().join(".koteli/store/secret"), b"secret").unwrap();
        symlink(
            root.path().join(".koteli/store"),
            root.path().join("store-alias"),
        )
        .unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_file("store-alias/secret"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
        assert!(matches!(
            resolver.resolve_write("store-alias/new"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn strict_resolution_rejects_reparse_links_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_file;

        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("target"), b"content").unwrap();
        if let Err(error) = symlink_file(root.path().join("target"), root.path().join("link")) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test symlink: {error}");
        }
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_without_links("link"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn canonical_resolution_rejects_reparse_aliases_into_internal_storage_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_dir;

        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(".koteli/store")).unwrap();
        fs::write(root.path().join(".koteli/store/secret"), b"secret").unwrap();
        if let Err(error) = symlink_dir(
            root.path().join(".koteli/store"),
            root.path().join("store-alias"),
        ) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test directory link: {error}");
        }
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        assert!(matches!(
            resolver.resolve_file("store-alias/secret"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
        assert!(matches!(
            resolver.resolve_write("store-alias/new"),
            Err(ProjectPathError::InvalidPath { .. })
        ));
    }
}
