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
/// A Python or JavaScript/TypeScript source also couples to the targets it
/// imports (see [`imports`]).
pub fn references(files: &[(String, String)], targets: &[String]) -> Vec<CallEdge> {
    let mut edges = Vec::new();
    for (source, text) in files {
        let linked = links(source, text);
        let imported = imports(source, text);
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

/// The files a source's imports may resolve to.
#[derive(Debug, Default)]
struct Imports {
    /// Repository paths, from relative imports.
    exact: Vec<String>,
    /// Path endings, from Python absolute imports, whose import roots are
    /// not known (`src/` layouts, `sys.path`).
    suffixes: Vec<String>,
}

impl Imports {
    fn reach(&self, target: &str) -> bool {
        self.exact.iter().any(|path| path == target)
            || self.suffixes.iter().any(|suffix| {
                target == suffix
                    || target
                        .strip_suffix(suffix.as_str())
                        .is_some_and(|head| head.ends_with('/'))
            })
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
/// `import`/`from … import`, and JavaScript/TypeScript relative specifiers
/// in `import`/`export … from`, `require(…)`, and `import(…)`.
///
/// WHY a scan, not a parser: an import inside a comment or string couples
/// too, which costs parallelism, never a broken split.
fn imports(source: &str, text: &str) -> Imports {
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
    }
    imports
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
}
