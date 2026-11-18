//! The Rust item reader `pub:` acceptance criteria are decided with
//! (I-032 S3; [design](../../../../docs/core/adaptive-orchestration.md#recommended-shape-option-b)).

use koteli_core::criteria::PublicItems;
use koteli_semantic::{Visibility, extract_rust};

use crate::code_graph::PARSE_BUDGET;

/// Reads a Rust source's public, non-test items with the semantic parser,
/// as the code graph does.
pub struct RustPublicItems;

impl PublicItems for RustPublicItems {
    fn public_items(&self, source: &str) -> Option<Vec<String>> {
        let symbols = extract_rust(source, PARSE_BUDGET).ok()?;
        Some(
            symbols
                .definitions
                .iter()
                .filter(|symbol| symbol.visibility == Visibility::Public && !symbol.is_test)
                .map(|symbol| {
                    let mut path = symbol.module_path.clone();
                    path.extend(symbol.owner.clone());
                    path.push(symbol.name.clone());
                    path.join("::")
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "pub fn parse() {}\n\
        fn private() {}\n\
        pub(crate) fn crate_only() {}\n\
        pub mod inner {\n\
            pub struct Parser;\n\
            impl Parser {\n\
                pub fn new() -> Self { Parser }\n\
                fn hidden(&self) {}\n\
            }\n\
        }\n\
        #[cfg(test)]\n\
        mod tests {\n\
            pub fn helper() {}\n\
        }\n";

    #[test]
    fn public_non_test_items_are_named_by_their_path_in_the_file() {
        let items = RustPublicItems.public_items(SOURCE).unwrap();
        for wanted in ["parse", "inner", "inner::Parser", "inner::Parser::new"] {
            assert!(
                items.iter().any(|item| item == wanted),
                "{wanted} in {items:?}"
            );
        }
        for unwanted in ["private", "crate_only", "hidden", "helper"] {
            assert!(
                !items.iter().any(|item| item.ends_with(unwanted)),
                "{unwanted} in {items:?}"
            );
        }
    }

    /// WHY: the parser recovers from syntax errors, so a broken item is
    /// not declared and a `pub:` criterion naming it is unmet; `TypeCheck`
    /// rejects such a change anyway.
    #[test]
    fn a_broken_item_is_not_declared() {
        let items = RustPublicItems
            .public_items("pub fn broken( {\npub fn fine() {}\n")
            .unwrap();
        assert!(!items.iter().any(|item| item == "broken"), "{items:?}");
    }
}
