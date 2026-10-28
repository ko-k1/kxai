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
pub fn references(files: &[(String, String)], targets: &[String]) -> Vec<CallEdge> {
    let mut edges = Vec::new();
    for (source, text) in files {
        let linked = links(source, text);
        for target in targets {
            if target == source || target.ends_with('/') {
                continue;
            }
            if linked.contains(target) || names(text, target) {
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
