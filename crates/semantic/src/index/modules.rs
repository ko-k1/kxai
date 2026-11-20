//! The module graph: which indexed files and crates each file's `use`
//! declarations and qualified calls name.
//!
//! WHY a walk rather than the call graph's name matching: a module path is
//! resolved by Rust one segment at a time from a known start — `crate`,
//! `self`, `super`, a crate name, or a child module — so syntax alone can
//! follow it to the one file it names. A segment a module re-exports
//! (`pub use`) is followed to where the re-export points, at most
//! [`MAX_REEXPORT_HOPS`] re-exports deep, so a path through a facade leads
//! to the module that defines what it names.

use std::collections::{BTreeMap, BTreeSet};

use super::{IndexView, MAX_REEXPORT_HOPS};
use crate::symbols::{FileSymbols, Import, SymbolKind, Visibility};

/// What a module path leads to.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ModuleNode<'a> {
    /// An indexed file: the one holding the deepest module the path names
    /// (an inline `mod` is its file's), through any re-exports.
    File(&'a str),
    /// A crate of the index, by its root file.
    Crate(&'a str),
    /// A crate the index does not hold, by the name the path starts with.
    External(&'a str),
}

/// One node of a module-graph answer and where each use of it is written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleEdge<'a> {
    pub node: ModuleNode<'a>,
    /// The file and 1-based line of each `use` declaration or qualified call
    /// leading there, one per line, sorted.
    pub sites: Vec<(&'a str, usize)>,
}

/// A module: a file and the inline modules within it.
type At<'a> = (&'a str, Vec<String>);

/// Where a path's walk ended.
enum Located<'a> {
    Module(At<'a>),
    External(&'a str),
}

/// What an unknown first segment of a path may be, besides a module.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Follow {
    /// A name a `use` in scope brought in, whose path the walk continues
    /// along, else an outside crate: a `use` declaration's path.
    Uses,
    /// An outside crate: the path of a `use` followed once already.
    Crates,
    /// Nothing: a qualified call's path.
    Modules,
}

/// One resolved path, written at `file:line`.
struct Use<'a> {
    file: &'a str,
    line: usize,
    /// [`ModuleNode::File`] or [`ModuleNode::External`].
    target: ModuleNode<'a>,
}

impl<'a> IndexView<'a> {
    /// The files and outside crates `file` names, or `None` when the index
    /// does not hold `file`.
    pub fn file_dependencies(&self, file: &str) -> Option<Vec<ModuleEdge<'a>>> {
        let (file, symbols) = self.files.get_key_value(file)?;
        Some(group(
            self.uses_in(file, symbols)
                .into_iter()
                .filter(|used| used.target != ModuleNode::File(file))
                .map(|used| (used.target, (used.file, used.line))),
        ))
    }

    /// The files that name `file`, or `None` when the index does not hold it.
    pub fn file_dependents(&self, file: &str) -> Option<Vec<ModuleEdge<'a>>> {
        let (file, _) = self.files.get_key_value(file)?;
        Some(group(
            self.all_uses()
                .filter(|used| used.target == ModuleNode::File(file) && used.file != *file)
                .map(|used| (ModuleNode::File(used.file), (used.file, used.line))),
        ))
    }

    /// Each `(dependent, named)` pair where an indexed file names one of
    /// `files`, sorted: [`Self::file_dependents`] for many files at once.
    ///
    /// WHY one pass: resolving every use in the index is the cost, and a
    /// directory target asks for each file under it.
    pub fn dependents_of(&self, files: &BTreeSet<&str>) -> Vec<(&'a str, &'a str)> {
        self.all_uses()
            .filter_map(|used| match used.target {
                ModuleNode::File(named) if used.file != named && files.contains(named) => {
                    Some((used.file, named))
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// [`Self::dependents_of`], with the line of each dependent's first use
    /// of the file it names.
    pub fn dependent_lines(&self, files: &BTreeSet<&str>) -> Vec<(&'a str, &'a str, usize)> {
        let mut first: BTreeMap<(&'a str, &'a str), usize> = BTreeMap::new();
        for used in self.all_uses() {
            if let ModuleNode::File(named) = used.target
                && used.file != named
                && files.contains(named)
            {
                first
                    .entry((used.file, named))
                    .and_modify(|line| *line = (*line).min(used.line))
                    .or_insert(used.line);
            }
        }
        first
            .into_iter()
            .map(|((dependent, named), line)| (dependent, named, line))
            .collect()
    }

    /// The other crates of the index and the outside crates that the crate
    /// rooted at `root` names, or `None` when `root` is no crate root.
    pub fn crate_dependencies(&self, root: &str) -> Option<Vec<ModuleEdge<'a>>> {
        let root = self.root_file(root)?;
        Some(group(
            self.all_uses()
                .filter(|used| self.crate_root(used.file) == Some(root))
                .filter_map(|used| {
                    let node = match used.target {
                        ModuleNode::File(file) => {
                            ModuleNode::Crate(self.crate_root(file).filter(|other| *other != root)?)
                        }
                        external => external,
                    };
                    Some((node, (used.file, used.line)))
                }),
        ))
    }

    /// The other crates of the index that name the crate rooted at `root`,
    /// or `None` when `root` is no crate root.
    pub fn crate_dependents(&self, root: &str) -> Option<Vec<ModuleEdge<'a>>> {
        let root = self.root_file(root)?;
        Some(group(self.all_uses().filter_map(|used| {
            let ModuleNode::File(file) = used.target else {
                return None;
            };
            let from = self.crate_root(used.file)?;
            (from != root && self.crate_root(file) == Some(root))
                .then_some((ModuleNode::Crate(from), (used.file, used.line)))
        })))
    }

    /// The root file of the crate `file` belongs to: its `src/lib.rs`, else
    /// its `src/main.rs`. `None` outside any `src` directory.
    pub fn crate_root_of(&self, file: &str) -> Option<&'a str> {
        self.crate_root(file)
    }

    /// The root file of the workspace library named `name`.
    pub fn crate_named(&self, name: &str) -> Option<&'a str> {
        let root = self.crates.get(name)?;
        self.files
            .get_key_value(root.as_str())
            .map(|(root, _)| *root)
    }

    /// The library name of the crate rooted at `root`, when it has one.
    pub fn crate_name(&self, root: &str) -> Option<&'a str> {
        self.crates
            .iter()
            .find(|(_, known)| known.as_str() == root)
            .map(|(name, _)| name.as_str())
    }

    /// `root` as the index names it, when it is a crate's root file.
    fn root_file(&self, root: &str) -> Option<&'a str> {
        let (root, _) = self.files.get_key_value(root)?;
        (self.crate_root(root) == Some(*root)).then_some(*root)
    }

    fn all_uses(&self) -> impl Iterator<Item = Use<'a>> + '_ {
        self.files
            .iter()
            .flat_map(|(file, symbols)| self.uses_in(file, symbols))
    }

    /// Every module path written in `file`, resolved.
    ///
    /// Each `use` counts, and a crate it names outside the index. A
    /// qualified call counts only when its path starts from `crate`, `self`,
    /// `super`, a crate of the index, or a child module: one through a name
    /// a `use` brought in repeats that `use`, and any other qualifier is a
    /// type or an outside crate syntax cannot tell apart.
    fn uses_in(&self, file: &'a str, symbols: &'a FileSymbols) -> Vec<Use<'a>> {
        let mut uses = Vec::new();
        for import in &symbols.imports {
            let target = match self.locate(
                file,
                &import.module_path,
                import.function,
                &import.path,
                Follow::Uses,
                0,
            ) {
                Some(Located::Module((target, _))) => ModuleNode::File(target),
                Some(Located::External(name)) if crate_like(name) => ModuleNode::External(name),
                _ => continue,
            };
            uses.push(Use {
                file,
                line: import.line,
                target,
            });
        }
        for call in symbols.calls.iter().filter(|call| !call.path.is_empty()) {
            let module_path = call
                .caller
                .and_then(|caller| symbols.definitions.get(caller))
                .map_or(&[][..], |caller| caller.module_path.as_slice());
            if let Some(Located::Module((target, _))) = self.locate(
                file,
                module_path,
                call.caller,
                &call.path,
                Follow::Modules,
                0,
            ) {
                uses.push(Use {
                    file,
                    line: call.line,
                    target: ModuleNode::File(target),
                });
            }
        }
        uses
    }

    /// Walk `path`, written in `file` inside the inline modules
    /// `module_path` (and the function `function`), to the deepest module it
    /// names; `follow` says what an unknown first segment may be, and `hops`
    /// how many re-exports led here.
    fn locate(
        &self,
        file: &'a str,
        module_path: &[String],
        function: Option<usize>,
        path: &'a [String],
        follow: Follow,
        hops: usize,
    ) -> Option<Located<'a>> {
        let (first, rest) = path.split_first()?;
        let here = (file, module_path.to_vec());
        let start = match first.as_str() {
            "crate" => (self.crate_root(file)?, Vec::new()),
            "self" => here,
            "super" => self.parent_of(here)?,
            name => {
                if let Some(child) = self.child(&here, name) {
                    child
                } else if let Some(root) = self
                    .renamed(name, file)
                    .or_else(|| self.crates.get(name).map(String::as_str))
                {
                    (root, Vec::new())
                } else if follow == Follow::Uses
                    && let Some(import) = self.in_scope(file, module_path, function, name)
                {
                    return match self.locate(
                        file,
                        &import.module_path,
                        import.function,
                        &import.path,
                        Follow::Crates,
                        hops,
                    )? {
                        Located::Module(at) => Some(Located::Module(self.walk(at, rest, hops)?)),
                        external => Some(external),
                    };
                } else {
                    return (follow != Follow::Modules).then_some(Located::External(first));
                }
            }
        };
        Some(Located::Module(self.walk(start, rest, hops)?))
    }

    /// Follow `segments` from `at` while they name modules, or names a
    /// module re-exports; what is left names items.
    fn walk(&self, mut at: At<'a>, segments: &'a [String], hops: usize) -> Option<At<'a>> {
        for (index, segment) in segments.iter().enumerate() {
            match segment.as_str() {
                "self" => {}
                "super" => at = self.parent_of(at)?,
                name => match self.child(&at, name) {
                    Some(next) => at = next,
                    None => {
                        if let Some(target) = self.reexported(&at, name, hops) {
                            return self.walk(target, &segments[index + 1..], hops + 1);
                        }
                        break;
                    }
                },
            }
        }
        Some(at)
    }

    /// Where `at` re-exports `name` from: the module a `pub use` naming it
    /// leads to (the item's own module, or the module when it names one),
    /// else a `pub use …::*` whose module holds it. `None` when `at`
    /// defines `name` itself, re-exports none, or `hops` is at
    /// [`MAX_REEXPORT_HOPS`].
    fn reexported(&self, at: &At<'a>, name: &str, hops: usize) -> Option<At<'a>> {
        if hops >= MAX_REEXPORT_HOPS || self.defines(at, name) {
            return None;
        }
        let (file, inline) = at;
        let exports: Vec<&'a Import> = self
            .files
            .get(file)?
            .imports
            .iter()
            .filter(|import| {
                import.visibility != Visibility::Private
                    && import.function.is_none()
                    && import.module_path == *inline
            })
            .collect();
        let named = exports
            .iter()
            .filter(|import| !import.glob && import.name == name);
        for import in named {
            if let Some(Located::Module(target)) = self.locate(
                file,
                &import.module_path,
                None,
                &import.path,
                Follow::Crates,
                hops + 1,
            ) {
                return Some(target);
            }
        }
        for import in exports.iter().filter(|import| import.glob) {
            let Some(Located::Module(module)) = self.locate(
                file,
                &import.module_path,
                None,
                &import.path,
                Follow::Crates,
                hops + 1,
            ) else {
                continue;
            };
            if let Some(child) = self.child(&module, name) {
                return Some(child);
            }
            if self.defines(&module, name) {
                return Some(module);
            }
            if let Some(target) = self.reexported(&module, name, hops + 1) {
                return Some(target);
            }
        }
        None
    }

    /// Whether the module `at` defines an item named `name` itself.
    fn defines(&self, (file, inline): &At<'a>, name: &str) -> bool {
        self.files.get(file).is_some_and(|symbols| {
            symbols.definitions.iter().any(|definition| {
                definition.name == name
                    && definition.owner.is_none()
                    && definition.kind != SymbolKind::Module
                    && definition.module_path == *inline
            })
        })
    }

    /// The module `name` inside `at`: its own file (`name.rs` or
    /// `name/mod.rs` beside or below `at`'s file), else an inline `mod`.
    fn child(&self, (file, inline): &At<'a>, name: &str) -> Option<At<'a>> {
        if inline.is_empty() {
            let directory = children_directory(file);
            for candidate in [
                format!("{directory}{name}.rs"),
                format!("{directory}{name}/mod.rs"),
            ] {
                if let Some((path, _)) = self.files.get_key_value(candidate.as_str()) {
                    return Some((path, Vec::new()));
                }
            }
        }
        let declared = self.files.get(file)?.definitions.iter().any(|definition| {
            definition.kind == SymbolKind::Module
                && definition.name == name
                && definition.module_path == *inline
        });
        declared.then(|| {
            (
                *file,
                inline.iter().cloned().chain([name.to_owned()]).collect(),
            )
        })
    }

    /// The module around `at`: its enclosing inline `mod`, else the file
    /// that declares its file's module. `None` at a crate root.
    fn parent_of(&self, (file, mut inline): At<'a>) -> Option<At<'a>> {
        if inline.pop().is_some() {
            return Some((file, inline));
        }
        let (directory, name) = file.rsplit_once('/').unwrap_or(("", file));
        let owner = match name.strip_suffix(".rs")? {
            "lib" | "main" => return None,
            "mod" => directory.rsplit_once('/').map_or("", |(above, _)| above),
            _ => directory,
        };
        Some((self.owner_of(owner)?, Vec::new()))
    }

    /// The non-glob `use` in scope at `module_path` (or in `function`) that
    /// brings in `name`.
    fn in_scope(
        &self,
        file: &str,
        module_path: &[String],
        function: Option<usize>,
        name: &str,
    ) -> Option<&'a Import> {
        self.files.get(file)?.imports.iter().find(|import| {
            !import.glob
                && import.name == name
                && ((function.is_some() && import.function == function)
                    || (import.function.is_none() && import.module_path == module_path))
        })
    }
}

/// The directory, with its trailing slash, that holds the files of `file`'s
/// child modules: a crate root's or `mod.rs`'s own directory, else one named
/// after the file.
fn children_directory(file: &str) -> String {
    let (directory, name) = match file.rsplit_once('/') {
        Some((directory, name)) => (format!("{directory}/"), name),
        None => (String::new(), file),
    };
    match name.strip_suffix(".rs") {
        Some("lib" | "main" | "mod") | None => directory,
        Some(stem) => format!("{directory}{stem}/"),
    }
}

/// Whether `name` can be a crate's: crate names are lower case, while a
/// path starting upper case names a type or variant syntax cannot place.
fn crate_like(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase() || first == '_')
}

fn group<'a>(
    uses: impl IntoIterator<Item = (ModuleNode<'a>, (&'a str, usize))>,
) -> Vec<ModuleEdge<'a>> {
    let mut nodes: BTreeMap<ModuleNode<'a>, BTreeSet<(&'a str, usize)>> = BTreeMap::new();
    for (node, site) in uses {
        nodes.entry(node).or_default().insert(site);
    }
    nodes
        .into_iter()
        .map(|(node, sites)| ModuleEdge {
            node,
            sites: sites.into_iter().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
