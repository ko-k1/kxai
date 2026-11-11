---
title: Semantic indexing
tags: [semantic, parsing, ast, symbol, graph, tree-sitter, code-graph]
related: [../adr/0007-syntactic-code-graph.md, ../agents/conversational-agent.md, ../architecture/architecture.md, knowledge-compression.md, ../agents/memory-model.md, ../core/consistency-model.md]
glossary: [Semantic Index, Code Graph, Edge Provenance, Impact Analysis]
priority: required
reading_order: 5
---

# Semantic indexing

Status: **Current — syntactic code graph for Rust, kept between daemon runs;
resolved edges and symbol-level impact analysis are Future** as of 2026-11-12.

## Goal

This page describes what the code graph indexes, how chat turns query it,
and where its answers stop. The decision and its alternatives are recorded in
[ADR-0007](../adr/0007-syntactic-code-graph.md).

## Current behavior

`koteli-semantic` is a pure library. It parses each Rust file with
tree-sitter and extracts:

- **definitions:** functions, methods, structs and unions, enums, traits, type
  aliases and associated types, consts, statics, modules, and `macro_rules!`
  macros. Each carries its owner (the impl's type or the trait), its
  inline-module path, visibility, first and last line, and whether it is test
  code;
- **call sites:** plain, qualified, `self`, and other method calls, plus
  macro invocations. Each carries its line and the function it is written in,
  and a qualified call its whole qualifier path (`a::b` for `a::b::f()`,
  none when the qualifier is generic);
- **imports:** each name a `use` declaration brings into scope, with its full
  path and where it applies: the module it is declared in, or the function
  whose body holds it, and its visibility. Groups, `self`, and `as` aliases
  are followed; a glob (`a::*`) is kept as the module it names, and a path
  longer than 32 segments is not kept.

A file with syntax errors keeps what the parser's error recovery found and is
flagged. `CodeIndex` keeps each file's results with a size-and-mtime stamp.
`IndexView` answers queries over the index plus an overlay of replaced,
added, or hidden files.

`koteli-application::code_graph::CodeGraphService` owns one index per daemon
project. The daemon starts building it in the background as soon as it has
started, and refreshes it before every query: changed files are parsed again,
deleted ones dropped, and files that failed are retried only once they
change. Listing and parsing run on blocking threads. Shutdown stops a running
parse between files, and a refresh cut short writes nothing.

Each refresh also names the project's library crates: for every listed
`src/lib.rs`, the sibling `Cargo.toml` gives the name code uses for it
(`[lib] name`, else the package name with `-` spelled `_`). A name two crates
share, a missing manifest, or one that does not parse names nothing. The
manifest beside each listed `src/lib.rs` or `src/main.rs` also gives the
dependencies that crate renames (`kc = { package = "koteli-core" }`, in any
dependency table, also under `[target.…]`, or `kc = { workspace = true }`
renamed in the root `Cargo.toml`'s `[workspace.dependencies]`), each kept
when the package is a listed library whose package name no other shares. The
names and renames are read again on every refresh and are not stored.

## Chat tools

Daemon chat turns granted `read` and rooted inside the project get four
read-only tools. The argument contract is in
[Conversational agent](../agents/conversational-agent.md#built-in-tool-contracts).

| Tool | Answers |
|---|---|
| `find_symbol` | Definitions of a name, `Owner::name`, or `module::name` (free items have no owner), optionally of one kind: path and line, kind, qualified name, visibility |
| `find_references` | Call sites naming the name as written, each with the function it is in |
| `call_graph` | Callers or callees of one function or method, 1–3 levels deep, cycles cut, at most `max_nodes` edges |
| `module_graph` | The files or crates one file or crate depends on, or those that depend on it, with the lines naming each; crates outside the index by name ([module graph](#module-graph)) |

Paths are relative to the turn root, and results outside it are left out
and counted. In a call tree, a function outside the root that leads to one
inside it stays as an unnamed `(outside this turn's root)` step, and a call
line in a file outside the root is not shown. The turn's own staged `.rs`
files replace their disk versions for its queries, and a file it deleted is
hidden. Every answer ends with the number of files indexed and any that
could not be. Test code is marked `(test)`.

## Edge provenance

| Provenance | Call form | Matched against |
|---|---|---|
| `qualified` | `Owner::name(..)`, `module::name(..)`, `Self::name(..)` | Callables owned by `Owner`, or free functions in a module or file of that name |
| `self method` | `self.name(..)` | The calling type's own methods (in a trait's default method, the trait's) |
| `import` | `name(..)` where the calling function or its module imports `name` (or an alias of it) with `use path::module::item`, or, with no such import, has a glob `use path::module::*` | Free functions named `item` (or `name`) in a module or file named `module`, or what that module re-exports under the name |
| `by name` | `name(..)` with no import to follow, or one that matches nothing in the project | Free functions of that name, the calling file's first |
| `macro` | `name!(..)` | `macro_rules!` definitions of that name |
| name only | `value.name(..)`, or `self.name(..)` when the calling type has no such method | Every method of that name: summarized per function, not listed |

A qualifier that is an imported alias (`use a::Node as N; N::new()`) is read
as the name it imports. A function's own `use` comes before its module's.

Path keywords are read from where the `use` is declared. `crate` is the
crate root, the `src/lib.rs` (else `src/main.rs`) above the file; `self` is
the declaring module; `super` is the inline `mod` around it, else the file
that declares the file's module (`a.rs` or `a/mod.rs` for `a/b.rs`, the
crate root for a file directly in `src`). So `use super::*` in a test module
reaches the module it tests, and `super::super` climbs twice. A file outside
any `src` has no crate root, so `crate` there is matched by name.
Qualified calls of keywords alone (`crate::f()`, `self::f()`, `super::f()`,
`super::super::f()`) resolve the same way.

A path that starts with a crate name or a path keyword stays in that crate:
`koteli_core::repo::fetch` and `crate::repo::fetch` (in an import, a
re-export, or a qualified call) match a module `repo` only under that
crate's `src/`, while a bare `repo::fetch()` may still be any crate's.

A crate name (`use koteli_core::run`, `koteli_core::run()`, or
`find_symbol koteli_core::run`) names the top level of that crate's
`src/lib.rs`, not an inline `mod` in it.

In a crate that renames a dependency, the new name works like a crate name in
that crate's files only, ahead of any crate it shadows: `use kc::fetch` and
`kc::fetch()` reach the top level of the renamed crate's root, and
`kc::repo::fetch` its `repo`.

When the module an import names holds no function of the name, the index
follows that module's re-exports: a `pub use` (any visibility but private) of
the name, renamed with `as` or not, or a public glob, declared in a file or
inline `mod` of the module's name. It follows at most four of them in a
chain, cuts cycles, and keeps the nearest step that finds a function. A
function of the name in the calling file's own module shadows every glob,
as in Rust. Callers of a function include calls through the names it is
re-exported under.

An edge shows `N candidates` when several definitions share the matched
name, and `N calls` when one function calls the other more than once. When a
function reaches another both precisely and by name only, the precise edge is
kept. A call that matches nothing in the project has no edge.

## Module graph

`module_graph` resolves module paths the way Rust does, one segment at a
time, so each edge leads to one file rather than to every module of a name.
A path starts from `crate`, `self`, `super`, a workspace crate's name (a
renamed one in the crate that renames it), or a child module of where it is
written (`graph::Node` beside `mod graph;`); each next segment that names a
module steps into `name.rs`, `name/mod.rs`, or an inline `mod`, and the
rest names items. A segment that is no child module but that the module
re-exports (`pub use engine::start;`, `pub use engine::parts as kit;`, or
a `pub use shapes::*;` glob whose module holds it) is followed to where
the re-export points, at most four re-exports deep, and the walk goes on
from there; the module's own item of that name shadows a glob. An edge is
to the file holding the deepest module reached: through a facade, the
module that defines the item.

- Every `use`, in a module or a function, counts. Its first segment may also
  be a name another `use` in scope brought in (`use a::graph as g; use
  g::edge;`). A lower-case first segment that is none of these is a crate
  outside the index (`std`, `serde`), listed by name; an upper-case one is a
  type or variant and has no edge.
- A qualified call (`koteli_core::repo::fetch()`, `crate::util::f()`) counts
  when its path starts from a keyword, a workspace crate, or a child module.
  A call through a name a `use` brought in repeats that `use`, and any other
  qualifier is a type.
- A file's dependencies are the files and outside crates its paths lead to;
  its dependents are the files whose paths lead to it. A crate's are the same
  summed over the files under its `src/`, leaving out edges within the
  crate; `src/main.rs` beside `src/lib.rs` is the same crate, and a file
  outside `src` (tests, benches, `build.rs`) belongs to none.
- A `module` argument ending in `.rs` is a file, one containing `/` a crate
  directory, and anything else a library name (`koteli-core` is read as
  `koteli_core`); a binary crate is named by its directory.
- Not followed: `#[path]` attributes, and modules a macro makes or `cfg`
  selects at build time. A chain of more than four re-exports stops at the
  fourth.

## Prerequisites met

While the crate was quarantined (refactor Phase 11 until ADR-0007), this
page required six things of any production use:

| Prerequisite | How it is met |
|---|---|
| Real parser adapters with language and version contracts | `tree-sitter` 0.27 and `tree-sitter-rust` 0.24 are pinned workspace dependencies; Rust is the only language |
| Deterministic extraction fixtures and malformed-source behavior | Table-driven fixtures for every definition and call kind; malformed files keep partial results and are flagged |
| An incremental cache schema and migration policy | See [Stored index](#stored-index): a versioned file that is rebuilt, never migrated |
| Performance and memory baselines | Time only: this repository (304 files, 5 683 definitions, 42 014 call sites) indexes in about 1.1 s on one thread in a release build, and a query takes well under a millisecond. Memory is not measured |
| Application-level ports and a dependency-boundary review | `koteli-application` is the only consumer; the boundary checker keeps the crate free of workspace dependencies, `std::fs`, `std::net`, `std::process`, and `tokio` |
| Explicit security handling for untrusted source | 1 MiB per file, a 2 s parse budget, 20 000 files, an iterative tree walk, names cut at 120 characters; ignore policy, symlinks, and `CACHEDIR.TAG` directories honoured |

## Stored index

The daemon keeps each code graph's index in
`~/.koteli/runtime/<project-hash>/code-graph.json` (the hash of the graph's
own root, like the [execution store](../core/execution-runtime.md)). At
start it loads the file, then refreshes as usual, so only files whose stamp
changed since are parsed: on this repository (391 files) a release build
warms in about 50 ms from the file instead of about 1.2 s. It stores the
index again after that warm-up and at shutdown, and only when the index
changed; a refresh before a query never writes. Each save replaces the file
through a synced temporary sibling and a rename. Daemons without a koteli
home (tests, `koteli-cli chat`) keep nothing.

The file is JSON with two versions, `version` (its layout, 1) and
`extraction_version` (`koteli_semantic::EXTRACTION_VERSION`, 4), and per
path a `stamp` (`len`, `modified` in nanoseconds) and the extracted
`symbols`. It is derived data: a file that is missing, unreadable, or of
another version is logged, ignored, and rebuilt from the sources. There is
no migration. A golden test in `koteli-semantic` fails when extraction or its
serialized form changes, and says to bump `EXTRACTION_VERSION`. The file is
about as large as the Rust source it indexes (5.7 MB for 5.9 MB here).

## Limits

- Rust only.
- No name resolution: items a macro generates, trait dispatch through
  generics or `dyn`, a renamed dependency that is not a listed library
  (an external crate), a crate whose `[lib] path` is not
  `src/lib.rs`, `#[path]` attributes and `src/bin` crate roots, a
  module re-export found only by the file's directory (it may also reach a
  sibling submodule's re-exports), a `use` scoped to one block of a
  function (it is taken to cover the whole function), and calls through a field
  (`self.inner.run()`) are not resolved.
- Built in the background at daemon start, from the [stored index](#stored-index)
  when there is one; a query that arrives before the build finishes waits
  for it (a task worker waits at most 1 s).
- A file is parsed again only when its length or modification time changes;
  an edit that keeps both is missed until the file changes again.
- Concurrent queries on one project wait for each other's refresh.
- Task-pipeline workers granted `read` get the tools, answered over the
  worker's private overlay, and also receive a code map of their files'
  callers and callees
  ([ADR-0008](../adr/0008-graph-projected-worker-context.md)). The map
  reflects the files on disk when the worker is built; the tools also see
  the worker's own uncommitted edits.

## Future

- Resolved edges from a language server, tagged with their own provenance.
- More languages, and impact analysis beyond the file-level notices a commit
  sends to running tasks
  ([consistency model](../core/consistency-model.md#current-behavior)).

## Verification

```powershell
cargo test -p koteli-semantic
cargo test -p koteli-infrastructure source_files
cargo test -p koteli-application code_graph
python scripts/check_dependency_boundaries.py
```

## Related documents

- [ADR-0007: A Syntactic Code Graph for Chat Turns](../adr/0007-syntactic-code-graph.md)
- [ADR-0008: Graph-Projected Context for Task Workers](../adr/0008-graph-projected-worker-context.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Architecture](../architecture/architecture.md)
- [Knowledge Compression](knowledge-compression.md)
- [Memory Model](../agents/memory-model.md)
- [Consistency model](../core/consistency-model.md)
