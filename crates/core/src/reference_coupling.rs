//! Coupling found in the targets' own text (ADR-0013, slice AO2).
//!
//! The code graph proves coupling only between `.rs` files. A target that
//! links to another target, or writes its repository path out, depends on
//! it just as surely: renaming or moving one breaks the other. These edges
//! only join targets — the scan seeing no reference proves nothing — so
//! the policy still asks the gateway about what it could not see.

use crate::re_evaluation::names;
use crate::task_policy::CallEdge;

/// The edges from each of `files` (path and text) to the other `targets`
/// it links to or names, each once.
///
/// A Markdown link `](path)` resolves against the linking file's directory
/// (`/` against the repository root, fragments and queries dropped); any
/// other mention must be the whole repository path. Directory targets
/// (`src/x/`) are never matched: a file under one is not that target.
///
/// A Python, JavaScript/TypeScript, Rust, Go, or C/C++ source also couples
/// to the targets it imports (see [`imports`]), and Go sources to the other
/// Go targets of their package directory.
pub fn references(files: &[(String, String)], targets: &[String]) -> Vec<CallEdge> {
    references_in(files, targets, &[])
}

/// A workspace crate a Rust path may name: `koteli_core::a::B`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustCrate {
    /// The name code uses: `[lib] name`, else the package name with `-`
    /// spelled `_`.
    pub name: String,
    /// Its `src` directory, as a repository path.
    pub src: String,
    /// The `src` directory of the one crate whose sources use `name` for
    /// it, when `name` is a rename in that crate's `Cargo.toml`
    /// (`alias = { package = "…" }`); `None` when every source may.
    pub only_in: Option<String>,
}

/// [`references`], with Rust paths through the workspace `crates` too: in
/// any `.rs` source, `<name>::a::B` resolves as `crate::a::B` does in that
/// crate. A renamed crate ([`RustCrate::only_in`]) resolves only in the
/// sources of the crate that renamed it.
pub fn references_in(
    files: &[(String, String)],
    targets: &[String],
    crates: &[RustCrate],
) -> Vec<CallEdge> {
    let mut edges = Vec::new();
    for (source, text) in files {
        let linked = links(source, text);
        let imported = imports(source, text, crates);
        for target in targets {
            if target == source || target.ends_with('/') {
                continue;
            }
            if linked.contains(target) || names(text, target) || imported.reach(target) {
                let edge = CallEdge {
                    caller: source.clone(),
                    callee: target.clone(),
                };
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
    }
    edges
}

/// The repository paths `text`'s Markdown links point at.
fn links(source: &str, text: &str) -> Vec<String> {
    let directory = source
        .rsplit_once('/')
        .map_or("", |(directory, _)| directory);
    text.split("](")
        .skip(1)
        .filter_map(|rest| {
            let link = rest.split([')', ' ', '\n']).next()?;
            let link = link.split(['#', '?']).next()?.trim_matches(['<', '>']);
            if link.is_empty() || link.contains("://") || link.starts_with("mailto:") {
                return None;
            }
            match link.strip_prefix('/') {
                Some(rooted) => normalize(rooted),
                None if directory.is_empty() => normalize(link),
                None => normalize(&format!("{directory}/{link}")),
            }
        })
        .collect()
}

/// Extensions a relative JavaScript/TypeScript specifier may omit.
const SCRIPT_EXTENSIONS: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"];

/// Prefixes tsconfig `paths` and bundlers conventionally map to a source
/// root (`@/components/x`); what follows is matched as a path ending.
const SCRIPT_ALIASES: &[&str] = &["@/", "~/", "#/"];

/// C and C++ sources and headers.
const C_EXTENSIONS: &[&str] = &[
    ".c", ".h", ".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx", ".ipp", ".inl",
];

/// The files a source's imports may resolve to.
#[derive(Debug, Default)]
struct Imports {
    /// Repository paths, from relative imports.
    exact: Vec<String>,
    /// Path endings, from imports whose roots are not known: Python
    /// absolute imports (`src/` layouts, `sys.path`), C/C++ includes
    /// (include directories), JavaScript/TypeScript aliases.
    suffixes: Vec<String>,
    /// Go: the source's own package directory, whose `.go` files share one
    /// namespace without importing each other.
    go_package: Option<String>,
    /// Go import paths; a `.go` target belongs to one when its directory
    /// ends the path (`example.com/m/internal/p` holds `internal/p/*.go`).
    go_imports: Vec<String>,
}

impl Imports {
    fn reach(&self, target: &str) -> bool {
        self.exact.iter().any(|path| path == target)
            || self
                .suffixes
                .iter()
                .any(|suffix| ends_with_path(target, suffix))
            || self.go_reach(target)
    }

    fn go_reach(&self, target: &str) -> bool {
        let Some(name) = target.strip_suffix(".go") else {
            return false;
        };
        let directory = name.rsplit_once('/').map_or("", |(directory, _)| directory);
        self.go_package.as_deref() == Some(directory)
            || (!directory.is_empty()
                && self
                    .go_imports
                    .iter()
                    .any(|import| ends_with_path(import, directory)))
    }

    /// A Python module `base` (a path without extension): its file and its
    /// package's `__init__.py`.
    fn python(&mut self, base: &str, exact: bool) {
        let paths = [format!("{base}.py"), format!("{base}/__init__.py")];
        match exact {
            true => self.exact.extend(paths),
            false => self.suffixes.extend(paths),
        }
    }
}

/// What `source`'s imports may reach, by its extension: Python
/// `import`/`from … import`, JavaScript/TypeScript relative specifiers
/// in `import`/`export … from`, `require(…)`, and `import(…)`, and Rust
/// `crate::`, `super::`, and `self::` paths (see [`rust_paths`]).
///
/// WHY a scan, not a parser: an import inside a comment or string couples
/// too, which costs parallelism, never a broken split.
fn imports(source: &str, text: &str, crates: &[RustCrate]) -> Imports {
    let mut imports = Imports::default();
    let directory = source
        .rsplit_once('/')
        .map_or("", |(directory, _)| directory);
    if source.ends_with(".py") {
        for line in text.lines().map(str::trim) {
            python_line(line, directory, &mut imports);
        }
    } else if SCRIPT_EXTENSIONS.iter().any(|ext| source.ends_with(ext)) {
        for specifier in script_specifiers(text) {
            if let Some(aliased) = SCRIPT_ALIASES
                .iter()
                .find_map(|alias| specifier.strip_prefix(alias))
                .and_then(normalize)
                .filter(|path| !path.is_empty())
            {
                for ext in SCRIPT_EXTENSIONS {
                    imports.suffixes.push(format!("{aliased}{ext}"));
                    imports.suffixes.push(format!("{aliased}/index{ext}"));
                }
                imports.suffixes.push(aliased);
                continue;
            }
            if !(specifier.starts_with("./") || specifier.starts_with("../")) {
                continue;
            }
            let Some(base) = normalize(&format!("{directory}/{specifier}")) else {
                continue;
            };
            imports.exact.push(base.clone());
            for ext in SCRIPT_EXTENSIONS {
                imports.exact.push(format!("{base}{ext}"));
                imports.exact.push(format!("{base}/index{ext}"));
            }
        }
    } else if source.ends_with(".rs") {
        rust_paths(source, text, crates, &mut imports);
    } else if source.ends_with(".go") {
        imports.go_package = Some(directory.to_owned());
        imports.go_imports = go_imports(text);
    } else if C_EXTENSIONS.iter().any(|ext| source.ends_with(ext)) {
        for included in c_includes(text) {
            if let Some(path) = normalize(&join(directory, included)) {
                imports.exact.push(path);
            }
            if let Some(path) = normalize(included).filter(|path| !path.is_empty()) {
                imports.suffixes.push(path);
            }
        }
    }
    imports
}

/// Whether `path` is `ending` or ends with `/` and then `ending`.
fn ends_with_path(path: &str, ending: &str) -> bool {
    path == ending
        || path
            .strip_suffix(ending)
            .is_some_and(|head| head.ends_with('/'))
}

/// The paths a Go source imports, from `import "p"`, `import alias "p"`, and
/// `import ( … )` blocks.
fn go_imports(text: &str) -> Vec<String> {
    // Every quoted string: a block may hold several on one line
    // (`import ("a"; "b")`).
    let quoted = |line: &str| -> Vec<String> {
        line.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    };
    let mut paths = Vec::new();
    let mut in_block = false;
    for line in text.lines().map(str::trim) {
        if in_block {
            if line.starts_with(')') {
                in_block = false;
            } else {
                paths.extend(quoted(line));
            }
        } else if let Some(rest) = line.strip_prefix("import") {
            // WHY the next character: `importer := …` is no import.
            if !rest.starts_with([' ', '\t', '"', '(']) {
                continue;
            }
            let rest = rest.trim_start();
            match rest.strip_prefix('(') {
                Some(block) => {
                    in_block = !block.contains(')');
                    paths.extend(quoted(block));
                }
                None => paths.extend(quoted(rest)),
            }
        }
    }
    paths
}

/// The quoted paths of a C/C++ source's `#include "…"` lines; `<…>`
/// includes name system or library headers, never a target.
fn c_includes(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix('#')?.trim_start();
            let rest = rest.strip_prefix("include")?.trim_start();
            let rest = rest.strip_prefix('"')?;
            rest.split_once('"').map(|(path, _)| path)
        })
        .collect()
}

/// The module files a Rust source's `crate::`, `super::`, and `self::`
/// paths may name, in `use` items and in code alike.
///
/// WHY: the code graph couples Rust targets only through calls, so a file
/// that uses another target's types (`use crate::parser::{Expr, Op}`) looked
/// independent of it, and a change adding a variant was split across workers
/// that could not compile without each other. Every prefix of a path counts
/// as a module (`crate::a::B` reaches `a.rs` and `a/B.rs`): an item named
/// like a file couples needlessly, which costs parallelism, never a split.
fn rust_paths(source: &str, text: &str, crates: &[RustCrate], imports: &mut Imports) {
    let Some(modules) = RustModules::of(source) else {
        return;
    };
    // (keyword, base directory, whether the base is a crate root)
    let mut roots = vec![
        ("crate::".to_owned(), modules.crate_root.clone(), true),
        ("self::".to_owned(), modules.children.clone(), false),
        ("super::".to_owned(), modules.parent.clone(), false),
    ];
    roots.extend(
        crates
            .iter()
            .filter(|krate| !krate.name.is_empty())
            .filter(|krate| {
                krate
                    .only_in
                    .as_ref()
                    .is_none_or(|user| *user == modules.crate_root)
            })
            .map(|krate| (format!("{}::", krate.name), krate.src.clone(), true)),
    );
    for (keyword, base, is_root) in &roots {
        let (keyword, base) = (keyword.as_str(), base.as_str());
        for (at, _) in text.match_indices(keyword) {
            // WHY: `my_crate::` and `myself::` are other names.
            let before = text[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let mut base = base.to_owned();
            let mut rest = &text[at + keyword.len()..];
            // WHY: `super::super::` climbs one module per step.
            while keyword == "super::"
                && let Some(next) = rest.strip_prefix("super::")
            {
                base = parent_directory(&base);
                rest = next;
            }
            // WHY the module's own file too: `super::*` and `crate::item`
            // use what that file defines.
            imports.exact.push(format!("{base}.rs"));
            imports.exact.push(join(&base, "mod.rs"));
            if *is_root || base == modules.crate_root {
                imports.exact.push(join(&base, "lib.rs"));
                imports.exact.push(join(&base, "main.rs"));
            }
            for path in rust_use_tree(rest) {
                for depth in 1..=path.len() {
                    let module = join(&base, &path[..depth].join("/"));
                    imports.exact.push(format!("{module}.rs"));
                    imports.exact.push(format!("{module}/mod.rs"));
                }
            }
        }
    }
}

/// The `src` directory of the crate a Rust source belongs to: the nearest
/// `src` directory above it. `None` for a path outside any `src`.
pub fn rust_crate_src(source: &str) -> Option<String> {
    RustModules::of(source).map(|modules| modules.crate_root)
}

/// Where a Rust source's paths resolve: the crate root (the nearest `src`
/// directory above it), its own child modules, and its parent's.
struct RustModules {
    crate_root: String,
    children: String,
    parent: String,
}

impl RustModules {
    fn of(source: &str) -> Option<Self> {
        let (directory, file) = source.rsplit_once('/').unwrap_or(("", source));
        let crate_root = if directory == "src" || directory.ends_with("/src") {
            directory.to_owned()
        } else {
            let at = directory
                .rfind("/src/")
                .map(|at| at + 4)
                .or_else(|| directory.starts_with("src/").then_some(3))?;
            directory[..at].to_owned()
        };
        let stem = file.strip_suffix(".rs")?;
        // WHY: `lib.rs`, `main.rs`, and `mod.rs` hold their children beside
        // them; any other `a.rs` holds them in `a/`.
        let owns_directory = matches!(stem, "lib" | "main" | "mod");
        let children = if owns_directory {
            directory.to_owned()
        } else {
            join(directory, stem)
        };
        Some(Self {
            parent: parent_directory(&children),
            crate_root,
            children,
        })
    }
}

/// The paths a `use` tree starting at `text` spells, each as its segments:
/// `a::b::{C, d::E}` gives `[a, b, C]` and `[a, b, d, E]`.
fn rust_use_tree(text: &str) -> Vec<Vec<String>> {
    let mut segments = Vec::new();
    let mut rest = text;
    loop {
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if ident.is_empty() {
            break;
        }
        rest = &rest[ident.len()..];
        segments.push(ident);
        match rest.strip_prefix("::") {
            Some(next) => rest = next,
            None => return vec![segments],
        }
    }
    let Some(group) = rest.strip_prefix('{') else {
        return if segments.is_empty() {
            Vec::new()
        } else {
            vec![segments]
        };
    };
    let mut paths = Vec::new();
    for item in split_group(group) {
        for tail in rust_use_tree(item.trim()) {
            paths.push(segments.iter().cloned().chain(tail).collect());
        }
    }
    if paths.is_empty() && !segments.is_empty() {
        paths.push(segments);
    }
    paths
}

/// The comma-separated items of a `{…}` group whose opening brace was
/// already read, nested groups kept whole.
fn split_group(group: &str) -> Vec<&str> {
    let (mut items, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (at, c) in group.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => {
                items.push(&group[start..at]);
                return items;
            }
            '}' => depth -= 1,
            ',' if depth == 0 => {
                items.push(&group[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    items
}

fn parent_directory(directory: &str) -> String {
    directory
        .rsplit_once('/')
        .map_or(String::new(), |(parent, _)| parent.to_owned())
}

fn join(base: &str, tail: &str) -> String {
    match (base.is_empty(), tail.is_empty()) {
        (_, true) => base.to_owned(),
        (true, false) => tail.to_owned(),
        (false, false) => format!("{base}/{tail}"),
    }
}

fn python_line(line: &str, directory: &str, imports: &mut Imports) {
    let name_of = |item: &str| item.split_whitespace().next().map(str::to_owned);
    if let Some(rest) = line.strip_prefix("import ") {
        for module in rest.split(',').filter_map(name_of) {
            imports.python(&module.replace('.', "/"), false);
        }
        return;
    }
    let Some(rest) = line.strip_prefix("from ") else {
        return;
    };
    let Some((module, names)) = rest.split_once(" import ") else {
        return;
    };
    let module = module.trim();
    let names: Vec<String> = names
        .trim_matches(['(', ')', ' '])
        .split(',')
        .filter_map(name_of)
        .filter(|name| name != "*")
        .collect();
    let level = module.chars().take_while(|c| *c == '.').count();
    let dotted = module[level..].replace('.', "/");
    if level == 0 {
        imports.python(&dotted, false);
        for name in &names {
            imports.python(&format!("{dotted}/{name}"), false);
        }
        return;
    }
    // WHY one level per dot past the first: `.` is the module's own
    // package, `..` its parent.
    let mut base = directory.to_owned();
    for _ in 1..level {
        match base.rsplit_once('/') {
            Some((parent, _)) => base = parent.to_owned(),
            None if !base.is_empty() => base.clear(),
            None => return,
        }
    }
    let joined = |tail: &str| match (base.is_empty(), tail.is_empty()) {
        (_, true) => base.clone(),
        (true, false) => tail.to_owned(),
        (false, false) => format!("{base}/{tail}"),
    };
    if !dotted.is_empty() {
        imports.python(&joined(&dotted), true);
    }
    for name in &names {
        let module = if dotted.is_empty() {
            name.clone()
        } else {
            format!("{dotted}/{name}")
        };
        imports.python(&joined(&module), true);
    }
}

/// The quoted specifiers after `from`, `import`, `require(`, and `import(`.
fn script_specifiers(text: &str) -> Vec<&str> {
    let mut specifiers = Vec::new();
    for keyword in ["from", "import", "require(", "import("] {
        for (at, _) in text.match_indices(keyword) {
            let rest = text[at + keyword.len()..].trim_start_matches([' ', '\t', '(']);
            let Some(quote) = rest
                .chars()
                .next()
                .filter(|c| matches!(c, '\'' | '"' | '`'))
            else {
                continue;
            };
            if let Some(specifier) = rest[1..].split(quote).next() {
                specifiers.push(specifier);
            }
        }
    }
    specifiers
}

/// `path` with `.` and `..` resolved; `None` when it climbs out of the
/// repository.
fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets() -> Vec<String> {
        ["docs/a.md", "docs/b.md", "src/c.rs", "src/x/"]
            .iter()
            .map(|target| (*target).into())
            .collect()
    }

    fn edges_from(source: &str, text: &str) -> Vec<String> {
        references(&[(source.into(), text.into())], &targets())
            .into_iter()
            .map(|edge| edge.callee)
            .collect()
    }

    #[test]
    fn links_and_whole_paths_couple_their_targets() {
        let cases: &[(&str, &str, &[&str])] = &[
            ("docs/a.md", "See [b](b.md).", &["docs/b.md"]),
            ("docs/a.md", "See [b](./b.md#usage).", &["docs/b.md"]),
            ("docs/a.md", "Code: [c](../src/c.rs?plain=1)", &["src/c.rs"]),
            ("docs/a.md", "Code: [c](/src/c.rs)", &["src/c.rs"]),
            (
                "docs/a.md",
                "Edit src/c.rs and docs/b.md.",
                &["docs/b.md", "src/c.rs"],
            ),
            ("src/c.rs", "include_str!(\"../docs/a.md\")", &[]),
            ("src/c.rs", "// see docs/a.md", &["docs/a.md"]),
        ];
        for (source, text, expected) in cases {
            assert_eq!(edges_from(source, text), *expected, "{source}: {text}");
        }
    }

    #[test]
    fn non_targets_self_references_and_lookalikes_couple_nothing() {
        let cases: &[(&str, &str)] = &[
            (
                "docs/a.md",
                "See [a](a.md) and [web](https://example.com/docs/b.md).",
            ),
            ("docs/a.md", "See [z](z.md) and [up](../../outside.md)."),
            ("docs/a.md", "Mentions lib/docs/b.md and docs/b.mdx only."),
            (
                "docs/a.md",
                "Mentions src/x/y.rs, inside a directory target.",
            ),
        ];
        for (source, text) in cases {
            assert!(edges_from(source, text).is_empty(), "{source}: {text}");
        }
    }

    fn imported_targets(source: &str, text: &str, targets: &[&str]) -> Vec<String> {
        let targets: Vec<String> = targets.iter().map(|target| (*target).into()).collect();
        references(&[(source.into(), text.into())], &targets)
            .into_iter()
            .map(|edge| edge.callee)
            .collect()
    }

    #[test]
    fn python_imports_couple_the_modules_they_name() {
        let targets = [
            "src/app/auth/session.py",
            "src/app/models/__init__.py",
            "src/app/views.py",
            "src/app/util.py",
            "src/app/helpers.py",
            "src/lib.py",
        ];
        let cases: &[(&str, &[&str])] = &[
            ("import app.auth.session", &["src/app/auth/session.py"]),
            (
                "import app.models as m, app.util",
                &["src/app/models/__init__.py", "src/app/util.py"],
            ),
            ("from app.auth import session", &["src/app/auth/session.py"]),
            ("from .util import thing", &["src/app/util.py"]),
            (
                "from . import helpers, util",
                &["src/app/util.py", "src/app/helpers.py"],
            ),
            ("from ..lib import x", &["src/lib.py"]),
            (
                "from .models import (\n    Model,\n)",
                &["src/app/models/__init__.py"],
            ),
            ("import numpy\nfrom os import path", &[]),
        ];
        for (text, expected) in cases {
            let mut found = imported_targets("src/app/views.py", text, &targets);
            let mut expected: Vec<String> = expected.iter().map(|path| (*path).into()).collect();
            found.sort();
            expected.sort();
            assert_eq!(found, expected, "{text}");
        }
    }

    #[test]
    fn script_imports_couple_the_files_their_relative_specifiers_resolve_to() {
        let targets = [
            "web/src/session.ts",
            "web/src/ui/index.tsx",
            "web/src/util.js",
            "web/lib/api.mjs",
            "web/src/app.ts",
        ];
        let cases: &[(&str, &[&str])] = &[
            ("import { a } from './session';", &["web/src/session.ts"]),
            ("import \"./ui\";", &["web/src/ui/index.tsx"]),
            ("const u = require('./util.js');", &["web/src/util.js"]),
            (
                "const api = await import(\"../lib/api\");",
                &["web/lib/api.mjs"],
            ),
            ("export * from './session'", &["web/src/session.ts"]),
            ("import React from 'react';", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(
                imported_targets("web/src/app.ts", text, &targets),
                *expected,
                "{text}"
            );
        }
    }

    #[test]
    fn script_aliases_and_type_only_imports_couple_too() {
        let targets = [
            "web/src/components/Button.tsx",
            "web/src/lib/api/index.ts",
            "web/src/types.ts",
            "web/src/app.ts",
        ];
        let cases: &[(&str, &[&str])] = &[
            (
                "import { Button } from '@/components/Button';",
                &["web/src/components/Button.tsx"],
            ),
            (
                "import api from \"~/lib/api\";",
                &["web/src/lib/api/index.ts"],
            ),
            (
                "import { x } from '#/lib/api'",
                &["web/src/lib/api/index.ts"],
            ),
            ("import type { Id } from './types';", &["web/src/types.ts"]),
            ("import x from '@scope/components/Button';", &[]),
            ("import x from '@/';", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(
                imported_targets("web/src/app.ts", text, &targets),
                *expected,
                "{text}"
            );
        }
    }

    #[test]
    fn go_files_couple_within_their_package_and_to_the_packages_they_import() {
        let targets = [
            "internal/parser/lexer.go",
            "internal/parser/parser_test.go",
            "internal/ast/node.go",
            "cmd/tool/main.go",
            "internal/http/client.go",
            "internal/parser/README.md",
        ];
        let cases: &[(&str, &[&str])] = &[
            (
                "package main\n\nimport \"example.com/m/internal/ast\"\n",
                &["internal/ast/node.go"],
            ),
            (
                "package main\n\nimport (\n\t\"fmt\"\n\tp \"example.com/m/internal/parser\"\n)\n",
                &["internal/parser/lexer.go", "internal/parser/parser_test.go"],
            ),
            (
                "package main\n\nimport (\"strings\"; \"example.com/m/internal/ast\")\n",
                &["internal/ast/node.go"],
            ),
            ("package main\n\nfunc main() { importer := 1 }\n", &[]),
        ];
        for (text, expected) in cases {
            let mut found = imported_targets("cmd/tool/main.go", text, &targets);
            let mut expected: Vec<String> = expected.iter().map(|path| (*path).into()).collect();
            found.sort();
            expected.sort();
            assert_eq!(found, expected, "{text}");
        }
        let mut same_package =
            imported_targets("internal/parser/lexer.go", "package parser\n", &targets);
        same_package.sort();
        assert_eq!(
            same_package,
            ["internal/parser/parser_test.go"],
            "one package's files share its names without importing"
        );
        assert!(
            imported_targets("cmd/tool/main.go", "import \"net/http\"\n", &targets).is_empty(),
            "the standard library's path does not end with internal/http"
        );
    }

    #[test]
    fn c_quoted_includes_couple_and_system_includes_do_not() {
        let targets = [
            "src/net/socket.h",
            "src/net/socket.c",
            "include/util/str.hpp",
            "src/main.cpp",
        ];
        let cases: &[(&str, &[&str])] = &[
            ("#include \"net/socket.h\"\n", &["src/net/socket.h"]),
            (
                "#  include \"../include/util/str.hpp\"\n",
                &["include/util/str.hpp"],
            ),
            ("#include \"util/str.hpp\"\n", &["include/util/str.hpp"]),
            ("#include <util/str.hpp>\n#include <stdio.h>\n", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(
                imported_targets("src/main.cpp", text, &targets),
                *expected,
                "{text}"
            );
        }
        assert_eq!(
            imported_targets("src/net/socket.c", "#include \"socket.h\"\n", &targets),
            ["src/net/socket.h"],
            "a header next to its source resolves from the source's directory"
        );
    }

    #[test]
    fn imports_count_only_in_their_own_language() {
        let targets = ["src/app/util.py", "web/src/session.ts"];
        assert!(
            imported_targets(
                "docs/guide.md",
                "import app.util\nfrom './session'",
                &targets
            )
            .is_empty(),
            "prose that looks like an import couples nothing"
        );
        assert!(
            imported_targets("web/src/app.ts", "import app.util", &targets).is_empty(),
            "a Python form in a script couples nothing"
        );
    }

    #[test]
    fn each_edge_is_kept_once() {
        let edges = references(
            &[(
                "docs/a.md".into(),
                "[b](b.md), [again](b.md), docs/b.md".into(),
            )],
            &targets(),
        );
        assert_eq!(edges.len(), 1);
    }

    fn rust_edges(files: &[(&str, &str)], targets: &[&str]) -> Vec<(String, String)> {
        let files: Vec<(String, String)> = files
            .iter()
            .map(|(path, text)| ((*path).into(), (*text).into()))
            .collect();
        let targets: Vec<String> = targets.iter().map(|target| (*target).into()).collect();
        references(&files, &targets)
            .into_iter()
            .map(|edge| (edge.caller, edge.callee))
            .collect()
    }

    #[test]
    fn rust_files_couple_to_the_modules_whose_types_they_use() {
        // The live case: a new operator needs all three files at once.
        let edges = rust_edges(
            &[
                ("src/lexer.rs", "pub enum Token { Plus }"),
                (
                    "src/parser.rs",
                    "use crate::lexer::Token;\npub enum Op { Add }",
                ),
                (
                    "src/eval.rs",
                    "use crate::parser::{Expr, Op};\nfn eval() {}",
                ),
            ],
            &["src/lexer.rs", "src/parser.rs", "src/eval.rs"],
        );
        assert_eq!(
            edges,
            [
                ("src/parser.rs".to_string(), "src/lexer.rs".to_string()),
                ("src/eval.rs".to_string(), "src/parser.rs".to_string()),
            ]
        );
    }

    #[test]
    fn rust_paths_through_another_workspace_crate_resolve_in_that_crate() {
        let targets: Vec<String> = [
            "crates/core/src/lib.rs",
            "crates/core/src/usage.rs",
            "crates/core/src/runtime/timing.rs",
            "crates/application/src/daemon/tasks.rs",
            "crates/protocol/src/task.rs",
        ]
        .iter()
        .map(|target| (*target).into())
        .collect();
        let crates = [
            RustCrate {
                name: "koteli_core".into(),
                src: "crates/core/src".into(),
                only_in: None,
            },
            RustCrate {
                name: "koteli_protocol".into(),
                src: "crates/protocol/src".into(),
                only_in: None,
            },
        ];
        let callees = |text: &str| {
            let mut found: Vec<String> = references_in(
                &[("crates/application/src/daemon/tasks.rs".into(), text.into())],
                &targets,
                &crates,
            )
            .into_iter()
            .map(|edge| edge.callee)
            .collect();
            found.sort();
            found
        };

        assert_eq!(
            callees("use koteli_core::usage::PriceTable;"),
            ["crates/core/src/lib.rs", "crates/core/src/usage.rs"]
        );
        assert_eq!(
            callees("use koteli_core::runtime::{TaskTiming, timing::X};"),
            [
                "crates/core/src/lib.rs",
                "crates/core/src/runtime/timing.rs"
            ]
        );
        assert!(
            callees("let a = koteli_protocol::TaskUsage::default();").is_empty(),
            "a re-exported item reaches only lib.rs, which is no target here"
        );
        assert!(callees("use serde::Serialize; use koteli_core_extra::usage::X;").is_empty());
        assert!(
            references(
                &[(
                    "crates/application/src/daemon/tasks.rs".into(),
                    "use koteli_core::usage::PriceTable;".into()
                )],
                &targets
            )
            .is_empty(),
            "without the crate list the name is unknown"
        );
    }

    #[test]
    fn a_renamed_crate_resolves_only_in_the_crate_that_renamed_it() {
        let targets: Vec<String> = [
            "crates/core/src/lib.rs",
            "crates/core/src/usage.rs",
            "crates/application/src/daemon/tasks.rs",
            "crates/cli/src/main.rs",
        ]
        .iter()
        .map(|target| (*target).into())
        .collect();
        // `crates/application` depends on `core = { package = "koteli-core" }`.
        let crates = [
            RustCrate {
                name: "koteli_core".into(),
                src: "crates/core/src".into(),
                only_in: None,
            },
            RustCrate {
                name: "core".into(),
                src: "crates/core/src".into(),
                only_in: Some("crates/application/src".into()),
            },
        ];
        let callees = |source: &str, text: &str| {
            let mut found: Vec<String> =
                references_in(&[(source.into(), text.into())], &targets, &crates)
                    .into_iter()
                    .map(|edge| edge.callee)
                    .collect();
            found.sort();
            found
        };

        assert_eq!(
            callees(
                "crates/application/src/daemon/tasks.rs",
                "use core::usage::PriceTable;"
            ),
            ["crates/core/src/lib.rs", "crates/core/src/usage.rs"]
        );
        assert!(
            callees("crates/cli/src/main.rs", "use core::usage::PriceTable;").is_empty(),
            "elsewhere `core` is the standard library's"
        );
        assert_eq!(
            callees(
                "crates/cli/src/main.rs",
                "use koteli_core::usage::PriceTable;"
            ),
            ["crates/core/src/lib.rs", "crates/core/src/usage.rs"]
        );
    }

    #[test]
    fn rust_paths_resolve_from_the_crate_root_and_the_files_own_module() {
        let targets = [
            "crates/core/src/lib.rs",
            "crates/core/src/runtime/mod.rs",
            "crates/core/src/runtime/outcome.rs",
            "crates/core/src/task.rs",
            "crates/core/src/execution/store.rs",
        ];
        let cases: &[(&str, &str, &[&str])] = &[
            // `super` from a child file names its siblings.
            (
                "crates/core/src/runtime/outcome.rs",
                "use super::*;",
                &["crates/core/src/runtime/mod.rs"],
            ),
            (
                "crates/core/src/runtime/outcome.rs",
                "crate::task::TaskStateMachine::transition(t)",
                &["crates/core/src/lib.rs", "crates/core/src/task.rs"],
            ),
            // Nested groups, and `self` from a `mod.rs`.
            (
                "crates/core/src/runtime/mod.rs",
                "use crate::{execution::{store::ExecutionStore, Other}, task};\nuse self::outcome::X;",
                &[
                    "crates/core/src/lib.rs",
                    "crates/core/src/runtime/outcome.rs",
                    "crates/core/src/task.rs",
                    "crates/core/src/execution/store.rs",
                ],
            ),
            // Other crates' names are not this crate.
            (
                "crates/core/src/task.rs",
                "use koteli_crate::runtime::X; let myself::runtime = 1;",
                &[],
            ),
        ];
        for (source, text, expected) in cases {
            let mut found: Vec<String> = rust_edges(&[(source, text)], &targets)
                .into_iter()
                .map(|(_, callee)| callee)
                .collect();
            found.sort();
            let mut expected: Vec<String> = expected.iter().map(|path| (*path).into()).collect();
            expected.sort();
            assert_eq!(found, expected, "{source}: {text}");
        }
        assert!(
            rust_edges(
                &[(
                    "crates/core/src/runtime/outcome.rs",
                    "use super::super::task::X;"
                )],
                &targets
            )
            .iter()
            .any(|(_, callee)| callee == "crates/core/src/task.rs"),
            "super::super climbs to the crate root"
        );
    }
}
