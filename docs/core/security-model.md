---
title: Security Model
tags: [security, capabilities, filesystem, process, prompt-injection]
related: [../agents/agent-model.md, repository-model.md, workflow.md, ../architecture/configuration.md]
glossary: [Capability Security, Prompt Injection, Threat Model, Capability Violation, Deny by Default]
priority: required
reading_order: 5
---

# Security Model

Status: **Current application-level controls; OS sandboxing is Future** as of
2026-07-26.

## Scope and trust assumptions

kxai currently provides application-level authorization and repository
transaction controls. It does **not** provide an operating-system sandbox.

The following are trusted at the host-process level:

- the kxai binaries and their configuration;
- the current user account and other same-user processes;
- executables selected through the host `PATH`;
- repositories whose build scripts, compiler plugins, and Git hooks are
  intentionally authorized to run.

LLM output, task descriptions, mentioned file content, tool arguments, and
repository paths are untrusted application inputs. They must pass the controls
below before kxai performs an operation.

For hostile repositories or mutually distrusting users, run kxai inside an
external container or VM with its own filesystem, network, process, and secret
policy.

## Implemented authorization layers

### Tool catalog permissions

`ToolPermissions` has four independent booleans:

```rust
pub struct ToolPermissions {
    pub write: bool,
    pub read: bool,
    pub execute: bool,
    pub shell: bool,
}
```

TUI tool composition omits tools that are not authorized:

- no `read`: no search, grep, or file-read tool;
- no `write`: no file-write or child coding-task tool;
- no `execute`: no process tool;
- no `shell`: no shell command tool.

Confirmation is not authorization. A user can confirm only a destructive tool
that the catalog already contains. Older serialized permission objects that do
not contain `execute` or `shell` deserialize them as `false`.

### Repository capabilities

`Capability` currently contains only a `ResourcePattern` and a list of
`Action::{Read, Write, Delete, Execute}` values. `CapabilityEnforcer` applies
read/write checks to file access, filters glob results, validates proposal
paths, and records which proposal IDs the wrapped agent is allowed to commit.

Worker capabilities are derived from task file context:

- read permission grants `Read` for file context;
- write permission grants `Write` only for `ReadWrite` file context;
- an empty capability set denies agent-facing repository reads and writes.

The current `ResourcePattern` matcher is a small wildcard matcher, not a
full glob engine. Snapshot, rollback, and diff are system workflow operations;
they are not independently path-authorized by `CapabilityEnforcer`. Process
authorization does not use `Action::Execute`; it uses the separate
`ToolPermissions` and `CommandPolicy` boundary.

### Project path resolution

Logical repository paths are validated in `kxai-core` and resolved in
`kxai-infrastructure`:

- paths must be non-empty and project-relative;
- absolute, prefixed, and parent-traversal paths are rejected;
- logical components must be Unicode and portable across supported platforms;
- Windows device names, alternate-data-stream syntax, trailing dot/space, and
  platform-forbidden component characters are rejected;
- `.kxai/store` is reserved with ASCII case-insensitive matching;
- existing paths are canonicalized and must remain under the canonical project
  root;
- canonical aliases into `.kxai/store` are rejected;
- repository mutation/traversal rejects symbolic links and Windows reparse
  points, including links that stay inside the project.

Chat file tools, search/grep traversal, TUI file/folder mentions, agent-ignore
loading, agent prompt files, repository adapters, snapshot traversal, and
process working directories use this policy.

These checks do not eliminate time-of-check/time-of-use races against another
same-user process that changes filesystem entries concurrently.

### Size and traversal bounds

The current adapters bound high-risk inputs:

- chat reads, writes, and grep inputs are limited to 1 MiB per file;
- repository-backed worker read/grep tools reject files over 1 MiB;
- `.koteli/.agentignore` is limited to 256 KiB;
- agent config and prompt files are limited to 1 MiB;
- materialized validation rejects individual files over 16 MiB;
- search and grep results are count-limited by their tool arguments.

These limits are adapter-specific. They are not fields on `Capability`.

## Process execution

`run_command` takes `{ program, args, workdir, timeout_secs }`; there is no
shell command string. `CommandPolicy::development_tools` currently:

- allows only `cargo`, `git`, and `rustc`;
- caps requested execution time at 120 seconds;
- rejects absolute and parent-relative path-bearing arguments;
- rejects response-file arguments and compact escape forms;
- resolves the working directory through `ProjectPathResolver`.

`run_shell` takes `{ command, workdir, timeout_secs }` and executes the
command through a platform shell. `ShellPolicy::development_tools` currently:

- uses `bash -c` on Unix, `pwsh -Command` or `cmd /C` on Windows;
- caps requested execution time at 120 seconds;
- rejects commands containing blocked patterns (e.g., `rm -rf /`);
- resolves the working directory through `ProjectPathResolver`.

The child is started directly with `tokio::process::Command` and is killed on
drop after timeout. Standard output and error are captured and tool-visible
text is truncated.

This boundary does not restrict network access, inherited environment
variables, executable lookup, filesystem syscalls made by the child, or
grandchild lifetime. Cargo build scripts, compiler plugins, and Git hooks may
execute code with the kxai process's OS permissions. Secrets present in the
parent environment may be inherited. External sandboxing is required when
those properties are not acceptable.

## Workspace validation and commit binding

Workers write to an in-memory `WorkspaceRepository` overlay. Before a
filesystem commit:

1. `WorkspaceView` rejects duplicate, reserved, escaping, rename, and malformed
   create/modify/delete operations.
2. Modify/delete operations must include the original Blake3 content hash.
3. The base repository is copied to an isolated temporary directory while
   links, reparse points, `.git`, `target`, and `.kxai/store` are excluded.
4. Original hashes are compared with the materialized base before validation.
5. Validation runs in that materialized directory, never in the unchanged base
   checkout.
6. The report contains hashes of the proposed files as validated.
7. Workflow commit proceeds only when those hashes equal the proposal bytes.
8. Repository preflight rechecks original hashes immediately before mutation.

A failed validation or stale hash leaves the base tree unchanged.
`ValidationStatus` distinguishes `Passed`, `Failed`, and `Skipped`. A required
check whose executable is unavailable fails closed; a disabled check or
unavailable optional check is reported as skipped.

Validation commands are still host processes. Temporary-directory
materialization prevents their ordinary writes from touching the base
checkout, but it is not syscall or network isolation.

## Repository transactions and recovery

Filesystem commit and rollback stage new bytes, preserve every affected
original under `.kxai/store/transactions/<id>`, and restore originals if an
ordinary multi-file installation step fails. Internal blob and tree identifiers
are validated and stored content is hash-verified when loaded.

The implementation does not claim crash-atomic multi-file commit. A process or
machine interruption can leave transaction residue. Repository startup checks
the transaction directory and returns `RepoError::InterruptedTransaction`
without deleting the retained state. Operators must inspect/recover that state
before reopening the repository. No automatic transaction-manifest replay is
implemented yet.

## Prompt and data trust

TUI file and directory attachments are represented as untrusted data, while
the user's direct request remains a user instruction. Provider tool calls must
deserialize into the declared tool schema, and every resulting operation is
still checked by the applicable tool/path/repository policy.

kxai does not currently detect or sanitize all prompt-injection patterns.
System prompts are not a security boundary. Authorization must remain in code
even when an LLM is instructed to behave safely.

## Network and secret boundary

Configured LLM requests may send prompts, repository excerpts, and tool results
to the selected provider. There is no per-agent network capability firewall.
Provider credentials are resolved by configuration/application code and are
not intentionally inserted into prompts or public provider-status DTOs, but
authorized child processes can inherit environment variables.

Review provider, endpoint, retention, and environment policy before using
remote models with sensitive code.

## Audit and known gaps

Capability denials and important repository failures are traced, and runtime
events provide operational history. There is not yet a durable,
tamper-evident audit record of every allowed and denied operation.

Not currently implemented:

- Git worktree, container, microVM, seccomp, or network sandbox isolation;
- syscall-level prevention of filesystem races;
- per-process secret/environment filtering;
- automatic interrupted-transaction replay;
- full capability checks on system snapshot/rollback/diff methods;
- prompt-injection detection guarantees;
- human approval records with authenticated approver identity.

These are limits of the current implementation, not properties supplied by
confirmation prompts or the content-addressed store.

## Related documents

- [Repository model](repository-model.md)
- [Workflow](workflow.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Phase 2 migration guide](../migrations/phase-2-workspace-security.md)
