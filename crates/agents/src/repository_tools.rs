//! Repository-backed tools used by code workers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use koteli_core::audit::DecisionRecorder;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_core::tool::{Tool, ToolConcurrency, ToolDef, ToolResult};
use koteli_shared::context::truncate_chars;
use koteli_shared::error::RepoError;
use koteli_shared::event::{
    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
};
use koteli_shared::task::target_includes_path;
use koteli_shared::text_edits::{EditMisfit, EditedText, apply_edits, requested_edits};
use koteli_shared::text_window::{DEFAULT_LINE_LIMIT, LineWindow, MAX_LINE_LIMIT};
use serde_json::{Value, json};

use crate::seen_files::SeenFiles;

const MAX_REPOSITORY_TOOL_FILE_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 200;
const DEFAULT_GREP_RESULTS: usize = 30;
/// The most matches one `grep_code` call returns, whatever `max_results`
/// asks: no layer above the tool caps a result's size, and 200 lines of at
/// most [`MAX_GREP_LINE_CHARS`] each keep the request bounded, as
/// `search_files` keeps its listing to [`MAX_SEARCH_RESULTS`].
const MAX_GREP_RESULTS: usize = MAX_SEARCH_RESULTS;
const MAX_GREP_LINE_CHARS: usize = 500;
/// The most matching lines a `grep_code` call that names no `output` is
/// answered with; when more match, it is answered with the files.
///
/// WHY 20 (I-103 S12b): after an answer that named only files the model
/// searched again for the lines 10 times of 15 in P11, each time a model
/// call of about 12k tokens. Of 107 searches kept from I-103's runs, 97
/// matched at most 20 lines, 612 characters at the median and 5,065 at
/// the most.
const FEW_GREP_MATCHES: usize = 20;
/// How much `grep_code` reads before it stops and says so.
///
/// WHY bytes and not a count of files: a count stopped the search at the
/// first 100 files of the sorted listing and the model was told "No
/// matches" for files it never read (P11, I-089 S3). A budget of bytes
/// bounds the work whatever the files' number, and this repository (about
/// 1,200 files, 17 MiB) is read whole under it.
const GREP_READ_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// How many files `grep_code` reads between yields to the runtime.
///
/// WHY: a working tree's reads complete without yielding, so a search
/// would otherwise run to its end in one poll, and a turn stopped meanwhile
/// could drop it only once it had read everything.
const GREP_YIELD_EVERY: usize = 64;
/// A file whose first bytes hold a NUL is binary, as git and ripgrep
/// decide, and is counted, never matched line by line.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// How many files a `grep_code` result names among those it could not
/// search; the rest are counted.
const MAX_NAMED_UNSEARCHED: usize = 5;

pub fn code_repository_tools(
    repo: Arc<dyn Repository>,
    allow_read: bool,
    writable_paths: Vec<PathBuf>,
) -> Vec<Arc<dyn Tool>> {
    code_repository_tools_recorded(repo, allow_read, writable_paths, None)
}

/// [`code_repository_tools`] whose write tools record each write they
/// refuse as outside the task's scope through `recorder`.
pub fn code_repository_tools_recorded(
    repo: Arc<dyn Repository>,
    allow_read: bool,
    writable_paths: Vec<PathBuf>,
    recorder: Option<DecisionRecorder>,
) -> Vec<Arc<dyn Tool>> {
    file_tools(repo, allow_read, writable_paths, recorder, None)
}

/// [`code_repository_tools_recorded`] for a conversation: its tools note in
/// `seen` which version of each file they read or wrote, and its
/// `write_file` refuses to replace a file that holds another by now, or that
/// `seen` does not know.
pub fn conversation_file_tools(
    repo: Arc<dyn Repository>,
    allow_read: bool,
    writable_paths: Vec<PathBuf>,
    recorder: Option<DecisionRecorder>,
    seen: SeenFiles,
) -> Vec<Arc<dyn Tool>> {
    file_tools(repo, allow_read, writable_paths, recorder, Some(seen))
}

fn file_tools(
    repo: Arc<dyn Repository>,
    allow_read: bool,
    writable_paths: Vec<PathBuf>,
    recorder: Option<DecisionRecorder>,
    seen: Option<SeenFiles>,
) -> Vec<Arc<dyn Tool>> {
    // WHY only with `read_file`: a refused write asks for a fresh read, which
    // a conversation without that tool could never make.
    let seen = seen.filter(|_| allow_read);
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    if allow_read {
        let mut read = RepositoryReadFile::new(repo.clone());
        let mut analyze = RepositoryDataAnalyze::new(repo.clone());
        read.seen = seen.clone();
        read.recorder = recorder.clone();
        analyze.recorder = recorder.clone();
        tools.extend([
            Arc::new(read) as Arc<dyn Tool>,
            Arc::new(RepositorySearchFiles::new(repo.clone())) as Arc<dyn Tool>,
            Arc::new(RepositoryGrepCode::new(repo.clone())) as Arc<dyn Tool>,
            Arc::new(analyze) as Arc<dyn Tool>,
        ]);
    }
    if !writable_paths.is_empty() {
        let mut edit = RepositoryEditFile::new(repo.clone(), writable_paths.clone());
        let mut write = RepositoryWriteFile::new(repo, writable_paths);
        edit.seen = seen.clone();
        write.seen = seen;
        if let Some(recorder) = recorder {
            edit.recorder = Some(recorder.clone());
            write.recorder = Some(recorder);
        }
        tools.push(Arc::new(edit));
        tools.push(Arc::new(write));
    }
    tools
}

/// The answer to a write outside the task's writable scope, recorded for the
/// audit trail when a recorder is given.
///
/// WHY here: these tools check the scope before the repository sees the
/// write, so a worker's out-of-scope write never reaches the capability
/// enforcer behind them.
///
/// WHY the writable paths in the answer (I-083 R4): told only "not in
/// scope", a worker guessed path after path until its budget ran out.
async fn refuse_unwritable(
    recorder: Option<&DecisionRecorder>,
    path: &Path,
    writable: &[PathBuf],
) -> ToolResult {
    const LISTED: usize = 8;
    let reason = "not in the writable scope of this task";
    if let Some(recorder) = recorder {
        let decision = SecurityDecision::new(
            DecisionOutcome::Denied,
            DecisionPoint::Capability,
            DecidedBy::Policy,
            path.to_string_lossy(),
            DecisionAction::Write,
        )
        .with_reason(reason);
        recorder.record(decision).await;
    }
    let mut listed: Vec<String> = writable
        .iter()
        .take(LISTED)
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    if writable.len() > LISTED {
        listed.push(format!("and {} more", writable.len() - LISTED));
    }
    ToolResult::Error(format!(
        "path '{}' is {reason}; this task may write: {}",
        path.display(),
        listed.join(", ")
    ))
}

/// The answer to a path that is not a project path (absolute, traversing
/// out, repository-internal, or not portable), recorded for the audit trail
/// as `project_path` when a recorder is given; `None` for a valid path.
///
/// WHY at the tool: the path is the agent's own argument here, so a refusal
/// is a decision about what the agent asked for; the repository's internal
/// resolutions are never recorded. The error text is the repository's.
async fn refuse_invalid_path(
    recorder: Option<&DecisionRecorder>,
    tool: &str,
    action: DecisionAction,
    path: &Path,
) -> Option<ToolResult> {
    let error = validate_workspace_path(path).err()?;
    if let (Some(recorder), RepoError::InvalidPath { reason, .. }) = (recorder, &error) {
        let decision = SecurityDecision::new(
            DecisionOutcome::Denied,
            DecisionPoint::ProjectPath,
            DecidedBy::Policy,
            path.to_string_lossy(),
            action,
        )
        .with_reason(reason);
        recorder.record(decision).await;
    }
    Some(ToolResult::Error(format!("{tool} error: {error}")))
}

/// Record a path the repository's path policy refused while resolving it
/// (a link component, an escape from the root), as `project_path`, when a
/// recorder is given. Any other repository error is not a decision and is
/// not recorded.
///
/// WHY after the call: only the repository resolves the path on disk, so
/// only its typed refusal says the policy decided, not the filesystem.
async fn record_path_refusal(
    recorder: Option<&DecisionRecorder>,
    action: DecisionAction,
    path: &Path,
    error: &RepoError,
) {
    let (Some(recorder), RepoError::PathRefused { reason, .. }) = (recorder, error) else {
        return;
    };
    let decision = SecurityDecision::new(
        DecisionOutcome::Denied,
        DecisionPoint::ProjectPath,
        DecidedBy::Policy,
        path.to_string_lossy(),
        action,
    )
    .with_reason(reason);
    recorder.record(decision).await;
}

pub struct RepositoryReadFile {
    repo: Arc<dyn Repository>,
    recorder: Option<DecisionRecorder>,
    seen: Option<SeenFiles>,
}

impl RepositoryReadFile {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self {
            repo,
            recorder: None,
            seen: None,
        }
    }
}

#[async_trait]
impl Tool for RepositoryReadFile {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_file".into(),
            description: "Read the contents of a file and return it as text. Supports offset (1-indexed line to start from) and limit (max lines to return). Use offset+limit to paginate large files.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "offset": { "type": "integer", "description": "1-indexed line number to start reading from", "default": 1 },
                    "limit": { "type": "integer", "description": format!("Maximum lines to return (default {DEFAULT_LINE_LIMIT}, max {MAX_LINE_LIMIT})"), "default": DEFAULT_LINE_LIMIT }
                },
                "required": ["path"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        if let Some(refused) = refuse_invalid_path(
            self.recorder.as_ref(),
            "read_file",
            DecisionAction::Read,
            &path,
        )
        .await
        {
            return refused;
        }
        let window = LineWindow::new(
            args.get("offset").and_then(Value::as_u64),
            args.get("limit").and_then(Value::as_u64),
        );

        match self.repo.read_file(&path).await {
            Ok(data) => {
                // WHY also past the limit: `write_file` asks for this read
                // before it replaces a file that changed, and a file no read
                // can show could otherwise never be replaced.
                if let Some(seen) = &self.seen {
                    seen.read(&path, &data);
                }
                if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES {
                    return ToolResult::Error(format!(
                        "read_file error: {} exceeds the {}-byte tool limit",
                        path.display(),
                        MAX_REPOSITORY_TOOL_FILE_BYTES
                    ));
                }
                ToolResult::Text(truncate_text(
                    window.render(&String::from_utf8_lossy(&data)),
                ))
            }
            Err(e) => {
                record_path_refusal(self.recorder.as_ref(), DecisionAction::Read, &path, &e).await;
                ToolResult::Error(format!("read_file error: {e}"))
            }
        }
    }

    /// WHY read again, unrecorded: the hint names where that call's own
    /// window stopped, and the loop keeps no result to read it from; a path
    /// the policy refuses gets no hint.
    async fn repeat_hint(&self, args: &Value) -> Option<String> {
        let path = path_arg(args)?;
        if refuse_invalid_path(None, "read_file", DecisionAction::Read, &path)
            .await
            .is_some()
        {
            return None;
        }
        let window = LineWindow::new(
            args.get("offset").and_then(Value::as_u64),
            args.get("limit").and_then(Value::as_u64),
        );
        let data = self.repo.read_file(&path).await.ok()?;
        // WHY: no read of such a file is answered, whatever its offset.
        if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES {
            return None;
        }
        let next = read_on_from(&window, &String::from_utf8_lossy(&data))?;
        Some(format!(
            "Its result stopped before line {next}: to read on, call read_file with offset {next}."
        ))
    }
}

pub struct RepositoryEditFile {
    repo: Arc<dyn Repository>,
    writable_paths: Vec<PathBuf>,
    recorder: Option<DecisionRecorder>,
    seen: Option<SeenFiles>,
}

impl RepositoryEditFile {
    pub fn new(repo: Arc<dyn Repository>, writable_paths: Vec<PathBuf>) -> Self {
        Self {
            repo,
            writable_paths,
            recorder: None,
            seen: None,
        }
    }
}

#[async_trait]
impl Tool for RepositoryEditFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "edit_file".into(),
            // WHY no more words (I-103 S19): every request carries them. A definition
            // that also ruled out overlaps and unchanged lines between two changes, and
            // described each argument, was 61 tokens longer, and a model given it wrote
            // no less.
            description: "Replace exact text in an existing UTF-8 file, in one or more places at once. Each old_text must occur exactly once in the file as it is before the call; keep it short, just enough to be unique. Put all changes to one file in one call, each its own edit.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the existing file" },
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_text": { "type": "string" },
                                "new_text": { "type": "string" }
                            },
                            "required": ["old_text", "new_text"]
                        }
                    }
                },
                "required": ["path", "edits"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        let edits = match requested_edits(&args) {
            Ok(edits) => edits,
            Err(missing) => return ToolResult::Error(missing),
        };
        // WHY before the scope check: a path that is not a project path is
        // refused as such, whatever the task's writable scope.
        if let Some(refused) = refuse_invalid_path(
            self.recorder.as_ref(),
            "edit_file",
            DecisionAction::Write,
            &path,
        )
        .await
        {
            return refused;
        }
        // Not in the definition: the form with one replacement had it, and
        // 752 calls of parity runs never set it (I-103 S19).
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if !path_is_writable(&self.writable_paths, &path) {
            return refuse_unwritable(self.recorder.as_ref(), &path, &self.writable_paths).await;
        }

        let data = match self.repo.read_file(&path).await {
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => {
                return ToolResult::Error(format!(
                    "edit_file error: {} exceeds the {}-byte tool limit",
                    path.display(),
                    MAX_REPOSITORY_TOOL_FILE_BYTES
                ));
            }
            Ok(data) => data,
            Err(error) => {
                record_path_refusal(self.recorder.as_ref(), DecisionAction::Write, &path, &error)
                    .await;
                return ToolResult::Error(format!("edit_file read error: {error}"));
            }
        };
        let content = match String::from_utf8(data) {
            Ok(content) => content,
            Err(_) => {
                return ToolResult::Error(format!(
                    "edit_file error: {} is not valid UTF-8 text",
                    path.display()
                ));
            }
        };
        let EditedText {
            text: edited,
            lines,
        } = match apply_edits(
            &content,
            &edits,
            replace_all,
            MAX_REPOSITORY_TOOL_FILE_BYTES,
        ) {
            Ok(edited) => edited,
            Err(misfit) => return ToolResult::Error(edit_misfit(misfit, edits.len(), &path)),
        };
        match self.repo.write_file(&path, edited.as_bytes()).await {
            Ok(()) => {
                if let Some(seen) = &self.seen {
                    seen.edited(&path, content.as_bytes(), edited.as_bytes());
                }
                let places = lines.iter().map(usize::to_string).collect::<Vec<_>>();
                ToolResult::Text(format!(
                    "edited {} ({} replacement{} at line{} {})",
                    path.display(),
                    places.len(),
                    if places.len() == 1 { "" } else { "s" },
                    if places.len() == 1 { "" } else { "s" },
                    places.join(", ")
                ))
            }
            Err(error) => {
                record_path_refusal(self.recorder.as_ref(), DecisionAction::Write, &path, &error)
                    .await;
                ToolResult::Error(format!("edit_file write error: {error}"))
            }
        }
    }
}

/// What an `edit_file` call of `count` edits is told when one does not fit
/// the file at `path`. A call of one edit names it by its argument, as the
/// form with one replacement does.
fn edit_misfit(misfit: EditMisfit, count: usize, path: &Path) -> String {
    let path = path.display();
    let which = |edit: usize| match count {
        1 => "old_text".to_owned(),
        _ => format!("old_text of edit {} of {count}", edit + 1),
    };
    // WHY said only of several: the model may take the others for made.
    let none = if count == 1 { "" } else { "; no edit was made" };
    match misfit {
        EditMisfit::Empty { edit } => format!("{} must not be empty{none}", which(edit)),
        EditMisfit::Missing { edit } => {
            format!(
                "edit_file error: {} was not found in {path}{none}",
                which(edit)
            )
        }
        EditMisfit::Ambiguous { edit, times } => format!(
            "edit_file error: {} occurs {times} times in {path}; give more of the lines around it{none}",
            which(edit)
        ),
        EditMisfit::Overlap { first, second } => format!(
            "edit_file error: edits {} and {} of {count} change some of the same text in {path}; make them one edit{none}",
            first + 1,
            second + 1
        ),
        EditMisfit::TooLong => format!(
            "edit_file error: {path} exceeds the {MAX_REPOSITORY_TOOL_FILE_BYTES}-byte tool limit after editing"
        ),
    }
}

/// Why a whole-file write waits for a read.
enum ReadFirst {
    /// The file holds another version than the conversation knows.
    Changed,
    /// The conversation never opened the file.
    Unread,
}

pub struct RepositoryWriteFile {
    repo: Arc<dyn Repository>,
    writable_paths: Vec<PathBuf>,
    recorder: Option<DecisionRecorder>,
    seen: Option<SeenFiles>,
}

impl RepositoryWriteFile {
    pub fn new(repo: Arc<dyn Repository>, writable_paths: Vec<PathBuf>) -> Self {
        Self {
            repo,
            writable_paths,
            recorder: None,
            seen: None,
        }
    }

    /// Why the conversation must read `path` before it may replace it, if it
    /// must.
    ///
    /// WHY (I-103 S12c): a turn that writes in place has nothing under it
    /// that compares versions, and live a turn replaced a file it had read in
    /// an earlier one, so another session's change to it was lost unnoticed
    /// (P23). A file the conversation never opened, or of which a command
    /// showed only a part, has no known version to compare, so it is read
    /// first too (S12e, S14).
    async fn read_first(&self, path: &Path) -> Result<Option<ReadFirst>, RepoError> {
        let Some(seen) = &self.seen else {
            return Ok(None);
        };
        let known = seen.version(path);
        let unseen = match &known {
            Some(version) => {
                (self.repo.read_file(path).await).map(|current| content_hash(&current) != *version)
            }
            // WHY not an empty file: replacing it loses nothing.
            None => self.holds_something(path).await,
        };
        match unseen {
            Ok(true) if known.is_some() => Ok(Some(ReadFirst::Changed)),
            Ok(true) => Ok(Some(ReadFirst::Unread)),
            // New, or gone since: there is nothing to replace.
            Ok(false) | Err(RepoError::FileNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The newline `content` lacks at its end as the text of the file at
    /// `path`, if it lacks one.
    ///
    /// WHY added here (T-502): a model's server can drop it from the call, as
    /// one did in 23 of 23 files of the long sessions, and then every file an
    /// agent writes ends in the middle of a line. A file that has none keeps
    /// none: that is how someone wants it.
    async fn missing_newline(&self, path: &Path, content: &str) -> &'static str {
        if content.is_empty()
            || content.ends_with('\n')
            || content.len() + 2 > MAX_REPOSITORY_TOOL_FILE_BYTES
        {
            return "";
        }
        match self.repo.read_file(path).await {
            Ok(old) if !old.is_empty() && !old.ends_with(b"\n") => "",
            _ if content.contains("\r\n") => "\r\n",
            _ => "\n",
        }
    }

    /// Whether the file at `path` has any content; read only when the
    /// repository cannot tell its size.
    async fn holds_something(&self, path: &Path) -> Result<bool, RepoError> {
        match self.repo.file_len(path).await? {
            Some(bytes) => Ok(bytes > 0),
            None => Ok(!self.repo.read_file(path).await?.is_empty()),
        }
    }
}

#[async_trait]
impl Tool for RepositoryWriteFile {
    fn def(&self) -> ToolDef {
        // WHY only where it is refused otherwise: a task's worker is not.
        let read_first = if self.seen.is_some() {
            " Replacing an existing file you have not read is refused: read it with read_file first."
        } else {
            ""
        };
        ToolDef {
            name: "write_file".into(),
            description: format!(
                "Write content to a file, creating parent directories if needed. WARNING: overwrites existing files.{read_first}"
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "content": { "type": "string", "description": "Content to write" }
                },
                "required": ["path", "content"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        let Some(content) = args.get("content").and_then(|value| value.as_str()) else {
            return ToolResult::Error("missing 'content' argument".into());
        };
        if let Some(refused) = refuse_invalid_path(
            self.recorder.as_ref(),
            "write_file",
            DecisionAction::Write,
            &path,
        )
        .await
        {
            return refused;
        }
        if content.len() > MAX_REPOSITORY_TOOL_FILE_BYTES {
            return ToolResult::Error(format!(
                "write_file error: {} exceeds the {}-byte tool limit",
                path.display(),
                MAX_REPOSITORY_TOOL_FILE_BYTES
            ));
        }

        if !path_is_writable(&self.writable_paths, &path) {
            return refuse_unwritable(self.recorder.as_ref(), &path, &self.writable_paths).await;
        }
        if is_written_stub(content) {
            return ToolResult::Error(format!(
                "write_file error: the content is the note that stands in for an earlier \
                 write's text in this conversation, not file text; {} is unchanged. Send \
                 the file's whole text",
                path.display()
            ));
        }

        let newline = self.missing_newline(&path, content).await;
        let content = format!("{content}{newline}");
        let written = match self.read_first(&path).await {
            Ok(Some(ReadFirst::Changed)) => {
                return ToolResult::Error(format!(
                    "write_file error: {} changed since this conversation last read or wrote \
                     it, so nothing was written; read it again with read_file and redo the \
                     write on what it holds now",
                    path.display()
                ));
            }
            Ok(Some(ReadFirst::Unread)) => {
                return ToolResult::Error(format!(
                    "write_file error: {} exists and this conversation has not read it, so \
                     nothing was written; read it with read_file first, then write it",
                    path.display()
                ));
            }
            Ok(None) => self.repo.write_file(&path, content.as_bytes()).await,
            Err(error) => Err(error),
        };
        match written {
            Ok(()) => {
                if let Some(seen) = &self.seen {
                    seen.wrote(&path, content.as_bytes());
                }
                // WHY said: the file is not byte for byte what was sent.
                let added = if newline.is_empty() {
                    ""
                } else {
                    " (final newline added)"
                };
                ToolResult::Text(format!(
                    "wrote {} lines to {}{added}",
                    content.lines().count(),
                    path.display()
                ))
            }
            Err(e) => {
                record_path_refusal(self.recorder.as_ref(), DecisionAction::Write, &path, &e).await;
                ToolResult::Error(format!("write_file error: {e}"))
            }
        }
    }
}

/// The start of the one-line note that stands in for an earlier
/// `write_file` call's content once the model has seen it answered.
pub(crate) const WRITTEN_STUB_PREFIX: &str = "[written: ";

/// Whether `content` is only that note, so writing it would replace a file
/// with the note.
///
/// WHY (I-083 F36): live, a worker copied the note it saw in its own
/// earlier calls as the whole content of new files, and rewrote them only
/// after reading them back.
fn is_written_stub(content: &str) -> bool {
    let content = content.trim();
    content.starts_with(WRITTEN_STUB_PREFIX) && content.ends_with(']') && !content.contains('\n')
}

fn path_is_writable(writable_paths: &[PathBuf], path: &std::path::Path) -> bool {
    writable_paths
        .iter()
        .any(|writable| target_includes_path(&writable.to_string_lossy(), path))
}

pub struct RepositorySearchFiles {
    repo: Arc<dyn Repository>,
}

impl RepositorySearchFiles {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

#[async_trait]
impl Tool for RepositorySearchFiles {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            name: "search_files".into(),
            description: "Search for files matching a glob pattern. Use ** for recursive matching."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern (e.g. **/*.rs)" }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(pattern) = args.get("pattern").and_then(|value| value.as_str()) else {
            return ToolResult::Error("missing 'pattern' argument".into());
        };

        match self.repo.glob(pattern).await {
            Ok(paths) => {
                let mut result = format!("{} matches for '{}':\n", paths.len(), pattern);
                for path in paths.iter().take(MAX_SEARCH_RESULTS) {
                    result.push_str(&format!("  {}\n", path.display()));
                }
                if paths.len() > MAX_SEARCH_RESULTS {
                    result.push_str(&format!(
                        "  ... and {} more matches\n",
                        paths.len() - MAX_SEARCH_RESULTS
                    ));
                }
                ToolResult::Text(result)
            }
            Err(e) => ToolResult::Error(format!("search_files error: {e}")),
        }
    }
}

/// Repository-backed `grep_code`: a regular expression matched line by line
/// in every file the repository lists, in sorted order, until it has
/// returned `max_results` matches or read [`GREP_READ_BUDGET_BYTES`]; its
/// result says which stop it reached and how many files it did not search.
pub struct RepositoryGrepCode {
    repo: Arc<dyn Repository>,
    read_budget: usize,
}

impl RepositoryGrepCode {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self {
            repo,
            read_budget: GREP_READ_BUDGET_BYTES,
        }
    }
}

/// The project's `.gitignore` files as `grep_code` applies them: each
/// file's rules hold under its own directory, and a deeper file decides
/// before a shallower one, as git and ripgrep read them.
///
/// WHY read through the repository: the search sees the project as the
/// turn does, staged writes included, and never the host's files. It reads
/// no `.git/info/exclude` and no global excludes: the turn cannot read
/// `.git/`, and the user's git configuration is not the project's.
struct GitIgnores {
    /// Each `.gitignore`'s directory and its rules, deepest first.
    layers: Vec<(PathBuf, Gitignore)>,
    /// Each `.gitignore` whose rules could not be applied, with why.
    unread: Vec<String>,
}

impl GitIgnores {
    /// The rules of every `.gitignore` in `listing`, read from `repo`.
    async fn load(repo: &dyn Repository, listing: &[PathBuf]) -> Self {
        let mut layers = Vec::new();
        let mut unread = Vec::new();
        for path in listing
            .iter()
            .filter(|path| path.file_name() == Some(std::ffi::OsStr::new(".gitignore")))
        {
            let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let text = match repo.read_file(path).await {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(error) => {
                    unread.push(format!("{} ({error})", path.display()));
                    continue;
                }
            };
            // WHY `.` for the project's root: the matcher strips its root
            // from each path, and `.` tells it to strip nothing.
            let root = if dir.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                dir.clone()
            };
            let mut builder = GitignoreBuilder::new(&root);
            for line in text.lines() {
                // WHY skipped: git ignores a pattern it cannot parse.
                if let Err(error) = builder.add_line(None, line) {
                    tracing::debug!(path = %path.display(), %error, "grep_code skips a .gitignore pattern");
                }
            }
            match builder.build() {
                Ok(gitignore) => layers.push((dir, gitignore)),
                Err(error) => unread.push(format!("{} ({error})", path.display())),
            }
        }
        layers.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.components().count()));
        Self { layers, unread }
    }

    /// Whether the `.gitignore` files ignore `path`, a file.
    ///
    /// WHY its directories first, from the top: git and ripgrep never
    /// enter a directory a `.gitignore` excludes, so no `!` rule, in the
    /// same file or in a `.gitignore` inside it, re-includes what is under
    /// it. `excluded` remembers each directory's answer across calls.
    fn ignores(&self, path: &Path, excluded: &mut HashMap<PathBuf, bool>) -> bool {
        let mut dir = PathBuf::new();
        for component in path.parent().into_iter().flat_map(Path::components) {
            dir.push(component);
            let ignored = match excluded.get(&dir) {
                Some(ignored) => *ignored,
                None => {
                    let ignored = self.decides(&dir, true) == Some(true);
                    excluded.insert(dir.clone(), ignored);
                    ignored
                }
            };
            if ignored {
                return true;
            }
        }
        self.decides(path, false) == Some(true)
    }

    /// What the deepest `.gitignore` with a rule for `path` says of it:
    /// `Some(true)` ignored, `Some(false)` re-included, `None` no rule.
    fn decides(&self, path: &Path, is_dir: bool) -> Option<bool> {
        for (dir, gitignore) in &self.layers {
            // INVARIANT: a layer sees only paths strictly under its
            // directory, by whole components: its matcher strips its root
            // as bytes, so `src` would also strip `srcfoo/`, and a
            // directory's own entry is its parent's to decide.
            if path == dir || !path.starts_with(dir) {
                continue;
            }
            let found = gitignore.matched(path, is_dir);
            if found.is_ignore() {
                return Some(true);
            }
            if found.is_whitelist() {
                return Some(false);
            }
        }
        None
    }
}

/// Why a `grep_code` search ended before it had read every file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrepStop {
    MaxResults,
    ReadBudget,
}

/// What one `grep_code` search saw, from which its result's first line and
/// notes are written.
#[derive(Debug, Default)]
struct GrepTally {
    /// Files the repository listed for the search (after `path_glob`), less
    /// those the project's `.gitignore` files ignore.
    listed: usize,
    /// Files the project's `.gitignore` files ignore, never read.
    git_ignored: usize,
    /// Each `.gitignore` whose rules could not be applied, with why.
    unread_ignores: Vec<String>,
    /// Files read and matched line by line.
    searched: usize,
    /// Files never opened because the search stopped first.
    not_reached: usize,
    /// Files skipped as binary.
    binary: usize,
    /// Files opened but not searched, each with its reason.
    unsearched: Vec<String>,
    stop: Option<GrepStop>,
}

/// `bytes` in the largest whole unit: `64 MiB`, `1 KiB`, `600 bytes`.
fn size_text(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * KIB;
    if bytes >= MIB && bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else if bytes >= KIB && bytes.is_multiple_of(KIB) {
        format!("{} KiB", bytes / KIB)
    } else {
        format!("{bytes} bytes")
    }
}

fn match_count(count: usize) -> String {
    if count == 1 {
        "1 match".to_string()
    } else {
        format!("{count} matches")
    }
}

/// What a `grep_code` result lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GrepOutput {
    /// Each file that matches, with its count of matching lines.
    Files,
    /// Each matching line, with its file and line number.
    Lines,
    /// The lines when at most [`FEW_GREP_MATCHES`] match, and no more than
    /// `max_results`; else the files.
    LinesIfFew,
}

/// A match as `grep_code` lists it: `<path>:<line>: <text>`, the text cut
/// at [`MAX_GREP_LINE_CHARS`].
fn grep_match_line(path: &Path, index: usize, line: &str) -> String {
    format!(
        "{}:{}: {}",
        path.display(),
        index + 1,
        truncate_chars(line.trim(), MAX_GREP_LINE_CHARS)
    )
}

fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_string()
    } else {
        format!("{count} files")
    }
}

impl GrepTally {
    /// The result's first line.
    ///
    /// INVARIANT: it says "No matches" only together with how many files
    /// were searched, and names a stop whenever files were not reached, so
    /// the model is never told a file it did not read holds no match.
    fn headline(&self, matches: usize, files: Option<usize>, read_budget: usize) -> String {
        let searched = if self.searched == self.listed {
            format!("searched all {}", file_count(self.listed))
        } else {
            format!("searched {} of {}", self.searched, file_count(self.listed))
        };
        let found = match (matches, files) {
            (0, _) => "No matches".to_string(),
            (matches, None) => match_count(matches),
            (matches, Some(files)) => format!("{} in {}", match_count(matches), file_count(files)),
        };
        match self.stop {
            None => format!(
                "{found}; {searched}{}",
                if matches == 0 { "." } else { ":" }
            ),
            // WHY no count at 0: the stop fell in the last file listed, and
            // "0 not reached" says nothing the stop does not.
            Some(GrepStop::MaxResults) if self.not_reached == 0 => format!(
                "{found}, stopped at max_results, so more may follow; {searched}. Narrow path_glob or the pattern to see the rest:"
            ),
            Some(GrepStop::MaxResults) => format!(
                "{found}, stopped at max_results, so more may follow; {searched}, {} not reached. Narrow path_glob or the pattern to see the rest:",
                self.not_reached
            ),
            Some(GrepStop::ReadBudget) => format!(
                "{found}; stopped after reading {}, {searched}, {} not reached. Narrow path_glob to search them{}",
                size_text(read_budget),
                self.not_reached,
                if matches == 0 { "." } else { ":" }
            ),
        }
    }

    /// The notes after the matches: files `.gitignore` ignores and binary
    /// files counted, files that could not be searched named up to
    /// [`MAX_NAMED_UNSEARCHED`], and any `.gitignore` not applied.
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.git_ignored > 0 {
            notes.push(format!(
                "{} not searched: ignored by .gitignore.",
                file_count(self.git_ignored)
            ));
        }
        if self.binary > 0 {
            notes.push(format!("{} not searched: binary.", file_count(self.binary)));
        }
        if !self.unsearched.is_empty() {
            let named = self
                .unsearched
                .iter()
                .take(MAX_NAMED_UNSEARCHED)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
            let more = self.unsearched.len().saturating_sub(MAX_NAMED_UNSEARCHED);
            notes.push(if more > 0 {
                format!(
                    "{} not searched: {named}; and {more} more.",
                    file_count(self.unsearched.len())
                )
            } else {
                format!(
                    "{} not searched: {named}.",
                    file_count(self.unsearched.len())
                )
            });
        }
        for unread in &self.unread_ignores {
            notes.push(format!(
                "Rules not applied from {unread}: what it ignores was searched."
            ));
        }
        notes
    }
}

#[async_trait]
impl Tool for RepositoryGrepCode {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            name: "grep_code".into(),
            description: format!(
                "Search the contents of every file in the project for a regex pattern. Returns the matching lines with their line numbers when at most {FEW_GREP_MATCHES} match, else the files that match, each with its count of matching lines; set output to get one or the other whatever the count. At most max_results files or lines; says when it stopped before reading every file; narrow path_glob to search part of the project."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern to search" },
                    "path_glob": { "type": "string", "description": "Optional file glob filter (e.g. '*.rs')" },
                    "output": { "type": "string", "enum": ["files", "lines"], "description": "files: each matching file with its count; lines: each matching line; left out: the lines if few match, else the files" },
                    "max_results": { "type": "integer", "description": "Maximum files or lines to return (at most 200)", "default": DEFAULT_GREP_RESULTS }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let pattern_str = match args.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::Error("missing 'pattern' argument".into()),
        };
        let max_results = args.get("max_results").and_then(|v| v.as_u64()).map_or(
            DEFAULT_GREP_RESULTS,
            |asked| {
                usize::try_from(asked)
                    .map_or(MAX_GREP_RESULTS, |asked| asked.clamp(1, MAX_GREP_RESULTS))
            },
        );
        // WHY not always the lines (I-103 S3): a search usually asks where
        // something is, and whole lines of every match filled the history
        // every later call carries (P27, comparison of 2026-12-20).
        let output = match args.get("output") {
            None | Some(Value::Null) => GrepOutput::LinesIfFew,
            Some(Value::String(asked)) if asked == "files" => GrepOutput::Files,
            Some(Value::String(asked)) if asked == "lines" => GrepOutput::Lines,
            Some(other) => {
                let other = other
                    .as_str()
                    .map_or_else(|| other.to_string(), |s| format!("{s:?}"));
                return ToolResult::Error(format!(
                    "output must be \"files\" or \"lines\", not {other}"
                ));
            }
        };
        let path_filter = args.get("path_glob").and_then(|v| v.as_str());
        let re = match regex::Regex::new(pattern_str) {
            Ok(re) => re,
            Err(e) => return ToolResult::Error(format!("invalid regex pattern: {e}")),
        };

        let scope = match self.repo.glob("**/*").await {
            Ok(paths) => paths,
            Err(e) => {
                return ToolResult::Error(format!("grep_code failed to enumerate files: {e}"));
            }
        };
        // WHY from the whole listing: a `.gitignore` applies whatever
        // `path_glob` narrows the search to.
        let ignores = GitIgnores::load(self.repo.as_ref(), &scope).await;
        let mut paths: Vec<_> = if let Some(filter) = path_filter {
            let matcher = match globset::Glob::new(filter) {
                Ok(g) => g.compile_matcher(),
                Err(e) => {
                    return ToolResult::Error(format!("invalid path_glob pattern: {e}"));
                }
            };
            scope.into_iter().filter(|p| matcher.is_match(p)).collect()
        } else {
            scope
        };
        // WHY sorted: which files a stopped search reached, and which it
        // names, must not depend on the order a repository lists them in.
        paths.sort();
        let before = paths.len();
        let mut excluded = HashMap::new();
        paths.retain(|path| !ignores.ignores(path, &mut excluded));

        let mut results = Vec::new();
        // The lines found so far, until they are more than a few.
        let mut few_lines = (output == GrepOutput::LinesIfFew).then(Vec::new);
        let few = FEW_GREP_MATCHES.min(max_results);
        let mut matches = 0usize;
        let mut tally = GrepTally {
            listed: paths.len(),
            git_ignored: before - paths.len(),
            unread_ignores: ignores.unread,
            ..GrepTally::default()
        };
        let mut bytes_read = 0usize;
        let mut opened = 0usize;

        for path in &paths {
            if results.len() >= max_results {
                tally.stop = Some(GrepStop::MaxResults);
                break;
            }
            if bytes_read >= self.read_budget {
                tally.stop = Some(GrepStop::ReadBudget);
                break;
            }
            if opened > 0 && opened.is_multiple_of(GREP_YIELD_EVERY) {
                tokio::task::yield_now().await;
            }
            opened += 1;
            // WHY asked before reading: a file over the limit is never
            // searched, and reading it whole to learn that held all of it in
            // memory and spent the read budget, so one large file sorting
            // early stopped the search before the rest (I-099 S3).
            match self.repo.file_len(path).await {
                Ok(Some(len)) if len > MAX_REPOSITORY_TOOL_FILE_BYTES as u64 => {
                    tally.unsearched.push(format!(
                        "{} (over the {MAX_REPOSITORY_TOOL_FILE_BYTES}-byte limit)",
                        path.display()
                    ));
                    continue;
                }
                Ok(_) => {}
                Err(e) => {
                    tally.unsearched.push(format!("{} ({e})", path.display()));
                    continue;
                }
            }
            let data = match self.repo.read_file(path).await {
                Ok(data) => data,
                Err(e) => {
                    tally.unsearched.push(format!("{} ({e})", path.display()));
                    continue;
                }
            };
            bytes_read = bytes_read.saturating_add(data.len());
            if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES {
                tally.unsearched.push(format!(
                    "{} (over the {MAX_REPOSITORY_TOOL_FILE_BYTES}-byte limit)",
                    path.display()
                ));
                continue;
            }
            if data[..data.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
                tally.binary += 1;
                continue;
            }
            tally.searched += 1;
            let content = String::from_utf8_lossy(&data);
            match output {
                GrepOutput::Files | GrepOutput::LinesIfFew => {
                    // WHY the whole file: its count is what the answer says
                    // of it, so it is never cut short by `max_results`.
                    let mut count = 0usize;
                    for (index, line) in content.lines().enumerate() {
                        if !re.is_match(line) {
                            continue;
                        }
                        count += 1;
                        if matches + count > few {
                            few_lines = None;
                        }
                        if let Some(lines) = &mut few_lines {
                            lines.push(grep_match_line(path, index, line));
                        }
                    }
                    if count > 0 {
                        matches += count;
                        results.push(format!("{}: {}", path.display(), match_count(count)));
                    }
                }
                GrepOutput::Lines => {
                    for (index, line) in content.lines().enumerate() {
                        if re.is_match(line) {
                            results.push(grep_match_line(path, index, line));
                            if results.len() >= max_results {
                                break;
                            }
                        }
                    }
                    matches = results.len();
                }
            }
        }
        // WHY after the loop too, for lines only: the last file listed can
        // fill `max_results` part way through, and its later lines were not
        // read; a file listed is always counted whole.
        if output == GrepOutput::Lines && tally.stop.is_none() && results.len() >= max_results {
            tally.stop = Some(GrepStop::MaxResults);
        }
        tally.not_reached = paths.len() - opened;

        let files = (output != GrepOutput::Lines && few_lines.is_none()).then_some(results.len());
        let results = few_lines.unwrap_or(results);
        let mut output = tally.headline(matches, files, self.read_budget);
        if !results.is_empty() {
            output.push('\n');
            output.push_str(&results.join("\n"));
        }
        for note in tally.notes() {
            output.push('\n');
            output.push_str(&note);
        }

        ToolResult::Text(output)
    }
}

/// Repository-backed `data_analyze` tool: bounded CSV/JSON summary.
///
/// WHY: Phase-1 generalization needs a non-code read tool. It answers
/// through the `Repository` port (capability- and ignore-checked by the
/// caller) and never touches the filesystem, network, or environment.
pub struct RepositoryDataAnalyze {
    repo: Arc<dyn Repository>,
    recorder: Option<DecisionRecorder>,
}

impl RepositoryDataAnalyze {
    /// Build the tool over `repo`.
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self {
            repo,
            recorder: None,
        }
    }
}

const MAX_DATA_ANALYZE_ROWS: usize = 20;
const MAX_DATA_ANALYZE_OUTPUT_BYTES: usize = 8 * 1024;
/// Maximum charted buckets per chart output.
///
/// WHY: chart output is structured text (`vega` JSON, `svg` XML) that must stay
/// well-formed. The shared byte-truncation used for summaries would cut a
/// chart mid-tag, so charts cap their data points *before* rendering instead.
const MAX_CHART_BUCKETS: usize = 50;
const MAX_CHART_LABEL_CHARS: usize = 40;
/// Maximum chars for a chart title before rendering.
///
/// WHY: titles come from raw column/field names (untrusted, up to 1 MiB).
/// Without a cap, one pathological header defeats the `render_chart`
/// bucket-halving loop, which returns as-is once `buckets <= 8`.
const MAX_CHART_TITLE_CHARS: usize = 80;

/// Parse a cell as a finite `f64`.
///
/// WHY: `str::parse::<f64>` accepts `inf`, `-inf`, `NaN`, and `1e999` (→ inf).
/// Those serialize as `null` in Vega JSON and as `width="NaN"` (invalid SVG),
/// breaking the well-formed chart guarantee, so only finite values chart.
fn parse_finite_f64(cell: &str) -> Option<f64> {
    cell.parse::<f64>().ok().filter(|value| value.is_finite())
}

#[async_trait]
impl Tool for RepositoryDataAnalyze {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            name: "data_analyze".into(),
            description: "Summarize a CSV or JSON data file: row/column counts, column names, sample rows, and numeric min/max/mean. Set format to 'vega' for a Vega-Lite bar spec or 'svg' for an SVG bar chart of the first numeric column (both text, bounded); default 'summary'. max_rows applies to summary only; charts auto-cap to 50 buckets. Read-only; use read_file for full content.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to a .csv, .json, or text data file" },
                    "max_rows": { "type": "integer", "description": "Sample rows to show for summary only (ignored for vega/svg; charts auto-cap to 50 buckets) (default 5, max 20)", "default": 5 },
                    "format": { "type": "string", "description": "Output format: 'summary', 'vega', or 'svg' (default 'summary')", "default": "summary" }
                },
                "required": ["path"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        if let Some(refused) = refuse_invalid_path(
            self.recorder.as_ref(),
            "data_analyze",
            DecisionAction::Read,
            &path,
        )
        .await
        {
            return refused;
        }
        let output_format = args
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("summary");
        if !matches!(output_format, "summary" | "vega" | "svg") {
            return ToolResult::Error(format!(
                "data_analyze error: unknown format '{output_format}'; use 'summary', 'vega', or 'svg'"
            ));
        }
        let max_rows = args
            .get("max_rows")
            .and_then(Value::as_u64)
            .map_or(5, |value| (value as usize).clamp(1, MAX_DATA_ANALYZE_ROWS));

        let data = match self.repo.read_file(&path).await {
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => {
                return ToolResult::Error(format!(
                    "data_analyze error: {} exceeds the {}-byte tool limit",
                    path.display(),
                    MAX_REPOSITORY_TOOL_FILE_BYTES
                ));
            }
            Ok(data) => data,
            Err(error) => {
                record_path_refusal(self.recorder.as_ref(), DecisionAction::Read, &path, &error)
                    .await;
                return ToolResult::Error(format!("data_analyze error: {error}"));
            }
        };
        let content = match String::from_utf8(data) {
            Ok(content) => content,
            Err(_) => {
                return ToolResult::Error(format!(
                    "data_analyze error: {} is not valid UTF-8 text",
                    path.display()
                ));
            }
        };
        if output_format == "summary" {
            if is_json_path(&path, &content) {
                return match summarize_json(&content, max_rows) {
                    Ok(output) => {
                        ToolResult::Text(truncate_bytes(output, MAX_DATA_ANALYZE_OUTPUT_BYTES))
                    }
                    Err(message) => ToolResult::Error(message),
                };
            }
            let output = summarize_csv(&content, max_rows);
            return ToolResult::Text(truncate_bytes(output, MAX_DATA_ANALYZE_OUTPUT_BYTES));
        }
        let chart = if is_json_path(&path, &content) {
            chart_json(&content, output_format)
        } else {
            chart_csv(&content, output_format)
        };
        match chart {
            Ok(rendered) => ToolResult::Text(rendered),
            Err(message) => ToolResult::Error(message),
        }
    }
}

fn is_json_path(path: &std::path::Path, content: &str) -> bool {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    let trimmed = content.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

fn summarize_csv(content: &str, max_rows: usize) -> String {
    let mut lines = content.lines().filter(|line| !line.trim().is_empty());
    let Some(header) = lines.next() else {
        return "data_analyze: file is empty".to_owned();
    };
    let columns: Vec<String> = split_csv_line(header);
    let rows: Vec<Vec<String>> = lines.map(split_csv_line).collect();
    let mut output = format!(
        "{} rows x {} columns\ncolumns: {}\n",
        rows.len(),
        columns.len(),
        columns.join(", ")
    );
    for (index, row) in rows.iter().take(max_rows).enumerate() {
        output.push_str(&format!("row {}: {}\n", index + 1, row.join(", ")));
    }
    if rows.len() > max_rows {
        output.push_str(&format!("... and {} more rows\n", rows.len() - max_rows));
    }
    // WHY numeric summary: min/max/mean answers "what is this data" without dumping it.
    // WHY finite only: inf/NaN would poison min/max/mean, matching chart filtering.
    for (col_index, column) in columns.iter().enumerate() {
        let numbers: Vec<f64> = rows
            .iter()
            .filter_map(|row| row.get(col_index).and_then(|cell| parse_finite_f64(cell)))
            .collect();
        if numbers.len() == rows.len() && !numbers.is_empty() {
            let min = numbers.iter().copied().fold(f64::INFINITY, f64::min);
            let max = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let mean = numbers.iter().sum::<f64>() / numbers.len() as f64;
            output.push_str(&format!("{column}: min={min}, max={max}, mean={mean:.2}\n"));
        }
    }
    output
}

fn summarize_json(content: &str, max_rows: usize) -> Result<String, String> {
    // WHY Error channel: all other data_analyze failures (missing path, oversize,
    // non-UTF8, bad format, no numeric data) return ToolResult::Error, so invalid
    // JSON must too; returning Text would give callers two shapes for one failure.
    let value: serde_json::Value = match serde_json::from_str(content) {
        Ok(value) => value,
        Err(error) => return Err(format!("data_analyze error: invalid JSON: {error}")),
    };
    Ok(match &value {
        serde_json::Value::Array(items) => {
            let mut output = format!("JSON array with {} items\n", items.len());
            if let Some(serde_json::Value::Object(first)) = items.first() {
                let keys: Vec<&String> = first.keys().collect();
                output.push_str(&format!(
                    "keys: {}\n",
                    keys.iter()
                        .map(|key| key.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for (index, item) in items.iter().take(max_rows).enumerate() {
                let preview = serde_json::to_string(item).unwrap_or_default();
                output.push_str(&format!(
                    "item {}: {}\n",
                    index + 1,
                    truncate_chars(&preview, 300)
                ));
            }
            if items.len() > max_rows {
                output.push_str(&format!("... and {} more items\n", items.len() - max_rows));
            }
            output
        }
        serde_json::Value::Object(map) => {
            format!(
                "JSON object with {} keys: {}\n",
                map.len(),
                map.keys()
                    .map(|key| key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        _ => "JSON scalar value".to_owned(),
    })
}

/// Split one CSV line into cells, honouring double-quoted fields.
///
/// WHY: chart aggregation bins rows by column, so `split(',')` would mis-bin
/// any quoted field containing a comma. `""` inside a quoted field is one
/// literal quote; surrounding whitespace is trimmed as before.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            } else {
                cell.push(ch);
            }
        } else if ch == '"' && cell.trim().is_empty() {
            quoted = true;
            cell.clear();
        } else if ch == ',' {
            cells.push(cell.trim().to_string());
            cell = String::new();
        } else {
            cell.push(ch);
        }
    }
    // WHY single push: quoted and plain trailing cells render identically.
    cells.push(cell.trim().to_string());
    cells
}

/// Indices of columns whose every row parses as finite `f64` (at least one row).
fn numeric_columns(rows: &[Vec<String>], column_count: usize) -> Vec<usize> {
    (0..column_count)
        .filter(|index| {
            !rows.is_empty()
                && rows.iter().all(|row| {
                    row.get(*index)
                        .is_some_and(|cell| parse_finite_f64(cell).is_some())
                })
        })
        .collect()
}

fn truncate_label(label: &str) -> String {
    truncate_chars(label, MAX_CHART_LABEL_CHARS)
}

/// Bar-chart a CSV file's first numeric column as `vega` or `svg` text.
///
/// Labels come from the first non-numeric column, falling back to row numbers.
/// Points are capped before rendering so the output is well-formed within the
/// byte budget; truncation after rendering would cut JSON/XML mid-token.
fn chart_csv(content: &str, output_format: &str) -> Result<String, String> {
    let mut lines = content.lines().filter(|line| !line.trim().is_empty());
    let Some(header) = lines.next() else {
        return Err("data_analyze error: file is empty".to_owned());
    };
    let columns = split_csv_line(header);
    let rows: Vec<Vec<String>> = lines.map(split_csv_line).collect();
    let numeric = numeric_columns(&rows, columns.len());
    let Some(value_index) = numeric.first().copied() else {
        return Err("data_analyze error: no numeric column to chart".to_owned());
    };
    let value_name = columns
        .get(value_index)
        .cloned()
        .unwrap_or_else(|| "value".to_owned());
    let label_index = (0..columns.len()).find(|index| !numeric.contains(index));
    let points: Vec<(String, f64)> = rows
        .iter()
        .enumerate()
        .filter_map(|(row_number, row)| {
            let value = row
                .get(value_index)
                .and_then(|cell| parse_finite_f64(cell))?;
            let label = label_index
                .and_then(|index| row.get(index))
                .filter(|label| !label.is_empty())
                .map(|label| truncate_label(label))
                .unwrap_or_else(|| format!("row {}", row_number + 1));
            Some((label, value))
        })
        .collect();
    if points.is_empty() {
        return Err("data_analyze error: no numeric rows to chart".to_owned());
    }
    Ok(render_chart(
        output_format,
        &format!("{value_name} by row"),
        &points,
    ))
}

/// Bar-chart a JSON file's first numeric series as `vega` or `svg` text.
///
/// Supports arrays of numbers and arrays of objects sharing a numeric field;
/// anything else has no chartable series.
fn chart_json(content: &str, output_format: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(content)
        .map_err(|error| format!("data_analyze error: invalid JSON: {error}"))?;
    let items = match &value {
        serde_json::Value::Array(items) if !items.is_empty() => items,
        _ => return Err("data_analyze error: no numeric data to chart".to_owned()),
    };
    if items.iter().all(|item| item.is_number()) {
        let points: Vec<(String, f64)> = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                // WHY finite only: JSON `1e999` decodes to inf, which would render
                // as `null` (vega) or `width="NaN"` (svg).
                item.as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| (format!("item {}", index + 1), value))
            })
            .collect();
        if points.is_empty() {
            return Err("data_analyze error: no numeric data to chart".to_owned());
        }
        return Ok(render_chart(output_format, "values by index", &points));
    }
    let objects: Vec<&serde_json::Map<String, serde_json::Value>> =
        items.iter().filter_map(|item| item.as_object()).collect();
    if objects.len() != items.len() {
        return Err("data_analyze error: no numeric data to chart".to_owned());
    }
    let Some(value_key) = find_numeric_key(&objects) else {
        return Err("data_analyze error: no numeric data to chart".to_owned());
    };
    let label_key = find_label_key(&objects, &value_key);
    let points: Vec<(String, f64)> = objects
        .iter()
        .enumerate()
        .filter_map(|(index, object)| {
            let value = object
                .get(&value_key)?
                .as_f64()
                .filter(|value| value.is_finite())?;
            let label = label_key
                .as_ref()
                .and_then(|key| object.get(key)?.as_str())
                .map(truncate_label)
                .unwrap_or_else(|| format!("item {}", index + 1));
            Some((label, value))
        })
        .collect();
    if points.is_empty() {
        return Err("data_analyze error: no numeric data to chart".to_owned());
    }
    Ok(render_chart(
        output_format,
        &format!("{value_key} by item"),
        &points,
    ))
}

/// First key whose value is finite-numeric in every object, if any.
fn find_numeric_key(objects: &[&serde_json::Map<String, serde_json::Value>]) -> Option<String> {
    objects
        .first()
        .map(|first| first.keys())
        .into_iter()
        .flatten()
        .find(|key| {
            objects.iter().all(|object| {
                object
                    .get(*key)
                    .and_then(|v| v.as_f64())
                    .is_some_and(|n| n.is_finite())
            })
        })
        .cloned()
}

/// Preferred label key: `name`, then `label`, then the first all-string key
/// that is not the value key.
fn find_label_key(
    objects: &[&serde_json::Map<String, serde_json::Value>],
    value_key: &str,
) -> Option<String> {
    ["name", "label"]
        .iter()
        .map(|key| (*key).to_owned())
        .chain(
            objects
                .first()
                .map(|first| first.keys().cloned())
                .into_iter()
                .flatten(),
        )
        .find(|key| {
            key != value_key
                && objects
                    .iter()
                    .all(|object| object.get(key).is_some_and(|v| v.is_string()))
        })
}

/// Render chart `points` as `vega` or `svg`, shrinking the bucket count until
/// the well-formed output fits the tool byte budget.
fn render_chart(output_format: &str, title: &str, points: &[(String, f64)]) -> String {
    // WHY truncate first: bucket-halving alone cannot bound a pathological
    // 8 KiB column name; an 80-char title plus 8 minimal buckets stays well
    // under `MAX_DATA_ANALYZE_OUTPUT_BYTES`.
    let title = truncate_chars(title, MAX_CHART_TITLE_CHARS);
    let mut buckets = points.len().clamp(1, MAX_CHART_BUCKETS);
    loop {
        let shown = &points[..buckets.min(points.len())];
        let shown_title = if points.len() > buckets {
            format!("{title} (showing first {buckets} of {})", points.len())
        } else {
            title.clone()
        };
        let rendered = match output_format {
            "svg" => render_svg_bar(&shown_title, shown),
            _ => render_vega_bar(&shown_title, shown),
        };
        if rendered.len() <= MAX_DATA_ANALYZE_OUTPUT_BYTES || buckets <= 8 {
            return rendered;
        }
        buckets /= 2;
    }
}

fn render_vega_bar(title: &str, points: &[(String, f64)]) -> String {
    let values: Vec<Value> = points
        .iter()
        .map(|(label, value)| json!({ "label": label, "value": value }))
        .collect();
    serde_json::to_string(&json!({
        "$schema": "https://vega.github.io/schema/vega-lite/v5.json",
        "title": title,
        "data": { "values": values },
        "mark": "bar",
        "encoding": {
            "x": { "field": "label", "type": "nominal", "axis": { "labelAngle": -45 } },
            "y": { "field": "value", "type": "quantitative" }
        }
    }))
    .unwrap_or_else(|_| "{\"data_analyze error\": \"failed to render chart\"}".to_owned())
}

fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn render_svg_bar(title: &str, points: &[(String, f64)]) -> String {
    const WIDTH: f64 = 600.0;
    const ROW_HEIGHT: f64 = 22.0;
    const TOP: f64 = 34.0;
    // WHY magnitude bars: one-directional bars cannot show sign, so a series
    // containing negatives says so in its title instead of misplotting them.
    let magnitudes = points.iter().any(|(_, value)| *value < 0.0);
    let max = points
        .iter()
        .map(|(_, value)| value.abs())
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let height = TOP + points.len() as f64 * ROW_HEIGHT + 8.0;
    let full_title = if magnitudes {
        format!("{title} (bar lengths are magnitudes)")
    } else {
        title.to_owned()
    };
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{WIDTH}\" height=\"{height}\" role=\"img\"><title>{}</title>",
        xml_escape(&full_title)
    );
    for (index, (label, value)) in points.iter().enumerate() {
        let bar_width = (value.abs() / max) * (WIDTH - 220.0);
        let y = TOP + index as f64 * ROW_HEIGHT;
        let short: String = label.chars().take(24).collect();
        svg.push_str(&format!(
            "<text x=\"8\" y=\"{}\" font-size=\"12\">{}</text><rect x=\"200\" y=\"{}\" width=\"{:.1}\" height=\"14\"/>",
            y + 12.0,
            xml_escape(&short),
            y,
            bar_width
        ));
    }
    svg.push_str("</svg>");
    svg
}

/// Where `text` is cut to hold at most `max_bytes`; `None` when it fits.
fn cut_point(text: &str, max_bytes: usize) -> Option<usize> {
    if text.len() <= max_bytes {
        return None;
    }
    text.char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= max_bytes)
        .last()
}

fn truncate_bytes(text: String, max_bytes: usize) -> String {
    let Some(split_at) = cut_point(&text, max_bytes) else {
        return text;
    };
    format!(
        "{}...\n[truncated {} bytes]",
        &text[..split_at],
        text.len() - split_at
    )
}

fn path_arg(args: &Value) -> Option<PathBuf> {
    args.get("path")
        .and_then(|value| value.as_str())
        .map(PathBuf::from)
}

/// The most of a file one `read_file` result holds.
const MAX_READ_RESULT_BYTES: usize = 80_000;

/// Bound a whole file read to what fits in one tool result.
fn truncate_text(text: String) -> String {
    truncate_bytes(text, MAX_READ_RESULT_BYTES)
}

/// The line to read on from after `read_file` answered with `window` over
/// `content`: where the result stopped, at the window's end or, before it,
/// at [`MAX_READ_RESULT_BYTES`]. `None` when the result showed the last
/// line, or stopped within its first, which reading on would show again.
fn read_on_from(window: &LineWindow, content: &str) -> Option<usize> {
    let rendered = window.render(content);
    let window_end = koteli_shared::text_window::next_offset(&rendered);
    let Some(cut) = cut_point(&rendered, MAX_READ_RESULT_BYTES) else {
        return window_end;
    };
    // Every line break before the cut ends a line shown whole; one in the
    // footer counts too much, which the window's own end corrects.
    let cut_at = window.offset() + rendered[..cut].matches('\n').count();
    let next = window_end.map_or(cut_at, |end| cut_at.min(end));
    (next > window.offset() && next <= content.lines().count()).then_some(next)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use koteli_core::repository::Repository;
    use koteli_core::tool::{Tool, ToolResult};

    use crate::test_support::TestRepository;

    use super::{
        DecisionAction, DecisionPoint, DecisionRecorder, RepositoryDataAnalyze, RepositoryEditFile,
        RepositoryGrepCode, RepositoryReadFile, RepositorySearchFiles, RepositoryWriteFile,
        SeenFiles, code_repository_tools, code_repository_tools_recorded, conversation_file_tools,
    };

    /// I-103 S10: a repeat of a `read_file` call whose result was cut is
    /// refused with the offset its result stopped at.
    #[tokio::test]
    async fn a_cut_read_says_where_to_read_on_when_repeated() {
        let repo = Arc::new(TestRepository::new());
        let long: String = (1..=300).map(|n| format!("line {n}\n")).collect();
        repo.write_file(Path::new("long.rs"), long.as_bytes())
            .await
            .unwrap();
        repo.write_file(Path::new("short.rs"), b"one\ntwo\n")
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let hint = tool
            .repeat_hint(&serde_json::json!({"path": "long.rs"}))
            .await;
        assert_eq!(
            hint.as_deref(),
            Some("Its result stopped before line 201: to read on, call read_file with offset 201.")
        );
        let hint = tool
            .repeat_hint(&serde_json::json!({"path": "long.rs", "offset": 201}))
            .await;
        assert_eq!(hint, None, "the last page has nothing more to read");
        let hint = tool
            .repeat_hint(&serde_json::json!({"path": "short.rs"}))
            .await;
        assert_eq!(hint, None);
        let hint = tool
            .repeat_hint(&serde_json::json!({"path": "../outside.rs"}))
            .await;
        assert_eq!(hint, None);
    }

    /// I-103 S13: the hint names the line the result itself stopped at, which
    /// is before the asked window's end when the size of one result cut it. A
    /// read that showed the last line, one cut within its first, and one
    /// refused for the file's size name none: reading on shows nothing new.
    #[tokio::test]
    async fn a_read_cut_by_its_size_says_where_it_stopped() {
        let repo = Arc::new(TestRepository::new());
        // 400 bytes a line with its break, so one result shows 200 whole.
        let wide = |lines: usize| -> String {
            (1..=lines)
                .map(|n| format!("{n:04} {}\n", "x".repeat(394)))
                .collect()
        };
        for (path, content) in [
            ("wide.rs", wide(900)),
            // 50 bytes less in the first line.
            ("footer.rs", wide(900).replacen(&"x".repeat(50), "", 1)),
            ("end.rs", wide(200)),
            ("one-line.rs", format!("{}\nlast\n", "x".repeat(90_000))),
            ("huge.rs", wide(2_700)),
        ] {
            repo.write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        let tool = RepositoryReadFile::new(repo);

        let mut wrong = Vec::new();
        for (path, offset, limit, next) in [
            ("wide.rs", 1, 900, Some(201)),
            ("wide.rs", 301, 500, Some(501)),
            // WHY these: the cut falls just past the window, in the footer.
            ("wide.rs", 1, 200, Some(201)),
            ("footer.rs", 1, 200, Some(201)),
            ("end.rs", 1, 200, None),
            ("wide.rs", 701, 200, None),
            ("one-line.rs", 1, 2, None),
            ("huge.rs", 1, 200, None),
        ] {
            let args = serde_json::json!({"path": path, "offset": offset, "limit": limit});
            let hint = tool.repeat_hint(&args).await;
            let expected = next.map(|line| {
                format!(
                    "Its result stopped before line {line}: to read on, call read_file with offset {line}."
                )
            });
            if hint != expected {
                wrong.push(format!("{path} from {offset}, {limit} lines: {hint:?}"));
            }
            let (ToolResult::Text(shown), Some(line)) = (tool.call(args).await, next) else {
                continue;
            };
            assert!(shown.contains(&format!("\n{:04} x", line - 1)), "{path}");
            assert!(!shown.contains(&format!("\n{:04} x", line + 1)), "{path}");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn read_only_worker_toolset_omits_write_tool() {
        let tools = code_repository_tools(Arc::new(TestRepository::new()), true, Vec::new());
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(!names.iter().any(|name| name == "write_file"));
        assert!(!names.iter().any(|name| name == "edit_file"));
    }

    #[test]
    fn read_only_worker_toolset_includes_data_analyze() {
        let tools = code_repository_tools(Arc::new(TestRepository::new()), true, Vec::new());
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(names.iter().any(|name| name == "data_analyze"));
    }

    #[test]
    fn no_read_worker_toolset_omits_read_and_search_tools() {
        let tools = code_repository_tools(
            Arc::new(TestRepository::new()),
            false,
            vec![Path::new("src/lib.rs").to_path_buf()],
        );
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert_eq!(names, vec!["edit_file", "write_file"]);
    }

    #[tokio::test]
    async fn repository_read_tool_rejects_oversized_content() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("large.txt"), &vec![b'x'; 1024 * 1024 + 1])
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "large.txt" })).await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("tool limit")));
    }

    #[tokio::test]
    async fn data_analyze_summarizes_csv_with_stats() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("data.csv"), b"name,age\nana,30\nbob,40\n")
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool.call(serde_json::json!({ "path": "data.csv" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text summary");
        };
        assert!(message.contains("2 rows x 2 columns"), "{message}");
        assert!(message.contains("age"), "{message}");
        assert!(message.contains("min=30"), "{message}");
    }

    #[tokio::test]
    async fn data_analyze_rejects_missing_path_and_invalid_json() {
        let repo = Arc::new(TestRepository::new());
        let tool = RepositoryDataAnalyze::new(repo.clone());
        let missing = tool.call(serde_json::json!({})).await;
        assert!(matches!(missing, ToolResult::Error(message) if message.contains("'path'")));

        repo.write_file(Path::new("bad.json"), b"{ invalid")
            .await
            .unwrap();
        let invalid = tool.call(serde_json::json!({ "path": "bad.json" })).await;
        assert!(
            matches!(invalid, ToolResult::Error(ref message) if message.contains("invalid JSON")),
            "got: {invalid:?}"
        );
        // WHY same channel for charts: summary and vega/svg must agree so
        // callers branch on Text vs Error exactly once.
        let invalid_chart = tool
            .call(serde_json::json!({ "path": "bad.json", "format": "vega" }))
            .await;
        assert!(
            matches!(invalid_chart, ToolResult::Error(ref message) if message.contains("invalid JSON")),
            "got: {invalid_chart:?}"
        );
    }

    #[tokio::test]
    async fn data_analyze_charts_csv_to_vega_spec() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(
            Path::new("sales.csv"),
            b"region,revenue\nnorth,30\nsouth,40\n",
        )
        .await
        .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "sales.csv", "format": "vega" }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected vega chart text");
        };
        // WHY well-formed: chart output is never byte-truncated, so it must
        // parse as JSON to prove the cap-before-render contract holds.
        let spec: serde_json::Value = serde_json::from_str(&message).unwrap();
        assert_eq!(
            spec.get("$schema").and_then(|schema| schema.as_str()),
            Some("https://vega.github.io/schema/vega-lite/v5.json"),
            "{message}"
        );
        assert_eq!(
            spec.pointer("/data/values")
                .and_then(|values| values.as_array())
                .map(Vec::len),
            Some(2),
            "{message}"
        );
    }

    #[tokio::test]
    async fn data_analyze_charts_csv_to_svg() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(
            Path::new("sales.csv"),
            b"region,revenue\nnorth,30\nsouth,40\n",
        )
        .await
        .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "sales.csv", "format": "svg" }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected svg chart text");
        };
        assert!(message.starts_with("<svg"), "{message}");
        assert!(message.ends_with("</svg>"), "{message}");
        assert!(message.contains("<rect"), "{message}");
        assert!(message.len() <= 8 * 1024, "chart exceeds byte budget");
    }

    #[tokio::test]
    async fn data_analyze_chart_caps_buckets_before_rendering() {
        let repo = Arc::new(TestRepository::new());
        let mut content = String::from("id,value\n");
        for index in 0..200 {
            content.push_str(&format!("r{index},{index}\n"));
        }
        repo.write_file(Path::new("big.csv"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "big.csv", "format": "vega" }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected vega chart text");
        };
        let spec: serde_json::Value = serde_json::from_str(&message).unwrap();
        let values = spec
            .pointer("/data/values")
            .and_then(|values| values.as_array())
            .unwrap();
        assert!(
            values.len() <= 50,
            "expected bucket cap, got {}",
            values.len()
        );
        assert!(message.contains("200"), "{message}");
        assert!(message.len() <= 8 * 1024, "chart exceeds byte budget");
    }

    #[tokio::test]
    async fn data_analyze_chart_rejects_non_numeric_and_bad_format() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("notes.csv"), b"title,body\nhello,world\n")
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let no_numeric = tool
            .call(serde_json::json!({ "path": "notes.csv", "format": "svg" }))
            .await;
        assert!(
            matches!(no_numeric, ToolResult::Error(ref message) if message.contains("no numeric")),
            "got: {no_numeric:?}"
        );

        let bad_format = tool
            .call(serde_json::json!({ "path": "notes.csv", "format": "png" }))
            .await;
        assert!(
            matches!(bad_format, ToolResult::Error(ref message) if message.contains("unknown format")),
            "got: {bad_format:?}"
        );
    }

    #[tokio::test]
    async fn data_analyze_csv_handles_quoted_fields_with_commas() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(
            Path::new("quoted.csv"),
            b"city,population\n\"Springfield, IL\",30000\nReno,25000\n",
        )
        .await
        .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool.call(serde_json::json!({ "path": "quoted.csv" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text summary");
        };
        assert!(message.contains("2 rows x 2 columns"), "{message}");

        let chart = tool
            .call(serde_json::json!({ "path": "quoted.csv", "format": "vega" }))
            .await;
        let ToolResult::Text(spec) = chart else {
            panic!("expected vega chart text, got: {chart:?}");
        };
        assert!(spec.contains("Springfield, IL"), "{spec}");
    }

    #[tokio::test]
    async fn data_analyze_chart_falls_back_to_row_labels_without_text_columns() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("pairs.csv"), b"a,b\n1,2\n3,4\n")
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "pairs.csv", "format": "vega" }))
            .await;

        let ToolResult::Text(spec) = result else {
            panic!("expected vega chart text, got: {result:?}");
        };
        let parsed: serde_json::Value = serde_json::from_str(&spec).unwrap();
        let values = parsed
            .pointer("/data/values")
            .and_then(|values| values.as_array())
            .unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(
            values[0].get("label").and_then(|label| label.as_str()),
            Some("row 1"),
            "{spec}"
        );
    }

    #[tokio::test]
    async fn data_analyze_svg_marks_negative_series_as_magnitudes() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("pnl.csv"), b"desk,pnl\nfx,-30\nrates,40\n")
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "pnl.csv", "format": "svg" }))
            .await;

        let ToolResult::Text(svg) = result else {
            panic!("expected svg chart text, got: {result:?}");
        };
        assert!(svg.ends_with("</svg>"), "{svg}");
        assert!(svg.contains("magnitudes"), "{svg}");
    }

    #[tokio::test]
    async fn data_analyze_chart_rejects_non_finite_floats() {
        let repo = Arc::new(TestRepository::new());
        // WHY failure first: inf/NaN/overflow must not chart as null/NaN widths.
        for (name, content) in [
            ("inf.csv", "desk,pnl\nfx,inf\nrates,40\n"),
            ("nan.csv", "desk,pnl\nfx,NaN\nrates,40\n"),
            ("overflow.csv", "desk,pnl\nfx,1e999\nrates,40\n"),
        ] {
            repo.write_file(Path::new(name), content.as_bytes())
                .await
                .unwrap();
        }
        let tool = RepositoryDataAnalyze::new(repo.clone());
        for name in ["inf.csv", "nan.csv", "overflow.csv"] {
            for format in ["vega", "svg"] {
                let result = tool
                    .call(serde_json::json!({ "path": name, "format": format }))
                    .await;
                assert!(
                    matches!(result, ToolResult::Error(ref m) if m.contains("no numeric")),
                    "expected no-numeric error for {name}/{format}, got: {result:?}"
                );
            }
        }
        // WHY success counterpart: finite values in the same shape still chart,
        // and the vega spec must not contain null values from non-finite floats.
        repo.write_file(Path::new("ok.csv"), b"desk,pnl\nfx,30\nrates,40\n")
            .await
            .unwrap();
        let vega = tool
            .call(serde_json::json!({ "path": "ok.csv", "format": "vega" }))
            .await;
        let ToolResult::Text(spec) = vega else {
            panic!("expected vega chart text, got: {vega:?}");
        };
        assert!(!spec.contains("null"), "{spec}");
        let svg = tool
            .call(serde_json::json!({ "path": "ok.csv", "format": "svg" }))
            .await;
        let ToolResult::Text(svg) = svg else {
            panic!("expected svg chart text, got: {svg:?}");
        };
        assert!(!svg.contains("NaN"), "{svg}");
        assert!(svg.ends_with("</svg>"), "{svg}");
    }

    #[tokio::test]
    async fn data_analyze_chart_bounds_long_title_within_budget() {
        let repo = Arc::new(TestRepository::new());
        // WHY pathological header: 8 KiB column name stays under the 1 MiB file
        // limit but would defeat bucket-halving without title truncation.
        let long_name = "v".repeat(8 * 1024);
        let mut content = format!("{long_name},label\n");
        for index in 0..8 {
            content.push_str(&format!("{index},r{index}\n"));
        }
        repo.write_file(Path::new("wide.csv"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);
        // WHY failure shape would be over-budget output; success is bounded + valid.
        for format in ["vega", "svg"] {
            let result = tool
                .call(serde_json::json!({ "path": "wide.csv", "format": format }))
                .await;
            let ToolResult::Text(rendered) = result else {
                panic!("expected {format} chart text, got: {result:?}");
            };
            assert!(rendered.len() <= 8 * 1024, "chart exceeds byte budget");
            assert!(rendered.contains("..."), "{rendered}");
        }
        let vega = tool
            .call(serde_json::json!({ "path": "wide.csv", "format": "vega" }))
            .await;
        let ToolResult::Text(spec) = vega else {
            panic!("expected vega chart text");
        };
        serde_json::from_str::<serde_json::Value>(&spec).unwrap();
    }

    #[tokio::test]
    async fn data_analyze_max_rows_applies_to_summary_only() {
        let repo = Arc::new(TestRepository::new());
        let mut content = String::from("id,value\n");
        for index in 0..10 {
            content.push_str(&format!("r{index},{index}\n"));
        }
        repo.write_file(Path::new("ten.csv"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);
        // WHY success for summary: max_rows=1 shows one row plus overflow note.
        let summary = tool
            .call(serde_json::json!({ "path": "ten.csv", "max_rows": 1 }))
            .await;
        let ToolResult::Text(text) = summary else {
            panic!("expected text summary, got: {summary:?}");
        };
        assert!(text.contains("row 1:"), "{text}");
        assert!(!text.contains("row 2:"), "{text}");
        // WHY documented chart behavior: max_rows is ignored, full buckets render.
        let chart = tool
            .call(serde_json::json!({ "path": "ten.csv", "format": "vega", "max_rows": 1 }))
            .await;
        let ToolResult::Text(spec) = chart else {
            panic!("expected vega chart text, got: {chart:?}");
        };
        let parsed: serde_json::Value = serde_json::from_str(&spec).unwrap();
        let values = parsed
            .pointer("/data/values")
            .and_then(|v| v.as_array())
            .unwrap();
        assert_eq!(values.len(), 10, "{spec}");
    }

    #[tokio::test]
    async fn repository_read_tool_returns_whole_small_file_without_paging_footer() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("a.txt"), b"alpha\nbeta\ngamma")
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "a.txt" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert_eq!(message, "alpha\nbeta\ngamma");
    }

    #[tokio::test]
    async fn repository_read_tool_pages_with_offset_and_limit() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("b.txt"), b"line1\nline2\nline3\nline4\nline5")
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "b.txt", "offset": 3, "limit": 2 }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert!(message.starts_with("line3\nline4"), "got: {message}");
        assert!(!message.contains("line1"), "got: {message}");
        assert!(!message.contains("line5"), "got: {message}");
        assert!(message.contains("lines 3–4 of 5 total"), "got: {message}");
        assert!(message.contains("offset=5"), "got: {message}");
    }

    #[tokio::test]
    async fn repository_read_tool_truncates_beyond_default_limit() {
        let repo = Arc::new(TestRepository::new());
        let content = (1..=250)
            .map(|index| format!("line{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        repo.write_file(Path::new("long.txt"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "long.txt" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert!(
            message.contains("lines 1–200 of 250 total"),
            "got: {message}"
        );
        assert!(message.contains("offset=201"), "got: {message}");
    }

    #[tokio::test]
    async fn a_write_of_the_written_stub_is_refused_and_real_text_is_written() {
        let repo = Arc::new(TestRepository::new());
        let tools = code_repository_tools_recorded(
            repo.clone(),
            true,
            vec![Path::new("src/lib.rs").to_path_buf()],
            None,
        );
        let write = tools
            .iter()
            .find(|tool| tool.def().name == "write_file")
            .unwrap();

        // I-083 F36: live, a worker copied the stub that stands for its
        // earlier writes' content into new writes, as the whole file.
        for stub in [
            "[written: 40 lines to src/main.rs; read_file shows its current text]",
            "[written: ...]\n",
        ] {
            let result = write
                .call(serde_json::json!({ "path": "src/lib.rs", "content": stub }))
                .await;
            let ToolResult::Error(message) = &result else {
                panic!("a stub was written: {stub}");
            };
            assert!(message.contains("whole text"), "{message}");
            assert!(repo.read_file(Path::new("src/lib.rs")).await.is_err());
        }
        let result = write
            .call(
                serde_json::json!({ "path": "src/lib.rs", "content": "[written: a]\nfn f() {}\n" }),
            )
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    }

    #[tokio::test]
    async fn an_out_of_scope_write_or_edit_is_recorded_and_still_refused() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let task = koteli_shared::id::TaskId::new();
        let recorder = DecisionRecorder::new(bus.clone()).for_task(task);
        let tools = code_repository_tools_recorded(
            Arc::new(TestRepository::new()),
            true,
            vec![Path::new("src/a.rs").to_path_buf()],
            Some(recorder),
        );
        let tool = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.def().name == name)
                .unwrap()
                .clone()
        };

        let written = tool("write_file")
            .call(serde_json::json!({ "path": "src/b.rs", "content": "x" }))
            .await;
        let edited = tool("edit_file")
            .call(serde_json::json!({ "path": "src/c.rs", "old_text": "a", "new_text": "b" }))
            .await;
        tool("write_file")
            .call(serde_json::json!({ "path": "src/a.rs", "content": "ok" }))
            .await;

        // I-083 R4: a worker told only "not in scope" guessed paths until its
        // budget ran out; the refusal names what it may write.
        let ToolResult::Error(message) = &written else {
            panic!("refused");
        };
        assert!(
            message.ends_with("; this task may write: src/a.rs"),
            "{message}"
        );
        assert!(
            matches!(written, ToolResult::Error(message) if message.contains("writable scope"))
        );
        assert!(matches!(edited, ToolResult::Error(message) if message.contains("writable scope")));
        let subjects: Vec<_> = bus
            .events_for_task(task)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => {
                    assert_eq!(decision.point, DecisionPoint::Capability);
                    assert_eq!(decision.action, DecisionAction::Write);
                    Some(decision.subject)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            subjects,
            ["src/b.rs", "src/c.rs"],
            "the allowed write records nothing"
        );
    }

    /// A path the agent gives that is not a project path is refused with the
    /// repository's error and recorded as `project_path`, before the write
    /// scope is checked; a valid path that does not exist records nothing.
    #[tokio::test]
    async fn an_invalid_agent_path_is_recorded_as_a_project_path_refusal() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let task = koteli_shared::id::TaskId::new();
        let recorder = DecisionRecorder::new(bus.clone()).for_task(task);
        let tools = code_repository_tools_recorded(
            Arc::new(TestRepository::new()),
            true,
            vec![Path::new("src/a.rs").to_path_buf()],
            Some(recorder),
        );
        let tool = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.def().name == name)
                .unwrap()
                .clone()
        };
        let cases = [
            (
                "read_file",
                serde_json::json!({ "path": "../outside.rs" }),
                DecisionAction::Read,
            ),
            (
                "read_file",
                serde_json::json!({ "path": "/etc/passwd" }),
                DecisionAction::Read,
            ),
            (
                "data_analyze",
                serde_json::json!({ "path": "../data.csv" }),
                DecisionAction::Read,
            ),
            (
                "write_file",
                serde_json::json!({ "path": "../src/a.rs", "content": "x" }),
                DecisionAction::Write,
            ),
            (
                "edit_file",
                serde_json::json!({ "path": "/tmp/a.rs", "old_text": "a", "new_text": "b" }),
                DecisionAction::Write,
            ),
        ];

        for (name, args, _) in &cases {
            let result = tool(name).call(args.clone()).await;
            let ToolResult::Error(message) = result else {
                panic!("{name} must refuse {args}: {result:?}");
            };
            assert!(
                message.starts_with(&format!("{name} error: Invalid repository path")),
                "{message}"
            );
        }
        tool("read_file")
            .call(serde_json::json!({ "path": "src/missing.rs" }))
            .await;

        let decisions: Vec<_> = bus
            .events_for_task(task)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect();
        let seen: Vec<_> = decisions
            .iter()
            .map(|decision| (decision.subject.as_str(), decision.action))
            .collect();
        let expected: Vec<_> = cases
            .iter()
            .map(|(_, args, action)| (args["path"].as_str().unwrap(), *action))
            .collect();
        assert_eq!(
            seen, expected,
            "one record per refused path, none for a missing file"
        );
        for decision in &decisions {
            assert_eq!(decision.point, DecisionPoint::ProjectPath);
            assert_eq!(decision.outcome, super::DecisionOutcome::Denied);
            assert_eq!(decision.by, super::DecidedBy::Policy);
            assert!(!decision.reason.is_empty());
        }
    }

    /// A path the repository's path policy refuses while resolving it (a
    /// link component) is recorded as `project_path` by every file tool,
    /// with the path as given and the policy's reason; a missing file and
    /// an allowed write record nothing.
    #[tokio::test]
    async fn a_path_the_repository_policy_refuses_is_recorded_as_a_project_path_refusal() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let task = koteli_shared::id::TaskId::new();
        let recorder = DecisionRecorder::new(bus.clone()).for_task(task);
        let tools = code_repository_tools_recorded(
            Arc::new(TestRepository::with_refused_prefix("docs/link")),
            true,
            vec![Path::new(".").to_path_buf()],
            Some(recorder),
        );
        let tool = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.def().name == name)
                .unwrap()
                .clone()
        };
        let cases = [
            (
                "read_file",
                serde_json::json!({ "path": "docs/link/secret" }),
                DecisionAction::Read,
            ),
            (
                "data_analyze",
                serde_json::json!({ "path": "docs/link/data.csv" }),
                DecisionAction::Read,
            ),
            (
                "write_file",
                serde_json::json!({ "path": "docs/link/new.txt", "content": "x" }),
                DecisionAction::Write,
            ),
            (
                "edit_file",
                serde_json::json!({ "path": "docs/link/a.rs", "old_text": "a", "new_text": "b" }),
                DecisionAction::Write,
            ),
        ];
        for (name, args, _) in &cases {
            let result = tool(name).call(args.clone()).await;
            let ToolResult::Error(message) = result else {
                panic!("{name} must refuse {args}: {result:?}");
            };
            assert!(message.contains("symbolic links"), "{message}");
        }
        tool("read_file")
            .call(serde_json::json!({ "path": "docs/missing.rs" }))
            .await;
        tool("write_file")
            .call(serde_json::json!({ "path": "docs/allowed.txt", "content": "x" }))
            .await;

        let decisions: Vec<_> = bus
            .events_for_task(task)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect();
        let seen: Vec<_> = decisions
            .iter()
            .map(|decision| (decision.subject.as_str(), decision.action))
            .collect();
        let expected: Vec<_> = cases
            .iter()
            .map(|(_, args, action)| (args["path"].as_str().unwrap(), *action))
            .collect();
        assert_eq!(
            seen, expected,
            "one record per refused path, none otherwise"
        );
        for decision in &decisions {
            assert_eq!(decision.point, DecisionPoint::ProjectPath);
            assert_eq!(decision.outcome, super::DecisionOutcome::Denied);
            assert_eq!(decision.by, super::DecidedBy::Policy);
            assert!(
                decision.reason.contains("symbolic links"),
                "{}",
                decision.reason
            );
        }
    }

    /// Without a recorder an invalid path is refused the same way.
    #[tokio::test]
    async fn an_invalid_agent_path_is_refused_without_a_recorder() {
        let tool = RepositoryReadFile::new(Arc::new(TestRepository::new()));

        let result = tool
            .call(serde_json::json!({ "path": "../outside.rs" }))
            .await;

        assert!(
            matches!(&result, ToolResult::Error(message) if message.contains("path traversal is not allowed")),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn repository_write_tool_rejects_oversized_content() {
        let repo = Arc::new(TestRepository::new());
        let tool = RepositoryWriteFile::new(repo, vec![Path::new("large.txt").to_path_buf()]);
        let content = "x".repeat(1024 * 1024 + 1);

        let result = tool
            .call(serde_json::json!({ "path": "large.txt", "content": content }))
            .await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("tool limit")));
    }

    /// T-502, live: no file a local model wrote ended with a newline, for its
    /// server leaves it out of the call.
    #[tokio::test]
    async fn a_written_file_ends_with_a_newline_unless_it_had_none() {
        // (what the file held, what is written, what it holds then)
        let cases: [(Option<&str>, &str, &str); 9] = [
            (None, "one\ntwo", "one\ntwo\n"),
            (None, "one\ntwo\n", "one\ntwo\n"),
            (None, "one\r\ntwo", "one\r\ntwo\r\n"),
            (None, "", ""),
            (Some(""), "one", "one\n"),
            (Some("old\n"), "one", "one\n"),
            (Some("old"), "one", "one"),
            (Some("old"), "one\n", "one\n"),
            (Some("a\r\nb"), "one\r\ntwo", "one\r\ntwo"),
        ];
        for (old, sent, held) in cases {
            let repo = Arc::new(TestRepository::new());
            let path = Path::new("a.txt");
            if let Some(old) = old {
                repo.write_file(path, old.as_bytes()).await.unwrap();
            }
            let tool = RepositoryWriteFile::new(repo.clone(), vec![path.to_path_buf()]);

            let result = tool
                .call(serde_json::json!({ "path": "a.txt", "content": sent }))
                .await;

            let holds = String::from_utf8(repo.read_file(path).await.unwrap()).unwrap();
            assert_eq!(holds, held, "{sent:?} over {old:?}");
            let ToolResult::Text(said) = result else {
                panic!("{result:?}");
            };
            assert_eq!(
                said.ends_with(" (final newline added)"),
                sent != held,
                "{said}"
            );
        }
    }

    /// The version noted is the file's own, or the conversation's next write
    /// would be refused as over someone else's change.
    #[tokio::test]
    async fn a_file_given_its_newline_can_be_written_again() {
        let repo = Arc::new(TestRepository::new());
        let tools = conversation(&repo);
        for content in ["one", "two"] {
            let args = serde_json::json!({ "path": "a.txt", "content": content });
            let result = call(&tools, "write_file", args).await;
            assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        }
        assert_eq!(repo.read_file(Path::new("a.txt")).await.unwrap(), b"two\n");
    }

    /// A conversation's file tools on `repo`, which may write any file.
    fn conversation(repo: &Arc<TestRepository>) -> Vec<Arc<dyn Tool>> {
        conversation_file_tools(
            repo.clone(),
            true,
            vec![Path::new(".").to_path_buf()],
            None,
            SeenFiles::default(),
        )
    }

    async fn call(tools: &[Arc<dyn Tool>], name: &str, args: serde_json::Value) -> ToolResult {
        tools
            .iter()
            .find(|tool| tool.def().name == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .call(args)
            .await
    }

    async fn reads(tools: &[Arc<dyn Tool>], path: &str) {
        let result = call(tools, "read_file", serde_json::json!({ "path": path })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{path}: {result:?}");
    }

    /// What `write_file` answers to replacing `path` with `content`: an
    /// error's text, or `None` once it is written.
    async fn refusal(tools: &[Arc<dyn Tool>], path: &str, content: &str) -> Option<String> {
        let args = serde_json::json!({ "path": path, "content": content });
        match call(tools, "write_file", args).await {
            ToolResult::Text(_) => None,
            ToolResult::Error(message) => Some(message),
        }
    }

    async fn content(repo: &TestRepository, path: &str) -> String {
        String::from_utf8(repo.read_file(Path::new(path)).await.unwrap()).unwrap()
    }

    /// Change `path` as another session, the user, or a command would.
    async fn another_writes(repo: &TestRepository, path: &str, content: &str) {
        repo.write_file(Path::new(path), content.as_bytes())
            .await
            .unwrap();
    }

    /// I-103 S12c: live, a turn replaced a file it had read earlier and lost
    /// what another session had changed in it since (P23).
    #[tokio::test]
    async fn a_file_changed_since_it_was_read_is_not_replaced_until_it_is_read_again() {
        let repo = repository_of(&[("a.rs", "one\n")]).await;
        let tools = conversation(&repo);
        reads(&tools, "a.rs").await;
        another_writes(&repo, "a.rs", "another's\n").await;

        assert_eq!(
            refusal(&tools, "a.rs", "mine\n").await.as_deref(),
            Some(
                "write_file error: a.rs changed since this conversation last read or wrote it, \
                 so nothing was written; read it again with read_file and redo the write on \
                 what it holds now"
            )
        );
        assert_eq!(content(&repo, "a.rs").await, "another's\n");
        // A search shows a line of it, not the file, so it is still unread.
        let found = call(
            &tools,
            "grep_code",
            serde_json::json!({ "pattern": "another" }),
        )
        .await;
        assert!(matches!(found, ToolResult::Text(text) if text.contains("a.rs:1:")));
        assert!(refusal(&tools, "./a.rs", "mine\n").await.is_some());

        reads(&tools, "a.rs").await;
        assert_eq!(refusal(&tools, "a.rs", "mine\n").await, None);
        assert_eq!(content(&repo, "a.rs").await, "mine\n");
    }

    /// What the conversation wrote or edited itself it has seen; an edit of a
    /// file that changed since, or that it never read, still applies, but
    /// does not count as having read the rest.
    #[tokio::test]
    async fn an_edit_counts_as_seen_only_on_the_version_the_conversation_knew() {
        let repo = repository_of(&[
            ("known.rs", "old\nrest\n"),
            ("moved.rs", "old\n"),
            ("unread.rs", "old\nrest\n"),
        ])
        .await;
        let tools = conversation(&repo);
        let edit = async |path: &str| {
            let args = serde_json::json!({ "path": path, "old_text": "old", "new_text": "new" });
            let result = call(&tools, "edit_file", args).await;
            assert!(matches!(result, ToolResult::Text(_)), "{path}: {result:?}");
        };

        assert_eq!(refusal(&tools, "own.rs", "one\n").await, None);
        assert_eq!(refusal(&tools, "own.rs", "two\n").await, None, "its own");
        another_writes(&repo, "own.rs", "another's\n").await;
        assert!(refusal(&tools, "own.rs", "three\n").await.is_some());

        reads(&tools, "known.rs").await;
        edit("known.rs").await;
        assert_eq!(refusal(&tools, "known.rs", "whole\n").await, None);

        reads(&tools, "moved.rs").await;
        another_writes(&repo, "moved.rs", "old\nanother's\n").await;
        edit("moved.rs").await;
        assert!(refusal(&tools, "moved.rs", "whole\n").await.is_some());
        assert_eq!(content(&repo, "moved.rs").await, "new\nanother's\n");

        edit("unread.rs").await;
        assert!(refusal(&tools, "unread.rs", "whole\n").await.is_some());
        assert_eq!(content(&repo, "unread.rs").await, "new\nrest\n");
    }

    /// A file past what `read_file` shows, grown so since or never read, can
    /// still be replaced: asked for the read the refusal wants, the
    /// conversation learns that it is too large to show, and the write after
    /// that is made knowingly.
    #[tokio::test]
    async fn a_file_too_large_to_read_is_replaced_once_that_is_known() {
        for known_before in [true, false] {
            let repo = repository_of(&[]).await;
            let tools = conversation(&repo);
            if known_before {
                assert_eq!(refusal(&tools, "out.csv", "sample\n").await, None);
            }
            let large = "x".repeat(super::MAX_REPOSITORY_TOOL_FILE_BYTES + 1);
            another_writes(&repo, "out.csv", &large).await;
            assert!(refusal(&tools, "out.csv", "sample\n").await.is_some());

            let args = serde_json::json!({ "path": "out.csv" });
            let read = call(&tools, "read_file", args).await;
            assert!(matches!(read, ToolResult::Error(message) if message.contains("tool limit")));
            assert_eq!(refusal(&tools, "out.csv", "sample\n").await, None);
            assert_eq!(content(&repo, "out.csv").await, "sample\n");
        }
    }

    /// I-103 S12e: a file the conversation has not read is not replaced
    /// until it is, though a search showed it a line of it. A repository that
    /// cannot tell a file's size answers the same.
    #[tokio::test]
    async fn a_file_never_read_is_not_replaced_until_it_is_read() {
        for repo in [TestRepository::new(), TestRepository::hiding_sizes()] {
            let repo = Arc::new(repo);
            another_writes(&repo, "a.rs", "another's\n").await;
            let tools = conversation(&repo);

            assert_eq!(
                refusal(&tools, "a.rs", "mine\n").await.as_deref(),
                Some(
                    "write_file error: a.rs exists and this conversation has not read it, so \
                     nothing was written; read it with read_file first, then write it"
                )
            );
            let args = serde_json::json!({ "pattern": "another" });
            let found = call(&tools, "grep_code", args).await;
            assert!(matches!(found, ToolResult::Text(text) if text.contains("a.rs:1:")));
            assert!(refusal(&tools, "./a.rs", "mine\n").await.is_some());
            assert_eq!(content(&repo, "a.rs").await, "another's\n");

            reads(&tools, "a.rs").await;
            assert_eq!(refusal(&tools, "a.rs", "mine\n").await, None);
            assert_eq!(content(&repo, "a.rs").await, "mine\n");
        }
    }

    /// A conversation is told to read first, so that it need not learn it
    /// from a refusal that costs it the whole write; a task's worker, which
    /// is refused nothing, is not.
    #[tokio::test]
    async fn only_a_conversations_write_file_says_to_read_first() {
        let repo = repository_of(&[]).await;
        let anywhere = vec![Path::new(".").to_path_buf()];
        let says_so = |tools: &[Arc<dyn Tool>]| {
            let write = tools.iter().find(|tool| tool.def().name == "write_file");
            let description = write.expect("write_file").def().description;
            description.contains("read it with read_file")
        };
        assert!(says_so(&conversation(&repo)));
        assert!(!says_so(&code_repository_tools(
            repo.clone(),
            true,
            anywhere
        )));
    }

    /// Nothing is refused where there is nothing to lose, no way to read, or,
    /// for a task's worker, a check of its own when the task commits.
    #[tokio::test]
    async fn a_new_an_empty_and_a_deleted_file_are_written_unread() {
        for repo in [TestRepository::new(), TestRepository::hiding_sizes()] {
            let repo = Arc::new(repo);
            another_writes(&repo, "empty.rs", "").await;
            another_writes(&repo, "gone.rs", "one\n").await;
            let tools = conversation(&repo);
            assert_eq!(refusal(&tools, "new.rs", "two\n").await, None);
            assert_eq!(refusal(&tools, "empty.rs", "two\n").await, None);
            reads(&tools, "gone.rs").await;
            repo.remove("gone.rs");
            assert_eq!(refusal(&tools, "gone.rs", "two\n").await, None);
        }
    }

    #[tokio::test]
    async fn a_writer_that_cannot_read_and_a_tasks_worker_are_refused_nothing() {
        let repo = repository_of(&[("blind.rs", "one\n"), ("never.rs", "one\n")]).await;

        let anywhere = vec![Path::new(".").to_path_buf()];
        let without_reads = conversation_file_tools(
            repo.clone(),
            false,
            anywhere.clone(),
            None,
            SeenFiles::default(),
        );
        assert_eq!(refusal(&without_reads, "blind.rs", "two\n").await, None);
        another_writes(&repo, "blind.rs", "another's\n").await;
        assert_eq!(refusal(&without_reads, "blind.rs", "three\n").await, None);

        let worker = code_repository_tools(repo.clone(), true, anywhere);
        assert_eq!(refusal(&worker, "never.rs", "two\n").await, None);
        reads(&worker, "never.rs").await;
        another_writes(&repo, "never.rs", "another's\n").await;
        assert_eq!(refusal(&worker, "never.rs", "three\n").await, None);
    }

    #[tokio::test]
    async fn repository_edit_tool_replaces_exact_text_and_enforces_scope() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"fn old() {}\n")
            .await
            .unwrap();
        let tool =
            RepositoryEditFile::new(repo.clone(), vec![Path::new("src/lib.rs").to_path_buf()]);

        let result = tool
            .call(serde_json::json!({
                "path": "src/lib.rs",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;
        let denied = tool
            .call(serde_json::json!({
                "path": "src/other.rs",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(message) if message.contains("1 replacement")));
        assert!(matches!(denied, ToolResult::Error(message) if message.contains("writable scope")));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"fn new() {}\n"
        );
    }

    /// I-103 S19: one call makes several replacements in a file, each looked
    /// for in the file as it was. When one does not fit, the call names it
    /// and makes none.
    #[tokio::test]
    async fn an_edit_call_makes_all_its_replacements_or_none() {
        let repo = Arc::new(TestRepository::new());
        let path = Path::new("src/lib.rs");
        let content = b"use a;\n\nfn old() {}\n\nfn kept() {}\n\nfn last() {}\n";
        repo.write_file(path, content).await.unwrap();
        let tool = RepositoryEditFile::new(repo.clone(), vec![path.to_path_buf()]);
        let call = async |edits: serde_json::Value| {
            let args = serde_json::json!({"path": "src/lib.rs", "edits": edits});
            tool.call(args).await
        };
        let edit = |old: &str, new: &str| serde_json::json!({"old_text": old, "new_text": new});

        for (edits, says) in [
            (
                vec![edit("old", "new"), edit("gone", "x")],
                "edit_file error: old_text of edit 2 of 2 was not found in src/lib.rs; no edit was made",
            ),
            (
                vec![edit("fn", "pub fn"), edit("old", "new")],
                "edit_file error: old_text of edit 1 of 2 occurs 3 times in src/lib.rs; give more of the lines around it; no edit was made",
            ),
            (
                vec![edit("old", "new"), edit("fn old() {}", "")],
                "edit_file error: edits 1 and 2 of 2 change some of the same text in src/lib.rs; make them one edit; no edit was made",
            ),
        ] {
            let refused = call(edits.into()).await;
            assert!(
                matches!(&refused, ToolResult::Error(message) if message == says),
                "{refused:?}"
            );
            assert_eq!(repo.read_file(path).await.unwrap(), content);
        }

        let edits = vec![
            edit("last", "end"),
            edit("use a;", "use a;\nuse b;"),
            edit("old", "new"),
        ];
        let made = call(edits.into()).await;
        assert!(
            matches!(&made, ToolResult::Text(message)
                if message == "edited src/lib.rs (3 replacements at lines 7, 1, 3)"),
            "{made:?}"
        );
        assert_eq!(
            String::from_utf8(repo.read_file(path).await.unwrap()).unwrap(),
            "use a;\nuse b;\n\nfn new() {}\n\nfn kept() {}\n\nfn end() {}\n"
        );
    }

    #[tokio::test]
    async fn repository_search_tool_bounds_rendered_results() {
        let repo = Arc::new(TestRepository::new());
        for index in 0..205 {
            repo.write_file(
                Path::new(&format!("src/generated_{index}.rs")),
                b"generated",
            )
            .await
            .unwrap();
        }
        let tool = RepositorySearchFiles::new(repo);

        let result = tool.call(serde_json::json!({ "pattern": "**/*.rs" })).await;

        assert!(
            matches!(result, ToolResult::Text(message) if message.contains("and 5 more matches"))
        );
    }

    #[tokio::test]
    async fn repository_grep_tool_bounds_matches_and_line_length() {
        let repo = Arc::new(TestRepository::new());
        let mut content = format!("needle {}\n", "x".repeat(600));
        for index in 1..55 {
            content.push_str(&format!("needle line {index}\n"));
        }
        repo.write_file(Path::new("src/grep.rs"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryGrepCode::new(repo);

        let result = tool
            .call(serde_json::json!({
                "pattern": "needle",
                "path_glob": "**/*.rs",
                "max_results": 50,
                "output": "lines"
            }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected bounded grep text result");
        };
        assert!(message.starts_with("50 matches, stopped at max_results"));
        assert_eq!(
            message
                .lines()
                .filter(|line| line.contains("grep.rs:"))
                .count(),
            50
        );
        assert!(!message.contains(&"x".repeat(501)));
    }

    /// The text of a `grep_code` call over `repo`, or a panic naming what it
    /// returned instead.
    /// `grep_code`'s text for `args`, in `lines` output unless `args`
    /// names one: the tests below were written for the lines.
    async fn grep_text(tool: &RepositoryGrepCode, mut args: serde_json::Value) -> String {
        if args.get("output").is_none() {
            args["output"] = serde_json::json!("lines");
        }
        grep_answer(tool, args).await
    }

    async fn grep_answer(tool: &RepositoryGrepCode, args: serde_json::Value) -> String {
        match tool.call(args).await {
            ToolResult::Text(message) => message,
            other => panic!("expected grep text, got {other:?}"),
        }
    }

    /// `count` files `src/f0000.rs`… each holding `content(index)`.
    async fn numbered_files(
        count: usize,
        content: impl Fn(usize) -> String,
    ) -> Arc<TestRepository> {
        let repo = Arc::new(TestRepository::new());
        for index in 0..count {
            repo.write_file(
                Path::new(&format!("src/f{index:04}.rs")),
                content(index).as_bytes(),
            )
            .await
            .unwrap();
        }
        repo
    }

    async fn three_files() -> Arc<TestRepository> {
        let repo = Arc::new(TestRepository::new());
        for (path, content) in [
            ("src/a.rs", "let needle = 1;\nlet x = needle;\n"),
            ("src/b.rs", "nothing here\n"),
            ("src/c.rs", "fn needle() {}\n"),
        ] {
            repo.write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        repo
    }

    /// I-103 S12b: a search that finds little answers with the lines, which
    /// the model otherwise searched for again (P11, rerun of 2026-12-23).
    #[tokio::test]
    async fn grep_shows_the_lines_when_few_match() {
        let tool = RepositoryGrepCode::new(three_files().await);
        assert_eq!(
            grep_answer(&tool, serde_json::json!({ "pattern": "needle" })).await,
            "3 matches; searched all 3 files:\nsrc/a.rs:1: let needle = 1;\nsrc/a.rs:2: let x = needle;\nsrc/c.rs:1: fn needle() {}"
        );
    }

    /// I-103 S3: a search that finds more answers with the files that match,
    /// each with its count: one-pattern searches with whole lines were most
    /// of P27's input (comparison of 2026-12-20). 20 matches are still few.
    #[tokio::test]
    async fn grep_lists_the_files_with_counts_when_more_match() {
        let twenty = RepositoryGrepCode::new(numbered_files(2, |_| "needle\n".repeat(10)).await);
        let answer = grep_answer(&twenty, serde_json::json!({ "pattern": "needle" })).await;
        assert!(
            answer.starts_with("20 matches; searched all 2 files:\nsrc/f0000.rs:1: needle\n")
                && answer.ends_with("\nsrc/f0001.rs:10: needle"),
            "{answer}"
        );
        assert_eq!(answer.lines().count(), 21);

        let more = RepositoryGrepCode::new(numbered_files(3, |_| "needle\n".repeat(7)).await);
        assert_eq!(
            grep_answer(&more, serde_json::json!({ "pattern": "needle" })).await,
            "21 matches in 3 files; searched all 3 files:\nsrc/f0000.rs: 7 matches\nsrc/f0001.rs: 7 matches\nsrc/f0002.rs: 7 matches"
        );
    }

    /// More lines than `max_results` allows are never shown, nor cut to it:
    /// the files say how many there are.
    #[tokio::test]
    async fn grep_lists_the_files_when_max_results_is_below_the_matches() {
        let tool = RepositoryGrepCode::new(three_files().await);
        assert_eq!(
            grep_answer(
                &tool,
                serde_json::json!({ "pattern": "needle", "max_results": 2 })
            )
            .await,
            "3 matches in 2 files; searched all 3 files:\nsrc/a.rs: 2 matches\nsrc/c.rs: 1 match"
        );
    }

    #[tokio::test]
    async fn grep_gives_the_files_when_asked() {
        let tool = RepositoryGrepCode::new(three_files().await);
        assert_eq!(
            grep_answer(
                &tool,
                serde_json::json!({ "pattern": "fn needle", "output": "files" })
            )
            .await,
            "1 match in 1 file; searched all 3 files:\nsrc/c.rs: 1 match"
        );
    }

    /// A search that stopped early shows the few lines it found and still
    /// says where it stopped, at `max_results` or at the read budget.
    #[tokio::test]
    async fn grep_shows_few_lines_and_names_its_stop() {
        let repo = numbered_files(50, |_| format!("needle {}\n", "x".repeat(600))).await;
        let args = serde_json::json!({ "pattern": "needle", "max_results": 2 });
        let answer = grep_answer(&RepositoryGrepCode::new(repo.clone()), args).await;
        assert!(
            answer.starts_with(
                "2 matches, stopped at max_results, so more may follow; searched 2 of 50 files, 48 not reached. Narrow path_glob or the pattern to see the rest:\nsrc/f0000.rs:1: needle x"
            ),
            "{answer}"
        );
        assert_eq!(answer.lines().count(), 3);

        let small_budget = RepositoryGrepCode {
            repo,
            read_budget: 1024,
        };
        let answer = grep_answer(&small_budget, serde_json::json!({ "pattern": "needle" })).await;
        assert!(
            answer.starts_with(
                "2 matches; stopped after reading 1 KiB, searched 2 of 50 files, 48 not reached. Narrow path_glob to search them:\nsrc/f0000.rs:1: needle x"
            ),
            "{answer}"
        );
        assert_eq!(answer.lines().count(), 3);
    }

    #[tokio::test]
    async fn grep_gives_the_lines_when_asked() {
        let tool = RepositoryGrepCode::new(three_files().await);
        assert_eq!(
            grep_answer(
                &tool,
                serde_json::json!({ "pattern": "needle", "output": "lines" })
            )
            .await,
            "3 matches; searched all 3 files:\nsrc/a.rs:1: let needle = 1;\nsrc/a.rs:2: let x = needle;\nsrc/c.rs:1: fn needle() {}"
        );
    }

    /// In files output `max_results` counts files, each counted whole.
    #[tokio::test]
    async fn grep_files_stop_at_max_results_files() {
        let tool = RepositoryGrepCode::new(numbered_files(5, |_| "needle\nneedle\n".into()).await);
        assert_eq!(
            grep_answer(
                &tool,
                serde_json::json!({ "pattern": "needle", "max_results": 2 })
            )
            .await,
            "4 matches in 2 files, stopped at max_results, so more may follow; searched 2 of 5 files, 3 not reached. Narrow path_glob or the pattern to see the rest:\nsrc/f0000.rs: 2 matches\nsrc/f0001.rs: 2 matches"
        );
    }

    #[tokio::test]
    async fn grep_refuses_an_output_it_does_not_have() {
        let tool = RepositoryGrepCode::new(three_files().await);
        match tool
            .call(serde_json::json!({ "pattern": "needle", "output": "count" }))
            .await
        {
            ToolResult::Error(error) => {
                assert_eq!(
                    error,
                    "output must be \"files\" or \"lines\", not \"count\""
                )
            }
            other => panic!("expected an error, got {other:?}"),
        }
    }

    /// I-099 S1: a match only the last file of a 1,200-file listing holds is
    /// found, where the first 100 files were all the search read before.
    #[tokio::test]
    async fn grep_finds_a_match_only_the_last_of_many_files_holds() {
        let repo = numbered_files(1200, |index| {
            if index == 1199 {
                "fn needle_only_here() {}\n".to_string()
            } else {
                "fn other() {}\n".to_string()
            }
        })
        .await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle_only_here" }),
        )
        .await;

        assert!(
            message.starts_with("1 match; searched all 1200 files:"),
            "{message}"
        );
        assert!(message.contains("src/f1199.rs:1: fn needle_only_here() {}"));
    }

    /// No match over a listing larger than the old cap names every file it
    /// searched, never a count of files it stopped at.
    #[tokio::test]
    async fn grep_with_no_match_says_it_searched_every_file() {
        let repo = numbered_files(150, |_| "fn other() {}\n".to_string()).await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo.clone()),
            serde_json::json!({ "pattern": "absent" }),
        )
        .await;

        assert_eq!(message, "No matches; searched all 150 files.");
        assert_eq!(repo.reads(), 150);
    }

    /// A search that fills `max_results` stops there and says so, with the
    /// files it did not reach.
    #[tokio::test]
    async fn grep_names_its_stop_at_max_results() {
        let repo = numbered_files(50, |index| format!("needle {index}\n")).await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo.clone()),
            serde_json::json!({ "pattern": "needle", "max_results": 10 }),
        )
        .await;

        assert!(
            message.starts_with(
                "10 matches, stopped at max_results, so more may follow; searched 10 of 50 files, 40 not reached."
            ),
            "{message}"
        );
        assert_eq!(
            message
                .lines()
                .filter(|line| line.contains(": needle"))
                .count(),
            10
        );
        assert_eq!(repo.reads(), 10);
    }

    /// A search that reads its budget stops there, and a pattern it has not
    /// found yet reads as no match in the files searched, with the rest
    /// named as not reached, never as "No matches" over them.
    #[tokio::test]
    async fn grep_names_its_stop_at_the_read_budget() {
        let repo = numbered_files(10, |index| {
            let line = if index == 9 { "needle" } else { "other" };
            format!("{line} {}\n", "x".repeat(600))
        })
        .await;
        let tool = RepositoryGrepCode {
            repo: repo.clone(),
            read_budget: 1024,
        };

        let message = grep_text(&tool, serde_json::json!({ "pattern": "needle" })).await;

        assert_eq!(
            message,
            "No matches; stopped after reading 1 KiB, searched 2 of 10 files, 8 not reached. Narrow path_glob to search them."
        );
        assert_eq!(repo.reads(), 2);
    }

    /// `max_results` above the cap returns at most 200 matches.
    #[tokio::test]
    async fn grep_returns_at_most_200_matches() {
        let repo = numbered_files(1, |_| "needle\n".repeat(300)).await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle", "max_results": 1000 }),
        )
        .await;

        assert_eq!(
            message
                .lines()
                .filter(|line| line.contains(": needle"))
                .count(),
            200
        );
        assert!(
            message.starts_with("200 matches, stopped at max_results"),
            "{message}"
        );
    }

    /// A binary file is counted and never matched, and many files over the
    /// size limit are counted with only the first five named.
    #[tokio::test]
    async fn grep_counts_binary_and_oversized_files() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("assets/logo.png"), b"\x89PNG\0needle")
            .await
            .unwrap();
        let oversized = "needle\n".repeat(160_000);
        for index in 0..8 {
            repo.write_file(
                Path::new(&format!("data/big{index}.txt")),
                oversized.as_bytes(),
            )
            .await
            .unwrap();
        }
        repo.write_file(Path::new("src/lib.rs"), b"// needle\n")
            .await
            .unwrap();

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert!(
            message.starts_with("1 match; searched 1 of 10 files:"),
            "{message}"
        );
        assert!(message.contains("src/lib.rs:1: // needle"));
        assert!(!message.contains("assets/logo.png:"));
        assert!(message.contains("1 file not searched: binary."));
        assert!(
            message.contains("8 files not searched: data/big0.txt (over the 1048576-byte limit);")
        );
        assert!(message.ends_with("; and 3 more."), "{message}");
        assert!(!message.contains("data/big5.txt"));
    }

    /// Write each `(path, content)` into a new test repository.
    async fn repository_of(files: &[(&str, &str)]) -> Arc<TestRepository> {
        let repo = Arc::new(TestRepository::new());
        for (path, content) in files {
            repo.write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        repo
    }

    /// I-099 S1b: what the project's `.gitignore` ignores is never read and
    /// is counted.
    #[tokio::test]
    async fn grep_skips_what_gitignore_ignores() {
        let repo = repository_of(&[
            (".gitignore", "dist/\n*.log\n"),
            ("dist/out.js", "needle\n"),
            ("app.log", "needle\n"),
            ("src/a.rs", "// needle\n"),
        ])
        .await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo.clone()),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert_eq!(
            message,
            "1 match; searched all 2 files:\nsrc/a.rs:1: // needle\n2 files not searched: ignored by .gitignore."
        );
        // `.gitignore` read once for its rules, then searched with `src/a.rs`.
        assert_eq!(repo.reads(), 3);
    }

    /// A deeper `.gitignore` decides under its own directory before the
    /// project's, and nowhere else: not beside it, and not in a directory
    /// whose name only starts with its directory's.
    #[tokio::test]
    async fn grep_applies_a_deeper_gitignore_first_and_only_under_it() {
        let repo = repository_of(&[
            (".gitignore", "*.log\n"),
            ("other.log", "needle\n"),
            ("src/.gitignore", "!keep.log\n"),
            ("src/keep.log", "needle\n"),
            ("src/drop.log", "needle\n"),
            ("srcfoo/keep.log", "needle\n"),
            ("docs/.gitignore", "draft.md\n"),
            ("docs/draft.md", "needle\n"),
            ("draft.md", "needle\n"),
        ])
        .await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert_eq!(
            message,
            "2 matches; searched all 5 files:\ndraft.md:1: needle\nsrc/keep.log:1: needle\n4 files not searched: ignored by .gitignore."
        );
    }

    /// I-099 S3: a file over the size limit is never read, so it holds no
    /// memory and spends none of the read budget: a search reaches the
    /// files after it.
    #[tokio::test]
    async fn grep_never_reads_a_file_over_the_limit() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("a.bin"), &vec![b'x'; 5 * 1024 * 1024])
            .await
            .unwrap();
        repo.write_file(Path::new("src/b.rs"), b"// needle\n")
            .await
            .unwrap();
        let grep = RepositoryGrepCode {
            repo: repo.clone(),
            read_budget: 4 * 1024 * 1024,
        };

        let message = grep_text(&grep, serde_json::json!({ "pattern": "needle" })).await;

        assert_eq!(
            message,
            "1 match; searched 1 of 2 files:\nsrc/b.rs:1: // needle\n1 file not searched: a.bin (over the 1048576-byte limit)."
        );
        assert_eq!(repo.reads(), 1, "only src/b.rs is read");
    }

    /// A repository that cannot tell a size has an oversized file read and
    /// then skipped, as before I-099 S3.
    #[tokio::test]
    async fn grep_reads_to_learn_a_size_its_repository_cannot_tell() {
        let repo = Arc::new(TestRepository::hiding_sizes());
        repo.write_file(Path::new("a.bin"), &vec![b'x'; 2 * 1024 * 1024])
            .await
            .unwrap();
        repo.write_file(Path::new("src/b.rs"), b"// needle\n")
            .await
            .unwrap();

        let message = grep_text(
            &RepositoryGrepCode::new(repo.clone()),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert_eq!(
            message,
            "1 match; searched 1 of 2 files:\nsrc/b.rs:1: // needle\n1 file not searched: a.bin (over the 1048576-byte limit)."
        );
        assert_eq!(repo.reads(), 2);
    }

    /// I-099 S3: a search stopped at `max_results` inside the last file it
    /// listed says so without counting "0 not reached" (Kilo's P11 run 1).
    #[tokio::test]
    async fn grep_stopped_in_its_last_file_names_no_unreached_count() {
        let repo = repository_of(&[("a.rs", "needle\nneedle\nneedle\n")]).await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle", "max_results": 2 }),
        )
        .await;

        assert_eq!(
            message,
            "2 matches, stopped at max_results, so more may follow; searched all 1 file. Narrow path_glob or the pattern to see the rest:\na.rs:1: needle\na.rs:2: needle"
        );
    }

    /// I-099 S3: as git and ripgrep, nothing under a directory a
    /// `.gitignore` excludes is searched, whatever a `!` rule says, in the
    /// same file or in a `.gitignore` inside it; a `!` rule still re-includes
    /// a file whose directory is not excluded.
    #[tokio::test]
    async fn grep_never_re_includes_a_file_under_an_excluded_directory() {
        let repo = repository_of(&[
            (
                ".gitignore",
                "dist/\n!dist/keep.js\nbuild/\nvendor/\nout/*\n!out/keep/\n",
            ),
            ("dist/keep.js", "needle\n"),
            ("build/.gitignore", "!keep.txt\n"),
            ("build/keep.txt", "needle\n"),
            ("vendor/pkg/.gitignore", "!*.c\n"),
            ("vendor/pkg/x.c", "needle\n"),
            ("out/drop.txt", "needle\n"),
            ("out/keep/a.txt", "needle\n"),
            ("src/a.rs", "// needle\n"),
        ])
        .await;

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert_eq!(
            message,
            "2 matches; searched all 3 files:\nout/keep/a.txt:1: needle\nsrc/a.rs:1: // needle\n6 files not searched: ignored by .gitignore."
        );
    }

    /// A `.gitignore` the search cannot read is named, and what it would
    /// have ignored is searched.
    #[tokio::test]
    async fn grep_names_a_gitignore_it_could_not_apply() {
        let repo = Arc::new(TestRepository::with_refused_prefix("locked"));
        repo.put_unreadable("locked/.gitignore", b"*.rs\n");
        repo.write_file(Path::new("a.rs"), b"needle\n")
            .await
            .unwrap();

        let message = grep_text(
            &RepositoryGrepCode::new(repo),
            serde_json::json!({ "pattern": "needle" }),
        )
        .await;

        assert!(message.starts_with("1 match;"), "{message}");
        assert!(message.contains("a.rs:1: needle"), "{message}");
        assert!(
            message.contains("Rules not applied from locked/.gitignore ("),
            "{message}"
        );
    }

    /// A search dropped after its first poll has read only its first files,
    /// so a turn stopped mid-search does not wait for the whole project.
    #[test]
    fn grep_dropped_after_its_first_poll_stops_reading() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let repo = runtime.block_on(numbered_files(200, |_| "fn other() {}\n".to_string()));
        let tool = RepositoryGrepCode::new(repo.clone());
        let _entered = runtime.enter();
        let mut search = std::pin::pin!(tool.call(serde_json::json!({ "pattern": "absent" })));
        let mut context = Context::from_waker(Waker::noop());

        let first = search.as_mut().poll(&mut context);

        assert!(
            matches!(first, Poll::Pending),
            "the search ran to its end in one poll"
        );
        assert_eq!(repo.reads(), 64);
    }
}
