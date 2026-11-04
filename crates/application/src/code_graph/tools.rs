//! The code-graph chat tools: `find_symbol`, `find_references`, `call_graph`.
//!
//! Each call refreshes the project's index, lays the turn's own staged Rust
//! files over it, and answers in paths relative to the turn root.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{Tool, ToolConcurrency, ToolDef, ToolResult};
use koteli_semantic::{
    CallNode, Definition, Direction, FileSymbols, IndexView, MAX_CALL_DEPTH, NameOnly, SymbolKind,
    extract_rust,
};
use koteli_shared::error::RepoError;
use serde_json::{Value, json};
use tracing::info;

use super::{CodeGraphService, IndexStatus, PARSE_BUDGET};
use crate::chat_tools::paths::{root_prefix, to_inner, to_outer};

const FIND_SYMBOL: &str = "find_symbol";
const FIND_REFERENCES: &str = "find_references";
const CALL_GRAPH: &str = "call_graph";

const DEFAULT_RESULTS: usize = 50;
/// WHY: results go into the model's context; a common name can match
/// thousands of call sites.
const MAX_RESULTS: usize = 200;
const DEFAULT_NODES: usize = 60;
const MAX_NODES: usize = 200;
const MAX_NAME_CHARS: usize = 200;
/// Candidates listed when a call-graph name matches several functions.
const MAX_CANDIDATES_SHOWN: usize = 10;
/// Method names listed in one name-only summary.
const MAX_NAMES_SHOWN: usize = 8;

/// Definitions of the code-graph tools, identical wherever they are offered.
pub(crate) fn definitions() -> Vec<ToolDef> {
    vec![find_symbol_def(), find_references_def(), call_graph_def()]
}

/// The code-graph tools for one turn rooted at `turn_root`, reading its own
/// changes through `overlay`; empty when the turn root is outside the indexed
/// project.
pub(crate) fn turn_tools(
    service: &CodeGraphService,
    turn_root: &Path,
    overlay: Arc<WorkspaceRepository>,
) -> Vec<Arc<dyn Tool>> {
    let prefix = match root_prefix(service.root(), turn_root) {
        Ok(prefix) => prefix,
        Err(reason) => {
            info!("code-graph tools are not offered: {reason}");
            return Vec::new();
        }
    };
    let turn = Arc::new(TurnGraph {
        service: service.clone(),
        prefix,
        overlay,
    });
    vec![
        Arc::new(FindSymbol(turn.clone())),
        Arc::new(FindReferences(turn.clone())),
        Arc::new(CallGraph(turn)),
    ]
}

fn find_symbol_def() -> ToolDef {
    let kinds: Vec<_> = SymbolKind::ALL.iter().map(|kind| kind.as_str()).collect();
    ToolDef {
        name: FIND_SYMBOL.into(),
        description: "Find where Rust items are defined — functions, methods, structs, enums, \
            traits, types, consts, statics, modules, macros — using koteli's syntactic code index \
            of the project. Pass a name, Owner::name (e.g. Parser::new), or module::name for a \
            free item, and optionally a kind. Prefer this over grep to locate a definition."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "Item name; Owner::name for a method or associated item, module::name for a free item" },
                "kind": { "type": "string", "enum": kinds, "description": "Only definitions of this kind" },
                "max_results": { "type": "integer", "minimum": 1, "maximum": MAX_RESULTS, "default": DEFAULT_RESULTS }
            },
            "required": ["name"]
        }),
        is_destructive: false,
    }
}

fn find_references_def() -> ToolDef {
    ToolDef {
        name: FIND_REFERENCES.into(),
        description: "List the places that call a Rust function, method, or macro by name — \
            calls, method calls, and macro invocations — with the function each is written in, \
            from koteli's syntactic code index. Names are matched as written, so same-named items \
            are not told apart."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "The called name, without its owner" },
                "max_results": { "type": "integer", "minimum": 1, "maximum": MAX_RESULTS, "default": DEFAULT_RESULTS }
            },
            "required": ["name"]
        }),
        is_destructive: false,
    }
}

fn call_graph_def() -> ToolDef {
    ToolDef {
        name: CALL_GRAPH.into(),
        description: "Show who calls a Rust function or method (direction: callers) or what it \
            calls (callees), up to 3 levels deep, from koteli's syntactic code index. Each edge \
            says how it was matched: qualified (Owner::name or module::name), self method \
            (self.name() within the same type), import (a plain call to a name the scope \
            imports with use or a glob, matched in the module the import names, following \
            pub use re-exports), by name (any \
            other plain call), or macro, with a \
            candidate count when several definitions share the name. Method calls on any other \
            value are summarized per function, not listed: syntax cannot see the receiver's \
            type. Pass Owner::name or module::name when a name is shared."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "symbol": { "type": "string", "description": "Function name; Owner::name for a method, module::name for a free function" },
                "direction": { "type": "string", "enum": ["callers", "callees"] },
                "depth": { "type": "integer", "minimum": 1, "maximum": MAX_CALL_DEPTH, "default": 1 },
                "max_nodes": { "type": "integer", "minimum": 1, "maximum": MAX_NODES, "default": DEFAULT_NODES }
            },
            "required": ["symbol", "direction"]
        }),
        is_destructive: false,
    }
}

/// One turn's window onto the project's code graph.
struct TurnGraph {
    service: CodeGraphService,
    /// The turn root inside the project, `/`-joined; empty at the root.
    prefix: String,
    overlay: Arc<WorkspaceRepository>,
}

/// The turn's staged Rust files, keyed as the index names files.
#[derive(Default)]
struct TurnOverlay {
    files: BTreeMap<String, FileSymbols>,
    hidden: HashSet<String>,
}

impl TurnGraph {
    /// Answer from a fresh view that includes this turn's own changes.
    async fn query<R>(
        &self,
        answer: impl FnOnce(&IndexView<'_>, IndexStatus) -> R,
    ) -> Result<R, String> {
        let status = self
            .service
            .refresh()
            .await
            .map_err(|error| format!("the code index could not be refreshed: {error}"))?;
        let overlay = self.staged_overlay().await?;
        let index = self.service.read().await;
        let view = index.view(&overlay.files, &overlay.hidden);
        Ok(answer(&view, status))
    }

    /// This turn's staged Rust files, parsed.
    ///
    /// WHY: a turn that just wrote a function expects to find it. A file it
    /// deleted, or rewrote into something unparseable, hides the disk
    /// version rather than answering from stale content.
    async fn staged_overlay(&self) -> Result<TurnOverlay, String> {
        let staged = self
            .overlay
            .staged_paths()
            .map_err(|error| format!("could not read this turn's changes: {error}"))?;
        let mut sources = Vec::new();
        let mut hidden = HashSet::new();
        for path in staged
            .iter()
            .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        {
            let indexed = to_outer(&self.prefix, &path.to_string_lossy().replace('\\', "/"));
            match self.overlay.read_file(path).await {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(source) => sources.push((indexed, source)),
                    Err(_) => {
                        hidden.insert(indexed);
                    }
                },
                Err(RepoError::FileNotFound(_)) => {
                    hidden.insert(indexed);
                }
                Err(error) => return Err(format!("could not read {}: {error}", path.display())),
            }
        }
        let extracted = tokio::task::spawn_blocking(move || {
            sources
                .into_iter()
                .map(|(path, source)| (path, extract_rust(&source, PARSE_BUDGET).ok()))
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|error| format!("the indexing worker failed: {error}"))?;
        let mut overlay = TurnOverlay {
            hidden,
            ..TurnOverlay::default()
        };
        for (path, symbols) in extracted {
            match symbols {
                Some(symbols) => {
                    overlay.files.insert(path, symbols);
                }
                None => {
                    overlay.hidden.insert(path);
                }
            }
        }
        Ok(overlay)
    }

    /// `path` as this turn names it, or `None` outside its root.
    fn shown<'p>(&self, path: &'p str) -> Option<&'p str> {
        to_inner(&self.prefix, path)
    }
}

struct FindSymbol(Arc<TurnGraph>);
struct FindReferences(Arc<TurnGraph>);
struct CallGraph(Arc<TurnGraph>);

#[async_trait]
impl Tool for FindSymbol {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        find_symbol_def()
    }

    async fn call(&self, args: Value) -> ToolResult {
        let request = match (
            name_arg(&args, "name"),
            kind_arg(&args),
            limit_arg(&args, "max_results", DEFAULT_RESULTS, MAX_RESULTS),
        ) {
            (Ok(name), Ok(kind), Ok(limit)) => (name, kind, limit),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                return ToolResult::Error(error);
            }
        };
        let (name, kind, limit) = request;
        let turn = &self.0;
        into_result(
            turn.query(|view, status| {
                let found: Vec<_> = view
                    .find_symbol(&name, kind)
                    .into_iter()
                    .filter_map(|definition| {
                        turn.shown(definition.file).map(|path| (path, definition))
                    })
                    .collect();
                let mut lines = Vec::new();
                if found.is_empty() {
                    let kind = kind.map_or(String::new(), |kind| format!(" {}", kind.as_str()));
                    lines.push(format!(
                        "No{kind} definition named `{name}` in the code index. Items a macro \
                     generates are not indexed."
                    ));
                } else {
                    lines.push(format!(
                        "{} of `{name}`:",
                        count(found.len(), "definition", "definitions")
                    ));
                    lines.extend(found.iter().take(limit).map(|(path, definition)| {
                        format!(
                            "{path}:{}  {}  {}{}  {}",
                            definition.symbol.line,
                            definition.symbol.kind.as_str(),
                            definition.symbol.qualified_name(),
                            test_mark(definition),
                            definition.symbol.visibility.as_str()
                        )
                    }));
                    push_more(&mut lines, found.len(), limit, "max_results");
                }
                finish(lines, status)
            })
            .await,
        )
    }
}

#[async_trait]
impl Tool for FindReferences {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        find_references_def()
    }

    async fn call(&self, args: Value) -> ToolResult {
        let (name, limit) = match (
            name_arg(&args, "name"),
            limit_arg(&args, "max_results", DEFAULT_RESULTS, MAX_RESULTS),
        ) {
            (Ok(name), Ok(limit)) => (name, limit),
            (Err(error), _) | (_, Err(error)) => return ToolResult::Error(error),
        };
        let turn = &self.0;
        into_result(
            turn.query(|view, status| {
                let found: Vec<_> = view
                    .references(&name)
                    .into_iter()
                    .filter_map(|reference| {
                        turn.shown(reference.file).map(|path| (path, reference))
                    })
                    .collect();
                let mut lines = Vec::new();
                if found.is_empty() {
                    lines.push(format!(
                        "Nothing in the code index calls `{name}` by that name."
                    ));
                } else {
                    lines.push(format!(
                    "{} name `{name}` (matched as written; same-named items are not told apart):",
                    count(found.len(), "call site", "call sites")
                ));
                    lines.extend(found.iter().take(limit).map(|(path, reference)| {
                        let within = reference.caller.map_or_else(
                            || "outside any function".to_owned(),
                            |caller| {
                                format!(
                                    "in {}{}",
                                    caller.symbol.qualified_name(),
                                    test_mark(&caller)
                                )
                            },
                        );
                        format!(
                            "{path}:{}  {}  {within}",
                            reference.call.line,
                            reference.call.kind.as_str()
                        )
                    }));
                    push_more(&mut lines, found.len(), limit, "max_results");
                }
                finish(lines, status)
            })
            .await,
        )
    }
}

#[async_trait]
impl Tool for CallGraph {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        call_graph_def()
    }

    async fn call(&self, args: Value) -> ToolResult {
        let request = match (
            name_arg(&args, "symbol"),
            direction_arg(&args),
            limit_arg(&args, "depth", 1, MAX_CALL_DEPTH),
            limit_arg(&args, "max_nodes", DEFAULT_NODES, MAX_NODES),
        ) {
            (Ok(symbol), Ok(direction), Ok(depth), Ok(max_nodes)) => {
                (symbol, direction, depth, max_nodes)
            }
            (Err(error), ..) | (_, Err(error), ..) | (_, _, Err(error), _) | (.., Err(error)) => {
                return ToolResult::Error(error);
            }
        };
        let (symbol, direction, depth, max_nodes) = request;
        let turn = &self.0;
        let answer = turn
            .query(|view, status| {
                let roots: Vec<_> = view
                    .find_symbol(&symbol, None)
                    .into_iter()
                    .filter(|definition| definition.symbol.kind.is_callable())
                    .filter_map(|definition| {
                        turn.shown(definition.file).map(|path| (path, definition))
                    })
                    .collect();
                let (path, root) = match roots.as_slice() {
                    [] => {
                        return Ok(finish(
                            vec![format!(
                                "No function or method named `{symbol}` in the code index; \
                                 find_symbol lists what the index has."
                            )],
                            status,
                        ));
                    }
                    [only] => *only,
                    several => return Err(ambiguous(&symbol, several)),
                };
                let tree = view.call_graph(root, direction, depth, max_nodes);
                let (heading, empty) = match direction {
                    Direction::Callers => ("Callers of", "Nothing in the code index calls it."),
                    Direction::Callees => (
                        "Callees of",
                        "It calls nothing the code index can match to a definition.",
                    ),
                };
                let mut lines = vec![format!(
                    "{heading} {} ({path}:{}), {} deep; line numbers are call sites in the \
                     calling function's file:",
                    root.symbol.qualified_name(),
                    root.symbol.line,
                    count(depth, "level", "levels")
                )];
                let mut omitted = 0;
                render_nodes(turn, &tree.nodes, direction, 0, &mut lines, &mut omitted);
                push_name_only(&mut lines, &tree.name_only, direction, 0);
                if lines.len() == 1 && omitted == 0 {
                    lines.push(empty.into());
                }
                if omitted > 0 {
                    lines.push(format!(
                        "{} outside this turn's root {} not shown.",
                        count(omitted, "edge", "edges"),
                        if omitted == 1 { "is" } else { "are" }
                    ));
                }
                if tree.truncated {
                    lines.push(format!(
                        "The tree stopped at {max_nodes} nodes; raise max_nodes (up to \
                         {MAX_NODES}) or ask a narrower question."
                    ));
                }
                Ok(finish(lines, status))
            })
            .await;
        match answer {
            Ok(Ok(text)) => ToolResult::Text(text),
            Ok(Err(error)) | Err(error) => ToolResult::Error(error),
        }
    }
}

fn render_nodes(
    turn: &TurnGraph,
    nodes: &[CallNode<'_>],
    direction: Direction,
    depth: usize,
    lines: &mut Vec<String>,
    omitted: &mut usize,
) {
    for node in nodes {
        let indent = "  ".repeat(depth);
        let path = turn.shown(node.symbol.file);
        match path {
            Some(path) => lines.push(node_line(turn, node, &indent, path)),
            // WHY a placeholder: functions inside the root beyond one outside
            // it are still this turn's to see; the outside one's name and
            // path are not.
            None if reaches_root(turn, &node.children) => {
                lines.push(format!("{indent}- (outside this turn's root)"));
            }
            None => {
                *omitted += subtree_size(node);
                continue;
            }
        }
        render_nodes(turn, &node.children, direction, depth + 1, lines, omitted);
        if path.is_some() {
            push_name_only(lines, &node.name_only, direction, depth + 1);
        }
    }
}

/// One listed edge: the function, where it is, and how its call was matched.
fn node_line(turn: &TurnGraph, node: &CallNode<'_>, indent: &str, path: &str) -> String {
    let mut how = node.provenance.describe().to_owned();
    // WHY: a call written outside the root keeps its line to itself.
    if turn.shown(node.call_file).is_some() {
        how.push_str(&format!("; line {}", node.call_line));
    }
    if node.candidates > 1 {
        how.push_str(&format!(", {} candidates", node.candidates));
    }
    if node.sites > 1 {
        how.push_str(&format!(", {} calls", node.sites));
    }
    let repeated = if node.repeated {
        " (repeated above)"
    } else {
        ""
    };
    format!(
        "{indent}- {}{}  {path}:{}  [{how}]{repeated}",
        node.symbol.symbol.qualified_name(),
        test_mark(&node.symbol),
        node.symbol.symbol.line,
    )
}

/// Whether any of `nodes`, or anything below them, is inside the turn root.
fn reaches_root(turn: &TurnGraph, nodes: &[CallNode<'_>]) -> bool {
    nodes
        .iter()
        .any(|node| turn.shown(node.symbol.file).is_some() || reaches_root(turn, &node.children))
}

/// Edges in the tree below and including `node`.
fn subtree_size(node: &CallNode<'_>) -> usize {
    1 + node.children.iter().map(subtree_size).sum::<usize>()
}

/// One line summing up the name-only edges of the function one level up.
///
/// WHY a summary: `.len()` or `.get()` matches every same-named method in
/// the project while usually calling the standard library's; listing each
/// would bury the edges syntax can vouch for.
fn push_name_only(
    lines: &mut Vec<String>,
    summary: &NameOnly<'_>,
    direction: Direction,
    depth: usize,
) {
    if summary.is_empty() {
        return;
    }
    let mut names: Vec<_> = summary
        .names
        .iter()
        .take(MAX_NAMES_SHOWN)
        .map(|name| format!(".{name}()"))
        .collect();
    let unlisted = summary.names.len().saturating_sub(MAX_NAMES_SHOWN);
    if unlisted > 0 {
        names.push(format!("and {unlisted} more"));
    }
    let names = names.join(", ");
    let line = match direction {
        Direction::Callers => format!(
            "+ {} {names} on a value whose type syntax cannot see: matched by method name \
             only, and {} in the index {} that name (find_references lists these calls)",
            if summary.functions == 1 {
                "1 caller calls".to_owned()
            } else {
                format!("{} callers call", summary.functions)
            },
            count(summary.candidates, "method", "methods"),
            if summary.candidates == 1 {
                "has"
            } else {
                "have"
            },
        ),
        Direction::Callees => format!(
            "+ method calls matched by name only ({names}) could reach {} in the index, or \
             methods outside it; the receivers' types decide",
            count(summary.functions, "method", "methods"),
        ),
    };
    lines.push(format!("{}{line}", "  ".repeat(depth)));
}

/// Marks test code where a definition is listed.
fn test_mark(definition: &Definition<'_>) -> &'static str {
    if definition.is_test() { " (test)" } else { "" }
}

fn ambiguous(symbol: &str, candidates: &[(&str, Definition<'_>)]) -> String {
    let shown: Vec<_> = candidates
        .iter()
        .take(MAX_CANDIDATES_SHOWN)
        .map(|(path, definition)| {
            format!(
                "{} ({path}:{})",
                definition.symbol.qualified_name(),
                definition.symbol.line
            )
        })
        .collect();
    let more = candidates.len().saturating_sub(MAX_CANDIDATES_SHOWN);
    let more = if more > 0 {
        format!(", and {more} more")
    } else {
        String::new()
    };
    format!(
        "`{symbol}` names {} functions; pass one as Owner::name or module::name: {}{more}",
        candidates.len(),
        shown.join(", ")
    )
}

fn into_result(answer: Result<String, String>) -> ToolResult {
    match answer {
        Ok(text) => ToolResult::Text(text),
        Err(error) => ToolResult::Error(error),
    }
}

/// Close an answer with what the index covered.
fn finish(mut lines: Vec<String>, status: IndexStatus) -> String {
    let mut coverage = format!(
        "(Syntactic index of {}.",
        count(status.files, "Rust file", "Rust files")
    );
    if status.skipped > 0 {
        coverage.push_str(&format!(
            " {} could not be indexed: too large, unreadable, or too slow to parse.",
            count(status.skipped, "file", "files")
        ));
    }
    if status.truncated {
        coverage.push_str(" The project has more files than the index holds.");
    }
    coverage.push(')');
    lines.push(coverage);
    lines.join("\n")
}

fn push_more(lines: &mut Vec<String>, found: usize, limit: usize, parameter: &str) {
    if found > limit {
        lines.push(format!(
            "… and {} more; raise {parameter} (up to {MAX_RESULTS}) to see them.",
            found - limit
        ));
    }
}

fn count(value: usize, one: &str, many: &str) -> String {
    format!("{value} {}", if value == 1 { one } else { many })
}

fn name_arg(args: &Value, key: &str) -> Result<String, String> {
    let name = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("`{key}` must be a non-empty name"))?;
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "`{key}` is longer than {MAX_NAME_CHARS} characters"
        ));
    }
    Ok(name.to_owned())
}

fn kind_arg(args: &Value) -> Result<Option<SymbolKind>, String> {
    match args.get("kind") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .and_then(|kind| SymbolKind::parse(&kind.trim().to_lowercase()))
            .map(Some)
            .ok_or_else(|| {
                let kinds: Vec<_> = SymbolKind::ALL.iter().map(|kind| kind.as_str()).collect();
                format!("`kind` must be one of: {}", kinds.join(", "))
            }),
    }
}

fn direction_arg(args: &Value) -> Result<Direction, String> {
    match args.get("direction").and_then(Value::as_str).map(str::trim) {
        Some("callers") => Ok(Direction::Callers),
        Some("callees") => Ok(Direction::Callees),
        _ => Err("`direction` must be \"callers\" or \"callees\"".into()),
    }
}

fn limit_arg(args: &Value, key: &str, default: usize, max: usize) -> Result<usize, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .filter(|limit| (1..=max).contains(limit))
            .ok_or_else(|| format!("`{key}` must be an integer from 1 to {max}")),
    }
}
