//! Project-scoped tool adapters.

mod edit_fs;
mod file_ops;
mod grep;
mod ignore_policy;
mod run_cmd;
mod run_shell;
mod search;
mod source_files;
mod web;
mod workspace_bash;
mod write_fs;

pub use edit_fs::EditFile;
pub use file_ops::ReadFile;
pub use grep::GrepCode;
pub use ignore_policy::{
    AgentIgnoreError, AgentIgnorePolicy, AgentIgnoreRepository, DEFAULT_AGENTIGNORE,
};
pub use run_cmd::RunCommand;
pub use run_shell::Bash;
pub use search::{SearchFiles, visit_repository};
pub use source_files::{SourceFile, SourceListing, source_files};
pub use web::{WebFetch, WebSearch, daemon_web_cache_dir};
pub use workspace_bash::WorkspaceBash;
pub use write_fs::WriteFile;

use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::project_path::ProjectPathResolver;

const MAX_AGENTIGNORE_BYTES: u64 = 256 * 1024;

/// Shared truncation for tool stdout/stderr rendering.
/// Single implementation for the `run_command`/`bash` processing step.
pub(crate) fn truncate_tool_output(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...\n[output truncated at {max_chars} characters]")
    } else {
        prefix
    }
}

pub fn load_agentignore(project_root: &Path) -> Option<GlobSet> {
    let resolver = ProjectPathResolver::new(project_root).ok()?;
    let path = resolver.resolve_file(".koteli/.agentignore").ok()?;
    resolver
        .enforce_file_size(&path, MAX_AGENTIGNORE_BYTES)
        .ok()?;
    let contents = std::fs::read_to_string(path).ok()?;
    let mut builder = GlobSetBuilder::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(glob) = Glob::new(line) {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn agentignore_loader_does_not_follow_escaping_links() {
        use std::os::unix::fs::symlink;

        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join(".agentignore"), "*").unwrap();
        symlink(outside.path(), project.path().join(".koteli")).unwrap();

        assert!(load_agentignore(project.path()).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn agentignore_loader_does_not_follow_escaping_reparse_points_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_dir;

        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join(".agentignore"), "*").unwrap();
        if let Err(error) = symlink_dir(outside.path(), project.path().join(".koteli")) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test directory link: {error}");
        }

        assert!(load_agentignore(project.path()).is_none());
    }
}
