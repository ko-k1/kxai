//! Experimental semantic-index contracts and honest unsupported results.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::graph::{CallGraph, DependencyGraph, OwnershipGraph, TraitImplGraph};
use crate::symbols::{Symbol, SymbolTable};
use crate::{ExperimentalError, ExperimentalResult};

pub struct ValidationKind;

pub struct InterfaceBreak;

pub struct TraitDef;

pub struct ImpactReport {
    pub changed_symbols: Vec<Symbol>,
    pub affected_files: Vec<PathBuf>,
    pub affected_tests: Vec<PathBuf>,
    pub affected_traits: Vec<TraitDef>,
    pub broken_interfaces: Vec<InterfaceBreak>,
}

pub struct SemanticIndex {
    pub symbol_table: SymbolTable,
    pub dependency_graph: DependencyGraph,
    pub call_graph: CallGraph,
    pub ownership_graph: OwnershipGraph,
    pub trait_impl_graph: TraitImplGraph,
    pub file_index: HashMap<String, u64>,
}

impl SemanticIndex {
    pub fn new() -> Self {
        Self {
            symbol_table: SymbolTable::new(),
            dependency_graph: DependencyGraph::new(),
            call_graph: CallGraph::new(),
            ownership_graph: OwnershipGraph::new(),
            trait_impl_graph: TraitImplGraph::new(),
            file_index: HashMap::new(),
        }
    }

    pub fn get_changed_since(&self, _baseline: u64) -> ExperimentalResult<Vec<String>> {
        Err(ExperimentalError::not_implemented("get_changed_since"))
    }

    pub fn impact_analysis(&self, _changed_files: &[PathBuf]) -> ExperimentalResult<ImpactReport> {
        Err(ExperimentalError::not_implemented("impact_analysis"))
    }

    pub fn to_cache(&self) -> ExperimentalResult<Vec<u8>> {
        Err(ExperimentalError::not_implemented("to_cache"))
    }
}

impl Default for SemanticIndex {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_analysis_and_cache_are_explicitly_unavailable() {
        let index = SemanticIndex::new();

        assert!(matches!(
            index.get_changed_since(0),
            Err(ExperimentalError::NotImplemented {
                operation: "get_changed_since"
            })
        ));
        assert!(matches!(
            index.impact_analysis(&[]),
            Err(ExperimentalError::NotImplemented {
                operation: "impact_analysis"
            })
        ));
        assert!(matches!(
            index.to_cache(),
            Err(ExperimentalError::NotImplemented {
                operation: "to_cache"
            })
        ));
    }
}
