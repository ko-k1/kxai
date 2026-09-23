//! Listing the source files of a project, as an index walks them.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::AgentIgnorePolicy;

/// Marker a cache directory carries, cargo's `target/` among them
/// (<https://bford.info/cachedir/>).
const CACHE_DIRECTORY_TAG: &str = "CACHEDIR.TAG";

/// One source file under a project root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceFile {
    /// Project-relative, `/`-separated.
    pub path: String,
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch; 0 when the
    /// platform cannot say.
    pub modified_nanos: u128,
}

/// What [`source_files`] found.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct SourceListing {
    /// Sorted by path.
    pub files: Vec<SourceFile>,
    /// More matching files existed than the listing kept.
    pub truncated: bool,
    /// Directories or entries that could not be read and were skipped.
    pub unreadable: usize,
}

/// List the files named `*.{extension}` under `root` that agents may read,
/// keeping at most `max_files`.
///
/// Symlinks are not followed. Directories `policy` hides and cache
/// directories marked with `CACHEDIR.TAG` are pruned, not walked.
///
/// WHY a walker of its own: an index stats every file on each refresh, so
/// ignored trees such as a build directory must cost nothing, and the
/// generated sources inside them must not be indexed.
pub fn source_files(
    root: &Path,
    policy: &AgentIgnorePolicy,
    extension: &str,
    max_files: usize,
) -> Result<SourceListing, String> {
    std::fs::read_dir(root)
        .map_err(|error| format!("cannot read project root {}: {error}", root.display()))?;
    let mut listing = SourceListing::default();
    let mut directories = vec![PathBuf::new()];
    while let Some(relative_dir) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&relative_dir)) else {
            listing.unreadable += 1;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                listing.unreadable += 1;
                continue;
            };
            let name = entry.file_name();
            if name.to_str().is_none() {
                // A name no tool can address, so nothing indexed here could be shown.
                listing.unreadable += 1;
                continue;
            }
            let relative = relative_dir.join(&name);
            let Ok(file_type) = entry.file_type() else {
                listing.unreadable += 1;
                continue;
            };
            if file_type.is_symlink() || !policy.allows(&relative, file_type.is_dir()) {
                continue;
            }
            if file_type.is_dir() {
                if !entry.path().join(CACHE_DIRECTORY_TAG).is_file() {
                    directories.push(relative);
                }
                continue;
            }
            if !file_type.is_file() || relative.extension() != Some(OsStr::new(extension)) {
                continue;
            }
            if listing.files.len() >= max_files {
                listing.truncated = true;
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                listing.unreadable += 1;
                continue;
            };
            listing.files.push(SourceFile {
                path: relative.to_string_lossy().replace('\\', "/"),
                len: metadata.len(),
                modified_nanos: metadata
                    .modified()
                    .ok()
                    .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |since| since.as_nanos()),
            });
        }
    }
    listing
        .files
        .sort_by(|left, right| left.path.cmp(&right.path));
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn paths(listing: &SourceListing) -> Vec<&str> {
        listing
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect()
    }

    #[test]
    fn lists_readable_sources_and_prunes_what_agents_may_not_see() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "src/lib.rs", "pub fn a() {}");
        write(root.path(), "src/nested/deep.rs", "fn b() {}");
        write(root.path(), "README.md", "# not rust");
        write(root.path(), "generated/out.rs", "fn hidden() {}");
        write(root.path(), ".agentignore", "generated/\n");
        write(root.path(), ".git/hooks/x.rs", "fn git() {}");
        write(root.path(), ".koteli/store/blob.rs", "fn store() {}");
        // Cargo's build output: a cache directory, whatever it is called.
        write(
            root.path(),
            "build-cache/CACHEDIR.TAG",
            "Signature: 8a477f597d28d172789f06886806bc55",
        );
        write(root.path(), "build-cache/debug/out.rs", "fn generated() {}");
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        let listing = source_files(root.path(), &policy, "rs", 100).unwrap();

        assert_eq!(paths(&listing), ["src/lib.rs", "src/nested/deep.rs"]);
        assert!(!listing.truncated);
        assert_eq!(listing.unreadable, 0);
        let lib = &listing.files[0];
        assert_eq!(lib.len, "pub fn a() {}".len() as u64);
        assert!(
            lib.modified_nanos > 0,
            "the platform reports modification times"
        );
    }

    #[test]
    fn a_full_listing_says_it_was_cut_short() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..5 {
            write(root.path(), &format!("src/f{index}.rs"), "");
        }
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        let listing = source_files(root.path(), &policy, "rs", 3).unwrap();

        assert_eq!(listing.files.len(), 3);
        assert!(listing.truncated);
    }

    #[test]
    fn a_missing_root_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        let error = source_files(&root.path().join("missing"), &policy, "rs", 10).unwrap_err();

        assert!(error.contains("cannot read project root"), "{error}");
    }
}
