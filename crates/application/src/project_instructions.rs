//! The project's instruction file, read for daemon chat turns and for task
//! workers alike.
//!
//! WHY a file in the repository: other agent harnesses read an `AGENTS.md`
//! at the project root, so a project written for them guides koteli too, and
//! `/init` writes a starting one. WHY untrusted: it arrives with a cloned
//! repository, so it is reference data for the model, never an instruction
//! that changes what a turn or a task may do. Permissions stay with the
//! profile, the task's capabilities, and the confirmation policy.
//!
//! WHY one loader: chat and workers must see the same text under the same
//! cap and the same link refusal, or a delegated change would follow other
//! conventions than the chat that asked for it.

use std::path::Path;

use koteli_core::tool::ChatMessage;
use koteli_infrastructure::project_path::ProjectPathResolver;

/// The instruction file's name at the project root.
pub(crate) const INSTRUCTIONS_FILE: &str = "AGENTS.md";
/// The most of the file a model call receives.
///
/// WHY bounded: the file is sent with every model call, so a large one would
/// crowd out the conversation it is meant to guide.
pub(crate) const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;
/// The source label the model sees on the guidance.
pub(crate) const INSTRUCTIONS_SOURCE: &str = "project_instructions:AGENTS.md";

/// The guidance message for work in `project_root`, or `None` when the
/// project has no readable `AGENTS.md`.
///
/// A file reached through a link is refused, as the repository refuses one,
/// so the guidance cannot be read from outside the project.
pub(crate) fn project_instructions(project_root: &Path) -> Option<ChatMessage> {
    let path = match ProjectPathResolver::new(project_root)
        .and_then(|resolver| resolver.resolve_without_links(INSTRUCTIONS_FILE))
    {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "project instructions skipped");
            return None;
        }
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "project instructions unreadable");
            return None;
        }
    };
    let total = bytes.len();
    let mut text = String::from_utf8_lossy(&bytes[..total.min(MAX_INSTRUCTION_BYTES)]).into_owned();
    if total > MAX_INSTRUCTION_BYTES {
        // WHY trimmed: the cut may fall inside a character, which the lossy
        // decode turned into a replacement character.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
        text.push_str(&format!(
            "\n\n[{INSTRUCTIONS_FILE} is {total} bytes; only the first {MAX_INSTRUCTION_BYTES} are shown]"
        ));
    }
    if text.trim().is_empty() {
        return None;
    }
    tracing::debug!(bytes = total, "project instructions loaded");
    Some(ChatMessage::untrusted_user(text, INSTRUCTIONS_SOURCE))
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::ContextTrust;

    use super::*;

    #[test]
    fn a_project_without_the_file_has_no_guidance() {
        let root = tempfile::tempdir().unwrap();
        assert!(project_instructions(root.path()).is_none());
    }

    #[test]
    fn the_file_becomes_untrusted_guidance_with_its_source() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(INSTRUCTIONS_FILE),
            "Run `make check` before done.\n",
        )
        .unwrap();

        let guidance = project_instructions(root.path()).expect("guidance");

        assert_eq!(guidance.content, "Run `make check` before done.\n");
        assert_eq!(guidance.trust, ContextTrust::UntrustedData);
        assert_eq!(guidance.source.as_deref(), Some(INSTRUCTIONS_SOURCE));
    }

    #[test]
    fn an_oversized_file_is_cut_and_says_so() {
        let root = tempfile::tempdir().unwrap();
        // A two-byte character straddles the limit.
        let mut text = "a".repeat(MAX_INSTRUCTION_BYTES - 1);
        text.push('é');
        text.push_str(&"b".repeat(100));
        std::fs::write(root.path().join(INSTRUCTIONS_FILE), &text).unwrap();

        let guidance = project_instructions(root.path()).expect("guidance");

        assert!(
            guidance
                .content
                .starts_with(&"a".repeat(MAX_INSTRUCTION_BYTES - 1))
        );
        assert!(!guidance.content.contains('\u{FFFD}'), "no half character");
        assert!(!guidance.content.contains("bb"), "nothing past the limit");
        assert!(
            guidance.content.ends_with(&format!(
                "only the first {MAX_INSTRUCTION_BYTES} are shown]"
            )),
            "{}",
            &guidance.content[guidance.content.len() - 80..]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_through_a_link_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("notes.md"), "read me from outside").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("notes.md"),
            root.path().join(INSTRUCTIONS_FILE),
        )
        .unwrap();

        assert!(project_instructions(root.path()).is_none());
    }

    #[test]
    fn an_empty_file_gives_no_guidance() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(INSTRUCTIONS_FILE), " \n\n").unwrap();
        assert!(project_instructions(root.path()).is_none());
    }
}
