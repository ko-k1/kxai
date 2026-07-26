//! Experimental symbol value types and in-memory table.

use crate::parser::SourceSpan;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SymbolKind {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
    Module,
    Type,
    Const,
    Macro,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Visibility {
    Public,
    PubCrate,
    Private,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub file: String,
    pub span: SourceSpan,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub module_path: Vec<String>,
    pub span: SourceSpan,
    pub visibility: Visibility,
    pub file: String,
    pub references: Vec<Reference>,
}

pub struct SymbolTable {
    symbols: Vec<Symbol>,
}

impl SymbolTable {
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
        }
    }

    pub fn add(&mut self, symbol: Symbol) {
        self.symbols.push(symbol);
    }

    pub fn lookup(&self, name: &str) -> Vec<&Symbol> {
        self.symbols.iter().filter(|s| s.name == name).collect()
    }

    pub fn lookup_in_module(&self, name: &str, module: &[String]) -> Vec<&Symbol> {
        self.symbols
            .iter()
            .filter(|s| s.name == name && s.module_path == module)
            .collect()
    }

    pub fn symbols_in_file(&self, file: &str) -> Vec<&Symbol> {
        self.symbols.iter().filter(|s| s.file == file).collect()
    }

    pub fn all(&self) -> &[Symbol] {
        &self.symbols
    }
}

impl Default for SymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str, module_path: &[&str], file: &str) -> Symbol {
        Symbol {
            name: name.into(),
            kind: SymbolKind::Function,
            module_path: module_path.iter().map(|part| (*part).into()).collect(),
            span: SourceSpan { start: 0, end: 1 },
            visibility: Visibility::Public,
            file: file.into(),
            references: Vec::new(),
        }
    }

    #[test]
    fn symbol_table_queries_store_real_entries() {
        let mut table = SymbolTable::new();
        table.add(symbol("reduce", &["gui", "model"], "model.rs"));
        table.add(symbol("reduce", &["tui", "update"], "reducer.rs"));

        assert_eq!(table.lookup("reduce").len(), 2);
        assert_eq!(
            table
                .lookup_in_module("reduce", &["gui".into(), "model".into()])
                .len(),
            1
        );
        assert_eq!(table.symbols_in_file("model.rs").len(), 1);
        assert_eq!(table.all().len(), 2);
    }
}
