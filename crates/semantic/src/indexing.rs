use std::collections::HashMap;
use std::path::PathBuf;

use crate::graph::{CallGraph, DependencyGraph, OwnershipGraph, TraitImplGraph};
use crate::symbols::{Symbol, SymbolTable};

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

    pub fn get_changed_since(&self, _baseline: u64) -> Vec<String> {
        Vec::new()
    }

    pub fn impact_analysis(&self, _changed_files: &[PathBuf]) -> ImpactReport {
        ImpactReport {
            changed_symbols: Vec::new(),
            affected_files: Vec::new(),
            affected_tests: Vec::new(),
            affected_traits: Vec::new(),
            broken_interfaces: Vec::new(),
        }
    }

    pub fn to_cache(&self) -> Vec<u8> {
        bincode_cache(self)
    }
}

impl Default for SemanticIndex {
    fn default() -> Self {
        Self::new()
    }
}

fn bincode_cache(_index: &SemanticIndex) -> Vec<u8> {
    Vec::new()
}
