---
title: Phase 2 Workspace and Security Migration
tags: [migration, repository, validation, tools, breaking-change]
related: [../core/repository-model.md, ../core/workflow.md, ../core/security-model.md]
---

# Phase 2 Workspace and Security Migration

This phase contains intentional Rust/API and behavior breaks required to make
validation operate on the proposed bytes and to give interactive I/O one
project boundary.

## Core port ownership

Repository, validation, and workflow ports now belong to `kxai-core`:

| Previous path | Preferred path |
|---|---|
| `kxai_infrastructure::repository::Repository` | `kxai_core::repository::Repository` |
| `kxai_infrastructure::repository::WorkspaceRepository` | `kxai_core::repository::WorkspaceRepository` |
| `kxai_infrastructure::validation::ValidationPipeline` | `kxai_core::validation::ValidationPipeline` |
| `kxai_infrastructure::validation::ValidationReport` | `kxai_core::validation::ValidationReport` |
| `kxai_infrastructure::workflow::WorkflowDriver` | `kxai_core::workflow::WorkflowDriver` |
| `kxai_infrastructure::workflow::WorkflowResult` | `kxai_core::workflow::WorkflowResult` |

Infrastructure keeps compatibility re-exports for these existing names during
the current migration window. New code should import the core paths.
`CommandValidationPipeline`, `ValidationConfig`, filesystem repositories, and
other concrete adapters remain in infrastructure.

## `WorkspaceView` validation input

`ValidationPipeline::validate` now receives a `&WorkspaceView`:

```rust
async fn validate(
    &self,
    workspace: &WorkspaceView,
    task: &Task,
) -> Result<ValidationReport, SystemError>;
```

Construct it with `WorkspaceView::try_new(changes)`. Construction now rejects:

- duplicate normalized paths;
- absolute, parent-relative, internal-store, or non-portable paths;
- create with `old_hash`;
- modify/delete without `old_hash`;
- delete with non-empty `new_content`;
- rename.

For modify/delete, compute the old hash from the exact base bytes:

```rust
let old_hash = kxai_core::repository::content_hash(&base_bytes);
```

Validators must return `validated_hashes` for every path in
`workspace.expected_hashes()`. Workflow rejects a report whose map differs,
even if every named check says it passed.

## Validation status

`ValidationResult` now uses:

```rust
pub enum ValidationStatus {
    Passed,
    Failed,
    Skipped,
}
```

Consumers must not model `Skipped` as `Passed`. Use `result.is_failed()` for
blocking checks and render/report the status explicitly.

The command adapter fails a required check when Cargo is unavailable. A
disabled check and an unavailable optional check are skipped. Any actual
failure rejects commit; `is_hard` controls the fatal/retry classification.

## Tool permissions

`ToolPermissions` adds `execute`:

```rust
ToolPermissions {
    read: true,
    write: false,
    execute: false,
}
```

Old serialized values without `execute` remain readable and default it to
`false`. Rust struct literals must add the field or use `..Default::default()`.

Tool composition semantics are now:

- `read = false`: omit search, grep, and read tools;
- `write = false`: omit write and child coding-task tools;
- `execute = false`: omit `run_command`.

Confirmation does not override these omissions.

## Structured process calls

`run_command` no longer accepts a shell string:

```json
{
  "program": "cargo",
  "args": ["test", "-p", "kxai-core"],
  "workdir": ".",
  "timeout_secs": 60
}
```

Replace legacy input such as:

```json
{"command":"cargo test -p kxai-core"}
```

TUI rendering continues to understand historical persisted `{ "command": ... }`
records, but the tool schema and executor accept only structured calls.

Rust callers construct the tool with an explicit policy:

```rust
RunCommand::new(root, CommandPolicy::development_tools())
```

The former boolean constructor is removed. `CommandPolicy::denied()` is useful
for explicit denial tests/adapters.

The policy executes an allowlisted program directly and rejects common
out-of-project path forms. It is not a shell and not an OS sandbox.

## Project path and search behavior

Chat file tools, TUI mentions, search/grep, agent prompt/ignore files, process
working directories, repository paths, and snapshot/tree storage now share the
project path policy.

Callers must provide project-relative paths. Newly rejected values include:

- absolute/prefixed or parent-relative paths;
- `.kxai/store` in any ASCII case;
- symlink/reparse escapes and aliases into the internal store;
- non-Unicode and non-portable components, including Windows device names and
  alternate-data-stream syntax.

`search_files` and `grep_code` now return project-relative paths. Code that
previously stripped the project root from absolute output should remove that
step.

Read/write/grep/prompt/ignore inputs also have explicit size limits; an
oversized value returns a tool/path error instead of being loaded unbounded.

## Repository transaction startup

Filesystem commit/rollback uses `.kxai/store/transactions/<id>` for staged
bytes and backups. Ordinary mid-operation failures restore originals.

Repository construction now fails when that directory contains residue:

```rust
RepoError::InterruptedTransaction { path }
```

Do not delete this path automatically in application startup. Surface the
error and preserve it for operator inspection/recovery. The path in the error
is canonical and may therefore use a Windows extended-length prefix.

This replaces the previous implicit crash-atomic claim. Automatic transaction
manifest recovery is not implemented.

## Removed inactive tools

The tracked but uncompiled `learn_add`, `learn_search`, and
`learn_consolidate` implementations were removed. They were not exported by
the module tree and were never part of a live tool catalog. TUI display support
for historical persisted calls remains.

## Verification expectations

Downstream adapters should add direct tests for:

- broken overlay fails while a valid base exists;
- valid overlay commits the exact validated bytes;
- stale original hash rejects before validation/commit;
- validation failure leaves the base unchanged;
- read-only/no-execute catalogs omit disallowed tools;
- traversal, link/reparse, internal-store, and oversized-file denial;
- interrupted transaction startup reporting.
