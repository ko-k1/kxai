//! Which of a task's target files call one another, from the code graph.
//!
//! The structural-analysis input to the routing policy
//! (`koteli_core::task_policy`) and the execution plan: targets joined by a
//! call share one plan step, so no child changes one side of a call alone.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Duration;

use koteli_core::task_policy::{CallEdge, Coupling};
use koteli_semantic::Direction;

use super::CodeGraphService;
use super::projection::{Freshness, REFRESH_WAIT};

impl CodeGraphService {
    /// Every call between `targets`, relative `/`-separated paths.
    ///
    /// Never fails: when the index cannot answer, the coupling has no edges
    /// and is not complete.
    pub async fn target_coupling(&self, targets: &[String]) -> Coupling {
        self.target_coupling_within(targets, REFRESH_WAIT).await
    }

    pub(crate) async fn target_coupling_within(
        &self,
        targets: &[String],
        wait: Duration,
    ) -> Coupling {
        let Ok(freshness) = self.refresh_within(wait).await else {
            return Coupling::unknown();
        };
        let index = self.read().await;
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let targets: BTreeSet<&str> = targets.iter().map(String::as_str).collect();

        // WHY only complete on a fresh index: a stale index or a target
        // outside it can hide a call, so a target without edges is known to
        // be independent only when every target was analyzed fresh.
        let mut complete = freshness != Freshness::Pending;
        let mut edges = BTreeSet::new();
        let mut indexed = BTreeSet::new();
        for &callee in &targets {
            let Some(definitions) = view
                .definitions_in(callee)
                .filter(|_| callee.ends_with(".rs"))
            else {
                // WHY not independent: a directory, non-Rust, or unindexed
                // target may still call or be called by the others.
                complete = false;
                continue;
            };
            // WHY kept: a module the index read exists, so it needs no join
            // with the file declaring it (I-084 R2).
            indexed.insert(callee.to_owned());
            for definition in definitions
                .into_iter()
                .filter(|definition| definition.symbol.kind.is_callable() && !definition.is_test())
            {
                // WHY no node cap: one level of callers is bounded by the
                // index's call sites, and a capped list could hide the one
                // caller that couples two targets. Name-only edges are left
                // out of the nodes: a method matched by its name alone is
                // too weak to keep a task from splitting.
                let callers = view.call_graph(definition, Direction::Callers, 1, usize::MAX);
                for node in &callers.nodes {
                    if node.symbol.file != callee
                        && targets.contains(node.symbol.file)
                        && !node.symbol.is_test()
                    {
                        edges.insert((node.symbol.file, callee));
                    }
                }
            }
        }
        Coupling {
            edges: edges
                .into_iter()
                .map(|(caller, callee)| CallEdge {
                    caller: caller.to_owned(),
                    callee: callee.to_owned(),
                })
                .collect(),
            complete,
            indexed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    const LIB: &str = "pub mod parser;
pub mod util;
pub fn run(items: Vec<u8>) { parser::parse(\"x\"); items.len(); }
";

    const PARSER: &str = "pub fn parse(input: &str) -> usize {
    util::count(input)
}
";

    const UTIL: &str = "pub fn count(input: &str) -> usize {
    input.len()
}
pub fn len() -> usize { 0 }
";

    const NOTES: &str = "# notes\n";

    /// `targets` as the set a coupling reads them in.
    fn indexed(targets: &[&str]) -> BTreeSet<String> {
        targets.iter().map(|target| (*target).to_owned()).collect()
    }

    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (relative, contents) in [
            ("src/lib.rs", LIB),
            ("src/parser.rs", PARSER),
            ("src/util.rs", UTIL),
            ("docs/notes.md", NOTES),
        ] {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        root
    }

    async fn coupling_of(root: &Path, targets: &[&str]) -> Coupling {
        let targets: Vec<String> = targets.iter().map(|&path| path.to_owned()).collect();
        // WHY a long wait: a loaded machine must not turn a cold index into
        // an unknown coupling.
        CodeGraphService::new(root.to_path_buf())
            .target_coupling_within(&targets, Duration::from_secs(30))
            .await
    }

    fn edge(caller: &str, callee: &str) -> CallEdge {
        CallEdge {
            caller: caller.into(),
            callee: callee.into(),
        }
    }

    #[tokio::test]
    async fn every_call_between_targets_is_an_edge() {
        let root = project();

        assert_eq!(
            coupling_of(root.path(), &["src/util.rs", "src/parser.rs", "src/lib.rs"]).await,
            Coupling {
                edges: vec![
                    edge("src/lib.rs", "src/parser.rs"),
                    edge("src/parser.rs", "src/util.rs"),
                ],
                complete: true,
                indexed: indexed(&["src/lib.rs", "src/parser.rs", "src/util.rs"]),
            }
        );
    }

    #[tokio::test]
    async fn targets_without_calls_between_them_have_no_edges() {
        let root = project();

        // WHY these two: `lib.rs` calls `items.len()`, which matches
        // `util::len` by method name only and must not couple them.
        assert_eq!(
            coupling_of(root.path(), &["src/lib.rs", "src/util.rs"]).await,
            Coupling {
                edges: Vec::new(),
                complete: true,
                indexed: indexed(&["src/lib.rs", "src/util.rs"]),
            }
        );
    }

    #[tokio::test]
    async fn coupling_is_incomplete_when_a_target_is_outside_the_index() {
        let root = project();

        for targets in [
            &["src/lib.rs", "docs/notes.md"][..],
            &["src/lib.rs", "src/"],
            &["src/lib.rs", "src/new.rs"],
        ] {
            assert_eq!(
                coupling_of(root.path(), targets).await,
                Coupling {
                    indexed: indexed(&["src/lib.rs"]),
                    ..Coupling::unknown()
                },
                "{targets:?}"
            );
        }
    }

    #[tokio::test]
    async fn edges_found_beside_an_unindexed_target_still_count() {
        let root = project();

        assert_eq!(
            coupling_of(
                root.path(),
                &["src/parser.rs", "docs/notes.md", "src/util.rs"]
            )
            .await,
            Coupling {
                edges: vec![edge("src/parser.rs", "src/util.rs")],
                complete: false,
                indexed: indexed(&["src/parser.rs", "src/util.rs"]),
            }
        );
    }

    #[tokio::test]
    async fn an_unavailable_index_leaves_coupling_unknown() {
        let missing = tempfile::tempdir().unwrap().path().join("gone");

        assert_eq!(
            coupling_of(&missing, &["src/a.rs", "src/b.rs"]).await,
            Coupling::unknown()
        );
    }
}
