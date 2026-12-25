//! Bounded reads that turn a repository path into prompt content.
//!
//! WHY: every read here is attacker-influenced content heading for a model
//! prompt, so each one is size-bounded and wrapped as untrusted, and the
//! budgets live beside the reads rather than in a caller that may forget them.

use std::io::Read;
use std::path::Path;

use koteli_core::tool::ChatMessage;
use koteli_infrastructure::tools::visit_repository;

use super::ProjectContext;

/// Largest single file inlined into a turn.
const MAX_INLINE_FILE_BYTES: u64 = 256 * 1024;
/// Largest total inlined across one turn's attachments.
const MAX_TOTAL_INLINE_FILE_BYTES: u64 = 512 * 1024;
/// Largest directory listing rendered into a tree.
const MAX_DIRECTORY_ENTRIES: usize = 2_000;
/// Byte ceiling on the rendered tree itself.
const MAX_DIRECTORY_BYTES: usize = 128 * 1024;

/// What the `source` of a message that attaches a file starts with, before
/// the file's path.
const FILE_SOURCE: &str = "repository_file:";
/// What stands between an attached file's description and its text.
const CONTENTS_HEADING: &str = "\n\nContents:\n";

/// The path and the whole text of the file a user's message with this
/// `source` and `content` attaches, as [`ProjectContext::file_attachment`]
/// writes it; `None` for any other message and for a file attached without
/// its text.
///
/// WHY read back from the message: a client attaches files, and the daemon
/// must know which ones the conversation was shown, and at which version
/// (I-103 S12e).
pub(crate) fn attached_file<'a>(
    source: Option<&'a str>,
    content: &'a str,
) -> Option<(&'a str, &'a str)> {
    let path = source?.strip_prefix(FILE_SOURCE)?;
    let (_, text) = content.split_once(CONTENTS_HEADING)?;
    Some((path, text))
}

/// A repository path rendered for a prompt.
pub struct Attachment {
    /// The message to place in the conversation, always untrusted.
    pub message: ChatMessage,
    /// Size/type summary that survives when the body is later dropped to fit
    /// the context window.
    pub metadata: String,
}

impl Attachment {
    fn new(message: ChatMessage, metadata: String) -> Self {
        Self { message, metadata }
    }

    /// Whether the body is the metadata line, meaning no content was inlined.
    pub fn is_metadata_only(&self) -> bool {
        self.message.content == self.metadata
    }
}

enum FileRead {
    Inline {
        size: u64,
        content: String,
    },
    Omitted {
        size: Option<u64>,
        kind: &'static str,
        reason: &'static str,
    },
}

impl FileRead {
    fn omitted(size: Option<u64>, kind: &'static str, reason: &'static str) -> Self {
        Self::Omitted { size, kind, reason }
    }
}

impl ProjectContext {
    /// Read `target` into a turn, charging its bytes against `inline_total`.
    ///
    /// `inline_total` carries the running per-turn budget across calls, so a
    /// caller attaching several files cannot exceed the turn ceiling by
    /// attaching each one individually.
    pub fn file_attachment(&self, target: &str, inline_total: &mut u64) -> Attachment {
        let source = format!("{FILE_SOURCE}{target}");
        match self.read_file(&self.named_from.join(target), *inline_total) {
            FileRead::Inline { size, content } => {
                let metadata = attachment_metadata(
                    target,
                    Some(size),
                    "UTF-8 text file",
                    "content omitted to fit the context window",
                );
                *inline_total = inline_total.saturating_add(size);
                let inline = format!(
                    "Repository file: {target}\nSize: {size} bytes\nType: UTF-8 text{CONTENTS_HEADING}{content}"
                );
                Attachment::new(ChatMessage::untrusted_user(inline, source), metadata)
            }
            FileRead::Omitted { size, kind, reason } => {
                let metadata = attachment_metadata(target, size, kind, reason);
                Attachment::new(
                    ChatMessage::untrusted_user(metadata.clone(), source),
                    metadata,
                )
            }
        }
    }

    fn read_file(&self, relative: &Path, inline_total: u64) -> FileRead {
        let Some(path) = self.validated_repository_path(relative) else {
            return FileRead::omitted(
                None,
                "unavailable file",
                "path is unavailable or outside the repository",
            );
        };
        let Ok(file_metadata) = std::fs::metadata(&path) else {
            return FileRead::omitted(None, "unreadable file", "metadata could not be read");
        };
        let size = file_metadata.len();
        if !file_metadata.is_file() {
            return FileRead::omitted(Some(size), "not a regular file", "content omitted");
        }
        if size > MAX_INLINE_FILE_BYTES {
            return FileRead::omitted(
                Some(size),
                "oversized file",
                "content exceeds the 256 KiB per-file limit",
            );
        }
        if inline_total.saturating_add(size) > MAX_TOTAL_INLINE_FILE_BYTES {
            return FileRead::omitted(
                Some(size),
                "regular file",
                "content exceeds the 512 KiB turn limit",
            );
        }

        let Ok(file) = std::fs::File::open(&path) else {
            return FileRead::omitted(Some(size), "unreadable file", "content could not be read");
        };
        // WHY: read one byte past the limit so a file that grew between the
        // metadata check and the open is still caught instead of streaming in.
        let mut bytes = Vec::with_capacity(size.min(MAX_INLINE_FILE_BYTES) as usize + 1);
        if file
            .take(MAX_INLINE_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return FileRead::omitted(Some(size), "unreadable file", "content could not be read");
        }
        let actual_size = bytes.len() as u64;
        if actual_size > MAX_INLINE_FILE_BYTES {
            return FileRead::omitted(
                Some(size.max(actual_size)),
                "oversized file",
                "content exceeds the 256 KiB per-file limit",
            );
        }
        let Ok(content) = std::str::from_utf8(&bytes) else {
            return FileRead::omitted(Some(actual_size), "binary file", "binary content omitted");
        };
        if content.contains('\0') {
            return FileRead::omitted(Some(actual_size), "binary file", "binary content omitted");
        }
        if inline_total.saturating_add(actual_size) > MAX_TOTAL_INLINE_FILE_BYTES {
            return FileRead::omitted(
                Some(actual_size),
                "UTF-8 text file",
                "content exceeds the 512 KiB turn limit",
            );
        }
        FileRead::Inline {
            size: actual_size,
            content: content.to_owned(),
        }
    }

    /// Render `target` as an indented tree, bounded by entry count and bytes.
    pub fn directory_attachment(&self, target: &str) -> Attachment {
        let source = format!("repository_directory:{target}");
        let relative = &self.named_from.join(target.trim_end_matches(['/', '\\']));
        if !self.policy_allows(relative, true) {
            return metadata_only(
                target,
                source,
                "unavailable directory",
                "path is unavailable or outside the repository",
            );
        }
        let Some(resolver) = &self.resolver else {
            return unavailable_directory(target, source);
        };
        if resolver.resolve_directory(relative).is_err() {
            return unavailable_directory(target, source);
        }

        let mut tree = format!("Repository directory: {target}\n\n{target}\n");
        let mut total = 0usize;
        let mut shown = 0usize;
        let result = visit_repository(
            resolver,
            relative,
            &self.ignore_set,
            |entry, is_directory| {
                if !self.policy_allows(entry, is_directory) {
                    return true;
                }
                total += 1;
                let child = entry.strip_prefix(relative).unwrap_or(entry);
                let depth = child.components().count().saturating_sub(1);
                let name = child
                    .file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default();
                let line = format!(
                    "{}{}{}\n",
                    "  ".repeat(depth + 1),
                    name,
                    if is_directory { "/" } else { "" }
                );
                // WHY: the 96-byte headroom reserves room for the trailing
                // "[N entries omitted]" line, which is appended after the budget
                // check and would otherwise push the tree past the ceiling.
                if shown < MAX_DIRECTORY_ENTRIES
                    && tree.len().saturating_add(line.len()).saturating_add(96)
                        <= MAX_DIRECTORY_BYTES
                {
                    tree.push_str(&line);
                    shown += 1;
                }
                true
            },
        );
        if result.is_err() {
            return metadata_only(
                target,
                source,
                "unreadable directory",
                "tree could not be read",
            );
        }
        let omitted = total.saturating_sub(shown);
        if omitted > 0 {
            tree.push_str(&format!("[{omitted} entries omitted]\n"));
        }
        let metadata = attachment_metadata(
            target,
            None,
            &format!("repository directory ({total} entries)"),
            "tree omitted to fit the context window",
        );
        Attachment::new(ChatMessage::untrusted_user(tree, source), metadata)
    }
}

fn metadata_only(target: &str, source: String, kind: &str, reason: &str) -> Attachment {
    let metadata = attachment_metadata(target, None, kind, reason);
    Attachment::new(
        ChatMessage::untrusted_user(metadata.clone(), source),
        metadata,
    )
}

fn unavailable_directory(target: &str, source: String) -> Attachment {
    metadata_only(target, source, "unavailable directory", "tree omitted")
}

fn attachment_metadata(target: &str, size: Option<u64>, kind: &str, reason: &str) -> String {
    format!(
        "Repository attachment metadata\nPath: {target}\nSize: {}\nType: {kind}\nContent: {reason}",
        size.map(|size| format!("{size} bytes"))
            .unwrap_or_else(|| "unknown".into())
    )
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::ContextTrust;

    use super::*;

    fn project(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, contents) in files {
            let full = root.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, contents).unwrap();
        }
        root
    }

    #[test]
    fn a_text_file_is_inlined_and_charged_against_the_turn_budget() {
        let root = project(&[("src/lib.rs", b"fn main() {}")]);
        let context = ProjectContext::new(root.path());
        let mut budget = 0;

        let attachment = context.file_attachment("src/lib.rs", &mut budget);

        assert!(attachment.message.content.contains("fn main() {}"));
        assert_eq!(budget, "fn main() {}".len() as u64);
        assert!(!attachment.is_metadata_only());
    }

    #[test]
    fn a_file_outside_the_repository_is_refused_without_reading_it() {
        let root = project(&[("src/lib.rs", b"")]);
        let context = ProjectContext::new(root.path());
        let mut budget = 0;

        let attachment = context.file_attachment("../../../etc/passwd", &mut budget);

        assert!(attachment.is_metadata_only());
        assert!(attachment.message.content.contains("unavailable file"));
        assert_eq!(budget, 0);
    }

    /// I-104 S1: read under the project's rules, named from the folder.
    #[test]
    fn a_folders_attachments_are_named_from_it_and_read_by_the_projects_rules() {
        let root = project(&[
            (".agentignore", b"sub/private.txt\nsub/hidden/\n"),
            ("top.txt", b"top words"),
            ("sub/notes.txt", b"the notes"),
            ("sub/private.txt", b"private words"),
            ("sub/hidden/far.txt", b""),
            ("sub/deep/far.txt", b""),
        ]);
        let context = ProjectContext::in_folder(root.path(), &root.path().join("sub"));
        let file = |target| context.file_attachment(target, &mut 0).message;

        let shown = file("notes.txt");
        assert_eq!(
            attached_file(shown.source.as_deref(), &shown.content),
            Some(("notes.txt", "the notes"))
        );
        for target in [
            "private.txt",
            "sub/notes.txt",
            "../top.txt",
            "../sub/private.txt",
        ] {
            assert!(
                file(target).content.contains("unavailable file"),
                "{target}"
            );
        }

        let tree = |target| context.directory_attachment(target).message;
        let deep = tree("deep/");
        assert_eq!(deep.source.as_deref(), Some("repository_directory:deep/"));
        assert!(deep.content.contains("far.txt"), "{}", deep.content);
        for target in ["hidden/", "../", "sub/"] {
            assert!(
                tree(target).content.contains("unavailable directory"),
                "{target}"
            );
        }
    }

    #[test]
    fn an_inlined_file_is_marked_untrusted_and_attributed_to_its_path() {
        let root = project(&[("src/lib.rs", b"fn main() {}")]);
        let context = ProjectContext::new(root.path());
        let mut budget = 0;

        let attachment = context.file_attachment("src/lib.rs", &mut budget);

        assert_eq!(attachment.message.trust, ContextTrust::UntrustedData);
        assert_eq!(
            attachment.message.source.as_deref(),
            Some("repository_file:src/lib.rs")
        );
    }

    /// I-103 S12e: the daemon tells from a message which file it shows whole;
    /// one attached without its text, and words a user typed, show none.
    #[test]
    fn an_inlined_file_is_known_again_from_its_message() {
        let text = "one\n\nContents:\ntwo\n";
        let root = project(&[("notes.md", text.as_bytes()), ("blob.bin", &[0, 1])]);
        let context = ProjectContext::new(root.path());
        let attach = |target| context.file_attachment(target, &mut 0).message;

        let shown = attach("notes.md");
        let source = shown.source.as_deref();
        assert_eq!(
            attached_file(source, &shown.content),
            Some(("notes.md", text))
        );
        assert_eq!(attached_file(None, &shown.content), None);
        let summarized = attach("blob.bin");
        let source = summarized.source.as_deref();
        assert_eq!(attached_file(source, &summarized.content), None);
    }

    #[test]
    fn a_file_over_the_per_file_limit_is_summarized_rather_than_inlined() {
        let oversized = vec![b'a'; MAX_INLINE_FILE_BYTES as usize + 1];
        let root = project(&[("large.txt", oversized.as_slice())]);
        let context = ProjectContext::new(root.path());
        let mut budget = 0;

        let attachment = context.file_attachment("large.txt", &mut budget);

        assert!(attachment.is_metadata_only());
        assert!(attachment.message.content.contains("oversized file"));
        assert!(attachment.message.content.contains("256 KiB"));
        assert_eq!(budget, 0);
    }

    #[test]
    fn a_binary_file_is_summarized_rather_than_inlined() {
        let root = project(&[("blob.bin", &[0x00, 0x01, 0x02])]);
        let context = ProjectContext::new(root.path());
        let mut budget = 0;

        let attachment = context.file_attachment("blob.bin", &mut budget);

        assert!(attachment.is_metadata_only());
        assert!(attachment.message.content.contains("binary file"));
        assert_eq!(budget, 0);
    }

    #[test]
    fn an_exhausted_turn_budget_omits_further_content() {
        let root = project(&[("src/lib.rs", b"fn main() {}")]);
        let context = ProjectContext::new(root.path());
        let mut budget = MAX_TOTAL_INLINE_FILE_BYTES;

        let attachment = context.file_attachment("src/lib.rs", &mut budget);

        assert!(attachment.is_metadata_only());
        assert!(attachment.message.content.contains("512 KiB turn limit"));
    }

    #[test]
    fn a_directory_renders_an_indented_tree() {
        let root = project(&[("src/app/main.rs", b""), ("src/lib.rs", b"")]);
        let context = ProjectContext::new(root.path());

        let attachment = context.directory_attachment("src");

        assert!(
            attachment
                .message
                .content
                .contains("Repository directory: src")
        );
        assert!(attachment.message.content.contains("main.rs"));
        assert!(attachment.message.content.contains("app/"));
    }

    #[test]
    fn a_directory_tree_caps_entries_and_reports_the_omitted_count() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("many")).unwrap();
        for index in 0..=MAX_DIRECTORY_ENTRIES {
            std::fs::write(root.path().join(format!("many/f{index:04}")), "").unwrap();
        }
        let context = ProjectContext::new(root.path());

        let attachment = context.directory_attachment("many/");

        assert!(attachment.message.content.len() < MAX_DIRECTORY_BYTES);
        assert!(attachment.message.content.contains("[1 entries omitted]"));
    }

    #[test]
    fn a_missing_directory_is_reported_as_unavailable() {
        let root = project(&[("src/lib.rs", b"")]);
        let context = ProjectContext::new(root.path());

        let attachment = context.directory_attachment("does-not-exist");

        assert!(attachment.is_metadata_only());
        assert!(attachment.message.content.contains("unavailable directory"));
    }
}
