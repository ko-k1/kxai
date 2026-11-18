//! What a rejected attempt changed, handed to whoever scores the task's
//! retry: the model router's `lines changed` and `public API break` factors
//! ([design](../../../docs/operations/model-router.md#recommendation)).
//!
//! WHY a hand-off rather than a field on `Task`: `Task` is persisted, and a
//! measure of an attempt the next attempt replaces need not outlive the
//! daemon; an interrupted attempt is failed at restart anyway.

use std::collections::HashMap;

use koteli_shared::id::TaskId;

/// One file a rejected attempt wrote: its content before the attempt and
/// the content the attempt proposed; `None` for a file that did not exist
/// before, or that the attempt deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenFile {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// Told about each change validation rejected, before the retry is built.
pub trait RejectedChanges: Send + Sync {
    /// `task`'s latest attempt wrote `files` and was rejected.
    fn rejected(&self, task: TaskId, files: &[WrittenFile]);
}

/// Lines added plus lines removed across `files`, comparing each file's
/// lines as a multiset: a moved line counts as neither.
///
/// WHY no ordered diff: the factor sizes the change, it does not show it,
/// and the workspace has no diff dependency to spend on it.
pub fn lines_changed(files: &[WrittenFile]) -> usize {
    files
        .iter()
        .map(|file| {
            let before = String::from_utf8_lossy(file.before.as_deref().unwrap_or_default());
            let after = String::from_utf8_lossy(file.after.as_deref().unwrap_or_default());
            let mut counts: HashMap<&str, isize> = HashMap::new();
            for line in before.lines() {
                *counts.entry(line).or_default() += 1;
            }
            for line in after.lines() {
                *counts.entry(line).or_default() -= 1;
            }
            counts
                .values()
                .map(|count| count.unsigned_abs())
                .sum::<usize>()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(before: Option<&str>, after: Option<&str>) -> WrittenFile {
        WrittenFile {
            path: "src/a.rs".into(),
            before: before.map(|text| text.as_bytes().to_vec()),
            after: after.map(|text| text.as_bytes().to_vec()),
        }
    }

    #[test]
    fn lines_changed_counts_added_and_removed_lines_of_every_file() {
        // One line replaced (1 removed, 1 added), one appended.
        let modified = file(Some("a\nb\nc\n"), Some("a\nB\nc\nd\n"));
        assert_eq!(lines_changed(std::slice::from_ref(&modified)), 3);
        // A new file's lines are all added, a deleted file's all removed.
        let created = file(None, Some("x\ny\n"));
        let deleted = file(Some("p\nq\nr\n"), None);
        assert_eq!(lines_changed(&[modified, created, deleted]), 3 + 2 + 3);
    }

    #[test]
    fn moved_or_unchanged_lines_are_no_change() {
        assert_eq!(lines_changed(&[file(Some("a\nb\n"), Some("b\na\n"))]), 0);
        assert_eq!(lines_changed(&[file(Some("a\na\n"), Some("a\n"))]), 1);
        assert_eq!(lines_changed(&[]), 0);
    }
}
