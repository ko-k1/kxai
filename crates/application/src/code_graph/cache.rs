//! The code graph's index kept on disk between daemon runs.
//!
//! WHY: parsing a project costs a few milliseconds a file at every start; a
//! restarted daemon loads what it parsed before, and the next refresh parses
//! only the files whose stamp changed since.
//!
//! The file is derived data: one that is missing, unreadable, or of another
//! version is ignored and rebuilt from the sources, never migrated.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use koteli_semantic::{CodeIndex, EXTRACTION_VERSION, FileStamp, FileSymbols};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

/// Version of the cache file's own layout.
pub(crate) const CACHE_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CacheError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("unreadable: {0}")]
    Format(#[from] serde_json::Error),
    #[error(
        "written by another version (layout {found}, extraction {extraction}; this daemon reads {CACHE_VERSION}, {EXTRACTION_VERSION})"
    )]
    Version { found: u32, extraction: u32 },
}

#[derive(Serialize)]
struct Stored<'a> {
    version: u32,
    extraction_version: u32,
    files: BTreeMap<&'a str, StoredFile<&'a FileSymbols>>,
}

/// The versions alone, read before the files so another version is told
/// apart from a damaged file.
#[derive(Deserialize)]
struct Header {
    version: u32,
    extraction_version: u32,
    #[serde(rename = "files")]
    _files: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Loaded {
    #[serde(rename = "version")]
    _version: u32,
    #[serde(rename = "extraction_version")]
    _extraction_version: u32,
    files: BTreeMap<String, StoredFile<FileSymbols>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredFile<S> {
    stamp: FileStamp,
    symbols: S,
}

/// The index stored at `path`, or `None` when there is none.
pub(crate) fn load(path: &Path) -> Result<Option<CodeIndex>, CacheError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let header: Header = serde_json::from_slice(&bytes)?;
    if header.version != CACHE_VERSION || header.extraction_version != EXTRACTION_VERSION {
        return Err(CacheError::Version {
            found: header.version,
            extraction: header.extraction_version,
        });
    }
    let loaded: Loaded = serde_json::from_slice(&bytes)?;
    let mut index = CodeIndex::new();
    for (path, file) in loaded.files {
        index.insert(path, file.stamp, file.symbols);
    }
    Ok(Some(index))
}

/// `index` as the cache file stores it.
pub(crate) fn encode(index: &CodeIndex) -> Result<Vec<u8>, CacheError> {
    let stored = Stored {
        version: CACHE_VERSION,
        extraction_version: EXTRACTION_VERSION,
        files: index
            .entries()
            .map(|(path, stamp, symbols)| (path, StoredFile { stamp, symbols }))
            .collect(),
    };
    Ok(serde_json::to_vec(&stored)?)
}

/// Replace the file at `path` with `bytes`, whole or not at all.
///
/// WHY a sibling temp file and a rename: a daemon killed mid-write must
/// leave the old cache or the new one, never half of one.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), CacheError> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the cache path has no directory"))?;
    std::fs::create_dir_all(directory)?;
    // WHY unique: the graph saves one at a time, but a second daemon on the
    // same project may save at once.
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    written
        .and_then(|()| std::fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })?;
    Ok(())
}
