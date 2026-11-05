//! A code graph over many files: definitions, references, and call edges.
//!
//! Every edge says how it was matched ([`EdgeProvenance`]) and how many
//! definitions its call could reach. Syntax alone cannot tell which `name` a
//! call reaches when several definitions share it, so the graph reports its
//! candidates instead of choosing one — and calls matched by method name
//! alone are summarized, not listed, because most of them reach a method
//! outside the project that happens to share a name with one inside it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path};

use crate::symbols::{
    CallKind, CallSite, Definition, FileSymbols, Import, SymbolKind, SymbolTable, Visibility,
};

mod modules;

pub use modules::{ModuleEdge, ModuleNode};

/// Deepest call tree [`IndexView::call_graph`] builds.
pub const MAX_CALL_DEPTH: usize = 3;

/// Most `pub use` declarations followed from an import to a definition.
///
/// WHY: re-exports may form long chains or cycles in untrusted source, and a
/// chain longer than this is rare enough that matching by name serves better.
const MAX_REEXPORT_HOPS: usize = 4;

/// What identifies a file's indexed contents, so a caller can tell when the
/// file must be extracted again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileStamp {
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch; 0 when unknown.
    pub modified: u128,
}

/// Extraction results for many files, keyed by `/`-separated relative path.
#[derive(Debug, Default)]
pub struct CodeIndex {
    files: BTreeMap<String, IndexedFile>,
    /// Crate names as code spells them (`koteli_core`), each with the path
    /// of its root file (`crates/core/src/lib.rs`).
    crates: BTreeMap<String, String>,
    /// Dependencies a crate renames, by the crate's `src/` directory with
    /// its slash: each name its code uses with the renamed crate's root file.
    aliases: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug)]
struct IndexedFile {
    stamp: FileStamp,
    symbols: FileSymbols,
}

impl CodeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The stamp `path` was indexed with, if it is indexed.
    pub fn stamp(&self, path: &str) -> Option<FileStamp> {
        self.files.get(path).map(|file| file.stamp)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// Every indexed file with its stamp and symbols, by path.
    pub fn entries(&self) -> impl Iterator<Item = (&str, FileStamp, &FileSymbols)> {
        self.files
            .iter()
            .map(|(path, file)| (path.as_str(), file.stamp, &file.symbols))
    }

    /// Index `symbols` for `path`, replacing what was there.
    pub fn insert(&mut self, path: String, stamp: FileStamp, symbols: FileSymbols) {
        self.files.insert(path, IndexedFile { stamp, symbols });
    }

    /// Forget `path`; returns whether it was indexed.
    pub fn remove(&mut self, path: &str) -> bool {
        self.files.remove(path).is_some()
    }

    /// Name the crates paths may start with: each crate name as code spells
    /// it, with the path of its root file. A path through a crate name then
    /// reaches that root's top-level items and what it re-exports.
    ///
    /// WHY told, not found: syntax alone cannot tell which files make a
    /// crate or what it is called; that is in the manifests.
    pub fn set_crates(&mut self, crates: BTreeMap<String, String>) {
        self.crates = crates;
    }

    pub fn crates(&self) -> &BTreeMap<String, String> {
        &self.crates
    }

    /// Name the dependencies each crate renames (`kc = { package = "…" }`):
    /// by the crate's `src/` directory with its slash (`crates/app/src/`),
    /// each name its code uses with the renamed crate's root file. In that
    /// crate's files a path through the name reaches that root, before any
    /// crate of the same name.
    ///
    /// WHY per crate: a rename holds only in the crate whose manifest
    /// declares it.
    pub fn set_aliases(&mut self, aliases: BTreeMap<String, BTreeMap<String, String>>) {
        self.aliases = aliases;
    }

    pub fn aliases(&self) -> &BTreeMap<String, BTreeMap<String, String>> {
        &self.aliases
    }

    /// The index as one reader sees it: `overlay` files replace or add to
    /// the indexed ones, and `hidden` paths are left out.
    ///
    /// WHY: a chat turn's own uncommitted edits must answer its questions,
    /// while other turns keep seeing the files on disk.
    pub fn view<'a>(
        &'a self,
        overlay: &'a BTreeMap<String, FileSymbols>,
        hidden: &'a HashSet<String>,
    ) -> IndexView<'a> {
        let base = self
            .files
            .iter()
            .filter(|(path, _)| !hidden.contains(*path) && !overlay.contains_key(*path))
            .map(|(path, file)| (path.as_str(), &file.symbols));
        let files: BTreeMap<&str, &FileSymbols> = base
            .chain(
                overlay
                    .iter()
                    .map(|(path, symbols)| (path.as_str(), symbols)),
            )
            .collect();
        let table = SymbolTable::from_files(files.iter().map(|(path, symbols)| (*path, *symbols)));
        let mut exports: HashMap<&str, Vec<(&str, &Import)>> = HashMap::new();
        for (path, symbols) in &files {
            for import in &symbols.imports {
                if import.visibility != Visibility::Private {
                    exports
                        .entry(import.name.as_str())
                        .or_default()
                        .push((*path, import));
                }
            }
        }
        IndexView {
            files,
            table,
            exports,
            crates: &self.crates,
            aliases: &self.aliases,
        }
    }
}

/// A consistent read of a [`CodeIndex`] and any overlay.
pub struct IndexView<'a> {
    files: BTreeMap<&'a str, &'a FileSymbols>,
    table: SymbolTable<'a>,
    /// Re-exports (`pub use`) by the name they export, `*` for globs, with
    /// the file declaring each.
    exports: HashMap<&'a str, Vec<(&'a str, &'a Import)>>,
    /// See [`CodeIndex::set_crates`].
    crates: &'a BTreeMap<String, String>,
    /// See [`CodeIndex::set_aliases`].
    aliases: &'a BTreeMap<String, BTreeMap<String, String>>,
}

/// One call site naming a queried name.
#[derive(Clone, Copy, Debug)]
pub struct Reference<'a> {
    pub file: &'a str,
    pub call: &'a CallSite,
    /// The function the call is written in.
    pub caller: Option<Definition<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    /// Functions that call the root.
    Callers,
    /// Functions the root calls.
    Callees,
}

/// How a call edge was matched to its definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EdgeProvenance {
    /// `Owner::name(..)` or `module::name(..)`, matched against definitions
    /// the qualifier names.
    Qualified,
    /// `self.name(..)`, matched against the calling type's own methods.
    SelfMethod,
    /// A plain `name(..)` whose name the calling scope imports with `use`,
    /// matched against free functions of the imported name in the module
    /// the import's path names.
    Imported,
    /// A plain `name(..)`, matched against free functions of that name.
    ByName,
    /// `receiver.name(..)`, matched by method name alone: the receiver's type
    /// decides, and syntax does not know it.
    NameOnly,
    /// `name!(..)`, matched against `macro_rules!` definitions.
    Macro,
}

impl EdgeProvenance {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Qualified => "qualified",
            Self::SelfMethod => "self method",
            Self::Imported => "import",
            Self::ByName => "by name",
            Self::NameOnly => "method name only",
            Self::Macro => "macro",
        }
    }
}

/// One edge of a call tree: the function at the far end and where the call
/// is written.
#[derive(Debug)]
pub struct CallNode<'a> {
    /// The caller for [`Direction::Callers`], the callee for
    /// [`Direction::Callees`].
    pub symbol: Definition<'a>,
    pub provenance: EdgeProvenance,
    /// Definitions the call could reach; more than one means the index
    /// could not tell them apart.
    pub candidates: usize,
    pub call_file: &'a str,
    /// Line of the first call along this edge.
    pub call_line: usize,
    /// Calls along this edge, when one function calls the other repeatedly.
    pub sites: usize,
    pub children: Vec<CallNode<'a>>,
    /// This node's own name-only edges, summarized.
    pub name_only: NameOnly<'a>,
    /// Already expanded elsewhere in this tree, so not expanded again.
    pub repeated: bool,
}

/// Edges matched by method name alone, summarized instead of listed.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct NameOnly<'a> {
    /// Functions at the far end: callers for [`Direction::Callers`],
    /// same-named methods for [`Direction::Callees`].
    pub functions: usize,
    /// The method names called, sorted and distinct.
    pub names: Vec<&'a str>,
    /// The most same-named methods any one of these calls could reach.
    pub candidates: usize,
}

impl NameOnly<'_> {
    pub fn is_empty(&self) -> bool {
        self.functions == 0
    }
}

#[derive(Debug)]
pub struct CallTree<'a> {
    pub root: Definition<'a>,
    pub direction: Direction,
    pub nodes: Vec<CallNode<'a>>,
    /// The root's own name-only edges, summarized.
    pub name_only: NameOnly<'a>,
    /// The node budget ran out before the tree was complete.
    pub truncated: bool,
}

/// A call edge before it joins a tree.
struct Edge<'a> {
    other: Definition<'a>,
    provenance: EdgeProvenance,
    candidates: usize,
    call_name: &'a str,
    call_file: &'a str,
    call_line: usize,
    sites: usize,
}

struct Walk<'a> {
    seen: HashSet<(&'a str, usize)>,
    budget: usize,
    truncated: bool,
}

impl<'a> IndexView<'a> {
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Every definition in `file`, in line order; `None` when the view does
    /// not hold the file.
    pub fn definitions_in(&self, file: &str) -> Option<Vec<Definition<'a>>> {
        let (&file, symbols) = self.files.get_key_value(file)?;
        let mut found: Vec<_> = symbols
            .definitions
            .iter()
            .enumerate()
            .map(|(index, symbol)| Definition {
                file,
                index,
                symbol,
            })
            .collect();
        found.sort_by_key(|definition| definition.symbol.line);
        Some(found)
    }

    /// Definitions matching `query` — `name`, `Owner::name`, or
    /// `module::name` — and `kind` when given, in path then line order.
    pub fn find_symbol(&self, query: &str, kind: Option<SymbolKind>) -> Vec<Definition<'a>> {
        // WHY only the segment before the name: owners and modules are
        // matched by name, as call sites are; a leading `::` qualifies nothing.
        let (qualifier, name) = match query.rsplit_once("::") {
            Some((path, name)) => (
                path.rsplit("::")
                    .next()
                    .filter(|segment| !segment.is_empty()),
                name,
            ),
            None => (None, query),
        };
        let mut found: Vec<_> = self
            .table
            .lookup(name)
            .iter()
            .copied()
            .filter(|definition| {
                qualifier.is_none_or(|qualifier| qualified_by(definition, qualifier, self.crates))
            })
            .filter(|definition| kind.is_none_or(|kind| definition.symbol.kind == kind))
            .collect();
        found.sort_by_key(|definition| (definition.file, definition.symbol.line));
        found
    }

    /// Every call site naming `name`, in path then line order.
    pub fn references(&self, name: &str) -> Vec<Reference<'a>> {
        self.files
            .iter()
            .flat_map(|(file, symbols)| {
                symbols
                    .calls
                    .iter()
                    .filter(move |call| call.name == name)
                    .map(move |call| Reference {
                        file,
                        call,
                        caller: caller(file, symbols, call),
                    })
            })
            .collect()
    }

    /// The call tree around `root`, `depth` edges deep (at most
    /// [`MAX_CALL_DEPTH`]), listing at most `max_nodes` nodes. A function
    /// reached twice is shown again but not expanded again, which also cuts
    /// cycles. Name-only edges are summarized on the node they leave from
    /// and take no part of the budget.
    pub fn call_graph(
        &self,
        root: Definition<'a>,
        direction: Direction,
        depth: usize,
        max_nodes: usize,
    ) -> CallTree<'a> {
        let mut walk = Walk {
            seen: HashSet::from([root.key()]),
            budget: max_nodes,
            truncated: false,
        };
        let (nodes, name_only) =
            self.expand(root, direction, depth.clamp(1, MAX_CALL_DEPTH), &mut walk);
        CallTree {
            root,
            direction,
            nodes,
            name_only,
            truncated: walk.truncated,
        }
    }

    fn expand(
        &self,
        from: Definition<'a>,
        direction: Direction,
        depth: usize,
        walk: &mut Walk<'a>,
    ) -> (Vec<CallNode<'a>>, NameOnly<'a>) {
        let mut nodes = Vec::new();
        let mut name_only = NameOnlyTally::default();
        for edge in self.edges(from, direction) {
            if edge.provenance == EdgeProvenance::NameOnly {
                name_only.add(&edge);
                continue;
            }
            if walk.budget == 0 {
                walk.truncated = true;
                continue;
            }
            walk.budget -= 1;
            let repeated = !walk.seen.insert(edge.other.key());
            let (children, child_name_only) = if repeated || depth <= 1 {
                (Vec::new(), NameOnly::default())
            } else {
                self.expand(edge.other, direction, depth - 1, walk)
            };
            nodes.push(CallNode {
                symbol: edge.other,
                provenance: edge.provenance,
                candidates: edge.candidates,
                call_file: edge.call_file,
                call_line: edge.call_line,
                sites: edge.sites,
                children,
                name_only: child_name_only,
                repeated,
            });
        }
        (nodes, name_only.finish())
    }

    /// Edges into or out of `symbol`, one per function at the far end.
    fn edges(&self, symbol: Definition<'a>, direction: Direction) -> Vec<Edge<'a>> {
        let mut edges: Vec<Edge<'a>> = Vec::new();
        match direction {
            Direction::Callers => {
                let names = self.exported_as(&symbol.symbol.name);
                for (file, symbols) in &self.files {
                    for call in symbols.calls.iter().filter(|call| {
                        names.contains(call.name.as_str()) || aliases(symbols, call, &names)
                    }) {
                        let Some(caller) = caller(file, symbols, call) else {
                            continue;
                        };
                        if let Some((targets, provenance)) = self.resolve(file, call)
                            && targets.iter().any(|target| target.key() == symbol.key())
                        {
                            merge(
                                &mut edges,
                                Edge {
                                    other: caller,
                                    provenance,
                                    candidates: targets.len(),
                                    call_name: &call.name,
                                    call_file: file,
                                    call_line: call.line,
                                    sites: 1,
                                },
                            );
                        }
                    }
                }
            }
            Direction::Callees => {
                let Some(symbols) = self.files.get(symbol.file) else {
                    return edges;
                };
                for call in symbols
                    .calls
                    .iter()
                    .filter(|call| call.caller == Some(symbol.index))
                {
                    let Some((targets, provenance)) = self.resolve(symbol.file, call) else {
                        continue;
                    };
                    let candidates = targets.len();
                    for target in targets {
                        merge(
                            &mut edges,
                            Edge {
                                other: target,
                                provenance,
                                candidates,
                                call_name: &call.name,
                                call_file: symbol.file,
                                call_line: call.line,
                                sites: 1,
                            },
                        );
                    }
                }
            }
        }
        edges
    }

    /// The definitions `call`, written in `file`, may reach, and how they
    /// were matched; `None` when nothing in the index matches, such as a
    /// standard-library call.
    fn resolve(
        &self,
        file: &'a str,
        call: &CallSite,
    ) -> Option<(Vec<Definition<'a>>, EdgeProvenance)> {
        let calling = self
            .files
            .get(file)
            .and_then(|symbols| caller(file, symbols, call));
        let import_of = |name: &str| {
            let symbols = self.files.get(file)?;
            imported(symbols, calling?, name)
        };
        if let CallKind::Plain = call.kind {
            let targets = match import_of(&call.name) {
                Some(import) => match import.path.split_last() {
                    Some((name, prefix)) => self
                        .module_of(prefix, file, &import.module_path)
                        .map(|module| self.in_module(module, name))
                        .unwrap_or_default(),
                    None => Vec::new(),
                },
                None => self.through_globs(file, calling, &call.name),
            };
            if !targets.is_empty() {
                return Some((targets, EdgeProvenance::Imported));
            }
        }
        let named = self.table.lookup(&call.name);
        let of_kind = |kind: SymbolKind| {
            named
                .iter()
                .copied()
                .filter(move |definition| definition.symbol.kind == kind)
        };
        let (targets, provenance): (Vec<_>, _) = match &call.kind {
            CallKind::Plain => {
                let free: Vec<_> = of_kind(SymbolKind::Function).collect();
                // WHY same file first: with no import to follow, a function
                // in the calling file is the likeliest target.
                let local: Vec<_> = free
                    .iter()
                    .copied()
                    .filter(|definition| definition.file == file)
                    .collect();
                (
                    if local.is_empty() { free } else { local },
                    EdgeProvenance::ByName,
                )
            }
            CallKind::Qualified(qualifier) => {
                // An aliased qualifier (`use a::Node as N; N::new()`) names
                // the type or module it imports.
                let aliased = import_of(qualifier).and_then(|import| import.path.last());
                let qualifier = aliased.unwrap_or(qualifier);
                // WHY the whole path only without an alias: an alias's own
                // path is not the call's.
                let module = match (aliased, calling) {
                    (None, Some(calling)) => {
                        self.module_of(&call.path, file, &calling.symbol.module_path)
                    }
                    (None, None) => self.module_of(&call.path, file, &[]),
                    (Some(_), _) => None,
                };
                // A path of keywords alone (`crate::f()`, `super::super::f()`)
                // names one module.
                if let Some(module @ Module::Exact(..)) = &module {
                    let targets = self.in_module(module.clone(), &call.name);
                    if !targets.is_empty() {
                        return Some((targets, EdgeProvenance::Qualified));
                    }
                }
                let within = match module {
                    Some(Module::Named(_, within)) => within,
                    _ => None,
                };
                let in_crate = |definition: &Definition<'_>| {
                    within.is_none_or(|directory| definition.file.starts_with(directory))
                };
                let owned: Vec<_> = named
                    .iter()
                    .copied()
                    .filter(|definition| {
                        definition.symbol.kind.is_callable()
                            && definition.symbol.owner.as_deref() == Some(qualifier.as_str())
                            && in_crate(definition)
                    })
                    .collect();
                let targets = if owned.is_empty() {
                    of_kind(SymbolKind::Function)
                        .filter(|definition| {
                            names_module(definition, qualifier, self.crates) && in_crate(definition)
                        })
                        .collect()
                } else {
                    owned
                };
                (targets, EdgeProvenance::Qualified)
            }
            CallKind::SelfMethod => {
                // WHY: `self` is the calling method's own type, so its own
                // methods are what the call means; anything else shares
                // only the name.
                let caller_owner = self
                    .files
                    .get(file)
                    .and_then(|symbols| caller(file, symbols, call))
                    .and_then(|caller| caller.symbol.owner.as_deref());
                let own: Vec<_> = of_kind(SymbolKind::Method)
                    .filter(|definition| {
                        caller_owner.is_some() && definition.symbol.owner.as_deref() == caller_owner
                    })
                    .collect();
                if own.is_empty() {
                    (
                        of_kind(SymbolKind::Method).collect(),
                        EdgeProvenance::NameOnly,
                    )
                } else {
                    (own, EdgeProvenance::SelfMethod)
                }
            }
            CallKind::Method => (
                of_kind(SymbolKind::Method).collect(),
                EdgeProvenance::NameOnly,
            ),
            CallKind::Macro => (of_kind(SymbolKind::Macro).collect(), EdgeProvenance::Macro),
        };
        (!targets.is_empty()).then_some((targets, provenance))
    }

    /// Free functions named `item` in `module`, found there or by following
    /// the module's `pub use` declarations, at most [`MAX_REEXPORT_HOPS`]
    /// deep. Only the nearest hop that finds any counts.
    fn in_module<'q>(&self, module: Module<'q>, item: &'q str) -> Vec<Definition<'a>>
    where
        'a: 'q,
    {
        let mut seen = HashSet::new();
        let mut frontier = vec![(module, item)];
        for _ in 0..=MAX_REEXPORT_HOPS {
            let mut found: Vec<Definition<'a>> = Vec::new();
            let mut next = Vec::new();
            for (module, item) in frontier {
                // WHY: a path keyword left unresolved names no module the
                // index can tell apart, so it would match every function of
                // the name.
                if matches!(module, Module::Named("crate" | "self" | "super", _))
                    || !seen.insert((module.clone(), item))
                {
                    continue;
                }
                for definition in self.table.lookup(item).iter().copied() {
                    if definition.symbol.kind == SymbolKind::Function
                        && self.holds(&module, &definition)
                        && !found.iter().any(|known| known.key() == definition.key())
                    {
                        found.push(definition);
                    }
                }
                let exports = [item, "*"]
                    .into_iter()
                    .filter_map(|name| self.exports.get(name))
                    .flatten();
                for (file, import) in exports {
                    if !self.declares(&module, file, import) {
                        continue;
                    }
                    let (prefix, name) = if import.glob {
                        (import.path.as_slice(), item)
                    } else {
                        match import.path.split_last() {
                            Some((name, prefix)) => (prefix, name.as_str()),
                            None => continue,
                        }
                    };
                    if let Some(inner) = self.module_of(prefix, file, &import.module_path) {
                        next.push((inner, name));
                    }
                }
            }
            if !found.is_empty() {
                return found;
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        Vec::new()
    }

    /// Free functions named `name` that a glob import in scope of `calling`
    /// brings in. A function of that name in the calling file's own module
    /// shadows every glob, as it does in Rust.
    fn through_globs(
        &self,
        file: &'a str,
        calling: Option<Definition<'a>>,
        name: &str,
    ) -> Vec<Definition<'a>> {
        let (Some(calling), Some(symbols)) = (calling, self.files.get(file)) else {
            return Vec::new();
        };
        let shadowed = self.table.lookup(name).iter().any(|definition| {
            definition.file == file
                && definition.symbol.kind == SymbolKind::Function
                && definition.symbol.module_path == calling.symbol.module_path
        });
        if shadowed {
            return Vec::new();
        }
        let mut targets: Vec<Definition<'a>> = Vec::new();
        for import in symbols.imports.iter().filter(|import| {
            import.glob
                && (import.function == Some(calling.index)
                    || (import.function.is_none()
                        && import.module_path == calling.symbol.module_path))
        }) {
            let Some(module) = self.module_of(&import.path, file, &import.module_path) else {
                continue;
            };
            for definition in self.in_module(module, name) {
                if !targets.iter().any(|known| known.key() == definition.key()) {
                    targets.push(definition);
                }
            }
        }
        targets
    }

    /// The module `prefix` (an import's path before its item, or a glob's
    /// whole path) names, read from where the import is declared: `file`,
    /// inside the inline modules `module_path`. A path ending in a name is
    /// any module of that name, within one crate when the path starts with
    /// a crate name or a path keyword; one of path keywords alone (`crate`,
    /// `self`, `super`, `super::super`) is one module exactly. `None` when
    /// the keywords lead nowhere the index holds.
    fn module_of<'q>(
        &self,
        prefix: &'q [String],
        file: &'q str,
        module_path: &'q [String],
    ) -> Option<Module<'q>>
    where
        'a: 'q,
    {
        let last = prefix.last()?;
        if !matches!(last.as_str(), "crate" | "self" | "super") {
            // A renamed dependency alone (`use kc::fetch`) is its crate's
            // root, which no file or module name spells.
            if prefix.len() == 1
                && let Some(root) = self.renamed(last, file)
            {
                return Some(Module::Exact(root, &[]));
            }
            let root = match prefix.first().map(String::as_str) {
                _ if prefix.len() < 2 => None,
                Some("crate" | "self" | "super") => self.crate_root(file),
                Some(name) => self
                    .renamed(name, file)
                    .or_else(|| self.crates.get(name).map(String::as_str)),
                None => None,
            };
            // The root's directory with its slash: `crates/core/src/lib.rs`
            // gives `crates/core/src/`.
            let within = root.map(|root| root.rfind('/').map_or("", |at| &root[..=at]));
            return Some(Module::Named(last, within));
        }
        let mut segments = prefix.iter();
        let mut at = match segments.next()?.as_str() {
            "crate" => (self.crate_root(file)?, &[][..]),
            "self" => (file, module_path),
            "super" => self.parent(file, module_path)?,
            _ => return None,
        };
        for segment in segments {
            if segment != "super" {
                return None;
            }
            at = self.parent(at.0, at.1)?;
        }
        Some(Module::Exact(at.0, at.1))
    }

    /// The module around `file`'s inline modules `module_path`: the
    /// enclosing inline `mod`, else the file that declares `file`'s module.
    /// `None` at a crate root.
    fn parent<'q>(
        &self,
        file: &'q str,
        module_path: &'q [String],
    ) -> Option<(&'q str, &'q [String])>
    where
        'a: 'q,
    {
        if let Some((_, outer)) = module_path.split_last() {
            return Some((file, outer));
        }
        let (directory, name) = file.rsplit_once('/').unwrap_or(("", file));
        let owner = match name.strip_suffix(".rs")? {
            "lib" | "main" => return None,
            // `a/b/mod.rs` is module `b`, declared by the owner of `a`.
            "mod" => directory.rsplit_once('/').map_or("", |(above, _)| above),
            _ => directory,
        };
        Some((self.owner_of(owner)?, &[][..]))
    }

    /// The file whose module holds the modules in `directory`: `src/lib.rs`
    /// or `src/main.rs` for a crate's `src`, else `directory.rs` or
    /// `directory/mod.rs`.
    fn owner_of(&self, directory: &str) -> Option<&'a str> {
        let candidates = if directory == "src" || directory.ends_with("/src") {
            [
                format!("{directory}/lib.rs"),
                format!("{directory}/main.rs"),
            ]
        } else if directory.is_empty() {
            return None;
        } else {
            [format!("{directory}.rs"), format!("{directory}/mod.rs")]
        };
        candidates
            .iter()
            .find_map(|candidate| self.files.get_key_value(candidate.as_str()))
            .map(|(path, _)| *path)
    }

    /// The root file of the crate `file` belongs to: the owner of the nearest
    /// `src` directory above it.
    fn crate_root(&self, file: &str) -> Option<&'a str> {
        let directory = file.rsplit_once('/').map_or("", |(directory, _)| directory);
        let src = if directory == "src" || directory.ends_with("/src") {
            directory
        } else if let Some(at) = directory.rfind("/src/") {
            &directory[..at + 4]
        } else if directory.starts_with("src/") {
            "src"
        } else {
            return None;
        };
        self.owner_of(src)
    }

    /// The root file of the dependency `file`'s crate renames to `name`.
    fn renamed(&self, name: &str, file: &str) -> Option<&'a str> {
        let root = self.crate_root(file)?;
        let src = root.rfind('/').map_or("", |at| &root[..=at]);
        self.aliases.get(src)?.get(name).map(String::as_str)
    }

    /// Whether `definition` lives in `module`.
    fn holds(&self, module: &Module<'_>, definition: &Definition<'_>) -> bool {
        match module {
            Module::Named(name, within) => {
                names_module(definition, name, self.crates)
                    && within.is_none_or(|directory| definition.file.starts_with(directory))
            }
            Module::Exact(file, module_path) => {
                definition.file == *file && definition.symbol.module_path == *module_path
            }
        }
    }

    /// Whether `import`, declared in `file`, is declared in `module`.
    fn declares(&self, module: &Module<'_>, file: &str, import: &Import) -> bool {
        match module {
            Module::Named(name, within) => {
                path_names_module(file, &import.module_path, name, self.crates)
                    && within.is_none_or(|directory| file.starts_with(directory))
            }
            Module::Exact(at, module_path) => file == *at && import.module_path == *module_path,
        }
    }

    /// `name` and every name a chain of `pub use .. as ..` declarations
    /// re-exports it under, at most [`MAX_REEXPORT_HOPS`] renames away.
    fn exported_as(&self, name: &'a str) -> HashSet<&'a str> {
        let mut names = HashSet::from([name]);
        let mut frontier = vec![name];
        for _ in 0..MAX_REEXPORT_HOPS {
            let mut next = Vec::new();
            for (exported, imports) in &self.exports {
                if !names.contains(exported)
                    && imports.iter().any(|(_, import)| {
                        !import.glob
                            && import
                                .path
                                .last()
                                .is_some_and(|last| frontier.contains(&last.as_str()))
                    })
                {
                    next.push(*exported);
                }
            }
            if next.is_empty() {
                break;
            }
            names.extend(next.iter().copied());
            frontier = next;
        }
        names
    }
}

/// A module an import's or a call's path names.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Module<'q> {
    /// Any module of this name: a crate, an inline `mod`, or a file or
    /// directory stem; only under the directory given (a crate's `src/`)
    /// when the path started with a crate name or a path keyword.
    Named(&'q str, Option<&'q str>),
    /// One module: the inline modules (the slice) of one file.
    Exact(&'q str, &'q [String]),
}

/// The function `call`, written in `file`, is inside of.
fn caller<'a>(file: &'a str, symbols: &'a FileSymbols, call: &CallSite) -> Option<Definition<'a>> {
    let index = call.caller?;
    symbols.definitions.get(index).map(|symbol| Definition {
        file,
        index,
        symbol,
    })
}

/// The import `name` refers to in the body of `caller`: the function's own
/// `use` first, then one at the level of the module it is defined in.
///
/// WHY the function only, not the block: extraction records which function
/// holds a `use`, not which block, so a `use` in one block of a function is
/// taken to cover all of it. A function nested in another sees only its own
/// and its module's imports.
fn imported<'a>(
    symbols: &'a FileSymbols,
    caller: Definition<'_>,
    name: &str,
) -> Option<&'a Import> {
    let named = || symbols.imports.iter().filter(|import| import.name == name);
    named()
        .find(|import| import.function == Some(caller.index))
        .or_else(|| {
            named().find(|import| {
                import.function.is_none() && import.module_path == caller.symbol.module_path
            })
        })
}

/// Whether `call`, a plain call, uses a name its file imports as an alias
/// of one of `targets`. A cheap filter: [`IndexView::resolve`] decides the
/// edge.
fn aliases(symbols: &FileSymbols, call: &CallSite, targets: &HashSet<&str>) -> bool {
    matches!(call.kind, CallKind::Plain)
        && symbols.imports.iter().any(|import| {
            import.name == call.name
                && import
                    .path
                    .last()
                    .is_some_and(|last| targets.contains(last.as_str()))
        })
}

/// Add `edge`, or count one more call along an edge to the same function.
///
/// WHY: when one function reaches another both precisely and by name only,
/// the precise match is what the edge is, and only precise calls count
/// along it; a name-only call adds nothing a reader can rely on.
fn merge<'a>(edges: &mut Vec<Edge<'a>>, edge: Edge<'a>) {
    let name_only = |edge: &Edge<'_>| edge.provenance == EdgeProvenance::NameOnly;
    match edges
        .iter_mut()
        .find(|known| known.other.key() == edge.other.key())
    {
        Some(known) => match (name_only(known), name_only(&edge)) {
            (true, false) => *known = edge,
            (false, true) => {}
            _ => known.sites += 1,
        },
        None => edges.push(edge),
    }
}

/// Accumulates name-only edges into a [`NameOnly`] summary.
#[derive(Default)]
struct NameOnlyTally<'a> {
    functions: usize,
    names: BTreeSet<&'a str>,
    candidates: usize,
}

impl<'a> NameOnlyTally<'a> {
    fn add(&mut self, edge: &Edge<'a>) {
        self.functions += 1;
        self.names.insert(edge.call_name);
        self.candidates = self.candidates.max(edge.candidates);
    }

    fn finish(self) -> NameOnly<'a> {
        NameOnly {
            functions: self.functions,
            names: self.names.into_iter().collect(),
            candidates: self.candidates,
        }
    }
}

/// Whether `qualifier` names `definition`'s owner, or, for an item without
/// one, a module it lives in.
///
/// WHY: a free function has no owner, so two of the same name in different
/// files could otherwise never be told apart in a query.
fn qualified_by(
    definition: &Definition<'_>,
    qualifier: &str,
    crates: &BTreeMap<String, String>,
) -> bool {
    match definition.symbol.owner.as_deref() {
        Some(owner) => owner == qualifier,
        None => names_module(definition, qualifier, crates),
    }
}

/// Whether `qualifier` can name the module a free function lives in: a path
/// keyword, a crate whose root holds it, an inline `mod`, or a directory or
/// file stem on the file's path.
fn names_module(
    definition: &Definition<'_>,
    qualifier: &str,
    crates: &BTreeMap<String, String>,
) -> bool {
    matches!(qualifier, "crate" | "self" | "super")
        || path_names_module(
            definition.file,
            &definition.symbol.module_path,
            qualifier,
            crates,
        )
}

/// Whether `qualifier` is the crate whose root file declares something at
/// its top level, an inline `mod` around the declaration (`module_path`),
/// or a directory or file stem on its file's path.
fn path_names_module(
    file: &str,
    module_path: &[String],
    qualifier: &str,
    crates: &BTreeMap<String, String>,
) -> bool {
    (module_path.is_empty() && crates.get(qualifier).is_some_and(|root| root == file))
        || module_path.iter().any(|module| module == qualifier)
        || Path::new(file)
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => Path::new(part).file_stem(),
                _ => None,
            })
            .any(|segment| segment == qualifier)
}

#[cfg(test)]
mod tests;
