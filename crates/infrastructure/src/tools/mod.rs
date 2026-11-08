//! Project-scoped tool adapters.

mod command_tool;
mod edit_fs;
mod file_ops;
mod grep;
mod ignore_policy;
mod interactive;
mod run_cmd;
mod run_shell;
mod search;
mod source_files;
mod web;
mod workspace_bash;
mod write_fs;

pub use command_tool::{CommandTool, CommandToolConfig, validate_command_tools};
pub use edit_fs::EditFile;
pub use file_ops::ReadFile;
pub use grep::GrepCode;
pub use ignore_policy::{
    AgentIgnoreError, AgentIgnorePolicy, AgentIgnoreRepository, DEFAULT_AGENTIGNORE,
};
pub use interactive::{InteractiveInputs, InteractiveTurn};
pub use run_cmd::RunCommand;
pub use run_shell::Bash;
pub use search::{SearchFiles, visit_repository};
pub use source_files::{SourceFile, SourceListing, source_files};
pub use web::{WebFetch, WebSearch, daemon_web_cache_dir};
pub use workspace_bash::{Invocation, WorkspaceBash, WorkspaceExecutor};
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

/// Characters of stdout and of stderr a process tool returns.
const PROCESS_STREAM_CHARS: usize = 4000;

/// Render a finished process for the model: exit code, then whichever of
/// stdout and stderr is non-empty, each truncated.
///
/// WHY one renderer: `run_command`, `bash`, and the workspace shell each
/// formatted this text themselves (one with its own truncation copy).
pub(crate) fn render_process_output(output: &crate::process::ProcessOutput) -> String {
    let mut parts = vec![format!("exit code: {}", output.exit_code)];
    for (label, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
        if !bytes.is_empty() {
            parts.push(format!(
                "{label}:\n{}",
                truncate_tool_output(&String::from_utf8_lossy(bytes), PROCESS_STREAM_CHARS)
            ));
        }
    }
    parts.join("\n\n")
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

    #[test]
    fn process_output_renders_both_streams_and_truncates() {
        let output = crate::process::ProcessOutput {
            exit_code: 2,
            stdout: "x".repeat(PROCESS_STREAM_CHARS + 1).into_bytes(),
            stderr: b"boom".to_vec(),
        };

        let text = super::render_process_output(&output);

        assert!(text.starts_with("exit code: 2\n\nstdout:\n"), "{text}");
        assert!(text.contains("[output truncated at 4000 characters]"));
        assert!(text.ends_with("stderr:\nboom"), "{text}");
    }

    #[test]
    fn empty_streams_are_left_out() {
        let output = crate::process::ProcessOutput {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };

        assert_eq!(super::render_process_output(&output), "exit code: 0");
    }
}
