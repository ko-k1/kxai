//! Which indexed files name the files a commit changed, from the module
//! graph: the input to the runtime's impact analysis
//! (`BehaviorFactory::file_dependents`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use koteli_shared::event::ReadDependency;

use super::CodeGraphService;

impl CodeGraphService {
    /// Each indexed file that names one of `paths` (relative,
    /// `/`-separated), with the line of its first use, and each file that
    /// names such a dependent, with that dependent as its `via`: two hops,
    /// no further (the consistency model's transitive impact design,
    /// I-044). Sorted. A path the
    /// index does not hold has none, and a file that names a changed one
    /// directly is never a chain too.
    ///
    /// WHY two scans whatever the number of paths: each scan resolves every
    /// use in the index, and the runtime asks while it handles a commit.
    /// WHY no further: past two hops the reach grows to most of the
    /// repository while few of those files ever change with the commit.
    ///
    /// WHY no refresh: the runtime asks while it handles a commit, and must
    /// not wait on a parse. A dependent's edge lives in the dependent's own
    /// file, which the commit did not change, so the index as it stands
    /// already holds it.
    /// The indexed files each of `paths` names (one hop, I-055 S5), sorted,
    /// without `paths` themselves.
    pub async fn file_dependencies(&self, paths: &[String]) -> Vec<String> {
        let index = self.read().await;
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let mut found = BTreeSet::new();
        for path in paths.iter().filter(|path| path.ends_with(".rs")) {
            for edge in view.file_dependencies(path).unwrap_or_default() {
                if let koteli_semantic::index::ModuleNode::File(file) = edge.node
                    && !paths.iter().any(|path| path == file)
                {
                    found.insert(file.to_owned());
                }
            }
        }
        found.into_iter().collect()
    }

    pub async fn file_dependents(&self, paths: &[String]) -> Vec<ReadDependency> {
        let index = self.read().await;
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let changed: BTreeSet<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|path| path.ends_with(".rs"))
            .collect();
        if changed.is_empty() {
            return Vec::new();
        }
        let direct = view.dependent_lines(&changed);
        let mut edges: Vec<ReadDependency> = direct
            .iter()
            .map(|(path, depends_on, line)| ReadDependency {
                path: (*path).to_owned(),
                depends_on: (*depends_on).to_owned(),
                line: *line,
                via: None,
            })
            .collect();
        // WHY not a changed file as a middle: its own dependents are direct.
        let middles: BTreeSet<&str> = direct
            .iter()
            .map(|(path, _, _)| *path)
            .filter(|path| !changed.contains(path))
            .collect();
        let direct_files: BTreeSet<&str> = direct.iter().map(|(path, _, _)| *path).collect();
        if !middles.is_empty() {
            for (far, via, line) in view.dependent_lines(&middles) {
                if changed.contains(far) || direct_files.contains(far) {
                    continue;
                }
                for (_, depends_on, _) in direct.iter().filter(|(path, _, _)| *path == via) {
                    edges.push(ReadDependency {
                        path: far.to_owned(),
                        depends_on: (*depends_on).to_owned(),
                        line,
                        via: Some(via.to_owned()),
                    });
                }
            }
        }
        edges.sort();
        edges.dedup();
        edges
    }

    /// How many indexed files outside a target's package name one of
    /// `targets`: the public API a change puts at stake (the model
    /// router's `public API` factor). A directory target, or `.`, stands
    /// for each indexed file under it.
    ///
    /// WHY by library package: another crate reaches a file only through
    /// its package's library, so a target outside every library (a
    /// binary's file, a crate-less file) has none, and the package's own
    /// files and integration tests sit under its directory and do not
    /// count.
    pub async fn other_package_dependents(&self, targets: &[String]) -> usize {
        let index = self.read().await;
        let packages: Vec<&str> = index
            .crates()
            .values()
            .filter_map(|root| root.strip_suffix("src/lib.rs"))
            .collect();
        let package_of = |file: &str| {
            packages
                .iter()
                .copied()
                .filter(|directory| file.starts_with(directory))
                .max_by_key(|directory| directory.len())
        };
        let files: BTreeSet<&str> = index
            .paths()
            .filter(|path| path.ends_with(".rs"))
            .filter(|path| targets.iter().any(|target| covers(target, path)))
            .collect();
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        view.dependents_of(&files)
            .into_iter()
            .filter(|(dependent, named)| {
                package_of(named).is_some_and(|package| package_of(dependent) != Some(package))
            })
            .map(|(dependent, _)| dependent)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// Whether `target` names `path`: the file itself, a directory above it
/// (`crates/core/`), or the whole workspace (`.` or empty).
pub(super) fn covers(target: &str, path: &str) -> bool {
    let target = target.trim_start_matches("./");
    match target {
        "" | "." => true,
        directory if directory.ends_with('/') => path.starts_with(directory),
        file => path == file,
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
                via: None,
            }]
        );
    }

    #[tokio::test]
    async fn a_file_two_hops_away_is_a_dependent_through_its_middle_file_and_no_further() {
        let root = tempfile::tempdir().unwrap();
        for (relative, contents) in [
            (
                "src/lib.rs",
                "pub mod a;\npub mod b;\npub mod c;\npub mod d;\npub mod e;\n",
            ),
            ("src/a.rs", "pub fn go() {}\n"),
            ("src/b.rs", "use crate::a::go;\npub fn run() { go(); }\n"),
            (
                "src/c.rs",
                "\nuse crate::b::run;\npub fn more() { run(); }\n",
            ),
            (
                "src/d.rs",
                "use crate::c::more;\npub fn most() { more(); }\n",
            ),
            // e.rs names a.rs and b.rs: a direct dependent, never a chain too.
            (
                "src/e.rs",
                "use crate::a::go;\nuse crate::b::run;\npub fn both() { go(); run(); }\n",
            ),
        ] {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        let edge = |path: &str, line: usize, via: Option<&str>| ReadDependency {
            path: path.into(),
            depends_on: "src/a.rs".into(),
            line,
            via: via.map(str::to_owned),
        };
        assert_eq!(
            graph.file_dependents(&["src/a.rs".into()]).await,
            [
                edge("src/b.rs", 1, None),
                edge("src/c.rs", 2, Some("src/b.rs")),
                edge("src/e.rs", 1, None),
            ],
            "d.rs is three hops away"
        );
    }

    #[tokio::test]
    async fn an_index_not_built_yet_knows_no_dependents() {
        let root = project();
        let graph = CodeGraphService::new(root.path().to_path_buf());

        assert!(graph.file_dependents(&["src/x.rs".into()]).await.is_empty());
    }

    /// `koteli-core` (a library with an integration test), an `app` binary
    /// that uses it and has a module of its own, and a crate-less file.
    fn workspace() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (relative, contents) in [
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            (
                "crates/core/Cargo.toml",
                "[package]\nname = \"koteli-core\"\n",
            ),
            ("crates/core/src/lib.rs", "pub mod repo;\npub mod local;\n"),
            ("crates/core/src/repo.rs", "pub fn fetch() {}\n"),
            (
                "crates/core/src/local.rs",
                "use crate::repo::fetch;\npub fn near() { fetch(); }\n",
            ),
            (
                "crates/core/tests/repo.rs",
                "use koteli_core::repo::fetch;\n#[test]\nfn t() { fetch(); }\n",
            ),
            ("crates/app/Cargo.toml", "[package]\nname = \"app\"\n"),
            (
                "crates/app/src/main.rs",
                "mod cli;\nuse cli::run;\nuse koteli_core::repo::fetch;\nfn main() { fetch(); run(); }\n",
            ),
            ("crates/app/src/cli.rs", "pub fn run() {}\n"),
            ("loose/src/lib.rs", "pub fn loose() {}\n"),
        ] {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        root
    }

    #[tokio::test]
    async fn only_files_of_another_package_count_as_public_api_dependents() {
        let root = workspace();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        // app's main.rs counts; local.rs and the package's own integration
        // test are inside `crates/core/`, so they do not.
        assert_eq!(
            graph
                .other_package_dependents(&["crates/core/src/repo.rs".into()])
                .await,
            1
        );
        // A directory target stands for each indexed file under it.
        assert_eq!(
            graph
                .other_package_dependents(&["crates/core/".into()])
                .await,
            1
        );
        assert_eq!(graph.other_package_dependents(&[".".into()]).await, 1);
    }

    #[tokio::test]
    async fn a_target_no_other_package_names_has_no_public_api_dependents() {
        let root = workspace();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        // cli.rs has a dependent, main.rs, but a binary has no library for
        // another package to reach it through.
        for target in [
            "crates/core/src/local.rs",
            "crates/app/src/cli.rs",
            "loose/src/lib.rs",
            "notes.md",
        ] {
            assert_eq!(
                graph.other_package_dependents(&[target.into()]).await,
                0,
                "{target}"
            );
        }
        let unbuilt = CodeGraphService::new(root.path().to_path_buf());
        assert_eq!(
            unbuilt
                .other_package_dependents(&["crates/core/src/repo.rs".into()])
                .await,
            0
        );
    }
}
