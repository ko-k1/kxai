# AO2e: targets that import each other stay together (Python, JS/TS)

Status: complete — 2026-10-28

## Goal

Extend AO2d's coupling floor from links and written paths to the two most
common non-Rust import forms: a Python `import`/`from … import` and a
JavaScript/TypeScript `import … from`/`require` that resolve to another
target couple the two, so a module and its importer are never split into
separate sub-tasks however the gateway answers.

## Today (checked in code)

- `koteli_core::reference_coupling::references(files, targets)` finds
  Markdown links and whole-path mentions; the factory adds its edges to
  the coupling before the policy decides (AO2d).
- An import names a module, not a path (`from app.auth import session`,
  `import { x } from './session'`), so neither rule sees it.
- `dev/gaps.md` AO2: "Missing: language imports in non-Rust targets".

## Scope

- In: in `reference_coupling`, per source language by extension —
  Python (`.py`): `import a.b[, c]`, `from a.b import x`, relative
  `from .x import y` / `from .. import x`; JS/TS (`.js .jsx .mjs .cjs .ts
  .tsx`): `import … from '…'`, `import '…'`, `export … from '…'`,
  `require('…')`, `import('…')` with relative specifiers (`./`, `../`),
  resolved with the usual extensions and `index` files. Edges only to
  targets; tests; a benchmark scenario; docs.
- Out: bare package specifiers (`react`, `numpy`), `tsconfig` paths and
  aliases, Python `sys.path` configuration, other languages, imports in
  strings or comments being told apart from code (a scan, not a parser).

## Decision: how a Python absolute import finds its file

- **A (recommended): by path suffix.** `import app.auth.session` couples
  any target ending in `app/auth/session.py` or
  `app/auth/session/__init__.py`, so `src/` layouts work without knowing
  the import roots. Two targets with the same suffix are both coupled —
  only less parallelism.
- **B: relative imports only.** Exact, but misses the common absolute
  form, so most Python projects gain little.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/reference_coupling.rs` | `imports(source, text) -> Vec<Import>` per language; resolution to candidate paths (JS/TS: exact, `+ext`, `/index+ext`; Python: suffix, relative from the package) matched against targets; `references` adds those edges |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | scenario 9: `app/session.py` imported by `app/views.py`, gateway says independent → one step |
| docs | `docs/core/adaptive-orchestration.md` (AO2d bullet), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

Targets that import each other now run in one sub-task. No new reads (the
factory already reads file targets for AO2d). No wire, persisted, config,
or CLI change; no migration guide.

## Tests

- core: Python absolute (suffix, package `__init__`), `from … import`,
  relative `.`/`..`, multi-name `import a, b`; JS/TS `from`, side-effect
  import, `require`, dynamic `import()`, `export … from`, extension and
  `index` resolution; bare specifiers and non-target modules ignored; a
  `.md` file's `import` prose ignored (language by extension).
- benchmark: scenario 9; the other eight unchanged.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- A commented-out import still couples (a scan, not a parser); the cost
  is parallelism, never a broken split. Revert the branch.

## Approvals needed

None: no new file, dependency, deletion, rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #85 (AO2d merged). Next: agreement and the
  Python resolution decision.
- 2026-10-28 — agreed ("go ahead A": suffix matching). Built on
  `feat/import-coupling`. The scan is line-based for Python, so a
  parenthesized multi-line `from .models import (…)` still couples its
  module (the names after `(` are on later lines and are not read). `from
  pkg import name` also tries `pkg/name.py`, since the name may be a
  submodule. The benchmark's reference check now covers both "stay
  together" scenarios. Verified: `reference_coupling` 6 (3 new); the
  benchmark's nine rows pass; workspace tests all pass; full gate (10
  steps, strict Clippy on Rust 1.99.1, latest stable).
