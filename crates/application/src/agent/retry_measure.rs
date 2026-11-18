//! What a rejected attempt's change measures, for its retry's complexity
//! score: lines added plus removed, and the public items it removed or
//! re-signed ([design](../../../../docs/operations/model-router.md#recommendation)).

use std::collections::HashMap;

use koteli_core::rejected_change::{WrittenFile, lines_changed};
use koteli_semantic::{Visibility, extract_rust};

use crate::code_graph::PARSE_BUDGET;

/// A rejected attempt's change, as its retry's score counts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetryMeasure {
    pub lines_changed: usize,
    /// `Public` non-test items the change removed or re-signed.
    pub public_api_break: usize,
}

/// Measure `files`, a rejected attempt's written files.
pub fn measure(files: &[WrittenFile]) -> RetryMeasure {
    RetryMeasure {
        lines_changed: lines_changed(files),
        public_api_break: files.iter().map(public_api_break).sum(),
    }
}

/// `Public` non-test items of `file` before the change that are gone after
/// it or whose signature changed.
///
/// WHY a parse failure counts nothing: a file the attempt left unparsable
/// says nothing about which items it meant to keep, and the score errs low.
fn public_api_break(file: &WrittenFile) -> usize {
    if !file.path.ends_with(".rs") {
        return 0;
    }
    let Some(before) = file.before.as_deref() else {
        return 0;
    };
    let Some(before) = public_items(&String::from_utf8_lossy(before)) else {
        return 0;
    };
    let after = match file.after.as_deref() {
        Some(after) => match public_items(&String::from_utf8_lossy(after)) {
            Some(items) => items,
            None => return 0,
        },
        None => HashMap::new(),
    };
    before
        .iter()
        .filter(|(item, signature)| after.get(*item) != Some(*signature))
        .count()
}

/// Each `Public` non-test item of `source`, by its module path, kind, and
/// name, with its signature; `None` when the source does not parse.
fn public_items(source: &str) -> Option<HashMap<String, String>> {
    let symbols = extract_rust(source, PARSE_BUDGET).ok()?;
    let lines: Vec<&str> = source.lines().collect();
    Some(
        symbols
            .definitions
            .iter()
            .filter(|symbol| symbol.visibility == Visibility::Public && !symbol.is_test)
            .map(|symbol| {
                let key = format!(
                    "{}::{:?}::{}",
                    symbol.module_path.join("::"),
                    symbol.kind,
                    symbol.qualified_name()
                );
                let text = lines
                    .get(symbol.line.saturating_sub(1)..symbol.end_line.min(lines.len()))
                    .unwrap_or_default()
                    .join("\n");
                (key, signature(&text))
            })
            .collect(),
    )
}

/// The part of an item's text that other code depends on: up to its body,
/// value, or end (`{`, `=`, or `;`), with whitespace collapsed.
///
/// WHY stop at `=`: a constant's new value, like a function's new body,
/// changes no caller's code.
fn signature(text: &str) -> String {
    let head = text.find(['{', '=', ';']).map_or(text, |end| &text[..end]);
    head.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust(before: Option<&str>, after: Option<&str>) -> WrittenFile {
        WrittenFile {
            path: "src/a.rs".into(),
            before: before.map(|text| text.as_bytes().to_vec()),
            after: after.map(|text| text.as_bytes().to_vec()),
        }
    }

    const BEFORE: &str = "pub fn kept(a: u32) -> u32 {\n    a\n}\n\
        pub fn dropped() {}\n\
        pub struct Shape;\n\
        impl Shape {\n    pub fn area(&self) -> u32 {\n        1\n    }\n}\n\
        pub const LIMIT: u32 = 5;\n\
        fn private() {}\n\
        #[cfg(test)]\nmod tests {\n    pub fn helper() {}\n}\n";

    #[test]
    fn a_removed_or_re_signed_public_item_is_a_break() {
        // `dropped` removed, `area` gains a parameter: two breaks.
        let after = BEFORE
            .replace("pub fn dropped() {}\n", "")
            .replace("pub fn area(&self)", "pub fn area(&self, scale: u32)");

        let measured = measure(&[rust(Some(BEFORE), Some(&after))]);

        assert_eq!(measured.public_api_break, 2);
        assert_eq!(measured.lines_changed, 3);
    }

    #[test]
    fn a_body_value_private_or_test_change_is_no_break() {
        let after = BEFORE
            .replace("    a\n", "    a + 1\n")
            .replace("= 5;", "= 6;")
            .replace("fn private() {}\n", "")
            .replace("    pub fn helper() {}\n", "");

        assert_eq!(
            measure(&[rust(Some(BEFORE), Some(&after))]).public_api_break,
            0
        );
        // A new file breaks nothing; a non-Rust file is not parsed.
        assert_eq!(measure(&[rust(None, Some(BEFORE))]).public_api_break, 0);
        let notes = WrittenFile {
            path: "notes.md".into(),
            before: Some(b"pub fn x() {}\n".to_vec()),
            after: None,
        };
        assert_eq!(measure(&[notes]).public_api_break, 0);
    }

    #[test]
    fn a_deleted_file_breaks_each_of_its_public_items() {
        // kept, dropped, Shape, area, LIMIT.
        assert_eq!(measure(&[rust(Some(BEFORE), None)]).public_api_break, 5);
    }
}
