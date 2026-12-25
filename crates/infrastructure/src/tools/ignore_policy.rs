use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use globset::GlobBuilder;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use koteli_core::repository::Repository;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::project_path::ProjectPathResolver;

const MAX_POLICY_BYTES: u64 = 256 * 1024;
/// How deep braces nest in a rule, as `globset` bounds them.
const MAX_BRACE_DEPTH: usize = 100;
const POLICY_PATHS: [&str; 2] = [".koteli/.agentignore", ".agentignore"];

pub const DEFAULT_AGENTIGNORE: &str = "\
# Local environment and secrets
/env
.env
.env.*
.envrc
!.env.example
!.env.sample

# Private keys
*.pem
*.key

# Generated dependencies and build output
target/
node_modules/

# Agent tool state
.claude/
.direnv/
__pycache__/
";

#[derive(Debug, thiserror::Error)]
pub enum AgentIgnoreError {
    #[error("agent access policy is unavailable")]
    Unavailable,
    #[error("invalid agent access policy")]
    Invalid,
}

/// Git-compatible project access boundary shared by every agent surface.
pub struct AgentIgnorePolicy {
    project_root: PathBuf,
    /// The directory the policy's paths are relative to: `project_root` or
    /// one below it.
    folder: PathBuf,
    matcher: RwLock<Gitignore>,
}

impl AgentIgnorePolicy {
    pub fn load(project_root: &Path) -> Result<Self, AgentIgnoreError> {
        Self::load_in(project_root, project_root)
    }

    /// The policy of the project at `project_root` over the paths of
    /// `folder` in it, as [`policy_text_in`] puts it together.
    pub fn load_in(project_root: &Path, folder: &Path) -> Result<Self, AgentIgnoreError> {
        let matcher = build_matcher(folder, &policy_text_in(project_root, folder)?)?;
        Ok(Self {
            project_root: project_root.to_path_buf(),
            folder: folder.to_path_buf(),
            matcher: RwLock::new(matcher),
        })
    }

    /// The directory the policy's paths are relative to.
    pub fn root(&self) -> &Path {
        &self.folder
    }

    pub fn reload(&self) -> Result<(), AgentIgnoreError> {
        let text = policy_text_in(&self.project_root, &self.folder)?;
        let matcher = build_matcher(&self.folder, &text)?;
        *self
            .matcher
            .write()
            .map_err(|_| AgentIgnoreError::Unavailable)? = matcher;
        Ok(())
    }

    pub fn allows(&self, path: &Path, is_dir: bool) -> bool {
        !reserved(path)
            && self.matcher.read().is_ok_and(|matcher| {
                // Directory rules such as `secrets/` must also hide nested files.
                // The parent-aware matcher panics outside its root, so rooted
                // paths keep direct matching and are rejected by path validation.
                let matched = if path.has_root()
                    || path
                        .components()
                        .any(|component| matches!(component, Component::Prefix(_)))
                {
                    matcher.matched(path, is_dir)
                } else {
                    matcher.matched_path_or_any_parents(path, is_dir)
                };
                !matched.is_ignore()
            })
    }

    pub fn require(&self, path: &Path, is_dir: bool) -> Result<(), RepoError> {
        if self.allows(path, is_dir) {
            Ok(())
        } else {
            Err(unavailable_path())
        }
    }
}

/// The matcher of the gitignore lines `text` over the paths of `folder`.
pub(crate) fn build_matcher(folder: &Path, text: &str) -> Result<Gitignore, AgentIgnoreError> {
    let mut builder = GitignoreBuilder::new(folder);
    for line in text.lines() {
        builder
            .add_line(None, line)
            .map_err(|_| AgentIgnoreError::Invalid)?;
    }
    builder.build().map_err(|_| AgentIgnoreError::Invalid)
}

/// The agent policy of `project_root` as gitignore lines: the defaults, then
/// each policy file the project has, in the order the policy applies them.
///
/// WHY one text for the policy and for snapshots: a snapshot must leave out
/// exactly what the agent may not touch (ADR-0025 Decision 3), so both are
/// built from the same lines.
pub fn policy_text(project_root: &Path) -> Result<String, AgentIgnoreError> {
    policy_text_in(project_root, project_root)
}

/// [`policy_text`] over the paths of `folder` in the project: the defaults,
/// the folder's own policy files, then the project's, whose lines are put as
/// they read from `folder`, then what the git repository around them hides.
///
/// WHY the project's after the folder's: in Git's order the last match
/// decides, so a folder's own file can hide more, and never shows what the
/// project hides.
///
/// WHY a folder the project's policy hides has only its own: that policy
/// would leave nothing of it, and it can be a checkout of its own, as a git
/// worktree kept under `.claude/` is. So has a folder outside the project.
pub fn policy_text_in(project_root: &Path, folder: &Path) -> Result<String, AgentIgnoreError> {
    // WHY: the documented defaults must hold even before a project runs
    // `/init`, otherwise `.env`, keys and build output are readable and every
    // turn snapshots them. A project ignore file can still negate a rule.
    let mut text = String::from(DEFAULT_AGENTIGNORE);
    let below = below(project_root, folder)?;
    text.push_str(&own_lines(folder)?);
    if !below.is_empty() {
        let project = own_lines(project_root)?;
        let within: PathBuf = below.iter().collect();
        let matcher = build_matcher(project_root, &format!("{DEFAULT_AGENTIGNORE}{project}"))?;
        let hidden = reserved(&within)
            || matcher
                .matched_path_or_any_parents(&within, true)
                .is_ignore();
        if !hidden {
            text.push_str(&lines_below(&project, &below)?);
        }
    }
    let around = repository_lines(project_root, folder, &text)?;
    text.push_str(&around);
    Ok(text)
}

/// What the policy files at the top of the git repository that holds `folder`
/// add to `text`, the policy without them; nothing when that top is `folder`
/// or the project's root, whose files `text` has.
///
/// WHY: a `kotelid` or a plain chat started below that top has its own folder
/// for its project, and read what the repository hides (I-104 S5).
///
/// WHY not all of its `!` lines: added last, one would show a file that
/// `text` hides. Only a name `text` shows anyway is taken, as `/init` writes
/// `!.env.example` for the default beside it.
fn repository_lines(
    project_root: &Path,
    folder: &Path,
    text: &str,
) -> Result<String, AgentIgnoreError> {
    let canonical = |path: &Path| {
        path.canonicalize()
            .map_err(|_| AgentIgnoreError::Unavailable)
    };
    let folder = canonical(folder)?;
    // A git worktree and a submodule have a `.git` file, and are their own.
    let top = folder.ancestors().find(|top| top.join(".git").exists());
    let Some(top) = top.filter(|top| *top != folder) else {
        return Ok(String::new());
    };
    if top == canonical(project_root)? {
        return Ok(String::new());
    }
    let mut lines = String::new();
    for line in own_lines(top)?.lines() {
        let Some(rule) = Rule::parse(line) else {
            continue;
        };
        if !rule.negated || shows_name(text, &rule)? {
            lines.push_str(line);
            lines.push('\n');
        }
    }
    lines_below(&lines, &below(top, &folder)?)
}

/// Whether the policy `text` shows each file that `exception`, a `!` rule,
/// names: it has the same rule, and none after it hides a file of that name.
fn shows_name(text: &str, exception: &Rule) -> Result<bool, AgentIgnoreError> {
    let name = exception.pattern;
    if exception.anchored || exception.directory || name.contains(['*', '?', '[', '\\']) {
        return Ok(false);
    }
    let mut shown = false;
    for rule in text.lines().filter_map(Rule::parse) {
        if rule.negated {
            shown |= !rule.anchored && !rule.directory && rule.pattern == name;
        } else if shown {
            let last = segments(rule.pattern).pop().unwrap_or_default();
            shown = !names_directory(last, name)?;
        }
    }
    Ok(shown)
}

/// The names of the directories from `project_root` down to `folder`; none
/// when they are one directory or `folder` is not in the project.
fn below(project_root: &Path, folder: &Path) -> Result<Vec<String>, AgentIgnoreError> {
    if project_root == folder {
        return Ok(Vec::new());
    }
    // WHY canonical: a link or a `..` must not place the folder elsewhere
    // than where its files are.
    let canonical = |path: &Path| {
        path.canonicalize()
            .map_err(|_| AgentIgnoreError::Unavailable)
    };
    let folder = canonical(folder)?;
    let Ok(below) = folder.strip_prefix(canonical(project_root)?) else {
        return Ok(Vec::new());
    };
    Ok(below
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect())
}

/// The lines of the policy files `directory` has, in the order they apply,
/// each ended.
fn own_lines(directory: &Path) -> Result<String, AgentIgnoreError> {
    let resolver =
        ProjectPathResolver::new(directory).map_err(|_| AgentIgnoreError::Unavailable)?;
    let mut text = String::new();
    for relative in POLICY_PATHS {
        let candidate = directory.join(relative);
        match std::fs::symlink_metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(AgentIgnoreError::Unavailable),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(AgentIgnoreError::Unavailable),
        }
        let path = resolver
            .resolve_file(relative)
            .map_err(|_| AgentIgnoreError::Unavailable)?;
        resolver
            .enforce_file_size(&path, MAX_POLICY_BYTES)
            .map_err(|_| AgentIgnoreError::Unavailable)?;
        let contents = std::fs::read_to_string(path).map_err(|_| AgentIgnoreError::Unavailable)?;
        spell_out(&contents, &mut text)?;
    }
    Ok(text)
}

/// Append the rules of the policy file `contents` to `text`, a rule with
/// braces as one line for each path pattern it stands for.
///
/// WHY: `*.{pem,key}` is two patterns to the policy's matcher and a file name
/// to Git, which would record in the snapshots what the policy hides.
fn spell_out(contents: &str, text: &mut String) -> Result<(), AgentIgnoreError> {
    let limit = text.len() + MAX_POLICY_BYTES as usize;
    for raw in contents.lines() {
        match Rule::parse(raw) {
            Some(rule) if rule.pattern.contains(['{', '}']) => {
                for pattern in without_braces(rule.pattern, 0)? {
                    // No path is empty or ends in `/`, so such a pattern
                    // matches none; as a line it would.
                    if pattern.is_empty() || pattern.ends_with('/') {
                        continue;
                    }
                    rule.write(&pattern, text);
                    if text.len() > limit {
                        return Err(AgentIgnoreError::Invalid);
                    }
                }
            }
            _ => {
                text.push_str(raw);
                text.push('\n');
            }
        }
    }
    Ok(())
}

/// The gitignore lines `text` of a directory, as they read from the one
/// `below` it: a rule without a `/` matches at any depth and stays; of any
/// other, what is left of it below that directory, or nothing.
fn lines_below(text: &str, below: &[String]) -> Result<String, AgentIgnoreError> {
    let mut lines = String::new();
    for rule in text.lines().filter_map(Rule::parse) {
        if !rule.anchored {
            rule.write(rule.pattern, &mut lines);
            continue;
        }
        for rest in rests_below(rule.pattern, below)? {
            rule.write(&rest, &mut lines);
        }
    }
    Ok(lines)
}

/// One gitignore rule.
///
/// INVARIANT: a line is taken apart as `GitignoreBuilder::add_line` does.
struct Rule<'a> {
    negated: bool,
    /// Matched from the policy's directory, not at any depth.
    anchored: bool,
    /// Without the marks the other fields stand for.
    pattern: &'a str,
    /// Matches directories only.
    directory: bool,
}

impl<'a> Rule<'a> {
    /// `None` for a comment or an empty line.
    fn parse(raw: &'a str) -> Option<Self> {
        let line = if raw.ends_with("\\ ") {
            raw
        } else {
            raw.trim_end()
        };
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (negated, pattern) = if line.starts_with("\\!") || line.starts_with("\\#") {
            (false, &line[1..])
        } else {
            line.strip_prefix('!')
                .map_or((false, line), |pattern| (true, pattern))
        };
        let (rooted, pattern) = pattern
            .strip_prefix('/')
            .map_or((false, pattern), |pattern| (true, pattern));
        let (directory, pattern) = match pattern.strip_suffix('/') {
            Some(pattern) => (true, pattern.strip_suffix('\\').unwrap_or(pattern)),
            None => (false, pattern),
        };
        Some(Self {
            negated,
            anchored: rooted || pattern.contains('/'),
            pattern,
            directory,
        })
    }

    /// Append the line of this rule with `pattern` for its own.
    fn write(&self, pattern: &str, lines: &mut String) {
        if self.negated {
            lines.push('!');
        }
        if self.anchored {
            lines.push('/');
        } else if !self.negated && pattern.starts_with(['!', '#']) {
            lines.push('\\');
        }
        lines.push_str(pattern);
        if self.directory {
            lines.push('/');
        }
        lines.push('\n');
    }
}

/// The patterns that `pattern` stands for, its braces, nested ones too,
/// replaced by each of their alternatives. As for the matcher, an empty
/// alternative is none.
fn without_braces(pattern: &str, depth: usize) -> Result<Vec<String>, AgentIgnoreError> {
    if depth > MAX_BRACE_DEPTH {
        return Err(AgentIgnoreError::Invalid);
    }
    let mut patterns = vec![String::new()];
    let mut at = 0;
    while at < pattern.len() {
        let end = at + token_len(&pattern[at..]);
        let ends = match &pattern[at..end] {
            "}" => return Err(AgentIgnoreError::Invalid),
            "{" => {
                let (alternatives, close) = alternatives(pattern, end)?;
                let mut ends = Vec::new();
                for alternative in alternatives {
                    ends.extend(without_braces(alternative, depth + 1)?);
                }
                ends.retain(|alternative| !alternative.is_empty());
                at = close;
                ends
            }
            token => {
                at = end;
                vec![token.to_owned()]
            }
        };
        match ends.as_slice() {
            [] => {}
            [only] => patterns.iter_mut().for_each(|start| start.push_str(only)),
            _ => {
                // WHY before they are made: a few braces in a row stand for
                // more patterns than fit in memory.
                let bytes = |list: &[String]| list.iter().map(String::len).sum::<usize>();
                let made = bytes(&patterns) * ends.len() + bytes(&ends) * patterns.len();
                if made > MAX_POLICY_BYTES as usize {
                    return Err(AgentIgnoreError::Invalid);
                }
                patterns = patterns
                    .iter()
                    .flat_map(|start| ends.iter().map(move |end| format!("{start}{end}")))
                    .collect();
            }
        }
    }
    Ok(patterns)
}

/// The alternatives of the braces whose first starts at `start` of
/// `pattern`, and where the pattern goes on after them.
fn alternatives(pattern: &str, start: usize) -> Result<(Vec<&str>, usize), AgentIgnoreError> {
    let (mut found, mut from, mut at, mut open) = (Vec::new(), start, start, 0);
    while at < pattern.len() {
        let end = at + token_len(&pattern[at..]);
        match &pattern[at..end] {
            "{" => open += 1,
            "}" if open > 0 => open -= 1,
            "}" => {
                found.push(&pattern[from..at]);
                return Ok((found, end));
            }
            "," if open == 0 => {
                found.push(&pattern[from..at]);
                from = end;
            }
            _ => {}
        }
        at = end;
    }
    Err(AgentIgnoreError::Invalid)
}

/// How long the first token of `pattern` is: an escaped character, a class
/// such as `[a-z]`, or one character, as is a `[` that nothing closes.
fn token_len(pattern: &str) -> usize {
    let mut rest = pattern.char_indices().skip(1);
    let next = |rest: &mut dyn Iterator<Item = (usize, char)>| {
        rest.next().map_or(pattern.len(), |(at, _)| at)
    };
    match pattern.as_bytes().first() {
        Some(b'\\') => {
            rest.next();
            next(&mut rest)
        }
        Some(b'[') => class_len(pattern).unwrap_or(1),
        _ => next(&mut rest),
    }
}

/// How long the class that `pattern` starts with is, or `None` when nothing
/// closes it. A `]` right after the start is one of its characters.
fn class_len(pattern: &str) -> Option<usize> {
    let mut at = 1 + usize::from(pattern[1..].starts_with(['!', '^']));
    at += usize::from(pattern[at..].starts_with(']'));
    loop {
        let rest = &pattern[at..];
        if rest.starts_with(']') {
            return Some(at + 1);
        }
        // A named class, such as `[:digit:]`, has a `]` of its own.
        let named = rest.strip_prefix("[:").and_then(|name| {
            let end = name.find(|c: char| !c.is_ascii_alphabetic())?;
            name[end..].starts_with(":]").then_some(end + 4)
        });
        at += named.or_else(|| rest.chars().next().map(char::len_utf8))?;
    }
}

/// What is left of `pattern`, which has no braces, matched from a directory,
/// once its segments have matched the directories `below`; more than one
/// where a `**` can match differently many of them.
fn rests_below(pattern: &str, below: &[String]) -> Result<Vec<String>, AgentIgnoreError> {
    let segments = segments(pattern);
    let mut at = BTreeSet::from([0]);
    for name in below {
        // A `**` also matches no directory at all.
        for (index, segment) in segments.iter().enumerate() {
            if at.contains(&index) && *segment == "**" {
                at.insert(index + 1);
            }
        }
        let mut next = BTreeSet::new();
        for index in at {
            match segments.get(index) {
                Some(&"**") => {
                    next.insert(index);
                }
                Some(segment) if names_directory(segment, name)? => {
                    next.insert(index + 1);
                }
                _ => {}
            }
        }
        at = next;
    }
    // A pattern used up names the directory itself, which is not hidden; one
    // with only an empty segment left, as `sub//` has, matches no path.
    Ok(at
        .into_iter()
        .filter_map(|index| segments.get(index..))
        .map(|rest| rest.join("/"))
        .filter(|rest| !rest.is_empty())
        .collect())
}

/// `pattern` split at each `/` but one in a class, which matches none.
fn segments(pattern: &str) -> Vec<&str> {
    let (mut found, mut from, mut at) = (Vec::new(), 0, 0);
    while at < pattern.len() {
        let end = at + token_len(&pattern[at..]);
        if &pattern[at..end] == "/" {
            found.push(&pattern[from..at]);
            from = end;
        }
        at = end;
    }
    found.push(&pattern[from..]);
    found
}

/// Whether `segment`, one directory's part of a gitignore pattern, matches
/// `name`.
fn names_directory(segment: &str, name: &str) -> Result<bool, AgentIgnoreError> {
    GlobBuilder::new(segment)
        .literal_separator(true)
        .backslash_escape(true)
        .allow_unclosed_class(true)
        .build()
        .map(|glob| glob.compile_matcher().is_match(name))
        .map_err(|_| AgentIgnoreError::Invalid)
}

fn reserved(path: &Path) -> bool {
    let mut names = path.components().filter_map(|component| match component {
        Component::Normal(value) => value.to_str(),
        _ => None,
    });
    let first = names.next();
    // WHY: git metadata is reserved at any depth (I-083 F27): a nested
    // repository's hooks run on git commands, and a `.git` file written into
    // a subdirectory breaks git there.
    first.is_some_and(|name| {
        name.eq_ignore_ascii_case(".git")
            || name.eq_ignore_ascii_case(".koteli")
            || name.eq_ignore_ascii_case(".agentignore")
    }) || names.any(|name| name.eq_ignore_ascii_case(".git"))
}

fn unavailable_path() -> RepoError {
    RepoError::InvalidPath {
        path: PathBuf::from("<unavailable>"),
        reason: "path is unavailable".into(),
    }
}

/// Repository decorator that applies [`AgentIgnorePolicy`] to explicit access,
/// discovery, proposals, and commits.
pub struct AgentIgnoreRepository {
    inner: Arc<dyn Repository>,
    policy: Arc<AgentIgnorePolicy>,
}

impl AgentIgnoreRepository {
    pub fn new(inner: Arc<dyn Repository>, policy: Arc<AgentIgnorePolicy>) -> Self {
        Self { inner, policy }
    }
}

#[async_trait]
impl Repository for AgentIgnoreRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.policy.require(path, false)?;
        self.inner.read_file(path).await
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.policy.require(path, false)?;
        self.inner.file_len(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.policy.require(path, false)?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        // WHY expand an empty scope: `snapshot(&[])` means the whole project,
        // and the inner store would otherwise read and persist every ignored
        // file (`.env`, `target/`, large binaries) before this decorator can
        // filter the returned entries. Hand it the allowed file list instead.
        let expanded;
        let effective_scope = if scope.is_empty() {
            expanded = self
                .inner
                .glob("**/*")
                .await?
                .into_iter()
                .filter(|path| self.policy.allows(path, false))
                .collect::<Vec<_>>();
            // WHY: an empty list must not reach the inner store, where it means
            // "the whole project" and would read every ignored file again. The
            // inner store still registers a real empty snapshot for the commit.
            if expanded.is_empty() {
                return self.inner.empty_snapshot().await;
            }
            expanded.as_slice()
        } else {
            for path in scope {
                self.policy.require(path, path.extension().is_none())?;
            }
            scope
        };
        let mut snapshot = self.inner.snapshot(effective_scope).await?;
        snapshot
            .files
            .retain(|path, _| self.policy.allows(Path::new(path), false));
        Ok(snapshot)
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.inner.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        for change in &proposal.changes {
            self.policy.require(Path::new(&change.path), false)?;
        }
        self.inner.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.inner.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        if snapshot
            .files
            .keys()
            .any(|path| !self.policy.allows(Path::new(path), false))
        {
            return Err(unavailable_path());
        }
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.policy.require(path, false)?;
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        Ok(self
            .inner
            .glob(pattern)
            .await?
            .into_iter()
            .filter(|path| self.policy.allows(path, false))
            .collect())
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        Ok(self
            .inner
            .diff(from, to)
            .await?
            .into_iter()
            .filter(|change| self.policy.allows(Path::new(&change.path), false))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_rules_override_legacy_rules_with_git_negation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".koteli")).unwrap();
        std::fs::write(root.path().join(".koteli/.agentignore"), "*.txt\n").unwrap();
        std::fs::write(root.path().join(".agentignore"), "!visible.txt\n/build/\n").unwrap();

        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        assert!(policy.allows(Path::new("visible.txt"), false));
        assert!(!policy.allows(Path::new("hidden.txt"), false));
        assert!(!policy.allows(Path::new("build"), true));
    }

    /// A project of `files`, each empty but the policy files.
    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, contents) in files {
            let full = root.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, contents).unwrap();
        }
        root
    }

    /// I-104 S2: from the project's root and from a folder, each rule decides
    /// as the library reads it at the root, whatever its form.
    #[test]
    fn a_folder_reads_each_rule_as_the_projects_root_does() {
        let rules = [
            "private.txt",
            "secrets/",
            "/private.txt",
            "/sub/private.txt",
            "sub/private.txt",
            "sub/secrets/",
            "/sub/deep/*.txt",
            "sub/*",
            "sub/*/private.txt",
            "s*/deep/private.txt",
            "s?b/private.txt",
            "[rs]ub/private.txt",
            "[!s]ub/private.txt",
            "other/private.txt",
            "sub/deep/secrets/",
            "**/private.txt",
            "**/sub/private.txt",
            "**/deep/private.txt",
            "sub/**/private.txt",
            "sub/**/secrets/",
            "sub/deep/**",
            "**/deep/**",
            "**/deep/**/private.txt",
            "/**/secrets/",
            "sub/**\n!sub/deep/\n!sub/deep/private.txt",
            "*.txt\n!/sub/private.txt",
            "*.txt\n!sub/deep/*.txt",
            "sub/deep/*\n!sub/deep/note.md",
            "!sub/private.txt",
            "# sub/private.txt\n\nsub/note.md   ",
            "\\#sub/private.txt\nsub/\\#odd.txt",
            "\\!sub/private.txt",
            "sub/with\\ ",
            "\\s\\ub/private.txt",
            "secrets",
            "sub/secrets/key.txt",
            "Sub/private.txt",
            // I-104 S5: braces, which may hold a `/`, and classes.
            "{sub/private,other}.txt",
            "/{sub/deep/private,sub/note}.{txt,md}",
            "sub/{deep/{private,x},note}.txt",
            "{private,note}.{txt,md}",
            "*.txt\n!sub/{private,x}.txt",
            "sub/{secrets,deep/secrets}/",
            "sub/{,deep/}private.txt",
            "sub/{secrets/,deep}",
            "sub/secrets/\n!sub/{secrets/,deep}",
            "\\#{odd,x}.txt",
            "sub/\\{private",
            "sub/[{]private",
            "/[sub/private.txt",
            "sub/[private.txt",
            "sub/{[private,note}.txt",
            "[r-t]ub/[!/x]rivate.txt",
            "[]s]ub/private.txt",
            "sub//",
        ];
        let names = [
            "private.txt",
            "note.md",
            "#odd.txt",
            "[private.txt",
            "{private",
            "with ",
            // A file, which a rule ending in `/` does not name.
            "secrets",
            "deep/secrets",
            "secrets/key.txt",
            "secrets/deep/private.txt",
            "deep/private.txt",
            "deep/note.md",
            "deep/secrets/key.txt",
            "deep/deep/private.txt",
            "sub/private.txt",
            "other/private.txt",
            "one/two/private.txt",
        ];
        let mut hid = 0;
        for rule in rules {
            let root = project(&[(".agentignore", rule), ("sub/deep/note.md", "")]);
            // The rule as the library reads it, none of it rewritten.
            let text = format!("{DEFAULT_AGENTIGNORE}{rule}\n");
            let library = build_matcher(root.path(), &text).unwrap();
            let shown = |path: &Path, is_dir| {
                !library
                    .matched_path_or_any_parents(path, is_dir)
                    .is_ignore()
            };
            for folder in ["", "sub", "sub/deep"] {
                if !folder.is_empty() && !shown(Path::new(folder), true) {
                    continue;
                }
                let from = AgentIgnorePolicy::load_in(root.path(), &root.path().join(folder));
                let from = from.unwrap();
                for name in names {
                    let at_root = shown(&Path::new(folder).join(name), false);
                    hid += usize::from(!at_root);
                    assert_eq!(
                        from.allows(Path::new(name), false),
                        at_root,
                        "{rule:?} on {name} from {folder:?}"
                    );
                }
            }
        }
        assert!(hid > 100, "the rules hid something to compare: {hid}");
    }

    #[test]
    fn a_folders_own_rules_hide_more_and_show_nothing_the_project_hides() {
        let root = project(&[
            (".koteli/.agentignore", "legacy.txt\n"),
            (
                ".agentignore",
                "sub/private.txt\nsub/shown.log\n!sub/shown.log\n",
            ),
            (
                "sub/.agentignore",
                "own.txt\n*.log\n!private.txt\n!legacy.txt\n",
            ),
        ]);
        let folder = root.path().join("sub");
        let policy = AgentIgnorePolicy::load_in(root.path(), &folder).unwrap();

        for (name, allowed) in [
            ("note.md", true),
            ("private.txt", false),
            ("legacy.txt", false),
            ("own.txt", false),
            ("other.log", false),
            // Both name it: the project decides.
            ("shown.log", true),
            // The defaults hold, and the folder's policy file stays hidden.
            (".env", false),
            (".agentignore", false),
        ] {
            assert_eq!(policy.allows(Path::new(name), false), allowed, "{name}");
        }
        assert_eq!(policy.root(), folder);
        assert_eq!(
            policy_text(root.path()).unwrap(),
            policy_text_in(root.path(), root.path()).unwrap()
        );
    }

    #[test]
    fn a_folder_the_project_hides_or_does_not_hold_has_only_its_own_rules() {
        let root = project(&[
            (".agentignore", "private.txt\n/hidden/\n"),
            (".claude/worktrees/one/.agentignore", "own.txt\n"),
            ("hidden/note.md", ""),
        ]);
        let elsewhere = project(&[("note.md", "")]);

        for (folder, own) in [
            (root.path().join(".claude/worktrees/one"), true),
            (root.path().join("hidden"), false),
            (elsewhere.path().to_path_buf(), false),
        ] {
            let policy = AgentIgnorePolicy::load_in(root.path(), &folder).unwrap();
            assert!(policy.allows(Path::new("private.txt"), false), "{folder:?}");
            assert!(!policy.allows(Path::new(".env"), false), "{folder:?}");
            assert_eq!(
                !policy.allows(Path::new("own.txt"), false),
                own,
                "{folder:?}"
            );
        }
    }

    /// I-104 S5: a `kotelid` or a plain chat started below the top of a git
    /// repository has that folder for its project, and hides what the
    /// repository's own files hide.
    #[test]
    fn the_repositorys_rules_hold_in_a_project_below_its_top() {
        let root = project(&[
            (".git/HEAD", ""),
            (
                ".agentignore",
                "/app/private.txt\n/app/web/far.txt\n*.log\n/hidden/\n",
            ),
            (".koteli/.agentignore", "legacy.txt\n"),
            (
                "app/.agentignore",
                "own.txt\n/web/near.txt\n!private.txt\n!far.txt\n",
            ),
            ("app/web/.agentignore", "!near.txt\n"),
            ("hidden/note.md", ""),
            // A repository of its own, as a git worktree has a `.git` file.
            ("nested/.git", "gitdir: elsewhere"),
            ("nested/.agentignore", "/app/theirs.txt\n"),
            ("nested/app/note.md", ""),
        ]);
        let shown = |project: &str, folder: &str, name: &str| {
            let at = |below: &str| root.path().join(below);
            let policy = AgentIgnorePolicy::load_in(&at(project), &at(folder)).unwrap();
            assert_eq!(policy.root(), at(folder));
            policy.allows(Path::new(name), false)
        };

        for (project, folder, name, allowed) in [
            ("app", "app", "note.md", true),
            // Hidden by the repository, whatever the project's file says.
            ("app", "app", "private.txt", false),
            ("app", "app", "web/far.txt", false),
            ("app", "app", "a.log", false),
            ("app", "app", "legacy.txt", false),
            // By the project's own, which the repository says nothing of.
            ("app", "app", "own.txt", false),
            ("app", "app", "web/near.txt", false),
            ("app", "app/web", "note.md", true),
            ("app", "app/web", "far.txt", false),
            ("app", "app/web", "near.txt", false),
            // A folder outside the project is in a repository too.
            ("nested", "app", "private.txt", false),
            // The rule that hides the folder itself leaves nothing in it.
            ("hidden", "hidden", "note.md", true),
            ("hidden", "hidden", "a.log", false),
            // A project at the top has its say in `policy_text_in` alone.
            ("", "hidden", "a.log", true),
            ("", "app", "private.txt", false),
            // A repository of its own follows its own top, not the outer one.
            ("nested", "nested", "a.log", true),
            ("nested/app", "nested/app", "a.log", true),
            ("nested/app", "nested/app", "theirs.txt", false),
        ] {
            assert_eq!(
                shown(project, folder, name),
                allowed,
                "{name} from {folder} in the project {project}"
            );
        }

        // A repository's file that cannot be read hides everything below.
        let policy = AgentIgnorePolicy::load(&root.path().join("app")).unwrap();
        std::fs::remove_file(root.path().join(".agentignore")).unwrap();
        std::fs::create_dir(root.path().join(".agentignore")).unwrap();
        assert!(policy.reload().is_err());
        assert!(AgentIgnorePolicy::load(&root.path().join("app")).is_err());
        assert!(AgentIgnorePolicy::load(&root.path().join("nested")).is_ok());
    }

    /// The user agreed to more hidden files than before I-104 S5, never to
    /// fewer: no `!` line of the repository shows what was hidden without it.
    #[test]
    fn the_repositorys_exceptions_show_nothing_hidden_without_them() {
        let names = [
            "note.md",
            "keep.md",
            "secret/keep.md",
            "own.txt",
            ".env",
            ".env.local",
            ".env.example",
            "web/.env.sample",
            "test.pem",
            "local.pem",
            "a.log",
            "keep.log",
        ];
        let theirs = format!(
            "{DEFAULT_AGENTIGNORE}*.log\n!keep.log\n!keep.md\n!own.txt\n!.env.local\n!*.pem\n!.env*\n"
        );
        let own = [
            "",
            "own.txt\nsecret/\n",
            ".env.example\n",
            ".env*\n!.env.example\n",
            "/web/*\n",
            "!*.pem\nlocal.pem\n",
            DEFAULT_AGENTIGNORE,
        ];
        for own in own {
            let root = project(&[(".agentignore", theirs.as_str()), ("app/.agentignore", own)]);
            let app = root.path().join("app");
            let before = AgentIgnorePolicy::load(&app).unwrap();
            std::fs::create_dir(root.path().join(".git")).unwrap();
            let after = AgentIgnorePolicy::load(&app).unwrap();
            for name in names.map(Path::new) {
                let (was, is) = (before.allows(name, false), after.allows(name, false));
                assert!(was || !is, "{name:?} is shown with {own:?}");
                // What `/init` writes hides nothing more than the defaults.
                if own.is_empty() || own == DEFAULT_AGENTIGNORE {
                    let log = name.extension() == Some("log".as_ref());
                    assert_eq!(is, was && !log, "{name:?} with {own:?}");
                }
            }
        }
    }

    /// I-104 S5: Git, which reads the lines for the snapshots, knows no
    /// braces, so what they hide was recorded there.
    #[test]
    fn a_rule_with_braces_is_spelled_out_for_git() {
        let root = project(&[(
            ".agentignore",
            "# {a,b}\n*.md\nsecret.{txt,md}\n!{x,y/z}.md\n\\!{a,b}/\n\\{a,b\\}\n",
        )]);

        let text = policy_text(root.path()).unwrap();

        assert_eq!(
            text.strip_prefix(DEFAULT_AGENTIGNORE).unwrap(),
            "# {a,b}\n*.md\nsecret.txt\nsecret.md\n!/x.md\n!/y/z.md\n\\!a/\n\\!b/\n\\{a,b\\}\n"
        );
    }

    /// A project policy that cannot be read or understood stops a folder's
    /// too, and a rule added while a turn waits is read when it begins.
    #[test]
    fn a_folders_policy_fails_and_reloads_with_the_projects() {
        let root = project(&[("sub/note.md", "")]);
        let folder = root.path().join("sub");
        let policy = AgentIgnorePolicy::load_in(root.path(), &folder).unwrap();
        assert!(policy.allows(Path::new("note.md"), false));

        std::fs::write(root.path().join(".agentignore"), "sub/note.md\n").unwrap();
        policy.reload().unwrap();
        assert!(!policy.allows(Path::new("note.md"), false));

        let many = "{a,b}".repeat(40);
        let deep = "{".repeat(5_000) + &"}".repeat(5_000);
        for bad in ["a{b/c\n", "a}b/c\n", "sub/[z-a]\n", &many, &deep] {
            std::fs::write(root.path().join(".agentignore"), bad).unwrap();
            assert!(policy.reload().is_err(), "{bad:.40}");
            assert!(AgentIgnorePolicy::load_in(root.path(), &folder).is_err());
        }
        std::fs::remove_file(root.path().join(".agentignore")).unwrap();
        std::fs::create_dir(root.path().join(".agentignore")).unwrap();
        assert!(AgentIgnorePolicy::load_in(root.path(), &folder).is_err());
        assert!(AgentIgnorePolicy::load_in(root.path(), &root.path().join("gone")).is_err());
    }

    #[test]
    fn directory_rules_hide_nested_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".agentignore"), "secrets/\n/build/\n").unwrap();

        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        assert!(!policy.allows(Path::new("secrets/api.txt"), false));
        assert!(!policy.allows(Path::new("app/secrets/deep/api.txt"), false));
        assert!(!policy.allows(Path::new("build/out/bundle.js"), false));
        assert!(policy.allows(Path::new("src/build/mod.rs"), false));
        // Rooted paths must not panic the parent-aware matcher.
        let _ = policy.allows(Path::new("/etc/passwd"), false);
        let _ = policy.allows(&root.path().join("secrets/api.txt"), false);
    }

    #[test]
    fn reserved_paths_and_policy_files_are_always_hidden() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        for path in [
            ".git/config",
            ".koteli/koteli.toml",
            ".koteli/koteli.toml",
            ".agentignore",
        ] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
    }

    #[test]
    fn git_metadata_below_the_root_is_hidden_and_unwritable() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        // WHY (I-083 F27): live, a step targeting `proj/.git` merged an empty
        // `.git` file, and a nested repository's hooks run on git commands.
        for path in ["proj/.git", "proj/.git/hooks/pre-commit", "a/b/.GIT/config"] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
        for path in [
            "proj/.gitignore",
            "proj/.github/workflows/ci.yml",
            "proj/git/x.rs",
        ] {
            assert!(policy.allows(Path::new(path), false), "{path}");
        }
    }

    #[test]
    fn invalid_or_oversized_policy_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".agentignore"), [0xff, 0xfe]).unwrap();
        assert!(AgentIgnorePolicy::load(root.path()).is_err());

        std::fs::write(
            root.path().join(".agentignore"),
            vec![b'a'; MAX_POLICY_BYTES as usize + 1],
        )
        .unwrap();
        assert!(AgentIgnorePolicy::load(root.path()).is_err());
    }

    #[test]
    fn documented_defaults_apply_without_a_policy_file() {
        let root = tempfile::tempdir().unwrap();
        let policy = AgentIgnorePolicy::load(root.path()).unwrap();

        for path in [
            "env",
            ".env",
            ".env.local",
            ".envrc",
            "target/debug/app",
            "node_modules/pkg/index.js",
            ".claude/worktrees/wt/src/main.rs",
            ".direnv/flake-profile",
            "__pycache__/x.pyc",
            "secret.pem",
            "secret.key",
        ] {
            assert!(!policy.allows(Path::new(path), false), "{path}");
        }
        for path in [
            "src/main.rs",
            "docs/readme.md",
            "src/env/mod.rs",
            ".env.example",
            ".env.sample",
        ] {
            assert!(policy.allows(Path::new(path), false), "{path}");
        }
    }

    /// I-099 S3: a size is told only for a file the policy lets the agent
    /// read; a hidden file's is refused as its read is.
    #[tokio::test]
    async fn a_hidden_file_size_is_refused_as_its_read_is() {
        use crate::repository::WorkingTreeRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();
        std::fs::write(root.path().join("src/a.rs"), b"fn a() {}").unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        assert_eq!(
            repository.file_len(Path::new("src/a.rs")).await.unwrap(),
            Some(9)
        );
        let read = repository.read_file(Path::new(".env")).await.unwrap_err();
        let size = repository.file_len(Path::new(".env")).await.unwrap_err();
        assert_eq!(size.to_string(), read.to_string());
    }

    #[tokio::test]
    async fn a_snapshot_of_only_ignored_files_is_empty() {
        use crate::repository::FilesystemRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("target")).unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();
        std::fs::write(root.path().join("target/out.bin"), b"build output").unwrap();

        let base =
            Arc::new(FilesystemRepository::try_create(root.path().to_path_buf(), None).unwrap());
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        let snapshot = repository.snapshot(&[]).await.unwrap();

        assert!(snapshot.files.is_empty(), "{:?}", snapshot.files);

        // An empty snapshot still lets the turn create a new allowed file.
        use koteli_shared::event::ChangeType;
        use koteli_shared::id::{AgentId, TaskId};

        let proposal_id = ProposalId::new();
        repository
            .propose_change(ChangeProposal {
                id: proposal_id,
                task_id: TaskId::new(),
                agent_id: AgentId::new(),
                based_on_snapshot: snapshot.id,
                changes: vec![FileChange {
                    path: "notes.txt".into(),
                    old_hash: None,
                    new_content: b"kept".to_vec(),
                    change_type: ChangeType::Create,
                }],
                reasoning: "test".into(),
            })
            .await
            .unwrap();
        repository.commit(proposal_id).await.unwrap();
        assert_eq!(
            repository.read_file(Path::new("notes.txt")).await.unwrap(),
            b"kept"
        );
    }

    #[tokio::test]
    async fn a_snapshot_does_not_read_or_store_ignored_files() {
        use crate::repository::FilesystemRepository;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::create_dir_all(root.path().join(".git")).unwrap();
        std::fs::create_dir_all(root.path().join("target")).unwrap();
        std::fs::write(root.path().join("src/main.rs"), b"fn main() {}").unwrap();
        std::fs::write(root.path().join("notes.txt"), b"kept").unwrap();
        std::fs::write(root.path().join(".git/config"), b"vcs metadata").unwrap();
        std::fs::write(root.path().join("target/out.bin"), b"build output").unwrap();
        std::fs::write(root.path().join(".env"), b"SECRET=1").unwrap();

        let base =
            Arc::new(FilesystemRepository::try_create(root.path().to_path_buf(), None).unwrap());
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let repository = AgentIgnoreRepository::new(base, policy);

        let snapshot = repository.snapshot(&[]).await.unwrap();

        for path in [
            ".env",
            "target/out.bin",
            ".git/config",
            ".agentignore",
            ".koteli/store",
        ] {
            assert!(!snapshot.files.contains_key(path), "{path}");
        }
        assert!(snapshot.files.contains_key("src/main.rs"));

        let tree_dir = root.path().join(".koteli/store/trees/trees");
        let tree = std::fs::read_dir(tree_dir)
            .unwrap()
            .next()
            .expect("the snapshot wrote a tree")
            .unwrap()
            .path();
        let tree = std::fs::read_to_string(tree).unwrap();
        for path in [".env", "target/out.bin", ".git/config"] {
            assert!(!tree.contains(path), "{path} was stored in {tree}");
        }
        assert!(tree.contains("src/main.rs"), "{tree}");
        assert!(tree.contains("notes.txt"), "{tree}");
    }
}
