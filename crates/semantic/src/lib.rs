#![doc = "A syntactic code graph: Rust definitions, references, and call edges."]
#![doc = ""]
#![doc = "Extraction reads a file's syntax tree (tree-sitter); the index answers"]
#![doc = "where a name is defined, what refers to it, and who calls whom. Every"]
#![doc = "call edge says how it was matched, because syntax cannot resolve every"]
#![doc = "name. The crate is pure: no filesystem, network, or async runtime."]

pub mod extract;
pub mod index;
pub mod symbols;

pub use extract::{EXTRACTION_VERSION, ExtractError, extract_rust};
pub use index::{
    CallNode, CallTree, CodeIndex, Direction, EdgeProvenance, FileStamp, IndexView, MAX_CALL_DEPTH,
    ModuleEdge, ModuleNode, NameOnly, Reference,
};
pub use symbols::{
    CallKind, CallSite, Definition, FileSymbols, Import, Symbol, SymbolKind, SymbolTable,
    Visibility,
};
