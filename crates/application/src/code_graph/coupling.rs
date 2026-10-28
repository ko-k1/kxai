//! Whether a task's target files call one another, from the code graph.
//!
//! The structural-analysis input to the routing policy
//! (`koteli_core::task_policy`): a coordinator gives each target its own
//! child, which is only safe when no target calls code another one defines.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use koteli_core::task_policy::Coupling;
use koteli_semantic::Direction;

use super::CodeGraphService;
use super::projection::{Freshness, REFRESH_WAIT};

impl CodeGraphService {
    /// How `targets`, relative `/`-separated paths, are coupled.
    ///
    /// Never fails: when the index cannot answer, the coupling is
    /// [`Coupling::Unknown`].
    pub async fn target_coupling(&self, targets: &[String]) -> Coupling {
        self.target_coupling_within(targets, REFRESH_WAIT).await
    }

    pub(crate) async fn target_coupling_within(
        &self,
        targets: &[String],
        wait: Duration,
    ) -> Coupling {
        let Ok(freshness) = self.refresh_within(wait).await else {
            return Coupling::Unknown;
        };
        let index = self.read().await;
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let targets: HashSet<&str> = targets.iter().map(String::as_str).collect();

        let mut complete = freshness != Freshness::Pending;
        let mut paths: Vec<&str> = targets.iter().copied().collect();
        paths.sort_unstable();
        for callee in paths {
            let Some(definitions) = view
                .definitions_in(callee)
                .filter(|_| callee.ends_with(".rs"))
            else {
                // WHY not independent: a directory, non-Rust, or unindexed
                // target may still call or be called by the others.
                complete = false;
                continue;
            };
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
                if let Some(caller) = callers.nodes.iter().find(|node| {
                    node.symbol.file != callee
                        && targets.contains(node.symbol.file)
                        && !node.symbol.is_test()
                }) {
                    return Coupling::Coupled {
                        caller: caller.symbol.file.to_owned(),
                        callee: callee.to_owned(),
                    };
                }
            }
        }
        // WHY only when complete: a stale index or a target outside it can
        // hide a call, so finding none proves independence only when every
        // target was analyzed against a fresh index.
        if complete {
            Coupling::Independent
        } else {
            Coupling::Unknown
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

    #[tokio::test]
    async fn a_target_calling_another_couples_them() {
        let root = project();

        assert_eq!(
            coupling_of(root.path(), &["src/util.rs", "src/parser.rs"]).await,
            Coupling::Coupled {
                caller: "src/parser.rs".into(),
                callee: "src/util.rs".into(),
            }
        );
    }

    #[tokio::test]
    async fn targets_without_calls_between_them_are_independent() {
        let root = project();

        // WHY these two: `lib.rs` calls `items.len()`, which matches
        // `util::len` by method name only and must not couple them.
        assert_eq!(
            coupling_of(root.path(), &["src/lib.rs", "src/util.rs"]).await,
            Coupling::Independent
        );
    }

    #[tokio::test]
    async fn coupling_is_unknown_when_a_target_is_outside_the_index() {
        let root = project();

        for targets in [
            &["src/lib.rs", "docs/notes.md"][..],
            &["src/lib.rs", "src/"],
            &["src/lib.rs", "src/new.rs"],
        ] {
            assert_eq!(
                coupling_of(root.path(), targets).await,
                Coupling::Unknown,
                "{targets:?}"
            );
        }
    }

    #[tokio::test]
    async fn coupling_found_through_an_unindexed_target_still_counts() {
        let root = project();

        assert!(matches!(
            coupling_of(
                root.path(),
                &["src/parser.rs", "docs/notes.md", "src/util.rs"]
            )
            .await,
            Coupling::Coupled { .. }
        ));
    }

    #[tokio::test]
    async fn an_unavailable_index_leaves_coupling_unknown() {
        let missing = tempfile::tempdir().unwrap().path().join("gone");

        assert_eq!(
            coupling_of(&missing, &["src/a.rs", "src/b.rs"]).await,
            Coupling::Unknown
        );
    }
}
