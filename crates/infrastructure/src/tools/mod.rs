//! Project-scoped tool adapters.

mod command_tool;
mod edit_fs;
mod file_ops;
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
pub(crate) use ignore_policy::build_matcher;
pub use ignore_policy::{
    AgentIgnoreError, AgentIgnorePolicy, AgentIgnoreRepository, DEFAULT_AGENTIGNORE, policy_text,
    policy_text_in,
};
pub use interactive::{InteractiveInputs, InteractiveTurn};
pub use run_cmd::RunCommand;
pub use run_shell::Bash;
pub use search::{SearchFiles, visit_repository};
pub use source_files::{SourceFile, SourceListing, source_files};
pub use web::{WebFetch, WebSearch, project_web_cache_dir};
pub use workspace_bash::{
    InPlace, Invocation, KeptOutside, ShownWhole, WorkspaceBash, WorkspaceExecutor,
};
pub use write_fs::WriteFile;

use std::path::Path;
use std::sync::OnceLock;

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

/// Strip terminal control sequences from PTY output before the model sees it.
///
/// Host-mode `bash` runs in a real pseudo-terminal, so output can contain ANSI
/// color codes, cursor-movement escapes, and `\r` in-place progress updates.
/// None of that is meaningful to the model, so it is stripped here. The TUI
/// does its own sanitization for display; this is only for the model-facing
/// text.
fn sanitize_pty_output(s: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    // WHY `[^\x07\x1b]`: an OSC body ends at its first BEL or ST (`ESC \`).
    // Allowing ESC in the body let one OSC run on to the last ST in the
    // output and delete everything between, e.g. all of a sudo command's
    // output inside pam_systemd's OSC 3008 start/end markers.
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"\x1b\[[0-9;?]*[a-zA-Z]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[A-Za-z]")
            .unwrap()
    });
    let cleaned = re.replace_all(s, "");
    let mut out = String::with_capacity(cleaned.len());
    for line in cleaned.split('\n') {
        if !out.is_empty() {
            out.push('\n');
        }
        // Trailing `\r`s are line endings, not progress: `\r\n`, or `\r\r\n`
        // when a nested terminal relay (sudo's `use_pty`) translates a `\n`
        // that already carries a `\r`. Stripping only one left `text\r`,
        // and the progress rule below then erased the whole line.
        let line = line.trim_end_matches('\r');
        // In-place `\r` progress: only the text after the last `\r` is shown.
        let segment = line.rsplit('\r').next().unwrap_or(line);
        for ch in segment.chars() {
            if ch.is_control() && ch != '\t' {
                continue;
            }
            out.push(ch);
        }
    }
    out
}

/// Characters of stdout and of stderr a process tool returns.
const PROCESS_STREAM_CHARS: usize = 4000;

/// Render a finished process for the model: its exit code or what killed it,
/// then whichever of stdout and stderr is non-empty, each truncated.
///
/// WHY one renderer: `run_command`, `bash`, and the workspace shell each
/// formatted this text themselves (one with its own truncation copy).
pub(crate) fn render_process_output(output: &crate::process::ProcessOutput) -> String {
    // INVARIANT: starts with `exit code:`, which the clients look for when
    // they sum a command's result up in one line.
    let mut parts = vec![match &output.killed {
        None => format!("exit code: {}", output.exit_code),
        Some(killed) => format!("exit code: none, {killed}"),
    }];
    for (label, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
        if !bytes.is_empty() {
            parts.push(format!(
                "{label}:\n{}",
                truncate_tool_output(
                    &sanitize_pty_output(&String::from_utf8_lossy(bytes)),
                    PROCESS_STREAM_CHARS
                )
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
            killed: None,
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
            killed: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };

        assert_eq!(super::render_process_output(&output), "exit code: 0");
    }

    #[test]
    fn a_killed_process_says_what_killed_it() {
        use crate::process::Killed;
        for (killed, line) in [
            (
                Killed::Signal("Terminated".into()),
                "exit code: none, killed by a signal: Terminated",
            ),
            (
                Killed::TimeLimit(std::time::Duration::from_secs(60)),
                "exit code: none, stopped at its time limit of 60s",
            ),
        ] {
            let output = crate::process::ProcessOutput {
                exit_code: -1,
                killed: Some(killed),
                stdout: b"hi".to_vec(),
                stderr: Vec::new(),
            };

            assert_eq!(
                super::render_process_output(&output),
                format!("{line}\n\nstdout:\nhi")
            );
        }
    }

    #[test]
    fn sanitize_pty_output_strips_ansi_and_cr_progress() {
        assert_eq!(
            super::sanitize_pty_output("\x1b[31mred\x1b[0m text"),
            "red text"
        );
        assert_eq!(
            super::sanitize_pty_output("10%\r50%\r100%\r\nnext line"),
            "100%\nnext line"
        );
        assert_eq!(
            super::sanitize_pty_output("\x1b]0;title\x07prompt> "),
            "prompt> "
        );
        assert_eq!(
            super::sanitize_pty_output("\x1b[2J\x1b[Hclear screen"),
            "clear screen"
        );
        assert_eq!(
            super::sanitize_pty_output("plain text, no escapes"),
            "plain text, no escapes"
        );
    }

    /// Regression: `paru -Syu` behind sudo's `use_pty` relay ended lines with
    /// `\r\r\n`; every pacman line was erased from the result, leaving only
    /// the password prompts.
    #[test]
    fn sanitize_pty_output_keeps_lines_ending_in_doubled_carriage_returns() {
        let relayed = "[sudo] password for koki: \r\n\
                       \x1b[1m:: Synchronizing package databases...\x1b[0m\r\r\n \
                       core downloading...\r core 100%\r\r\n\
                       :: Proceed with installation? [Y/n] \r\r\n";
        assert_eq!(
            super::sanitize_pty_output(relayed),
            "[sudo] password for koki: \n\
             :: Synchronizing package databases...\n \
             core 100%\n\
             :: Proceed with installation? [Y/n] \n"
        );
    }

    /// Regression: pam_systemd wraps a sudo session's output in OSC 3008
    /// context markers ended by ST (`ESC \`). The OSC rule matched to
    /// the *last* ST in the output, so everything between the markers — the
    /// whole command behind sudo, e.g. all of `paru -Syu`'s pacman output —
    /// was deleted, leaving only the password prompt.
    #[test]
    fn sanitize_pty_output_keeps_output_between_st_terminated_osc_sequences() {
        let behind_sudo = concat!(
            "[sudo] password for user: \r\n",
            "\x1b]3008;start=0f1e2d3c;user=user;comm=sudo;targetuser=root;type=session\x1b\\",
            "A-relay\r\n",
            "B-relay\r\n",
            "\x1b]3008;end=0f1e2d3c\x1b\\",
        );
        assert_eq!(
            super::sanitize_pty_output(behind_sudo),
            "[sudo] password for user: \nA-relay\nB-relay\n"
        );
        // OSC 8 hyperlinks (`ls --hyperlink`, systemd tools) keep their text.
        let links = "\x1b]8;;file:///a\x1b\\a.txt\x1b]8;;\x1b\\ \
                     \x1b]8;;file:///b\x07b.txt\x1b]8;;\x07\n";
        assert_eq!(super::sanitize_pty_output(links), "a.txt b.txt\n");
    }

    #[test]
    fn render_process_output_sanitizes_pty_output() {
        let output = crate::process::ProcessOutput {
            exit_code: 0,
            killed: None,
            stdout: "\x1b[32mok\x1b[0m\n50%\r100%\r\n".as_bytes().to_vec(),
            stderr: Vec::new(),
        };

        let text = super::render_process_output(&output);
        assert!(text.contains("ok"), "{text}");
        assert!(text.contains("100%"), "{text}");
        assert!(!text.contains("\x1b"), "ANSI escape remained: {text:?}");
        assert!(!text.contains('\r'), "carriage return remained: {text:?}");
    }
}
