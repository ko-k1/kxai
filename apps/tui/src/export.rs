//! Exporting the transcript (ADR-0011 decision 8): `/export` hands the whole
//! transcript to `$PAGER`, `/export <path>` writes it to a new file, so the
//! terminal's own tools can read it.
//!
//! The text is Markdown built from the chat entries, not from layouts, so it
//! does not depend on the pane width and needs no block laid out. Collapsed
//! thoughts and tool output are exported in full.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::model::chat::{ChatEntry, ChatEntryKind, ToolActionState};

/// The transcript as Markdown, or `None` when no entry has text.
pub(crate) fn transcript_markdown(entries: &[ChatEntry]) -> Option<String> {
    let blocks: Vec<String> = entries.iter().filter_map(entry_markdown).collect();
    if blocks.is_empty() {
        return None;
    }
    let mut text = blocks.join("\n\n");
    text.push('\n');
    Some(text)
}

fn entry_markdown(entry: &ChatEntry) -> Option<String> {
    let text = entry.text.trim_end();
    match &entry.kind {
        ChatEntryKind::UserMessage => Some(format!("## You\n\n{text}")),
        ChatEntryKind::AssistantToken => (!text.trim().is_empty()).then(|| text.to_string()),
        ChatEntryKind::Thought { .. } => {
            let quoted: Vec<String> = text
                .lines()
                .map(|line| {
                    if line.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect();
            (!text.trim().is_empty()).then(|| format!("> _Thought_\n>\n{}", quoted.join("\n")))
        }
        ChatEntryKind::ToolCall => Some(tool_markdown(text, entry.action.as_ref())),
        ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError => {
            (!text.trim().is_empty()).then(|| fenced(text))
        }
        ChatEntryKind::ResponseFooter => {
            // Stored `|`-joined; shown joined with ` · `, as the footer row.
            let text = crate::markdown::strip_terminal_controls(text);
            let parts: Vec<&str> = text.split('|').filter(|part| !part.is_empty()).collect();
            (!parts.is_empty()).then(|| format!("_{}_", parts.join(" · ")))
        }
        // The separator's text is the turn's date or time.
        ChatEntryKind::Separator if text.trim().is_empty() => Some("---".to_string()),
        ChatEntryKind::Separator => Some(format!("---\n\n_{}_", text.trim())),
    }
}

fn tool_markdown(heading: &str, action: Option<&ToolActionState>) -> String {
    match action {
        Some(ToolActionState::Finished {
            duration,
            succeeded,
            output,
            ..
        }) => {
            let status = if *succeeded { "done" } else { "failed" };
            let status = match duration {
                Some(duration) => format!("{status}, {:.1}s", duration.as_secs_f64()),
                None => status.to_string(),
            };
            let output = output.trim_end();
            if output.is_empty() {
                format!("### {heading} ({status})")
            } else {
                format!("### {heading} ({status})\n\n{}", fenced(output))
            }
        }
        Some(ToolActionState::Running { .. }) => format!("### {heading} (running)"),
        None => format!("### {heading}"),
    }
}

/// `text` in a fence one backtick longer than its longest backtick run, so
/// the text can never close it.
fn fenced(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

/// The pager command line: `$PAGER` through the shell, so `less -R` works,
/// or the platform's pager when it is unset or blank.
pub(crate) fn pager_command(pager: Option<&str>) -> Command {
    let pager = pager.map(str::trim).filter(|pager| !pager.is_empty());
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/C", pager.unwrap_or("more")]);
        command
    }
    #[cfg(not(windows))]
    {
        match pager {
            Some(pager) => {
                let mut command = Command::new("sh");
                command.args(["-c", pager]);
                command
            }
            None => Command::new("less"),
        }
    }
}

/// Run `command` with `text` on its stdin and wait for it. The terminal must
/// already be handed back to the pager.
pub(crate) fn page(mut command: Command, text: &str) -> Result<(), String> {
    let program = describe(&command);
    let mut child = command
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start the pager `{program}`: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // WHY: a pager quit before reading everything closes the pipe; that
        // is the reader's choice, not a failure.
        match stdin.write_all(text.as_bytes()) {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
                let _ = child.wait();
                return Err(format!("Could not write to the pager `{program}`: {error}"));
            }
            _ => {}
        }
    }
    let status = child
        .wait()
        .map_err(|error| format!("The pager `{program}` failed: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("The pager `{program}` exited with {status}"))
    }
}

/// The pager as the user named it: the shell's command line, not the shell.
fn describe(command: &Command) -> String {
    match command.get_args().last() {
        Some(line) if matches!(command.get_program().to_str(), Some("sh" | "cmd")) => {
            line.to_string_lossy().into_owned()
        }
        _ => command.get_program().to_string_lossy().into_owned(),
    }
}

/// Write `text` to `path`, which must not exist yet.
pub(crate) fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    fn tool(heading: &str, output: &str, succeeded: bool) -> ChatEntry {
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: heading.into(),
            action: Some(ToolActionState::Finished {
                duration: Some(Duration::from_millis(1250)),
                succeeded,
                output: output.into(),
                expanded: false,
            }),
        }
    }

    #[test]
    fn every_entry_kind_becomes_markdown_with_collapsed_parts_in_full() {
        let entries = vec![
            entry(ChatEntryKind::UserMessage, "list the files"),
            entry(
                ChatEntryKind::Thought {
                    duration: Some(Duration::from_secs(2)),
                    expanded: false,
                },
                "look first\n\nthen answer",
            ),
            tool("[bash] ls", "a.rs\nb.rs\n", true),
            tool("[read_file] c.rs", "not found", false),
            entry(
                ChatEntryKind::AssistantToken,
                "Two files: `a.rs` and **b.rs**.\n",
            ),
            entry(ChatEntryKind::ResponseFooter, "Ask|mock|1.3s"),
            entry(ChatEntryKind::Separator, "10/22/2026"),
            entry(ChatEntryKind::Separator, ""),
        ];

        let text = transcript_markdown(&entries).unwrap();

        assert_eq!(
            text,
            "## You\n\nlist the files\n\n\
             > _Thought_\n>\n> look first\n>\n> then answer\n\n\
             ### [bash] ls (done, 1.2s)\n\n```\na.rs\nb.rs\n```\n\n\
             ### [read_file] c.rs (failed, 1.2s)\n\n```\nnot found\n```\n\n\
             Two files: `a.rs` and **b.rs**.\n\n\
             _Ask · mock · 1.3s_\n\n\
             ---\n\n_10/22/2026_\n\n\
             ---\n"
        );
    }

    #[test]
    fn a_backtick_run_in_tool_output_gets_a_longer_fence() {
        let text =
            transcript_markdown(&[tool("[read_file] a.md", "````rust\nfn a() {}\n````", true)])
                .unwrap();

        assert!(
            text.contains("\n`````\n````rust\nfn a() {}\n````\n`````\n"),
            "{text}"
        );
    }

    #[test]
    fn a_transcript_without_text_exports_nothing() {
        assert_eq!(transcript_markdown(&[]), None);
        assert_eq!(
            transcript_markdown(&[entry(ChatEntryKind::AssistantToken, "  \n")]),
            None
        );
    }

    #[test]
    fn the_pager_is_pager_through_the_shell_or_the_platform_default() {
        let set = pager_command(Some("less -R"));
        let unset = pager_command(None);
        let blank = pager_command(Some("  "));
        #[cfg(not(windows))]
        {
            assert_eq!(set.get_program(), "sh");
            assert_eq!(set.get_args().collect::<Vec<_>>(), ["-c", "less -R"]);
            assert_eq!(unset.get_program(), "less");
            assert_eq!(blank.get_program(), "less");
        }
        #[cfg(windows)]
        {
            assert_eq!(set.get_args().collect::<Vec<_>>(), ["/C", "less -R"]);
            assert_eq!(unset.get_args().collect::<Vec<_>>(), ["/C", "more"]);
            assert_eq!(blank.get_args().collect::<Vec<_>>(), ["/C", "more"]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_pager_reads_the_text_and_a_failing_pager_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("paged.md");
        let pager = format!("cat > '{}'", out.display());

        page(pager_command(Some(&pager)), "## You\n\nhi\n").unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "## You\n\nhi\n");

        let error = page(pager_command(Some("exit 3")), "text").unwrap_err();
        assert!(error.contains("`exit 3` exited with"), "{error}");

        let missing = page(Command::new("koteli-no-such-pager"), "text").unwrap_err();
        assert!(
            missing.starts_with("Could not start the pager"),
            "{missing}"
        );
    }

    #[test]
    fn writing_refuses_an_existing_file_and_leaves_it_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.md");

        write_new(&path, "first").unwrap();
        let error = write_new(&path, "second").unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
    }
}
