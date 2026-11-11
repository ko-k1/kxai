---
title: "ADR-0007: A Syntactic Code Graph for Chat Turns"
tags: [adr, decision, code-graph, semantic, tree-sitter, conversational-agent]
related: [../operations/semantic-indexing.md, ../agents/conversational-agent.md, ../architecture/project-structure.md, 0006-chat-delegates-coding-tasks.md]
glossary: [Code Graph, Edge Provenance]
priority: required
reading_order: 7
---

# ADR-0007: A Syntactic Code Graph for Chat Turns

Status: **Current — accepted decision** as of 2026-09-22.

**Date:** 2026-09-22

## Context

A chat agent navigates code with `search_files`, `grep_code`, and
`read_file`. Text matches cannot say where a name is defined, what calls it,
or what it calls, so one such question costs several tool rounds and the
tokens of every file read to answer it.

`koteli-semantic` held tested in-memory collections and a parser that
returned `NotImplemented`. The boundary checker quarantined it in refactor
Phase 11, and [Semantic indexing](../operations/semantic-indexing.md) listed
six prerequisites before production could depend on it.

Walking a syntax tree is deterministic and cheap, so it belongs to the
system; deciding what to do with the answer is the model's job. Resolving
every name needs types, which only a compiler front end or a language server
has, and a language server is an external process per language.

## Decision

1. **A syntactic index, owned by the daemon.** `koteli-semantic` parses Rust
   with tree-sitter (`tree-sitter` 0.27 and `tree-sitter-rust` 0.24, both
   MIT, compiled with the `cc` crate the build already uses) and extracts
   definitions and call sites. `koteli-application`'s `CodeGraphService`
   keeps one in-memory index per daemon project, built on the first query and
   refreshed before each one by file size and modification time.
2. **Three read-only tools under `read`.** `find_symbol`, `find_references`,
   and `call_graph` are offered to every daemon chat turn granted `read` and
   rooted inside the project. A query names an item as `name`, `Owner::name`,
   or `module::name`, the last for free items, which have no owner. Output is
   bounded, names paths relative to the turn root, and ends with what the
   index covered. Results outside the root are left out and counted; a call
   tree keeps a function outside the root as an unnamed placeholder when
   functions inside the root lie beyond it.
3. **Every edge says how it was matched.** An edge's provenance is
   `qualified` (`Owner::name(..)` or `module::name(..)`), `self method`
   (`self.name(..)`, matched against the calling type's own methods), `by
   name` (a plain call, matched against free functions, the calling file's
   first), or `macro` (`name!`, matched against `macro_rules!`). An edge
   shows its candidate count when several definitions share the name. A call
   that matches nothing in the project, such as a standard-library call, has
   no edge.
4. **Method calls on any other value are summarized, not listed.** For
   `value.name(..)` the receiver's type decides, and syntax cannot see it, so
   the call matches by method name alone. Each function's name-only edges are
   counted in one line that names the methods, and take no part of the node
   budget. A precise edge to the same function outranks a name-only one.
5. **A turn sees its own changes.** The turn's staged `.rs` files replace or
   hide their disk versions for that turn's queries only.
6. **Untrusted source is bounded.** Files over 1 MiB are skipped. A 2 s
   budget per file cancels parsing through the parser's progress callback.
   At most 20 000 files are indexed. The tree walk is iterative, so nesting
   depth cannot overflow the stack. Names are cut at 120 characters, and
   parsing runs on blocking threads. The file listing honours the agent-ignore
   policy and skips symlinks, `.git`, `.koteli`, and directories marked with
   `CACHEDIR.TAG`, such as Cargo's `target/`.
7. **Test code is marked.** Functions with a test attribute (`#[test]`,
   `#[tokio::test]`), items and modules under `#[cfg(test)]`, and files in a
   `tests` directory or named `tests.rs` or `test.rs` are listed with
   `(test)`.
8. **`koteli-semantic` leaves quarantine and stays pure.** The boundary
   checker forbids `std::fs`, `std::net`, `std::process`, and `tokio` in its
   sources, and `koteli-application` is its one consumer. The stub modules
   with no consumer (`parser`, `indexing`, `graph`, `error`) are removed.

## Rationale

- **One grounded answer per call** replaces rounds of grep and read.
- **Syntax needs nothing but the file.** It is deterministic, and this
  repository (about 300 files) indexes in about a second in a release build.
- **Provenance keeps answers honest.** The model knows which edges to rely
  on and which to check.
- **No wire or schema change.** Answers are ordinary tool results, and the
  index lives in memory.

## Consequences

- A daemon's first query pays the whole indexing cost; later queries
  re-parse only the files that changed. Amended 2026-09-23: the daemon builds
  the index in the background once it has started, so the first query
  usually finds it ready; shutdown stops a build between files
  ([ADR-0008](0008-graph-projected-worker-context.md)).
- Concurrent queries on one project wait for each other's refresh, so no file
  is parsed twice; a refresh that finds nothing changed costs one listing of
  the project.
- Rust only. Items a macro generates, trait dispatch through generics or
  `dyn`, `use` imports and re-exports, and calls through a field
  (`self.inner.run()`) are not resolved; field calls are summarized as
  name-only.
- The index is rebuilt at every daemon start; nothing is persisted.
- Task-pipeline workers do not get the tools. Amended 2026-09-23: workers
  receive a code map projected from this index instead
  ([ADR-0008](0008-graph-projected-worker-context.md)). Amended 2026-09-24:
  workers granted `read` also get the three tools, answered over their own
  private overlay as a chat turn's are over its staged files.

## Alternatives considered

### 1. A language server now

rust-analyzer resolves names exactly, but it is an external process per
language with a slow cold start on a large workspace, and installing it is a
setup step the self-contained build rules out. Future: a language-server
provider can add a `resolved` provenance beside these.

### 2. Text search only

Needs no dependency, but cannot tell a definition from a use, or say who
calls what.

### 3. List every name-only edge

Complete, but for common names (`get`, `len`, `insert`) the list buries the
edges syntax can vouch for.

### 4. Persist the index

Faster restarts, at the price of a cache schema, migrations, and
invalidation rules. Future.

## Verification

- `crates/semantic/src/extract/tests.rs` — every definition and call kind;
  calls on `self` told apart from calls on a field; test marking; a malformed
  file; an exhausted budget; 50 000-deep nesting; an empty file.
- `crates/semantic/src/index/tests.rs` — lookup by name, owner, and kind;
  references; each provenance rule; self-method resolution and its name-only
  fallback; name-only summaries outside the node budget; a precise edge
  outranking a name-only one; cycles and the depth clamp; overlays; stamps.
- `crates/semantic/src/symbols.rs` — the test-path convention and kind names.
- `crates/infrastructure/src/tools/source_files.rs` — the ignore policy,
  cache directories, and the file cap.
- `crates/application/src/code_graph/tests.rs` — a refresh following
  additions, changes, and deletions; unindexable files counted until they
  change; each tool's output with candidates, name-only summaries, and test
  markers; ambiguous names and their `module::name` resolution; malformed
  arguments; a turn's staged files; the turn root, including functions inside
  it reached through code outside it.
- `crates/application/src/chat_tools/mod.rs` — the tools counted under
  `read`.
- `python scripts/check_dependency_boundaries.py` — the crate's purity and
  its single consumer. The scan skips comments and ends each file at its
  first line-leading `#[cfg(test)]` attribute, not at a mention of one.

## Related documents

- [Semantic indexing](../operations/semantic-indexing.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Project structure](../architecture/project-structure.md)
- [ADR-0006: Chat Turns Delegate Coding Tasks](0006-chat-delegates-coding-tasks.md)
