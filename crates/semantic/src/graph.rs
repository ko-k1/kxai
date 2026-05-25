use std::collections::{HashMap, HashSet};

pub type ModulePath = String;
pub type FunctionName = String;
pub type TraitName = String;
pub type DomainName = String;

pub struct DependencyGraph {
    edges: HashMap<ModulePath, HashSet<ModulePath>>,
}

impl DependencyGraph {
    pub fn new() -> Self {
        Self {
            edges: HashMap::new(),
        }
    }

    pub fn add_dependency(&mut self, from: ModulePath, to: ModulePath) {
        self.edges.entry(from).or_default().insert(to);
    }

    pub fn dependencies_of(&self, module: &str) -> Vec<&ModulePath> {
        self.edges
            .get(module)
            .map(|s| s.iter().collect())
            .unwrap_or_default()
    }

    pub fn dependents_of(&self, module: &str) -> Vec<ModulePath> {
        let mut result = Vec::new();
        for (from, deps) in &self.edges {
            if deps.contains(module) {
                result.push(from.clone());
            }
        }
        result
    }
}

impl Default for DependencyGraph {
    fn default() -> Self {
        Self::new()
    }
}

pub struct CallGraph {
    edges: HashMap<FunctionName, HashSet<FunctionName>>,
}

impl CallGraph {
    pub fn new() -> Self {
        Self {
            edges: HashMap::new(),
        }
    }

    pub fn add_call(&mut self, caller: FunctionName, callee: FunctionName) {
        self.edges.entry(caller).or_default().insert(callee);
    }

    pub fn callees_of(&self, function: &str) -> Vec<&FunctionName> {
        self.edges
            .get(function)
            .map(|s| s.iter().collect())
            .unwrap_or_default()
    }

    pub fn callers_of(&self, function: &str) -> Vec<FunctionName> {
        let mut result = Vec::new();
        for (caller, callees) in &self.edges {
            if callees.contains(function) {
                result.push(caller.clone());
            }
        }
        result
    }
}

impl Default for CallGraph {
    fn default() -> Self {
        Self::new()
    }
}

pub struct OwnershipGraph {
    domains: HashMap<DomainName, HashSet<String>>,
}

impl OwnershipGraph {
    pub fn new() -> Self {
        Self {
            domains: HashMap::new(),
        }
    }

    pub fn assign(&mut self, domain: DomainName, path: String) {
        self.domains.entry(domain).or_default().insert(path);
    }

    pub fn domain_for(&self, path: &str) -> Option<&DomainName> {
        for (domain, paths) in &self.domains {
            if paths.iter().any(|p| path.starts_with(p)) {
                return Some(domain);
            }
        }
        None
    }

    pub fn paths_in_domain(&self, domain: &str) -> Vec<&String> {
        self.domains
            .get(domain)
            .map(|s| s.iter().collect())
            .unwrap_or_default()
    }
}

impl Default for OwnershipGraph {
    fn default() -> Self {
        Self::new()
    }
}

pub struct TraitImplGraph {
    trait_impls: HashMap<TraitName, HashSet<String>>,
}

impl TraitImplGraph {
    pub fn new() -> Self {
        Self {
            trait_impls: HashMap::new(),
        }
    }

    pub fn add_implementor(&mut self, trait_name: TraitName, implementor: String) {
        self.trait_impls
            .entry(trait_name)
            .or_default()
            .insert(implementor);
    }

    pub fn implementors_of(&self, trait_name: &str) -> Vec<&String> {
        self.trait_impls
            .get(trait_name)
            .map(|s| s.iter().collect())
            .unwrap_or_default()
    }

    pub fn traits_implemented_by(&self, implementor: &str) -> Vec<TraitName> {
        let mut result = Vec::new();
        for (trait_name, impls) in &self.trait_impls {
            if impls.contains(implementor) {
                result.push(trait_name.clone());
            }
        }
        result
    }
}

impl Default for TraitImplGraph {
    fn default() -> Self {
        Self::new()
    }
}
