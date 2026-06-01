---
title: Semantic Indexing
tags: [semantic, parsing, ast, symbol, graph, tree-sitter]
related: [../architecture/architecture.md, ../operations/knowledge-compression.md, ../agents/memory-model.md, ../core/consistency-model.md]
glossary: [Semantic Index, tree-sitter, Symbol Table, Code Graph, Impact Analysis, Symbol Resolution]
priority: required
reading_order: 5
---

# Semantic Indexing

> **⚠️ Aspirational design document.** The AST parser, symbol table, code graphs, and
> impact analysis engine described here are **not yet implemented**. The `kxai-semantic`
> crate contains stub parser structs only. See [`dev/gaps.md`](../../dev/gaps.md) for
> accurate status.

## Design Principle

The system must understand code **without invoking AI**. The semantic layer is entirely deterministic — it parses, resolves, and indexes code structure so the rest of the system can answer questions like "what breaks if this changes?" without asking an LLM.

```
Source Code
    │
    ▼
tree-sitter AST Parser
    │
    ├──► Symbol Table (definitions by module)
    ├──► Dependency Graph (imports)
    ├──► Call Graph (function calls)
    ├──► Ownership Graph (domain assignments)
    └──► Trait Implementation Graph
              │
              ▼
         Impact Analysis Engine
              │
              ▼
    "affects: AuthService, SessionManager, 3 test files"
```

## Components

### 1. AST Parser (tree-sitter)

The foundation of all semantic analysis. tree-sitter provides:

- **Incremental parsing** — only reparse changed files, not the whole tree
- **Multi-language support** — single parser framework for Rust, TypeScript, Python, etc.
- **AST queries** — pattern matching against syntax trees (e.g., "find all trait definitions")
- **Error tolerance** — produces usable AST even with syntax errors

```rust
struct Parser {
    language: Language,
    tree: Tree,
    // Per-file incremental state
    edits: Vec<Edit>,
}

impl Parser {
    fn parse(&mut self, source: &str) -> Tree;
    fn incremental_parse(&mut self, old_source: &str, new_source: &str) -> Tree;
    fn query(&self, pattern: &str) -> Vec<Match>;
}
```

### 2. Symbol Table

Maps every named entity to its definition location:

```rust
struct Symbol {
    name: String,
    kind: SymbolKind,     // Function, Struct, Trait, Impl, Module, ...
    module: ModulePath,
    span: SourceSpan,     // File + line/column range
    visibility: Visibility, // Pub, PubCrate, Private
    references: Vec<Reference>, // All locations where this symbol is used
}

enum SymbolKind {
    Function, Struct, Enum, Trait,
    Impl, Module, Type, Const,
    Macro,
}
```

### 3. Dependency Graph

Module-level import relationships:

```
src/auth/mod.rs
  ├── src/db/user.rs  (use crate::db::User)
  ├── src/cache/mod.rs (use crate::cache::SessionCache)
  └── external::jwt   (use jsonwebtoken)

src/api/handlers.rs
  └── src/auth/mod.rs  (use crate::auth::AuthService)
```

Used for:
- Build order determination
- Impact analysis ("if auth changes, api needs recheck")
- Snapshot scope calculation

### 4. Call Graph

Function-level caller/callee relationships:

```
authenticate()
  ├── find_user_by_id()
  ├── verify_password()
  └── create_session()
       └── cache_set()
```

Used for:
- Test coverage mapping
- Refactoring impact analysis
- Security audit trails

### 5. Ownership Graph

Which domain owns which resources:

```
Domain: Auth (owner: Backend Lead)
  ├── src/auth/         (exclusive write)
  ├── src/db/user.rs    (exclusive write)
  └── src/api/auth.rs   (exclusive write)

Domain: API (owner: Backend Lead)
  └── src/api/          (exclusive write)
       └── *except* src/api/auth.rs (owned by Auth)
```

Used for:
- Capability enforcement
- Semantic lock assignment
- Merge conflict resolution

### 6. Trait Implementation Graph

Trait definitions and their implementors:

```
IntoUserResponse
  ├── User (db model)
  └── UserDto (API response)

AuthService
  ├── PostgresAuth
  └── MockAuth
```

Critical for semantic consistency — a trait change automatically invalidates all implementors.

## Impact Analysis

The impact analysis engine answers: **"If this file changes, what else needs to change?"**

```rust
struct ImpactReport {
    changed_symbols: Vec<Symbol>,
    affected_files: Vec<PathBuf>,
    affected_tests: Vec<PathBuf>,
    affected_traits: Vec<TraitDef>,
    broken_interfaces: Vec<InterfaceBreak>,
    validation_required: Vec<ValidationKind>,
}
```

### Example

```
Change: src/auth/service.rs — modify AuthService trait
  ├── Direct impact:
  │    ├── src/auth/postgres.rs (implementor: PostgresAuth → broken)
  │    └── src/auth/mock.rs (implementor: MockAuth → broken)
  ├── Transitive impact:
  │    ├── src/api/handlers.rs (uses AuthService → type error risk)
  │    └── src/tests/auth_test.rs (tests AuthService → must update)
  ├── Suggested tasks:
  │    ├── Fix PostgresAuth (worker)
  │    ├── Fix MockAuth (worker)
  │    └── Update test expectations (worker)
  └── Span: Lock AuthService trait (no other agent touches it)
```

## Semantic Index Cache

The index is cached and incrementally updated:

```
Cached:
  - Symbol table (file → [symbols])
  - Dependency graph (module → [dependencies])
  - Call graph (function → [callees])
  - Ownership map (path → domain)
  - Trait implementors (trait → [implementors])

Update trigger:
  - File write event (incremental)
  - Git commit (full rebuild)
  - Periodic consistency check

Storage:
  - Phase 1-2: In-memory HashMap
  - Phase 3+: SQLite persisted cache
```

## Integration Points

| System | Uses Semantic Indexing For |
|--------|---------------------------|
| Scheduler | Dependency resolution, parallelization |
| Repository | Snapshot scope determination |
| Consistency | Semantic lock assignment, conflict detection |
| Memory | Context pruning (keep relevant, prune irrelevant) |
| Task | Auto-detection of impacted files |
| Validation | Automatic test selection |
| Model Router | Complexity score estimation |
