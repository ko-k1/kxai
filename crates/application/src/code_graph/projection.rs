//! A code map of a task's files, projected from the code graph for the
//! worker that edits them.
//!
//! WHY: a worker otherwise sees its files in isolation and spends tool rounds
//! finding who calls what it changes. The graph answers that
//! deterministically, so the system compiles the answer into the worker's
//! context instead of leaving the model to rediscover it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use koteli_semantic::{CallNode, CallTree, Definition, Direction, IndexView, NameOnly};

use super::{CodeGraphService, IndexStatus};

/// Largest code map, in bytes.
///
/// WHY: the map is a hint beside files of up to 1 MiB; it must stay small
/// next to them so it never crowds out the source it summarizes.
pub(crate) const MAX_CODE_MAP_BYTES: usize = 16 * 1024;

/// Room kept for the closing notes on what the map does not cover.
const NOTES_RESERVE: usize = 512;

/// Levels of callers listed above each definition.
const CALLER_DEPTH: usize = 1;

/// Levels of callees listed below each definition.
///
/// WHY one more than callers: an edit must keep working with what it calls,
/// often through a helper, while its callers only need the contract kept.
const CALLEE_DEPTH: usize = 2;

/// Most edges one call tree lists.
const MAX_NODES: usize = 40;

/// Longest a worker's creation waits for the index to refresh.
///
/// WHY short: the runtime builds a behavior inline in its dispatch loop, so
/// every moment spent here holds up every other task, cancellation, and
/// command. A warm refresh is a stat walk and fits easily; the first index
/// after a daemon start does not, and finishes in the background instead.
pub(crate) const REFRESH_WAIT: Duration = Duration::from_secs(1);

/// Most source lines a signature spans before it is cut.
///
/// WHY 12: rustfmt puts each parameter of a long signature on its own line,
/// and a header without its return type misstates the contract.
const MAX_SIGNATURE_LINES: usize = 12;

const PREAMBLE: &str = "Code map of this task's Rust files, from koteli's syntactic index. Each \
edge says how its call was matched (qualified, self method, by name, macro); \"N candidates\" \
means same-named definitions could not be told apart. Calls through other values' methods are \
matched by name only and summed up. Macros, trait dispatch, and imports are not resolved, so \
an unlisted caller is not proof that none exists.";

impl CodeGraphService {
    /// The code map of `targets`, relative `/`-separated paths, or `None`
    /// when none of them is Rust source.
    ///
    /// Never fails: when the index cannot be brought up to date in time, the
    /// map says so instead, since the worker can still read its files.
    pub async fn code_map(&self, targets: &[String]) -> Option<String> {
        self.code_map_within(targets, REFRESH_WAIT).await
    }

    pub(crate) async fn code_map_within(
        &self,
        targets: &[String],
        wait: Duration,
    ) -> Option<String> {
        let rust: Vec<&str> = targets
            .iter()
            .map(String::as_str)
            .filter(|path| path.ends_with(".rs"))
            .collect();
        if rust.is_empty() {
            return None;
        }
        let freshness = match self.refresh_within(wait).await {
            Ok(freshness) => freshness,
            Err(reason) => return Some(format!("code map unavailable: {reason}")),
        };
        let index = self.read().await;
        if freshness == Freshness::Pending && index.is_empty() {
            return Some(
                "code map unavailable: the project's code index is still being built".to_owned(),
            );
        }
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let trees = TargetTrees::collect(&view, &rust);
        let sources = read_sources(self.root(), trees.neighbor_files()).await;
        Some(trees.render(&sources, freshness))
    }

    /// Refresh the index, waiting at most `wait` for it.
    ///
    /// WHY spawned: a refresh cut off by the wait keeps running, so the
    /// index a slow first build started is ready for the next task instead
    /// of being thrown away.
    pub(super) async fn refresh_within(&self, wait: Duration) -> Result<Freshness, String> {
        let graph = self.clone();
        let refresh = tokio::spawn(async move { graph.refresh().await });
        match tokio::time::timeout(wait, refresh).await {
            Ok(Ok(Ok(status))) => Ok(Freshness::Fresh(status)),
            Ok(Ok(Err(error))) => Err(error.to_string()),
            Ok(Err(error)) => Err(format!("the refresh task failed: {error}")),
            Err(_) => Ok(Freshness::Pending),
        }
    }
}

/// How current the index a map is drawn from is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Freshness {
    /// Refreshed for this map.
    Fresh(IndexStatus),
    /// A refresh is still running; the map uses the index as it stood.
    Pending,
}

/// The call trees around each definition in the target files.
struct TargetTrees<'a> {
    targets: Vec<(&'a str, Option<Vec<DefinitionTrees<'a>>>)>,
}

struct DefinitionTrees<'a> {
    definition: Definition<'a>,
    callers: CallTree<'a>,
    callees: CallTree<'a>,
}

impl<'a> TargetTrees<'a> {
    fn collect(view: &IndexView<'a>, targets: &[&'a str]) -> Self {
        let targets = targets
            .iter()
            .map(|&path| {
                let definitions = view.definitions_in(path).map(|definitions| {
                    definitions
                        .into_iter()
                        .filter(|definition| {
                            definition.symbol.kind.is_callable() && !definition.is_test()
                        })
                        .map(|definition| DefinitionTrees {
                            definition,
                            callers: view.call_graph(
                                definition,
                                Direction::Callers,
                                CALLER_DEPTH,
                                MAX_NODES,
                            ),
                            callees: view.call_graph(
                                definition,
                                Direction::Callees,
                                CALLEE_DEPTH,
                                MAX_NODES,
                            ),
                        })
                        .collect()
                });
                (path, definitions)
            })
            .collect();
        Self { targets }
    }

    /// Files holding a listed definition outside the target files, whose
    /// signatures the map quotes.
    fn neighbor_files(&self) -> BTreeSet<String> {
        let targets: HashSet<&str> = self.targets.iter().map(|(path, _)| *path).collect();
        let mut files = BTreeSet::new();
        for trees in self.targets.iter().filter_map(|(_, trees)| trees.as_ref()) {
            for tree in trees
                .iter()
                .flat_map(|trees| [&trees.callers, &trees.callees])
            {
                collect_files(&tree.nodes, &targets, &mut files);
            }
        }
        files
    }

    fn render(&self, sources: &HashMap<String, Vec<String>>, freshness: Freshness) -> String {
        let mut map = Budgeted::new(PREAMBLE);
        for (path, trees) in &self.targets {
            let Some(trees) = trees else {
                map.push(vec![format!(
                    "\n## {path}\nnot in the code index: new, unparsable, or excluded"
                )]);
                continue;
            };
            let blocks: Vec<_> = trees
                .iter()
                .filter(|trees| {
                    !trees.callers.nodes.is_empty()
                        || !trees.callees.nodes.is_empty()
                        || !trees.callers.name_only.is_empty()
                        || !trees.callees.name_only.is_empty()
                })
                .map(|trees| render_definition(trees, path, sources))
                .collect();
            if blocks.is_empty() {
                map.push(vec![format!(
                    "\n## {path}\nno calls in or out of this file were found"
                )]);
                continue;
            }
            map.push(vec![format!("\n## {path}")]);
            for block in blocks {
                map.push(block);
            }
        }
        map.finish(freshness)
    }
}

fn collect_files(nodes: &[CallNode<'_>], targets: &HashSet<&str>, files: &mut BTreeSet<String>) {
    for node in nodes {
        if !targets.contains(node.symbol.file) {
            files.insert(node.symbol.file.to_owned());
        }
        collect_files(&node.children, targets, files);
    }
}

/// The lines of each file in `files`, read off the async runtime; a file that
/// cannot be read is left out, and its definitions go unquoted.
async fn read_sources(root: &Path, files: BTreeSet<String>) -> HashMap<String, Vec<String>> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .filter_map(|file| {
                let source = std::fs::read_to_string(root.join(&file)).ok()?;
                Some((file, source.lines().map(str::to_owned).collect()))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn render_definition(
    trees: &DefinitionTrees<'_>,
    target: &str,
    sources: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    let symbol = trees.definition.symbol;
    let mut lines = vec![format!(
        "{} (line {})",
        symbol.qualified_name(),
        symbol.line
    )];
    for (heading, tree) in [("called by", &trees.callers), ("calls", &trees.callees)] {
        let mut listed = Vec::new();
        let tests = render_nodes(&tree.nodes, tree.direction, target, sources, 2, &mut listed);
        push_name_only(&mut listed, &tree.name_only, tree.direction, 2);
        if tests > 0 {
            let noun = if tests == 1 { "function" } else { "functions" };
            listed.push(format!("    + {tests} test {noun}, not listed"));
        }
        if tree.truncated {
            listed.push("    + more edges than the map lists".to_owned());
        }
        if !listed.is_empty() {
            lines.push(format!("  {heading}:"));
            lines.extend(listed);
        }
    }
    lines
}

/// Lists `nodes` and their children; returns the test functions left out.
fn render_nodes(
    nodes: &[CallNode<'_>],
    direction: Direction,
    target: &str,
    sources: &HashMap<String, Vec<String>>,
    depth: usize,
    lines: &mut Vec<String>,
) -> usize {
    let mut tests = 0;
    for node in nodes {
        // WHY: tests exercise a definition; they are not part of the contract
        // an edit must keep, and they would crowd out the callers that are.
        if node.symbol.is_test() {
            tests += 1;
            continue;
        }
        lines.push(node_line(node, target, sources, &"  ".repeat(depth)));
        tests += render_nodes(&node.children, direction, target, sources, depth + 1, lines);
        push_name_only(lines, &node.name_only, direction, depth + 1);
    }
    tests
}

fn node_line(
    node: &CallNode<'_>,
    target: &str,
    sources: &HashMap<String, Vec<String>>,
    indent: &str,
) -> String {
    let symbol = node.symbol.symbol;
    let mut how = node.provenance.describe().to_owned();
    if node.candidates > 1 {
        how.push_str(&format!(", {} candidates", node.candidates));
    }
    let place = if node.symbol.file == target {
        format!("line {}", symbol.line)
    } else {
        format!("{}:{}", node.symbol.file, symbol.line)
    };
    let tail = if node.repeated {
        " (listed above)".to_owned()
    } else if node.symbol.file == target {
        // WHY: the file itself is in the worker's context.
        String::new()
    } else {
        signature(sources.get(node.symbol.file), symbol.line, symbol.end_line)
            .map(|signature| format!(": `{signature}`"))
            .unwrap_or_default()
    };
    format!(
        "{indent}- {}  {place}  [{how}]{tail}",
        symbol.qualified_name()
    )
}

/// The definition's header — its source up to the body — on one line.
fn signature(lines: Option<&Vec<String>>, line: usize, end_line: usize) -> Option<String> {
    let lines = lines?;
    let last = end_line.min(line + MAX_SIGNATURE_LINES - 1);
    let mut header = String::new();
    let mut complete = false;
    for text in lines.get(line.checked_sub(1)?..last.min(lines.len()))? {
        let (head, done) = match text.find(['{', ';']) {
            Some(end) => (&text[..end], true),
            None => (text.as_str(), false),
        };
        header.push_str(head.trim());
        header.push(' ');
        if done {
            complete = true;
            break;
        }
    }
    if !complete {
        header.push('…');
    }
    // WHY: a header wrapped over lines joins as `f( a, b, )`; rustfmt's
    // one-line form is what the model would write.
    let header = header
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("( ", "(")
        .replace(", )", ")")
        .replace(" )", ")");
    (!header.is_empty()).then_some(header)
}

fn push_name_only(
    lines: &mut Vec<String>,
    summary: &NameOnly<'_>,
    direction: Direction,
    depth: usize,
) {
    if summary.is_empty() {
        return;
    }
    let names: Vec<_> = summary
        .names
        .iter()
        .map(|name| format!(".{name}()"))
        .collect();
    let line = match direction {
        Direction::Callers => format!(
            "+ {} {} on some value: matched by method name only",
            if summary.functions == 1 {
                "1 caller calls".to_owned()
            } else {
                format!("{} callers call", summary.functions)
            },
            names.join(", ")
        ),
        Direction::Callees => format!("+ method calls matched by name only: {}", names.join(", ")),
    };
    lines.push(format!("{}{line}", "  ".repeat(depth)));
}

/// Blocks of lines kept whole until the byte budget runs out.
struct Budgeted {
    text: String,
    omitted: usize,
}

impl Budgeted {
    fn new(preamble: &str) -> Self {
        Self {
            text: preamble.to_owned(),
            omitted: 0,
        }
    }

    fn push(&mut self, block: Vec<String>) {
        let block = block.join("\n");
        // WHY whole blocks: half a definition's edges reads as all of them.
        if self.omitted > 0
            || self.text.len() + block.len() + 1 > MAX_CODE_MAP_BYTES - NOTES_RESERVE
        {
            self.omitted += 1;
            return;
        }
        self.text.push('\n');
        self.text.push_str(&block);
    }

    fn finish(mut self, freshness: Freshness) -> String {
        let mut notes = Vec::new();
        let status = match freshness {
            Freshness::Fresh(status) => status,
            Freshness::Pending => {
                notes.push(
                    "the index was still refreshing; entries may not reflect recent edits"
                        .to_owned(),
                );
                IndexStatus::default()
            }
        };
        if self.omitted > 0 {
            notes.push(format!(
                "{} more entries omitted at the code map's {} KiB limit",
                self.omitted,
                MAX_CODE_MAP_BYTES / 1024
            ));
        }
        if status.skipped > 0 {
            notes.push(format!(
                "{} project files could not be indexed; their calls are missing",
                status.skipped
            ));
        }
        if status.truncated {
            notes.push("the index stopped at its file limit; some files are missing".to_owned());
        }
        for note in notes {
            self.text.push_str("\nnot covered: ");
            self.text.push_str(&note);
        }
        self.text
    }
}

#[cfg(test)]
mod tests;
