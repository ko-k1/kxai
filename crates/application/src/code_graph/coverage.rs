//! Which target files no test covers, from the symbol index: the input to
//! the model router's `coverage gap` factor
//! ([design](../../../../docs/operations/model-router.md#measuring-the-missing-factors-design)).

use std::collections::HashSet;

use koteli_semantic::{FileSymbols, SymbolKind};

use super::CodeGraphService;
use super::dependents::covers;

impl CodeGraphService {
    /// How many indexed Rust files under `targets` no test covers: each
    /// defines a function, holds no test code of its own, and has no
    /// function that test code calls by name. A directory target, or `.`,
    /// stands for each indexed file under it.
    ///
    /// WHY by name: the index matches calls by name, not resolved path, so
    /// a common name a test calls anywhere (`new`) counts as covered. That
    /// errs toward a lower score, the direction the score took before this
    /// factor existed. A file with no function has nothing to test.
    pub async fn untested_targets(&self, targets: &[String]) -> usize {
        let index = self.read().await;
        // One pass over every call, so a directory target costs one scan.
        let tested: HashSet<&str> = index
            .entries()
            .flat_map(|(_, _, symbols)| {
                symbols
                    .calls
                    .iter()
                    .filter(|call| {
                        call.caller
                            .and_then(|caller| symbols.definitions.get(caller))
                            .is_some_and(|caller| caller.is_test)
                    })
                    .map(|call| call.name.as_str())
            })
            .collect();
        index
            .entries()
            .filter(|(path, _, _)| path.ends_with(".rs"))
            .filter(|(path, _, _)| targets.iter().any(|target| covers(target, path)))
            .filter(|(_, _, symbols)| untested(symbols, &tested))
            .count()
    }
}

/// Whether `symbols` define a function, no test code, and no function
/// `tested` names.
fn untested(symbols: &FileSymbols, tested: &HashSet<&str>) -> bool {
    if symbols.definitions.iter().any(|symbol| symbol.is_test) {
        return false;
    }
    let mut functions = symbols
        .definitions
        .iter()
        .filter(|symbol| matches!(symbol.kind, SymbolKind::Function | SymbolKind::Method))
        .peekable();
    functions.peek().is_some() && functions.all(|function| !tested.contains(function.name.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One file per case: tested by its own module, called from an
    /// integration test, untested, called only from non-test code, and
    /// holding no function at all.
    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (relative, contents) in [
            (
                "src/lib.rs",
                "pub mod a;\npub mod b;\npub mod c;\npub mod d;\npub mod e;\n",
            ),
            (
                "src/a.rs",
                "pub fn parse() {}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { parse(); }\n}\n",
            ),
            ("src/b.rs", "pub fn render() {}\n"),
            ("tests/it.rs", "#[test]\nfn it() { demo::b::render(); }\n"),
            ("src/c.rs", "pub fn lonely() { crate::e::other(); }\n"),
            ("src/d.rs", "pub struct Only;\n"),
            ("src/e.rs", "pub fn other() {}\n"),
            ("notes.md", "src/c.rs\n"),
        ] {
            let path = root.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        root
    }

    #[tokio::test]
    async fn a_file_whose_functions_no_test_calls_is_untested() {
        let root = project();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        assert_eq!(graph.untested_targets(&["src/c.rs".into()]).await, 1);
        // e.rs is called, but only from c.rs, which is not test code.
        assert_eq!(
            graph
                .untested_targets(&["src/c.rs".into(), "src/e.rs".into()])
                .await,
            2
        );
        // A directory target stands for each indexed file under it.
        assert_eq!(graph.untested_targets(&["src/".into()]).await, 2);
        assert_eq!(graph.untested_targets(&[".".into()]).await, 2);
    }

    #[tokio::test]
    async fn a_tested_file_or_one_with_no_function_is_no_gap() {
        let root = project();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();

        for target in [
            "src/a.rs",
            "src/b.rs",
            "tests/it.rs",
            "src/d.rs",
            "src/lib.rs",
            "notes.md",
            "src/missing.rs",
        ] {
            assert_eq!(
                graph.untested_targets(&[target.into()]).await,
                0,
                "{target}"
            );
        }
        let unbuilt = CodeGraphService::new(root.path().to_path_buf());
        assert_eq!(unbuilt.untested_targets(&["src/c.rs".into()]).await, 0);
    }
}
