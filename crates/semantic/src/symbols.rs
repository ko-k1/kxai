use crate::parser::SourceSpan;

#[derive(Clone)]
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

#[derive(Clone)]
pub enum Visibility {
    Public,
    PubCrate,
    Private,
}

#[derive(Clone)]
pub struct Reference {
    pub file: String,
    pub span: SourceSpan,
}

#[derive(Clone)]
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
