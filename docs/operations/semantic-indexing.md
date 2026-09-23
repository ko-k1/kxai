---
title: Semantic indexing
tags: [semantic, parsing, ast, symbol, graph, tree-sitter, code-graph]
related: [../adr/0007-syntactic-code-graph.md, ../agents/conversational-agent.md, ../architecture/architecture.md, knowledge-compression.md, ../agents/memory-model.md, ../core/consistency-model.md]
glossary: [Semantic Index, Code Graph, Edge Provenance, Impact Analysis]
priority: required
reading_order: 5
---

# Semantic indexing

Status: **Current syntactic code graph for Rust; resolved edges, impact
analysis, and persistence are Future** as of 2026-09-22.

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
  macro invocations. Each carries its line and the function it is written in.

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

## Chat tools

Daemon chat turns granted `read` and rooted inside the project get three
read-only tools. The argument contract is in
[Conversational agent](../agents/conversational-agent.md#built-in-tool-contracts).

| Tool | Answers |
|---|---|
| `find_symbol` | Definitions of a name, `Owner::name`, or `module::name` (free items have no owner), optionally of one kind: path and line, kind, qualified name, visibility |
| `find_references` | Call sites naming the name as written, each with the function it is in |
| `call_graph` | Callers or callees of one function or method, 1–3 levels deep, cycles cut, at most `max_nodes` edges |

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
| `by name` | `name(..)` | Free functions of that name, the calling file's first |
| `macro` | `name!(..)` | `macro_rules!` definitions of that name |
| name only | `value.name(..)`, or `self.name(..)` when the calling type has no such method | Every method of that name: summarized per function, not listed |

An edge shows `N candidates` when several definitions share the matched
name, and `N calls` when one function calls the other more than once. When a
function reaches another both precisely and by name only, the precise edge is
kept. A call that matches nothing in the project has no edge.

## Prerequisites met

While the crate was quarantined (refactor Phase 11 until ADR-0007), this
page required six things of any production use:

| Prerequisite | How it is met |
|---|---|
| Real parser adapters with language and version contracts | `tree-sitter` 0.27 and `tree-sitter-rust` 0.24 are pinned workspace dependencies; Rust is the only language |
| Deterministic extraction fixtures and malformed-source behavior | Table-driven fixtures for every definition and call kind; malformed files keep partial results and are flagged |
| An incremental cache schema and migration policy | Nothing is persisted: the index lives in memory and is refreshed by file stamp. A persisted cache is Future and needs a schema and migration |
| Performance and memory baselines | Time only: this repository (304 files, 5 683 definitions, 42 014 call sites) indexes in about 1.1 s on one thread in a release build, and a query takes well under a millisecond. Memory is not measured |
| Application-level ports and a dependency-boundary review | `koteli-application` is the only consumer; the boundary checker keeps the crate free of workspace dependencies, `std::fs`, `std::net`, `std::process`, and `tokio` |
| Explicit security handling for untrusted source | 1 MiB per file, a 2 s parse budget, 20 000 files, an iterative tree walk, names cut at 120 characters; ignore policy, symlinks, and `CACHEDIR.TAG` directories honoured |

## Limits

- Rust only.
- No name resolution: items a macro generates, trait dispatch through
  generics or `dyn`, `use` imports and re-exports, and calls through a field
  (`self.inner.run()`) are not resolved.
- Rebuilt at every daemon start, in the background; a query that arrives
  before the build finishes waits for it (a task worker waits at most 1 s).
- Concurrent queries on one project wait for each other's refresh.
- Task-pipeline workers do not get the tools; they receive a code map of
  their files' callers and callees instead
  ([ADR-0008](../adr/0008-graph-projected-worker-context.md)). The map
  reflects the files on disk, not the worker's own uncommitted edits.

## Future

- Resolved edges from a language server, tagged with their own provenance.
- More languages, impact analysis, and a persisted, versioned cache.
- Code-graph tools for task-pipeline workers, over a view that includes the
  worker's private overlay.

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
