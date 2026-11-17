//! What a worker is shown up front of a context file: the whole text, or for a
//! large file an outline of its definitions
//! ([design](../../../../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)).

use std::borrow::Cow;

use koteli_shared::context::truncate_chars;
use koteli_shared::text_window::{DEFAULT_LINE_LIMIT, LineWindow};

/// Largest file preloaded whole.
///
/// WHY: the preloaded files are re-sent on every model turn and every turn
/// counts against the task's token budget; one 157 KB target cost 42,042
/// tokens a turn and spent a 200,000-token budget in five turns (I-027 S1).
pub(super) const PRELOAD_WHOLE_MAX_BYTES: usize = 32 * 1024;
/// Most bytes of outline entries shown for one file.
const OUTLINE_MAX_BYTES: usize = 16 * 1024;
/// Fewer entries than this and the outline says too little to navigate by,
/// so the file's first lines are shown instead.
const OUTLINE_MIN_ENTRIES: usize = 10;
/// Deepest indentation, in columns, at which a definition is listed.
const OUTLINE_MAX_INDENT: usize = 4;
/// Longest outline entry, in characters, before it is cut.
const OUTLINE_MAX_LINE_CHARS: usize = 200;

/// Words that start a definition in the languages workers edit.
const DEFINITION_KEYWORDS: &[&str] = &[
    "fn",
    "struct",
    "enum",
    "impl",
    "trait",
    "mod",
    "type",
    "const",
    "class",
    "def",
    "func",
    "interface",
    "function",
    "export",
];

/// Words that may come before a definition keyword.
const DEFINITION_MODIFIERS: &[&str] = &[
    "pub",
    "async",
    "unsafe",
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "final",
];

/// A context file as the worker is first shown it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Preloaded<'a> {
    /// What the header says about a file that is not shown whole.
    pub(super) note: Option<String>,
    pub(super) body: Cow<'a, str>,
}

/// The whole `content`, or for a file above [`PRELOAD_WHOLE_MAX_BYTES`] an
/// outline of its definitions with their line numbers, or its first lines
/// when the outline would have fewer than [`OUTLINE_MIN_ENTRIES`] entries.
pub(super) fn preload(content: &str) -> Preloaded<'_> {
    if content.len() <= PRELOAD_WHOLE_MAX_BYTES {
        return Preloaded {
            note: None,
            body: Cow::Borrowed(content),
        };
    }
    let size = format!(
        "{} lines, {} bytes: over the {} KiB preloaded whole",
        content.lines().count(),
        content.len(),
        PRELOAD_WHOLE_MAX_BYTES / 1024
    );
    let definitions: Vec<(usize, &str)> = content
        .lines()
        .enumerate()
        .filter(|(_, line)| is_definition(line))
        .map(|(index, line)| (index + 1, line))
        .collect();
    if definitions.len() < OUTLINE_MIN_ENTRIES {
        return Preloaded {
            note: Some(format!(
                "{size}, so only its first {DEFAULT_LINE_LIMIT} lines follow; read the rest \
                 with read_file offset and limit"
            )),
            body: Cow::Owned(LineWindow::new(None, None).render(content)),
        };
    }
    Preloaded {
        note: Some(format!(
            "{size}, so only an outline of its definitions follows, each after its line \
             number; read the ranges you need with read_file offset and limit before you \
             edit them"
        )),
        body: Cow::Owned(render_outline(&definitions)),
    }
}

/// `definitions` as `<line>: <text>` entries, at most [`OUTLINE_MAX_BYTES`]
/// of them, then a line saying how many were left out.
fn render_outline(definitions: &[(usize, &str)]) -> String {
    let mut outline = String::new();
    for (shown, (line, text)) in definitions.iter().enumerate() {
        let entry = format!(
            "{line}: {}\n",
            truncate_chars(text.trim_end(), OUTLINE_MAX_LINE_CHARS)
        );
        // WHY the newline excluded: the cap bounds the entries; the last
        // entry's newline separates them from the cut line.
        if outline.len() + entry.len() - 1 > OUTLINE_MAX_BYTES {
            outline.push_str(&format!(
                "(outline cut at {} KiB: {} more definitions)",
                OUTLINE_MAX_BYTES / 1024,
                definitions.len() - shown
            ));
            return outline;
        }
        outline.push_str(&entry);
    }
    outline.pop();
    outline
}

/// Whether `line` starts a definition: at most [`OUTLINE_MAX_INDENT`]
/// columns in (a tab counts four), then any [`DEFINITION_MODIFIERS`], then a
/// [`DEFINITION_KEYWORDS`] word.
fn is_definition(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent: usize = line[..line.len() - rest.len()]
        .chars()
        .map(|character| if character == '\t' { 4 } else { 1 })
        .sum();
    if indent > OUTLINE_MAX_INDENT {
        return false;
    }
    let mut words = rest.split_whitespace();
    let Some(mut word) = words.next() else {
        return false;
    };
    while is_modifier(word) {
        let Some(next) = words.next() else {
            return false;
        };
        word = next;
    }
    // WHY the stem: `impl<T>` and `fn(` start a definition as `impl` does.
    let stem = word
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .next()
        .unwrap_or_default();
    DEFINITION_KEYWORDS.contains(&stem)
        && word[stem.len()..]
            .chars()
            .next()
            .is_none_or(|character| matches!(character, '<' | '('))
}

/// `pub`, `pub(crate)` and the other [`DEFINITION_MODIFIERS`].
fn is_modifier(word: &str) -> bool {
    let word = word.strip_prefix("pub(").map_or(word, |_| "pub");
    DEFINITION_MODIFIERS.contains(&word)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Rust file of `count` functions, each with a padded body.
    fn rust_file(count: usize) -> String {
        (0..count)
            .map(|index| {
                format!(
                    "pub fn function_{index}() -> u64 {{\n    let padding = \"{}\";\n    {index}\n}}\n",
                    "x".repeat(60)
                )
            })
            .collect()
    }

    #[test]
    fn a_file_up_to_the_limit_is_preloaded_whole() {
        let content = "a".repeat(PRELOAD_WHOLE_MAX_BYTES);

        let preloaded = preload(&content);

        assert_eq!(preloaded.note, None);
        assert_eq!(preloaded.body, content);
    }

    #[test]
    fn a_large_file_is_preloaded_as_an_outline_of_its_definitions() {
        let content = rust_file(400);
        assert!(content.len() > PRELOAD_WHOLE_MAX_BYTES);

        let preloaded = preload(&content);

        let note = preloaded.note.expect("a large file has a note");
        assert!(note.contains(&format!("{} lines", content.lines().count())));
        assert!(note.contains(&format!("{} bytes", content.len())));
        assert!(note.contains("outline"));
        assert!(note.contains("read_file"));
        assert!(
            preloaded
                .body
                .starts_with("1: pub fn function_0() -> u64 {\n5: pub fn function_1() -> u64 {\n")
        );
        assert!(
            preloaded
                .body
                .contains("\n1597: pub fn function_399() -> u64 {")
        );
        assert!(!preloaded.body.contains("padding"));
        assert!(preloaded.body.len() < content.len() / 2);
    }

    #[test]
    fn an_outline_is_cut_at_its_limit_and_says_so() {
        let content = rust_file(2000);

        let preloaded = preload(&content);

        let (entries, cut) = preloaded
            .body
            .rsplit_once('\n')
            .expect("an outline with a closing line");
        assert!(
            entries.len() <= OUTLINE_MAX_BYTES,
            "{} bytes",
            entries.len()
        );
        assert!(entries.starts_with("1: pub fn function_0()"));
        assert!(cut.starts_with("(outline cut at 16 KiB: "), "{cut}");
        assert!(cut.ends_with(" more definitions)"), "{cut}");
    }

    #[test]
    fn a_large_file_with_few_definitions_is_preloaded_as_its_first_lines() {
        let content: String = (1..=2000)
            .map(|line| format!("plain data line {line} {}\n", "y".repeat(20)))
            .collect();
        assert!(content.len() > PRELOAD_WHOLE_MAX_BYTES);

        let preloaded = preload(&content);

        let note = preloaded.note.expect("a large file has a note");
        assert!(note.contains("first 200 lines"), "{note}");
        assert!(note.contains("read_file"));
        assert_eq!(preloaded.body, LineWindow::new(None, None).render(&content));
        assert!(preloaded.body.contains("plain data line 200 "));
        assert!(!preloaded.body.contains("plain data line 201 "));
    }

    #[test]
    fn definitions_are_recognised_by_keyword_modifiers_and_indentation() {
        let cases = [
            ("fn main() {", true),
            ("pub fn run() {", true),
            ("pub(crate) async fn run() {", true),
            ("    pub(super) unsafe fn method(&self) {", true),
            ("impl<T> Trait for Wrapper<T> {", true),
            ("pub struct Snapshot {", true),
            ("const LIMIT: usize = 4;", true),
            ("def handler(request):", true),
            ("    async def method(self):", true),
            ("class Store:", true),
            ("func (s *Server) Serve() error {", true),
            ("export const value = 1;", true),
            ("function render() {", true),
            ("public static class Program {", true),
            ("\tfn tabbed() {}", true),
            ("        fn nested_too_deep() {}", false),
            ("\t\tfn tabbed_too_deep() {}", false),
            ("let fnord = 1;", false),
            ("fnord();", false),
            ("// fn commented()", false),
            ("pub use crate::thing;", false),
            ("", false),
        ];
        for (line, expected) in cases {
            assert_eq!(is_definition(line), expected, "{line:?}");
        }
    }
}
