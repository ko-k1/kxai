//! What extraction finds in a file: definitions and the calls between them.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// What a definition is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    /// A free function.
    Function,
    /// A function inside an `impl` block or a trait.
    Method,
    Struct,
    Enum,
    Trait,
    /// A type alias or an associated type.
    Type,
    Const,
    Static,
    Module,
    /// A `macro_rules!` definition.
    Macro,
}

impl SymbolKind {
    pub const ALL: [Self; 10] = [
        Self::Function,
        Self::Method,
        Self::Struct,
        Self::Enum,
        Self::Trait,
        Self::Type,
        Self::Const,
        Self::Static,
        Self::Module,
        Self::Macro,
    ];

    /// The lowercase name tool arguments and output use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Type => "type",
            Self::Const => "const",
            Self::Static => "static",
            Self::Module => "module",
            Self::Macro => "macro",
        }
    }

    /// The kind named `value`, as [`Self::as_str`] spells it.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Whether calling this kind of definition is possible.
    pub fn is_callable(self) -> bool {
        matches!(self, Self::Function | Self::Method)
    }
}

/// How far a definition is visible, as its source declares it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// `pub`
    Public,
    /// `pub(crate)`
    PubCrate,
    /// `pub(super)`, `pub(self)`, or `pub(in path)`
    Restricted,
    /// No modifier.
    Private,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "pub",
            Self::PubCrate => "pub(crate)",
            Self::Restricted => "pub(restricted)",
            Self::Private => "private",
        }
    }
}

/// One definition found in a source file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// The type or trait a method or associated item belongs to.
    pub owner: Option<String>,
    /// Inline `mod` blocks around the definition within its file.
    pub module_path: Vec<String>,
    pub visibility: Visibility,
    /// 1-based first line.
    pub line: usize,
    /// 1-based last line.
    pub end_line: usize,
    /// Test code: a `#[test]`-style function, or anything inside a
    /// `#[cfg(test)]` module.
    pub is_test: bool,
}

impl Symbol {
    /// `Owner::name` for an owned item, `name` otherwise.
    pub fn qualified_name(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner}::{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// How a call site names what it calls.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    /// `name(..)`
    Plain,
    /// `Qualifier::name(..)`, keeping the path segment just before the name.
    /// `Self` has already been replaced by the enclosing impl's type.
    Qualified(String),
    /// `self.name(..)`: the enclosing impl's own method, when it has one.
    SelfMethod,
    /// `receiver.name(..)`: the receiver's type is unknown to syntax.
    Method,
    /// `name!(..)`
    Macro,
}

impl CallKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Plain | Self::Qualified(_) => "call",
            Self::SelfMethod | Self::Method => "method call",
            Self::Macro => "macro",
        }
    }
}

/// One call site found in a source file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallSite {
    pub name: String,
    pub kind: CallKind,
    /// 1-based line.
    pub line: usize,
    /// Index into the file's definitions of the function containing the call;
    /// `None` outside any function, such as in a `const` initializer.
    pub caller: Option<usize>,
    /// For a qualified call, every segment of its qualifier: `[a, b]` for
    /// `a::b::name(..)`, `Self` replaced as in [`CallKind::Qualified`].
    /// Empty for other calls, and when the qualifier is not a plain path
    /// (`Vec::<T>::new`, `<T as Trait>::name`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
}

/// One name a `use` declaration brings into scope, or, for a glob
/// (`a::*`), the module whose names it brings.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    /// The name the scope uses: the alias, or the path's last segment; `*`
    /// for a glob.
    pub name: String,
    /// The imported path, one segment each; the last is the item's own name,
    /// or, for a glob, the module's.
    pub path: Vec<String>,
    /// Inline `mod` blocks around the declaration within its file.
    pub module_path: Vec<String>,
    /// Index into the file's definitions of the function whose body holds
    /// the declaration; `None` for a module-level import.
    pub function: Option<usize>,
    /// 1-based line.
    pub line: usize,
    /// The declaration's visibility: anything but private re-exports the
    /// name from the module it is declared in.
    pub visibility: Visibility,
    /// `a::*`: every name of the module `path` names.
    pub glob: bool,
}

/// Everything extraction found in one file.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSymbols {
    pub definitions: Vec<Symbol>,
    pub calls: Vec<CallSite>,
    pub imports: Vec<Import>,
    /// The file did not parse cleanly; the results cover what the parser's
    /// error recovery kept.
    pub has_errors: bool,
}

/// One definition, located in its file.
#[derive(Clone, Copy, Debug)]
pub struct Definition<'a> {
    pub file: &'a str,
    /// Index into the file's definitions.
    pub index: usize,
    pub symbol: &'a Symbol,
}

impl<'a> Definition<'a> {
    /// The pair that identifies this definition within one index view.
    pub fn key(&self) -> (&'a str, usize) {
        (self.file, self.index)
    }

    /// Test code, by its source or by where its file lives.
    pub fn is_test(&self) -> bool {
        self.symbol.is_test || is_test_path(self.file)
    }
}

/// Whether `path` holds tests by convention: a `tests` directory, or a
/// `tests.rs` / `test.rs` module file.
pub fn is_test_path(path: &str) -> bool {
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        if (!last && segment == "tests") || (last && matches!(segment, "tests.rs" | "test.rs")) {
            return true;
        }
    }
    false
}

/// The definitions of many files, looked up by name.
#[derive(Debug, Default)]
pub struct SymbolTable<'a> {
    by_name: HashMap<&'a str, Vec<Definition<'a>>>,
}

impl<'a> SymbolTable<'a> {
    /// Index every definition of `files` by name, in file then source order.
    pub fn from_files(files: impl IntoIterator<Item = (&'a str, &'a FileSymbols)>) -> Self {
        let mut by_name: HashMap<&'a str, Vec<Definition<'a>>> = HashMap::new();
        for (file, symbols) in files {
            for (index, symbol) in symbols.definitions.iter().enumerate() {
                by_name
                    .entry(symbol.name.as_str())
                    .or_default()
                    .push(Definition {
                        file,
                        index,
                        symbol,
                    });
            }
        }
        Self { by_name }
    }

    /// Every definition named `name`.
    pub fn lookup(&self, name: &str) -> &[Definition<'a>] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str, kind: SymbolKind, owner: Option<&str>) -> Symbol {
        Symbol {
            name: name.into(),
            kind,
            owner: owner.map(str::to_owned),
            module_path: Vec::new(),
            visibility: Visibility::Public,
            line: 1,
            end_line: 1,
            is_test: false,
        }
    }

    #[test]
    fn test_files_are_recognized_by_convention() {
        for path in [
            "crates/core/tests/runtime.rs",
            "tests/cli.rs",
            "src/extract/tests.rs",
            "src/test.rs",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in [
            "src/tests_helper.rs",
            "src/lib.rs",
            "tests.rs.bak/x.rs",
            "src/contest.rs",
        ] {
            assert!(!is_test_path(path), "{path}");
        }
    }

    #[test]
    fn kinds_round_trip_through_their_names() {
        for kind in SymbolKind::ALL {
            assert_eq!(SymbolKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(SymbolKind::parse("impl"), None);
        assert!(SymbolKind::Method.is_callable());
        assert!(!SymbolKind::Struct.is_callable());
    }

    #[test]
    fn owned_items_are_qualified_by_their_owner() {
        assert_eq!(
            symbol("new", SymbolKind::Method, Some("Parser")).qualified_name(),
            "Parser::new"
        );
        assert_eq!(
            symbol("main", SymbolKind::Function, None).qualified_name(),
            "main"
        );
    }

    #[test]
    fn the_table_finds_every_definition_of_a_name_across_files() {
        let first = FileSymbols {
            definitions: vec![
                symbol("reduce", SymbolKind::Function, None),
                symbol("Model", SymbolKind::Struct, None),
            ],
            ..FileSymbols::default()
        };
        let second = FileSymbols {
            definitions: vec![symbol("reduce", SymbolKind::Method, Some("Model"))],
            ..FileSymbols::default()
        };

        let table = SymbolTable::from_files([("a.rs", &first), ("b.rs", &second)]);

        let found: Vec<_> = table
            .lookup("reduce")
            .iter()
            .map(|definition| (definition.file, definition.index))
            .collect();
        assert_eq!(found, [("a.rs", 0), ("b.rs", 0)]);
        assert!(table.lookup("missing").is_empty());
    }
}
