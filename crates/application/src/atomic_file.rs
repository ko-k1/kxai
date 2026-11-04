//! Whole-or-nothing file replacement for the daemon's derived state.

use std::io::Write;
use std::path::Path;

/// Replace the file at `path` with `bytes`, whole or not at all, creating
/// its directory.
///
/// WHY a sibling temp file and a rename: a daemon killed mid-write must
/// leave the old file or the new one, never half of one.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the path has no directory"))?;
    std::fs::create_dir_all(directory)?;
    // WHY unique: a second daemon on the same project may save at once.
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    written
        .and_then(|()| std::fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
}
