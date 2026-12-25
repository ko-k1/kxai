use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use koteli_application::project_context::{ProjectContext as WorkspaceContext, RepositoryEntry};
use koteli_core::tool::ChatMessage;

use crate::model::chat::{InputMention, MentionCandidate, MentionKind, PreparedChatTurn};

/// Mention-surface view over the project checkout.
///
/// The TUI model owns mention state and prepared messages; traversal, path
/// containment, and bounded attachment reads belong to
/// `koteli_application::project_context`. This adapter only ranks and labels
/// what that returns.
pub(crate) struct ProjectContext {
    workspace: WorkspaceContext,
}

impl ProjectContext {
    /// The files in `folder` of the project at `root`, named from `folder`.
    pub(crate) fn new(root: &Path, folder: &Path) -> Self {
        Self {
            workspace: WorkspaceContext::in_folder(root, folder),
        }
    }

    pub(crate) fn mention_candidates(&self) -> Vec<MentionCandidate> {
        let mut entries = BTreeMap::<(u8, String), MentionCandidate>::new();
        for entry in self.workspace.entries() {
            let candidate = candidate_for(entry);
            entries.insert((candidate.kind.rank(), candidate.target.clone()), candidate);
        }
        entries.into_values().collect()
    }

    pub(crate) fn prepare_turn(
        &self,
        input: String,
        mentions: &[InputMention],
    ) -> PreparedChatTurn {
        let visible_prompt = input.trim().to_string();
        let mut messages = vec![ChatMessage::user(visible_prompt.clone())];
        let mut attachment_fallbacks = Vec::new();
        let mut inline_file_bytes = 0;
        let mut seen = HashSet::new();
        let mut ordered = mentions.to_vec();
        ordered.sort_by_key(|mention| mention.range.start);

        for mention in &ordered {
            if !seen.insert((mention.kind, mention.target.clone())) {
                continue;
            }
            let attachment = match mention.kind {
                MentionKind::File => self
                    .workspace
                    .file_attachment(&mention.target, &mut inline_file_bytes),
                MentionKind::Folder => self.workspace.directory_attachment(&mention.target),
            };
            let message_index = messages.len();
            if !attachment.is_metadata_only() {
                attachment_fallbacks.push((message_index, attachment.metadata));
            }
            messages.push(attachment.message);
        }

        PreparedChatTurn::with_attachment_fallbacks(visible_prompt, messages, attachment_fallbacks)
    }
}

/// Folders carry a trailing separator so the completion inserts a path the
/// user can keep typing into.
fn candidate_for(entry: RepositoryEntry) -> MentionCandidate {
    let kind = if entry.is_directory {
        MentionKind::Folder
    } else {
        MentionKind::File
    };
    let mut target = entry.target;
    if entry.is_directory {
        target.push('/');
    }
    MentionCandidate {
        kind,
        description: kind.label().into(),
        target,
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::ContextTrust;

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

    fn mention(index: usize, kind: MentionKind, target: &str) -> InputMention {
        InputMention {
            range: index..index + 1,
            kind,
            target: target.into(),
            generated_separator: false,
        }
    }

    #[test]
    fn candidates_list_folders_first_with_a_trailing_separator() {
        let root = project(&[("src/lib.rs", "")]);
        let context = ProjectContext::new(root.path(), root.path());

        let candidates = context.mention_candidates();
        let targets = candidates
            .iter()
            .map(|candidate| candidate.target.as_str())
            .collect::<Vec<_>>();

        assert_eq!(targets.first(), Some(&"src/"));
        assert!(targets.contains(&"src/lib.rs"));
    }

    #[test]
    fn a_prepared_turn_keeps_the_prompt_trusted_and_its_attachments_untrusted() {
        let root = project(&[("notes.txt", "hello")]);
        let context = ProjectContext::new(root.path(), root.path());

        let turn = context.prepare_turn(
            "inspect this".into(),
            &[mention(0, MentionKind::File, "notes.txt")],
        );

        assert_eq!(turn.visible_prompt, "inspect this");
        assert!(turn.messages[0].is_direct_user_request());
        assert_eq!(turn.messages[1].trust, ContextTrust::UntrustedData);
        assert!(turn.messages[1].content.contains("hello"));
    }

    #[test]
    fn a_repeated_mention_is_attached_only_once() {
        let root = project(&[("notes.txt", "hello")]);
        let context = ProjectContext::new(root.path(), root.path());

        let turn = context.prepare_turn(
            "inspect".into(),
            &[
                mention(0, MentionKind::File, "notes.txt"),
                mention(2, MentionKind::File, "notes.txt"),
            ],
        );

        assert_eq!(turn.messages.len(), 2);
    }
}
