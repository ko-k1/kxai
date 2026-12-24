//! Which version of each file a conversation last read or wrote.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use koteli_core::repository::{content_hash, validate_workspace_path};

/// The version (content hash) of each file a conversation last read or wrote
/// with `read_file`, `write_file`, or `edit_file`, or was shown whole in a
/// message or by a `bash` command, by which `write_file` tells a file that
/// changed since (I-103 S12c) from one the conversation never opened (S12e).
/// Clones share one record.
///
/// WHY noted by the tools and not by the repository under them: `grep_code`
/// reads every file through the repository and shows the model few of them.
#[derive(Clone, Debug, Default)]
pub struct SeenFiles {
    /// Where the tools' root lies below the root the kept paths start at,
    /// `/`-joined; empty when they are the same.
    prefix: String,
    versions: Arc<Mutex<Versions>>,
}

/// Content hashes by `/`-separated path.
#[derive(Debug, Default)]
struct Versions {
    /// The version last read or written.
    latest: BTreeMap<String, String>,
    /// The version last written or, for a file only read since, the first
    /// one read: see [`SeenFiles::after_a_stop`].
    oldest: BTreeMap<String, String>,
}

impl SeenFiles {
    /// An empty record for tools whose root lies at `prefix` below the root
    /// its paths are kept under, as a turn run in a project's subdirectory.
    pub fn under(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            ..Self::default()
        }
    }

    /// Start from what the conversation's earlier turns saw.
    pub fn restore(&self, files: BTreeMap<String, String>) {
        let mut versions = self.versions();
        versions.oldest = files.clone();
        versions.latest = files;
    }

    /// What to keep of a turn that completed.
    pub fn after_a_turn(&self) -> BTreeMap<String, String> {
        self.versions().latest.clone()
    }

    /// What to keep of a turn that stopped or failed: for a file it read at
    /// two versions, the older.
    ///
    /// WHY: the calls such a turn had not finished leave the conversation
    /// with what they read. Keeping a version only they saw would let a
    /// later write replace it from the older text the conversation still
    /// holds; keeping the older one costs at most one more read.
    pub fn after_a_stop(&self) -> BTreeMap<String, String> {
        self.versions().oldest.clone()
    }

    /// The version of `path` the conversation knows; `None` for a file it
    /// never opened.
    pub(crate) fn version(&self, path: &Path) -> Option<String> {
        self.versions().latest.get(&self.key(path)?).cloned()
    }

    /// The conversation was shown `path` holding `content`, or a part of it,
    /// or was told that it is too large to show.
    ///
    /// WHY public: a message can show a file too, as an attachment and a
    /// change agent's brief do, and so can a command (S14), and whoever
    /// writes the message or runs the command knows it.
    pub fn read(&self, path: &Path, content: &[u8]) {
        let Some(key) = self.key(path) else { return };
        let version = content_hash(content);
        let mut versions = self.versions();
        versions
            .oldest
            .entry(key.clone())
            .or_insert_with(|| version.clone());
        versions.latest.insert(key, version);
    }

    /// The conversation wrote `content` to `path` whole.
    pub(crate) fn wrote(&self, path: &Path, content: &[u8]) {
        let Some(key) = self.key(path) else { return };
        let version = content_hash(content);
        let mut versions = self.versions();
        versions.oldest.insert(key.clone(), version.clone());
        versions.latest.insert(key, version);
    }

    /// The conversation replaced text in `path`, which held `before` and now
    /// holds `after`.
    ///
    /// WHY not always a write: an edit applies to the file as it is now, so
    /// on one that changed since, or that the conversation never opened, it
    /// proves nothing about the rest, and noting it would let a later whole
    /// write drop what the conversation never saw.
    pub(crate) fn edited(&self, path: &Path, before: &[u8], after: &[u8]) {
        if self.version(path) == Some(content_hash(before)) {
            self.wrote(path, after);
        }
    }

    /// `path`, as the tools name it, below the root the paths are kept
    /// under; `None` for one that is no project path, which no tool reads.
    fn key(&self, path: &Path) -> Option<String> {
        let path = validate_workspace_path(path).ok()?;
        let path = path.to_string_lossy().replace('\\', "/");
        Some(if self.prefix.is_empty() {
            path
        } else {
            format!("{}/{path}", self.prefix)
        })
    }

    fn versions(&self) -> MutexGuard<'_, Versions> {
        self.versions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(files: &[(&str, &[u8])]) -> BTreeMap<String, String> {
        files
            .iter()
            .map(|(path, content)| ((*path).to_owned(), content_hash(content)))
            .collect()
    }

    /// A file is one entry however a call spells its path, kept under the
    /// root above the tools' own; a path outside the project is none.
    #[test]
    fn a_file_is_known_by_its_path_under_the_kept_root() {
        for (prefix, spelled, path) in [
            ("", "src/a.rs", "src/a.rs"),
            ("", "./src//a.rs", "src/a.rs"),
            ("crates/core", "src/a.rs", "crates/core/src/a.rs"),
        ] {
            let seen = SeenFiles::under(prefix);
            seen.read(Path::new(spelled), b"one");
            assert_eq!(seen.after_a_turn(), kept(&[(path, b"one")]), "{spelled}");
            assert_eq!(
                seen.version(Path::new("src/a.rs")),
                Some(content_hash(b"one")),
                "{spelled}"
            );
        }
        let seen = SeenFiles::default();
        seen.read(Path::new("../outside.rs"), b"one");
        assert!(seen.after_a_turn().is_empty());
    }

    /// A turn that completed keeps the versions it last saw. One that
    /// stopped keeps what it wrote and what it read first, and of a file it
    /// read again after another change, the version it knew before.
    #[test]
    fn a_stopped_turn_keeps_the_older_version_of_a_file_it_only_read_again() {
        let seen = SeenFiles::default();
        seen.restore(kept(&[("again.rs", b"one"), ("written.rs", b"one")]));
        seen.read(Path::new("again.rs"), b"two");
        seen.read(Path::new("written.rs"), b"two");
        seen.wrote(Path::new("written.rs"), b"three");
        seen.read(Path::new("new.rs"), b"one");

        assert_eq!(
            seen.after_a_turn(),
            kept(&[
                ("again.rs", b"two"),
                ("new.rs", b"one"),
                ("written.rs", b"three"),
            ])
        );
        assert_eq!(
            seen.after_a_stop(),
            kept(&[
                ("again.rs", b"one"),
                ("new.rs", b"one"),
                ("written.rs", b"three"),
            ])
        );
    }
}
