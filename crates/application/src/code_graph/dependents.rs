//! Which indexed files name the files a commit changed, from the module
//! graph: the input to the runtime's impact analysis
//! (`BehaviorFactory::file_dependents`).

use std::collections::{BTreeMap, HashSet};

use koteli_semantic::ModuleNode;
use koteli_shared::event::ReadDependency;

use super::CodeGraphService;

impl CodeGraphService {
    /// Each indexed file that names one of `paths` (relative,
    /// `/`-separated), with the line of its first use; sorted. A path the
    /// index does not hold has none.
    ///
    /// WHY no refresh: the runtime asks while it handles a commit, and must
    /// not wait on a parse. A dependent's edge lives in the dependent's own
    /// file, which the commit did not change, so the index as it stands
    /// already holds it.
    pub async fn file_dependents(&self, paths: &[String]) -> Vec<ReadDependency> {
        let index = self.read().await;
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let mut edges = Vec::new();
        for changed in paths.iter().filter(|path| path.ends_with(".rs")) {
            let Some(dependents) = view.file_dependents(changed) else {
                continue;
            };
            for edge in dependents {
                let (ModuleNode::File(path), Some((_, line))) = (edge.node, edge.sites.first())
                else {
                    continue;
                };
                edges.push(ReadDependency {
                    path: path.to_owned(),
                    depends_on: changed.clone(),
                    line: *line,
                });
            }
        }
        edges.sort();
        edges.dedup();
        edges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (relative, contents) in [
            ("src/lib.rs", "pub mod x;\npub mod y;\npub mod z;\n"),
            ("src/x.rs", "pub fn go() {}\n"),
            (
                "src/y.rs",
                "// uses x\nuse crate::x::go;\npub fn run() { go(); }\n",
            ),
            ("src/z.rs", "pub fn other() {}\n"),
            ("notes.md", "src/x.rs\n"),
        ] {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        root
    }

    #[tokio::test]
    async fn a_file_that_uses_a_changed_file_is_its_dependent() {
        let root = project();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        let edges = graph
            .file_dependents(&[
                "src/x.rs".into(),
                "src/z.rs".into(),
                "notes.md".into(),
                "src/missing.rs".into(),
            ])
            .await;

        // lib.rs declares `mod x;` and `mod z;`, which the module graph does
        // not count as a use; y.rs's `use` on line 2 does.
        assert_eq!(
            edges,
            [ReadDependency {
                path: "src/y.rs".into(),
                depends_on: "src/x.rs".into(),
                line: 2,
            }]
        );
    }

    #[tokio::test]
    async fn an_index_not_built_yet_knows_no_dependents() {
        let root = project();
        let graph = CodeGraphService::new(root.path().to_path_buf());

        assert!(graph.file_dependents(&["src/x.rs".into()]).await.is_empty());
    }
}
