//! Rust source → definitions and call sites, read from its syntax tree.
//!
//! WHY syntax only: a syntax tree is deterministic, fast, and needs nothing
//! but the file. It cannot resolve names — which method a `.name()` call
//! reaches depends on types — so the index tags every edge with how it was
//! matched instead of pretending to precision it does not have.

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Tree};

use crate::symbols::{CallKind, CallSite, FileSymbols, Import, Symbol, SymbolKind, Visibility};

/// Which extraction made a [`FileSymbols`]: bump it whenever the same source
/// would extract differently, or the serialized form of the results changes.
///
/// WHY: a stored index is trusted while a file's stamp is unchanged, so only
/// this tells it that its symbols came from an older extraction.
pub const EXTRACTION_VERSION: u32 = 4;

/// Longest name kept from the source, in characters.
///
/// WHY: names come from untrusted source, and a fallback path can take the
/// text of a whole type expression; output that quotes a name stays bounded.
const MAX_NAME_CHARS: usize = 120;

/// Most segments an imported path keeps; a longer one is not recorded.
///
/// WHY: each group of a use tree copies the path so far, so an unbounded
/// path would make a deeply nested tree in untrusted source cost time
/// quadratic in its depth. Real paths are far shorter.
const MAX_IMPORT_SEGMENTS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ExtractError {
    #[error("the Rust grammar could not be loaded: {0}")]
    Grammar(String),
    #[error("parsing did not finish within {0:?}")]
    Budget(Duration),
}

/// Parse `source` as Rust within `budget` and list what it defines and calls.
///
/// A file with syntax errors still yields what the parser's error recovery
/// kept, with [`FileSymbols::has_errors`] set.
pub fn extract_rust(source: &str, budget: Duration) -> Result<FileSymbols, ExtractError> {
    let tree = parse(source, budget)?;
    Ok(collect(source, &tree))
}

fn parse(source: &str, budget: Duration) -> Result<Tree, ExtractError> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .map_err(|error| ExtractError::Grammar(error.to_string()))?;
    let deadline = Instant::now() + budget;
    // WHY: the source is untrusted; a pathological file must cost a bounded
    // amount of time rather than stall the thread that parses it.
    let mut progress = |_: &ParseState| {
        if Instant::now() >= deadline {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let bytes = source.as_bytes();
    parser
        .parse_with_options(
            &mut |offset, _| bytes.get(offset..).unwrap_or_default(),
            None,
            Some(ParseOptions::new().progress_callback(&mut progress)),
        )
        .ok_or(ExtractError::Budget(budget))
}

/// Siblings inspected for an item's attributes and doc comments.
///
/// WHY: attributes are siblings before the item, and a run of them is
/// unbounded in untrusted source.
const MAX_ATTRIBUTE_SIBLINGS: usize = 64;

/// What a point in the tree is inside of.
#[derive(Clone, Debug, Default)]
struct Scope {
    module_path: Vec<String>,
    /// Owner given to definitions directly inside: an impl's type or a trait.
    owner: Option<String>,
    /// What `Self` names here.
    self_type: Option<String>,
    /// The function containing this point, as an index into definitions.
    function: Option<usize>,
    /// Inside a `#[cfg(test)]` module or a test function.
    in_test: bool,
}

/// Walk the tree once, depth first, without recursion.
///
/// WHY iterative: the source is untrusted, and nesting depth is unbounded; a
/// recursive walk would let one file overflow the stack of the thread that
/// indexes it.
fn collect(source: &str, tree: &Tree) -> FileSymbols {
    let mut out = FileSymbols {
        has_errors: tree.root_node().has_error(),
        ..FileSymbols::default()
    };
    // INVARIANT: a scope pushed while visiting a node at depth `d` is
    // recorded with `d + 1` and applies to that node's descendants only; the
    // root scope (depth 0) is never popped.
    let mut scopes: Vec<(usize, Scope)> = vec![(0, Scope::default())];
    let mut cursor = tree.walk();
    let mut depth = 0usize;
    loop {
        let node = cursor.node();
        let inner = scopes
            .last()
            .and_then(|(_, scope)| visit(node, scope, source, &mut out));
        if let Some(inner) = inner {
            scopes.push((depth + 1, inner));
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        loop {
            while scopes.len() > 1 && scopes.last().is_some_and(|(start, _)| *start > depth) {
                scopes.pop();
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
            depth -= 1;
        }
    }
}

/// Record what `node` defines or calls; return the scope its descendants
/// see, when it opens one.
fn visit(node: Node<'_>, scope: &Scope, source: &str, out: &mut FileSymbols) -> Option<Scope> {
    match node.kind() {
        "mod_item" => {
            let name = field_name(node, "name", source)?;
            let in_test = scope.in_test || marked_test(node, source);
            define(
                out,
                scope,
                SymbolKind::Module,
                name.clone(),
                node,
                source,
                in_test,
            );
            let module_path = scope.module_path.iter().cloned().chain([name]).collect();
            Some(Scope {
                module_path,
                in_test,
                ..Scope::default()
            })
        }
        "function_item" | "function_signature_item" => {
            let name = field_name(node, "name", source)?;
            let kind = if scope.owner.is_some() {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = scope.in_test || marked_test(node, source);
            let index = define(out, scope, kind, name, node, source, is_test);
            // A function's body defines free items again, but `Self` still
            // means the enclosing impl's type.
            Some(Scope {
                module_path: scope.module_path.clone(),
                owner: None,
                self_type: scope.self_type.clone(),
                function: Some(index),
                in_test: is_test,
            })
        }
        "impl_item" => {
            let self_type = type_name(node.child_by_field_name("type")?, source);
            Some(Scope {
                module_path: scope.module_path.clone(),
                owner: Some(self_type.clone()),
                self_type: Some(self_type),
                function: scope.function,
                in_test: scope.in_test || marked_test(node, source),
            })
        }
        "trait_item" => {
            let name = field_name(node, "name", source)?;
            let in_test = scope.in_test || marked_test(node, source);
            define(
                out,
                scope,
                SymbolKind::Trait,
                name.clone(),
                node,
                source,
                in_test,
            );
            Some(Scope {
                module_path: scope.module_path.clone(),
                owner: Some(name.clone()),
                self_type: Some(name),
                function: scope.function,
                in_test,
            })
        }
        kind => {
            if let Some(defined) = defined_kind(kind) {
                if let Some(name) = field_name(node, "name", source) {
                    let is_test = scope.in_test || marked_test(node, source);
                    define(out, scope, defined, name, node, source, is_test);
                }
            } else if kind == "use_declaration" {
                record_imports(out, scope, node, source);
            } else if kind == "call_expression" {
                if let Some((name, call, path)) = node
                    .child_by_field_name("function")
                    .and_then(|target| call_target(target, scope, source))
                {
                    record_call(out, scope, name, call, path, node);
                }
            } else if kind == "macro_invocation"
                && let Some(name) = node
                    .child_by_field_name("macro")
                    .and_then(|target| last_segment(target, source))
            {
                record_call(out, scope, name, CallKind::Macro, Vec::new(), node);
            }
            None
        }
    }
}

/// The kind of a named definition that opens no scope of its own.
fn defined_kind(kind: &str) -> Option<SymbolKind> {
    match kind {
        "struct_item" | "union_item" => Some(SymbolKind::Struct),
        "enum_item" => Some(SymbolKind::Enum),
        "type_item" | "associated_type" => Some(SymbolKind::Type),
        "const_item" => Some(SymbolKind::Const),
        "static_item" => Some(SymbolKind::Static),
        "macro_definition" => Some(SymbolKind::Macro),
        _ => None,
    }
}

fn define(
    out: &mut FileSymbols,
    scope: &Scope,
    kind: SymbolKind,
    name: String,
    node: Node<'_>,
    source: &str,
    is_test: bool,
) -> usize {
    out.definitions.push(Symbol {
        name,
        kind,
        owner: scope.owner.clone(),
        module_path: scope.module_path.clone(),
        visibility: visibility(node, source),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_test,
    });
    out.definitions.len() - 1
}

/// The attributes written just before `node`, nearest first, without their
/// `#[` `]`; doc comments between them are skipped.
fn attributes(node: Node<'_>, source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut sibling = node.prev_sibling();
    for _ in 0..MAX_ATTRIBUTE_SIBLINGS {
        let Some(previous) = sibling else {
            break;
        };
        match previous.kind() {
            "attribute_item" => {
                let written = text(previous, source);
                found.push(
                    written
                        .trim_start_matches("#[")
                        .trim_end_matches(']')
                        .trim()
                        .to_owned(),
                );
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = previous.prev_sibling();
    }
    found
}

/// Whether `node`'s own attributes mark it as test code: `#[cfg(test)]` on
/// any item, or a test attribute on a function.
fn marked_test(node: Node<'_>, source: &str) -> bool {
    let is_function = node.kind() == "function_item";
    attributes(node, source)
        .iter()
        .any(|attribute| is_cfg_test(attribute) || (is_function && is_test_marker(attribute)))
}

/// `test`, `tokio::test`, `tokio::test(flavor = ..)`: an attribute whose path
/// ends in `test` marks a test function.
fn is_test_marker(attribute: &str) -> bool {
    let path = attribute.split(['(', '=', ' ']).next().unwrap_or_default();
    path.rsplit("::").next() == Some("test")
}

fn is_cfg_test(attribute: &str) -> bool {
    attribute.replace(' ', "") == "cfg(test)"
}

fn record_call(
    out: &mut FileSymbols,
    scope: &Scope,
    name: String,
    kind: CallKind,
    path: Vec<String>,
    node: Node<'_>,
) {
    out.calls.push(CallSite {
        name,
        kind,
        line: node.start_position().row + 1,
        caller: scope.function,
        path,
    });
}

/// Record each name a `use` declaration brings into scope, and each module a
/// glob brings all names of.
///
/// WHY a stack: a use tree's groups nest without bound in untrusted source.
fn record_imports(out: &mut FileSymbols, scope: &Scope, declaration: Node<'_>, source: &str) {
    let Some(argument) = declaration.child_by_field_name("argument") else {
        return;
    };
    let line = declaration.start_position().row + 1;
    // (name, path, glob)
    let mut found: Vec<(String, Vec<String>, bool)> = Vec::new();
    let mut pending = vec![(argument, Vec::new())];
    while let Some((node, prefix)) = pending.pop() {
        if prefix.len() > MAX_IMPORT_SEGMENTS {
            continue;
        }
        let joined = |path: Vec<String>| prefix.iter().cloned().chain(path).collect::<Vec<_>>();
        match node.kind() {
            "use_as_clause" => {
                if let (Some(path), Some(alias)) = (
                    node.child_by_field_name("path")
                        .and_then(|path| path_segments(path, source)),
                    field_name(node, "alias", source),
                ) {
                    found.push((alias, joined(path), false));
                }
            }
            "scoped_use_list" => {
                let prefix = match node.child_by_field_name("path") {
                    Some(path) => match path_segments(path, source) {
                        Some(path) => joined(path),
                        None => continue,
                    },
                    None => prefix,
                };
                if let Some(list) = node.child_by_field_name("list") {
                    pending.push((list, prefix));
                }
            }
            "use_list" => {
                let mut cursor = node.walk();
                let children: Vec<_> = node.named_children(&mut cursor).collect();
                // Reversed, so the stack yields them in source order.
                for child in children.into_iter().rev() {
                    pending.push((child, prefix.clone()));
                }
            }
            // `a::{self}` imports `a` itself.
            "self" if !prefix.is_empty() => {
                if let Some(name) = prefix.last().cloned() {
                    found.push((name, prefix, false));
                }
            }
            "use_wildcard" => {
                let mut cursor = node.walk();
                let module = match node.named_children(&mut cursor).next() {
                    Some(path) => match path_segments(path, source) {
                        Some(path) => joined(path),
                        None => continue,
                    },
                    None => prefix,
                };
                if !module.is_empty() {
                    found.push(("*".to_owned(), module, true));
                }
            }
            _ => {
                if let Some(path) = path_segments(node, source) {
                    let path = joined(path);
                    if let Some(name) = path.last().cloned() {
                        found.push((name, path, false));
                    }
                }
            }
        }
    }
    found.retain(|(_, path, _)| path.len() <= MAX_IMPORT_SEGMENTS);
    let visibility = visibility(declaration, source);
    out.imports
        .extend(found.into_iter().map(|(name, path, glob)| Import {
            name,
            path,
            module_path: scope.module_path.clone(),
            function: scope.function,
            line,
            visibility,
            glob,
        }));
}

/// The segments of a path, first to last: `["crate", "a", "b"]` for
/// `crate::a::b`. A leading `::` adds no segment. `None` when a segment is a
/// macro metavariable or not a plain name.
fn path_segments(path: Node<'_>, source: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut current = Some(path);
    while let Some(node) = current {
        match node.kind() {
            "scoped_identifier" => {
                segments.push(field_name(node, "name", source)?);
                current = node.child_by_field_name("path");
            }
            "identifier" | "crate" | "self" | "super" => {
                segments.push(identifier(node, source)?);
                current = None;
            }
            _ => return None,
        }
    }
    segments.reverse();
    Some(segments)
}

/// The name a call expression calls, how it names it, and a qualified
/// call's whole qualifier ([`CallSite::path`]).
fn call_target(
    target: Node<'_>,
    scope: &Scope,
    source: &str,
) -> Option<(String, CallKind, Vec<String>)> {
    // A turbofish (`name::<T>(..)`) wraps the real target once.
    let target = if target.kind() == "generic_function" {
        target.child_by_field_name("function")?
    } else {
        target
    };
    let in_self = |segment: String| {
        if segment == "Self" {
            scope.self_type.clone().unwrap_or(segment)
        } else {
            segment
        }
    };
    match target.kind() {
        "identifier" => Some((identifier(target, source)?, CallKind::Plain, Vec::new())),
        "scoped_identifier" => {
            let name = field_name(target, "name", source)?;
            let (kind, segments) = match target.child_by_field_name("path") {
                Some(path) => {
                    let qualifier = in_self(last_segment(path, source)?);
                    let segments = path_segments(path, source)
                        .filter(|segments| segments.len() <= MAX_IMPORT_SEGMENTS)
                        .map(|segments| segments.into_iter().map(in_self).collect())
                        .unwrap_or_default();
                    (CallKind::Qualified(qualifier), segments)
                }
                // `::name(..)`: a path from the crate root with no segment.
                None => (CallKind::Plain, Vec::new()),
            };
            Some((name, kind, segments))
        }
        "field_expression" => {
            let name = field_name(target, "field", source)?;
            let on_self = target
                .child_by_field_name("value")
                .is_some_and(|receiver| receiver.kind() == "self");
            Some((
                name,
                if on_self {
                    CallKind::SelfMethod
                } else {
                    CallKind::Method
                },
                Vec::new(),
            ))
        }
        _ => None,
    }
}

/// The last segment of a path: `name` in `a::b::name`, `Vec` in `Vec::<T>`.
fn last_segment(path: Node<'_>, source: &str) -> Option<String> {
    match path.kind() {
        "scoped_identifier" | "scoped_type_identifier" => field_name(path, "name", source),
        "generic_type" => path
            .child_by_field_name("type")
            .and_then(|inner| last_segment(inner, source)),
        _ => identifier(path, source),
    }
}

/// The type an impl block is for, reduced to its base name: `Vec` for
/// `Vec<T>`, `Node` for `&mut tree::Node<'a>`.
fn type_name(node: Node<'_>, source: &str) -> String {
    let mut node = node;
    // WHY a loop: wrapper nesting (`&&&T`) is unbounded in untrusted source.
    loop {
        match node.kind() {
            "generic_type" | "reference_type" | "pointer_type" => {
                match node.child_by_field_name("type") {
                    Some(inner) => node = inner,
                    None => return text(node, source),
                }
            }
            "scoped_type_identifier" => {
                return field_name(node, "name", source).unwrap_or_else(|| text(node, source));
            }
            _ => return text(node, source),
        }
    }
}

fn field_name(node: Node<'_>, field: &str, source: &str) -> Option<String> {
    identifier(node.child_by_field_name(field)?, source)
}

/// The text of a name node, or `None` for a macro metavariable (`$name`),
/// which names nothing until the macro expands.
fn identifier(node: Node<'_>, source: &str) -> Option<String> {
    let name = text(node, source);
    (!name.is_empty() && !name.starts_with('$')).then_some(name)
}

fn text(node: Node<'_>, source: &str) -> String {
    let raw = node.utf8_text(source.as_bytes()).unwrap_or_default();
    raw.chars().take(MAX_NAME_CHARS).collect()
}

fn visibility(node: Node<'_>, source: &str) -> Visibility {
    let mut cursor = node.walk();
    let modifier = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
        .map(|child| text(child, source));
    match modifier.as_deref() {
        None => Visibility::Private,
        Some("pub") => Visibility::Public,
        Some(modifier) if modifier.replace(' ', "") == "pub(crate)" => Visibility::PubCrate,
        Some(_) => Visibility::Restricted,
    }
}

#[cfg(test)]
mod tests;
