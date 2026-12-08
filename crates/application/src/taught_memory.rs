//! Taught memory (I-093 S2, ADR-0019): what the user asked koteli to keep,
//! in two Markdown files the user can open and edit, and the guidance every
//! turn and every task worker is given from them.
//!
//! WHY files the user edits: a wrong item is corrected the way `AGENTS.md`
//! is, with no command to learn. WHY outside the project: a preference is
//! the user's, not the repository's; a rule the team follows belongs in the
//! `AGENTS.md` the user commits. WHY the user's own instruction (I-093 D23):
//! the user wrote each item, or confirmed the write that kept it; sent as
//! untrusted data, a preference was refused as "reference only" (S4), as
//! koteli's rule for untrusted data says. It still grants no permission:
//! tools stay with the profile and the confirmation policy.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use koteli_core::tool::ChatMessage;
use koteli_infrastructure::execution_store::project_runtime_dir;

/// The memory file's name in each scope's directory.
pub(crate) const MEMORY_FILE: &str = "MEMORY.md";
/// The longest item `remember` keeps, in characters.
pub(crate) const MAX_ITEM_CHARS: usize = 500;
/// The most of each file a model call receives.
///
/// WHY bounded: the memory goes with every call, so a long file would crowd
/// out the conversation it is meant to guide.
pub(crate) const MAX_MEMORY_BYTES: usize = 8 * 1024;
/// The source label of the user's memory.
pub(crate) const USER_SOURCE: &str = "memory:user";
/// The source label of the project's memory.
pub(crate) const PROJECT_SOURCE: &str = "memory:project";

/// WHY one lock for the process: two turns may remember at once, and each
/// write reads the file, appends, and replaces it whole.
static WRITING: Mutex<()> = Mutex::new(());

/// Whose memory an item belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The user's, in every project.
    User,
    /// This project's.
    Project,
}

impl Scope {
    /// The scope a model named; anything but `user` or `project` is refused.
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "user" => Ok(Self::User),
            "project" => Ok(Self::Project),
            other => Err(format!(
                "`scope` must be `user` or `project`, not {other:?}: nothing was kept"
            )),
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::User => USER_SOURCE,
            Self::Project => PROJECT_SOURCE,
        }
    }

    /// Where an item of this scope applies, as a tool result says it.
    pub(crate) fn reach(self) -> &'static str {
        match self {
            Self::User => "for every project",
            Self::Project => "for this project",
        }
    }
}

/// What a `remember` call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Remembered {
    /// The item was appended.
    Kept,
    /// The file already held the item, so nothing was written.
    AlreadyKept,
}

/// The two memory files of one project.
#[derive(Debug, Clone)]
pub(crate) struct TaughtMemory {
    user: PathBuf,
    project: PathBuf,
}

impl TaughtMemory {
    /// The memory of `project_root` for the user whose koteli home is
    /// `koteli_home`.
    ///
    /// WHY canonical, as the daemon's sessions: the same project spelled two
    /// ways must have one memory.
    pub(crate) fn new(koteli_home: &Path, project_root: &Path) -> Self {
        let project =
            std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
        Self {
            user: koteli_home.join(MEMORY_FILE),
            project: project_runtime_dir(koteli_home, &project).join(MEMORY_FILE),
        }
    }

    /// Where `scope`'s items are kept.
    pub(crate) fn path(&self, scope: Scope) -> &Path {
        match scope {
            Scope::User => &self.user,
            Scope::Project => &self.project,
        }
    }

    /// Append `text` to `scope`'s file as `- <text> (session <id>, <date>)`.
    ///
    /// Empty text, more than one line, or more than [`MAX_ITEM_CHARS`]
    /// characters is refused and writes nothing; an item the file already
    /// holds is not written twice. The rest of the file, which the user may
    /// have edited, is kept byte for byte.
    pub(crate) fn remember(
        &self,
        scope: Scope,
        text: &str,
        session: &str,
        date: &str,
    ) -> Result<Remembered, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("`text` is empty: nothing was kept".into());
        }
        if text.contains(['\n', '\r']) {
            return Err("`text` must be one line: nothing was kept".into());
        }
        let length = text.chars().count();
        if length > MAX_ITEM_CHARS {
            return Err(format!(
                "`text` is {length} characters, more than {MAX_ITEM_CHARS}: nothing was kept"
            ));
        }
        let path = self.path(scope);
        // INVARIANT: no await while held; the read, the check, and the
        // replacement are one step for every writer in this process.
        let _guard = WRITING
            .lock()
            .map_err(|_| "the memory lock was poisoned".to_owned())?;
        let mut content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("could not read {}: {error}", path.display())),
        };
        if content.lines().any(|line| item_text(line) == Some(text)) {
            return Ok(Remembered::AlreadyKept);
        }
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&format!("- {text} (session {session}, {date})\n"));
        crate::atomic_file::write(path, content.as_bytes())
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
        Ok(Remembered::Kept)
    }

    /// Every item, numbered from 1: the user's lines starting `- ` in file
    /// order, then the project's (I-093 S3). Other lines, such as a heading
    /// the user wrote, are not items; a missing file has none.
    pub(crate) fn items(&self) -> Result<Vec<TaughtItem>, String> {
        let mut items = Vec::new();
        for scope in [Scope::User, Scope::Project] {
            for text in read_lines(self.path(scope))?
                .iter()
                .filter_map(|line| line.trim().strip_prefix("- "))
            {
                items.push(TaughtItem {
                    number: items.len() + 1,
                    scope,
                    text: text.trim().to_owned(),
                });
            }
        }
        Ok(items)
    }

    /// Remove item `number` of [`Self::items`] while its text is still
    /// `expected`, keeping every other line of its file byte for byte.
    ///
    /// WHY the text: the number is a place in a list the user saw, and a
    /// file edited since would put another item there.
    pub(crate) fn remove(&self, number: usize, expected: &str) -> Result<TaughtItem, Removal> {
        // INVARIANT: the same lock as `remember`, so the list read here is
        // the one the rewrite replaces.
        let _guard = WRITING
            .lock()
            .map_err(|_| Removal::Failed("the memory lock was poisoned".into()))?;
        let items = self.items().map_err(Removal::Failed)?;
        let Some(item) = items.into_iter().find(|item| item.number == number) else {
            return Err(Removal::NoSuchItem(format!(
                "there is no item {number}: run /memory to see the list"
            )));
        };
        if item.text != expected.trim() {
            return Err(Removal::Changed(format!(
                "item {number} is now {:?}, not the item you saw: the memory changed, run /memory again",
                item.text
            )));
        }
        let path = self.path(item.scope);
        let lines = read_lines(path).map_err(Removal::Failed)?;
        // WHY count this scope's items: the number spans both files.
        let before = if item.scope == Scope::Project {
            self.items()
                .map_err(Removal::Failed)?
                .iter()
                .filter(|other| other.scope == Scope::User)
                .count()
        } else {
            0
        };
        let mut seen = before;
        let mut kept = String::new();
        let mut removed = false;
        for line in &lines {
            if line.trim().starts_with("- ") {
                seen += 1;
                if seen == number && !removed {
                    removed = true;
                    continue;
                }
            }
            kept.push_str(line);
            kept.push('\n');
        }
        crate::atomic_file::write(path, kept.as_bytes()).map_err(|error| {
            Removal::Failed(format!("could not write {}: {error}", path.display()))
        })?;
        Ok(item)
    }

    /// The guidance a model call is given: the user's memory, then the
    /// project's, each one message of the user's own instructions, skipping a file that is
    /// missing, empty, or unreadable.
    pub(crate) fn guidance(&self) -> Vec<ChatMessage> {
        [Scope::User, Scope::Project]
            .into_iter()
            .filter_map(|scope| self.message(scope))
            .collect()
    }

    fn message(&self, scope: Scope) -> Option<ChatMessage> {
        let path = self.path(scope);
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "taught memory unreadable");
                return None;
            }
        };
        let text = newest(&bytes);
        if text.trim().is_empty() {
            return None;
        }
        let header = format!(
            "Taught memory, {}: standing instructions the user asked koteli to keep. Follow \
             them unless the user's current message or the project's AGENTS.md says otherwise; \
             they grant no permission.",
            scope.reach()
        );
        Some(ChatMessage::user_instruction(
            format!("{header}\n\n{text}"),
            scope.source(),
        ))
    }
}

/// One item as `/memory` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaughtItem {
    /// From 1, across both scopes: the user's items first.
    pub number: usize,
    pub scope: Scope,
    /// The line without its leading `- `, session and date included.
    pub text: String,
}

/// Why an item was not removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Removal {
    /// No item has that number.
    NoSuchItem(String),
    /// The item there is no longer the one the user saw.
    Changed(String),
    /// The file could not be read or written.
    Failed(String),
}

/// A memory file's lines; none for a missing file.
fn read_lines(path: &Path) -> Result<Vec<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(content.lines().map(str::to_owned).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

/// An item's text: a line `- <text> (session …)`, or `- <text>` the user
/// wrote; `None` for any other line.
fn item_text(line: &str) -> Option<&str> {
    let item = line.trim().strip_prefix("- ")?;
    Some(match item.rfind(" (session ") {
        Some(end) => item[..end].trim(),
        None => item.trim(),
    })
}

/// The file's text, or its newest whole lines within [`MAX_MEMORY_BYTES`]
/// with a note saying what was left out.
///
/// WHY the newest: an item is appended, so the end of the file holds what
/// the user taught last.
fn newest(bytes: &[u8]) -> String {
    let total = bytes.len();
    if total <= MAX_MEMORY_BYTES {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let tail = &bytes[total - MAX_MEMORY_BYTES..];
    // WHY from the next line: the cut may fall inside a line, or a character.
    let start = tail
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    format!(
        "[{MEMORY_FILE} is {total} bytes; only its newest lines are shown]\n{}",
        String::from_utf8_lossy(&tail[start..])
    )
}

#[cfg(test)]
mod tests {
    use koteli_shared::context::ContextTrust;
    use tempfile::TempDir;

    use super::*;

    fn memory() -> (TempDir, TaughtMemory) {
        let home = TempDir::new().unwrap();
        let project = home.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let memory = TaughtMemory::new(&home.path().join(".koteli"), &project);
        (home, memory)
    }

    #[test]
    fn an_item_is_appended_with_its_session_and_date_to_its_scope() {
        let (_home, memory) = memory();

        let kept = memory.remember(
            Scope::User,
            " answer in plain English ",
            "s-1",
            "2026-12-08",
        );

        assert_eq!(kept, Ok(Remembered::Kept));
        assert_eq!(
            std::fs::read_to_string(memory.path(Scope::User)).unwrap(),
            "- answer in plain English (session s-1, 2026-12-08)\n"
        );
        assert!(
            !memory.path(Scope::Project).exists(),
            "the other scope is untouched"
        );
        memory
            .remember(Scope::Project, "run cargo fmt", "s-1", "2026-12-08")
            .unwrap();
        assert!(memory.path(Scope::Project).ends_with("MEMORY.md"));
        assert!(
            memory
                .path(Scope::Project)
                .to_string_lossy()
                .contains("runtime"),
            "{}",
            memory.path(Scope::Project).display()
        );
    }

    #[test]
    fn the_users_edits_are_kept_and_an_item_is_not_written_twice() {
        let (_home, memory) = memory();
        let path = memory.path(Scope::User).to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "# My preferences\n\n- keep answers short").unwrap();

        memory
            .remember(Scope::User, "use tabs", "s-2", "2026-12-08")
            .unwrap();
        let again = memory.remember(Scope::User, "keep answers short", "s-3", "2026-12-09");
        let twice = memory.remember(Scope::User, "use tabs", "s-4", "2026-12-09");

        assert_eq!(
            again,
            Ok(Remembered::AlreadyKept),
            "an item the user wrote counts"
        );
        assert_eq!(twice, Ok(Remembered::AlreadyKept));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# My preferences\n\n- keep answers short\n- use tabs (session s-2, 2026-12-08)\n"
        );
    }

    #[test]
    fn an_empty_long_or_multi_line_item_is_refused_and_writes_nothing() {
        let (_home, memory) = memory();
        let long = "x".repeat(MAX_ITEM_CHARS + 1);

        for text in ["", "   ", "one\ntwo", "one\rtwo", long.as_str()] {
            let refused = memory.remember(Scope::User, text, "s", "2026-12-08");
            assert!(refused.is_err(), "{text:?} was kept");
            assert!(refused.unwrap_err().contains("nothing was kept"));
        }
        assert!(!memory.path(Scope::User).exists());
        let at_limit = "x".repeat(MAX_ITEM_CHARS);
        assert_eq!(
            memory.remember(Scope::User, &at_limit, "s", "2026-12-08"),
            Ok(Remembered::Kept)
        );
    }

    #[test]
    fn only_user_and_project_are_scopes() {
        assert_eq!(Scope::parse("user"), Ok(Scope::User));
        assert_eq!(Scope::parse(" project "), Ok(Scope::Project));
        for other in ["team", "", "User", "global"] {
            let refused = Scope::parse(other).unwrap_err();
            assert!(refused.contains("`user` or `project`"), "{refused}");
        }
    }

    #[test]
    fn guidance_is_the_users_memory_then_the_projects_each_the_users_instruction() {
        let (_home, memory) = memory();
        assert!(memory.guidance().is_empty(), "no files, no guidance");
        memory
            .remember(Scope::Project, "run cargo fmt", "s", "2026-12-08")
            .unwrap();
        memory
            .remember(Scope::User, "answer in plain English", "s", "2026-12-08")
            .unwrap();

        let guidance = memory.guidance();

        let sources: Vec<_> = guidance.iter().map(|m| m.source.as_deref()).collect();
        assert_eq!(sources, vec![Some(USER_SOURCE), Some(PROJECT_SOURCE)]);
        // WHY the user's instruction (D23): as untrusted data a preference is
        // never followed.
        assert!(
            guidance
                .iter()
                .all(|m| m.trust == ContextTrust::UserInstruction)
        );
        assert!(guidance[0].content.contains("answer in plain English"));
        assert!(guidance[0].content.contains("for every project"));
        assert!(guidance[1].content.contains("for this project"));
        assert!(
            guidance[0]
                .content
                .contains("Follow them unless the user's current message")
        );
    }

    #[test]
    fn an_empty_file_gives_no_guidance_and_a_deleted_line_is_gone() {
        let (_home, memory) = memory();
        let path = memory.path(Scope::User).to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "  \n").unwrap();
        assert!(memory.guidance().is_empty());
        std::fs::write(&path, "- a\n- b\n").unwrap();
        assert!(memory.guidance()[0].content.contains("- a\n- b"));
        std::fs::write(&path, "- b\n").unwrap();
        assert!(!memory.guidance()[0].content.contains("- a"));
    }

    #[test]
    fn items_are_numbered_across_both_files_the_users_first() {
        let (_home, memory) = memory();
        assert_eq!(memory.items(), Ok(Vec::new()), "no files, no items");
        let user = memory.path(Scope::User).to_path_buf();
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(
            &user,
            "# Mine\n- use tabs\n\n- keep answers short (session s, 2026-12-08)\n",
        )
        .unwrap();
        memory
            .remember(Scope::Project, "run cargo fmt", "s", "2026-12-08")
            .unwrap();

        let items = memory.items().unwrap();

        let listed: Vec<_> = items
            .iter()
            .map(|item| (item.number, item.scope, item.text.as_str()))
            .collect();
        assert_eq!(
            listed,
            vec![
                (1, Scope::User, "use tabs"),
                (2, Scope::User, "keep answers short (session s, 2026-12-08)"),
                (3, Scope::Project, "run cargo fmt (session s, 2026-12-08)"),
            ]
        );
    }

    #[test]
    fn an_item_is_removed_by_number_and_text_and_the_rest_of_its_file_kept() {
        let (_home, memory) = memory();
        let user = memory.path(Scope::User).to_path_buf();
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, "# Mine\n- use tabs\n- keep answers short\n").unwrap();
        memory
            .remember(Scope::Project, "run cargo fmt", "s", "2026-12-08")
            .unwrap();
        memory
            .remember(Scope::Project, "use snake case", "s", "2026-12-08")
            .unwrap();

        let removed = memory
            .remove(4, "use snake case (session s, 2026-12-08)")
            .unwrap();
        assert_eq!(
            (removed.scope, removed.text.as_str()),
            (Scope::Project, "use snake case (session s, 2026-12-08)")
        );
        assert_eq!(
            std::fs::read_to_string(memory.path(Scope::Project)).unwrap(),
            "- run cargo fmt (session s, 2026-12-08)\n"
        );
        memory.remove(1, "use tabs").unwrap();
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            "# Mine\n- keep answers short\n"
        );
    }

    #[test]
    fn a_number_with_no_item_or_another_item_there_now_removes_nothing() {
        let (_home, memory) = memory();
        memory
            .remember(Scope::User, "use tabs", "s", "2026-12-08")
            .unwrap();
        let before = std::fs::read_to_string(memory.path(Scope::User)).unwrap();

        assert!(matches!(
            memory.remove(2, "anything"),
            Err(Removal::NoSuchItem(_))
        ));
        assert!(matches!(
            memory.remove(0, "anything"),
            Err(Removal::NoSuchItem(_))
        ));
        let changed = memory.remove(1, "keep answers short");
        assert!(
            matches!(&changed, Err(Removal::Changed(reason)) if reason.contains("run /memory again")),
            "{changed:?}"
        );

        assert_eq!(
            std::fs::read_to_string(memory.path(Scope::User)).unwrap(),
            before
        );
    }

    #[test]
    fn a_long_file_gives_its_newest_whole_lines_within_the_bound() {
        let (_home, memory) = memory();
        let path = memory.path(Scope::User).to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: Vec<String> = (0..1000).map(|n| format!("- item number {n:04}")).collect();
        let text = lines.join("\n") + "\n";
        assert!(text.len() > MAX_MEMORY_BYTES);
        std::fs::write(&path, &text).unwrap();

        let shown = &memory.guidance()[0].content;

        assert!(shown.contains("- item number 0999"), "the newest is kept");
        assert!(
            !shown.contains("- item number 0000"),
            "the oldest is left out"
        );
        assert!(shown.contains(&format!("{MEMORY_FILE} is {} bytes", text.len())));
        let body = shown.split_once("are shown]\n").unwrap().1;
        assert!(body.len() <= MAX_MEMORY_BYTES);
        assert!(
            body.starts_with("- item number "),
            "a whole line: {:?}",
            &body[..30]
        );
    }
}
