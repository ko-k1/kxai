//! Where a runtime keeps what it stores for a project, outside the project.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_infrastructure::execution_store::{
    TemporaryRuntimeHome, create_private_dir, project_runtime_dir,
};
use koteli_infrastructure::tools::project_web_cache_dir;
use koteli_shared::error::RepoError;

/// The store's directory inside a project's runtime directory.
const STORE_DIR: &str = "store";

/// The daemon's sessions inside a project's runtime directory (ADR-0015);
/// `conversations` before 2026-12, which the session store moves here.
const SESSIONS_DIR: &str = "sessions";
/// The snapshots of a turn root that writes in place (ADR-0025 Decision 3),
/// inside that root's runtime directory.
const SNAPSHOTS_DIR: &str = "snapshots";

/// The directory under which a runtime keeps per-project state.
///
/// WHY not the project: working in a repository is not a reason to keep
/// state in it. The daemon uses the user's `~/.koteli`; a runtime without one
/// (a test, `koteli-cli chat`) gets a directory that lasts as long as it
/// does, as it keeps its undo records in memory.
#[derive(Clone, Debug)]
pub struct StateRoot {
    root: PathBuf,
    /// Keeps a temporary root on disk for as long as anything holds it.
    _temporary: Option<Arc<TemporaryRuntimeHome>>,
}

impl StateRoot {
    /// State under the user's `~/.koteli`, kept between runs.
    pub fn home(koteli_home: &Path) -> Self {
        Self {
            root: koteli_home.to_path_buf(),
            _temporary: None,
        }
    }

    /// State in a temporary directory, removed when the last holder drops it.
    pub fn temporary() -> Result<Self, RepoError> {
        let directory = TemporaryRuntimeHome::create().map_err(|error| RepoError::Io {
            operation: "creating a temporary state directory".into(),
            path: std::env::temp_dir(),
            reason: error.to_string(),
        })?;
        Ok(Self {
            root: directory.path().to_path_buf(),
            _temporary: Some(Arc::new(directory)),
        })
    }

    /// The store of a repository over the files in `base_path`.
    pub fn store_dir(&self, base_path: &Path) -> PathBuf {
        // WHY canonical: the task repository and a chat turn spell the same
        // directory differently (`project/.`, `project`). They must share one
        // store, so recovery finds a commit either of them recorded.
        let canonical =
            std::fs::canonicalize(base_path).unwrap_or_else(|_| base_path.to_path_buf());
        project_runtime_dir(&self.root, &canonical).join(STORE_DIR)
    }

    /// [`Self::store_dir`], created and readable by the user alone.
    ///
    /// WHY created here: the store holds copies of project files, and the
    /// directories it makes for itself later would take the default mode.
    pub fn open_store_dir(&self, base_path: &Path) -> Result<PathBuf, RepoError> {
        let directory = self.store_dir(base_path);
        create_private_dir(&directory).map_err(|error| RepoError::Io {
            operation: "creating the store directory".into(),
            path: directory.clone(),
            reason: error.to_string(),
        })?;
        Ok(directory)
    }

    /// Where the snapshots of the turn root `root` are kept, created and
    /// readable by the user alone, as the store is: they hold copies of the
    /// project's files.
    ///
    /// WHY by the turn's root: a snapshot's paths are the root's, as the
    /// undo record's are; a root that is the project is the project's
    /// runtime directory.
    pub fn open_snapshots_dir(&self, root: &Path) -> Result<PathBuf, RepoError> {
        let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let directory = project_runtime_dir(&self.root, &canonical).join(SNAPSHOTS_DIR);
        create_private_dir(&directory).map_err(|error| RepoError::Io {
            operation: "creating the snapshots directory".into(),
            path: directory.clone(),
            reason: error.to_string(),
        })?;
        Ok(directory)
    }

    /// Where the daemon keeps the sessions of `project_root`.
    ///
    /// WHY canonical, as [`Self::store_dir`]: a restarted daemon must find
    /// the sessions however its project path was spelled.
    pub fn sessions_dir(&self, project_root: &Path) -> PathBuf {
        let canonical =
            std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
        project_runtime_dir(&self.root, &canonical).join(SESSIONS_DIR)
    }

    /// The directory everything is kept under: the user's `~/.koteli`, or
    /// a temporary one; its `MEMORY.md` is the user's taught memory.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The cache of pages fetched for turns in `project_root`.
    pub fn web_cache_dir(&self, project_root: &Path) -> PathBuf {
        project_web_cache_dir(&project_runtime_dir(&self.root, project_root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_directory_has_one_store_however_it_is_spelled() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let state = StateRoot::home(home.path());

        let plain = state.store_dir(project.path());
        let dotted = state.store_dir(&project.path().join("."));

        assert_eq!(plain, dotted);
        assert!(plain.starts_with(home.path().join("runtime")));
        assert!(plain.ends_with("store"));
        assert!(!plain.starts_with(project.path()));
    }

    #[cfg(unix)]
    #[test]
    fn an_opened_store_is_readable_by_its_user_alone() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let state = StateRoot::home(home.path());
        // A directory left by an earlier run with the default mode.
        let loose = state.store_dir(project.path());
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();

        let opened = state.open_store_dir(project.path()).unwrap();

        assert_eq!(opened, loose);
        let mode = std::fs::metadata(&opened).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{mode:o}");
    }

    #[test]
    fn different_directories_have_different_stores() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("sub")).unwrap();
        let state = StateRoot::home(home.path());

        assert_ne!(
            state.store_dir(project.path()),
            state.store_dir(&project.path().join("sub"))
        );
    }

    #[test]
    fn a_temporary_root_lasts_as_long_as_a_clone_of_it() {
        let state = StateRoot::temporary().unwrap();
        let root = state.root.clone();
        let clone = state.clone();
        assert!(root.is_dir());

        drop(state);
        assert!(root.is_dir(), "a clone still holds the directory");
        drop(clone);
        assert!(!root.exists());
    }

    #[test]
    fn the_web_cache_sits_in_the_project_runtime_directory() {
        let home = tempfile::tempdir().unwrap();
        let state = StateRoot::home(home.path());
        let cache = state.web_cache_dir(Path::new("/work/project"));

        assert!(cache.starts_with(home.path().join("runtime")));
        assert!(cache.ends_with("web-cache"));
    }
}
