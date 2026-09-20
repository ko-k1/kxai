//! Shared file-context validation for the behavior pipeline.
//!
//! Both the worker (`validate_task_shape`) and the coordinator (`decompose`)
//! start from the same source contract: only `File` context refs with valid
//! workspace paths. This module owns that shared prefix so the two behaviors
//! cannot drift apart; each caller maps the typed failure into its own build
//! error.

use std::path::PathBuf;

use koteli_core::repository::validate_workspace_path;
use koteli_shared::error::RepoError;
use koteli_shared::task::{ContextKind, Task};

/// Shared failure for non-file or invalid file context refs.
#[derive(Debug)]
pub(crate) enum FileContextError {
    UnsupportedKind {
        kind: ContextKind,
        id: String,
    },
    InvalidPath {
        path: PathBuf,
        source: Box<RepoError>,
    },
}

/// Validate the shared source prefix: file-only kinds and workspace paths.
pub(crate) fn validate_file_context_refs(task: &Task) -> Result<(), FileContextError> {
    if let Some(context) = task
        .context_refs
        .iter()
        .find(|context| !matches!(context.kind, ContextKind::File))
    {
        return Err(FileContextError::UnsupportedKind {
            kind: context.kind.clone(),
            id: context.id.clone(),
        });
    }
    for context in &task.context_refs {
        if context.id == "." {
            continue;
        }
        let path = PathBuf::from(&context.id);
        validate_workspace_path(&path).map_err(|source| FileContextError::InvalidPath {
            path,
            source: Box::new(source),
        })?;
    }
    Ok(())
}
