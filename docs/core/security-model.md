---
title: Security Model
tags: [security, capabilities, filesystem, process, prompt-injection]
related: [../agents/agent-model.md, repository-model.md, workflow.md, ../architecture/configuration.md]
glossary: [Capability Security, Prompt Injection, Threat Model, Capability Violation, Deny by Default]
priority: required
reading_order: 5
---

# Security Model

Status: **Current transactional workspace with risk-based confirmation and
optional OCI shell isolation** as of 2026-07-28.

## Scope and trust assumptions

koteli provides application-level authorization, repository transactions, a
Git-compatible project access boundary, risk-based host-command confirmation,
and optional OCI isolation. Provider execution and koteli itself remain trusted
host processes.

The following are trusted at the host-process level:

- the koteli binaries and their configuration;
- the current user account and other same-user processes;
- the configured Docker or Podman client and project-selected local image.

LLM output, task descriptions, mentioned file content, tool arguments, and
repository paths are untrusted application inputs. They must pass the controls
below before koteli performs an operation.

The OCI boundary is intended for agent shell commands. It is not a tenant
isolation boundary around the daemon or model provider.

Daemon clients authenticate with a per-start token that only the daemon's
user can read (`~/.koteli/auth/<tcp-port>.token`): TCP connections send it
first, and the HTTP API takes it as a bearer token or a session cookie set by
a `koteli-cli dashboard` login link. Other local users and processes without that
file are refused. See
[ADR-0009](../adr/0009-authenticated-daemon-clients.md).

## Implemented authorization layers

### Tool catalog permissions

`ToolPermissions` (`crates/shared/src/task.rs`) has four independent booleans:

```rust
pub struct ToolPermissions {
    pub write: bool,
    pub read: bool,
    pub bash: bool, // serde aliases: "execute", "shell"
    pub web: bool,  // serde alias: "network"
}
```

Turn and worker tool composition omits tools that are not authorized:

- no `read`: no search, grep, data_analyze, code-graph, or file-read tool;
- no `write`: no file-write or edit tool;
- no `bash`: no `bash` shell tool and no `[[command_tool]]`;
- `write` and `bash` together are required for `run_coding_task`;
- `write` and `web` together, and a daemon `[image]` section, are required
  for `create_image`;
- no `web`: no `web_search` or `web_fetch`.

Confirmation is not authorization. A user can confirm only a destructive tool
that the catalog already contains. Older serialized permission objects that use
`execute` or `shell` map to `bash`; a missing `bash` deserializes as `false`
and a missing `web` as `true`.

### Repository capabilities

`Capability` currently contains only a `ResourcePattern` and a list of
`Action::{Read, Write, Delete, Execute}` values. `CapabilityEnforcer` applies
read/write checks to file access, filters glob results, validates proposal
paths, and records which proposal IDs the wrapped agent is allowed to commit.

Worker capabilities are the file grants of the agent's
[authority](adaptive-orchestration.md#authority-protocol)
(`koteli_core::authority`), which the behavior factory compiles from the task
and its execution plan:

- read permission grants `read:**`, so a reading agent explores the whole
  workspace;
- write permission grants `write:<target>` only for `ReadWrite` file context
  (a directory target `dir/` becomes `dir/*`);
- an empty capability set denies agent-facing repository reads and writes.

The same authority bounds child tasks: the runtime admits a child only when
its parent's authority holds `spawn:implementer`, has not passed the task's
deadline, and holds every grant the child's scope needs, and the child
would not make a chain of parents deeper than `[orchestration] max_depth`
(default 3) tasks, nor take an implementer past `max_children_per_task`
(default 4) sub-agents in one attempt
(`RuntimeError::ChildOutsideAuthority` otherwise). A child's deadline never
falls after its parent's. A worker that hands
files to a child through `spawn_subtask` loses write access to them: its
repository is wrapped in `HandoffRepository`, which denies writes to every
handed-off file while reads still pass.

Workers have no shell. A writing worker's `check_change` runs only the
validation's own `cargo check`, with no arguments, after the in-memory
`SourcePolicy` and `Semantic` checks pass; validation would build the same
code once the worker finishes. Cargo commands run with credential-like
environment variables removed ([workflow](workflow.md#worker-change-check)).

The current `ResourcePattern` matcher is a small wildcard matcher, not a
full glob engine. Snapshot, rollback, and diff are system workflow operations;
they are not independently path-authorized by `CapabilityEnforcer`. Process
authorization does not use `Action::Execute`; it uses the separate
`ToolPermissions` and `CommandPolicy` boundary.

### Project path resolution

Logical repository paths are validated in `koteli-core` and resolved in
`koteli-infrastructure`:

- paths must be non-empty and project-relative;
- absolute, prefixed, and parent-traversal paths are rejected;
- logical components must be Unicode and portable across supported platforms;
- Windows device names, alternate-data-stream syntax, trailing dot/space, and
  platform-forbidden component characters are rejected;
- `.koteli/store` is reserved with ASCII case-insensitive matching;
- existing paths are canonicalized and must remain under the canonical project
  root;
- canonical aliases into `.koteli/store` are rejected;
- repository mutation/traversal rejects symbolic links and Windows reparse
  points, including links that stay inside the project.

Chat file tools, search/grep traversal, TUI file/folder mentions, agent-ignore
loading, agent prompt files, repository adapters, snapshot traversal, and
process working directories use this policy.

These checks do not eliminate time-of-check/time-of-use races against another
same-user process that changes filesystem entries concurrently.

### Agent ignore boundary

Every workspace loads `.koteli/.agentignore` first and root `.agentignore`
second. Rules use Git semantics, including comments, negation, anchored
patterns, directory rules, and `**`; later root rules take precedence. Invalid,
oversized, or unreadable existing policy files fail workspace activation
closed.

The documented default policy applies even when neither file exists, so a
project that has not run `/init` still hides local secrets, keys, build output,
and agent tool state (`.claude/`, `.direnv/`). A project can negate a default
rule with its own `.agentignore`.

The policy is enforced by the repository decorator for explicit
read/write/exists, discovery, snapshots, proposals, diffs, commits, and shell
materialization. Snapshot filtering happens before the store reads a file, so
an ignored file is not hashed or persisted. `.git/` and `.koteli/` are
excluded even from a direct snapshot that does not pass through the decorator.
`.git/`, `.koteli/`, and the policy files are always hidden from agent tools.
Explicit denial uses one generic unavailable-path error and does not confirm
whether the requested path exists.

### Size and traversal bounds

The current adapters bound high-risk inputs:

- chat reads, writes, and grep inputs are limited to 1 MiB per file;
- repository-backed worker read/grep/data_analyze tools reject files over 1 MiB;
- each `.koteli/.agentignore` and root `.agentignore` is limited to 256 KiB;
- agent config and prompt files are limited to 1 MiB;
- materialized validation rejects individual files over 16 MiB;
- search and grep results are count-limited by their tool arguments.

These limits are adapter-specific. They are not fields on `Capability`.

## Process execution

The `RunCommand` adapter (`run_command`, taking `{ program, args, workdir,
timeout_secs }` with no shell string) is implemented but no turn or worker
catalog offers it today; agents run processes through `bash` below. Its
`CommandPolicy::development_tools` policy:

- allows only `cargo`, `git`, and `rustc`;
- caps requested execution time at 120 seconds;
- rejects absolute and parent-relative path-bearing arguments;
- rejects response-file arguments and compact escape forms;
- resolves the working directory through `ProjectPathResolver`.

Operator-declared `[[command_tool]]` entries run on the same runner as
`bash` and need the same grant. The program is fixed by the operator and gets
its arguments as argv, never through a shell, so a model's value cannot add a
command or an argument. A value is also refused when it could become a flag
(a leading `-`), a response file (a leading `@`), or a path outside the
workspace (absolute or `..`), or when it holds NUL. On the host the program
runs with the daemon's privileges, as host `bash` does. Each call is confirmed
unless the operator sets `destructive = false` for that tool.

Profile `bash` takes `{ command, workdir, timeout_secs }`. It is disabled by
default. `[agent_shell].mode = "oci"` requires `[agent_sandbox].image`, a
usable Docker or Podman executable, and that image already present locally.
Koteli never pulls an image implicitly.

Each call receives only the filtered overlay at `/workspace`. The container
uses no network, a read-only root, writable `/workspace`, tmpfs `/tmp`, dropped
capabilities, `no-new-privileges`, and a PID limit. No host home, environment,
caches, credentials, Git metadata, or container socket are mounted. Timeout or
cancellation force-removes the named container. Normal exits, including
nonzero exits, are diffed back into the overlay.

The default `[agent_shell].mode = "transactional_host"` runs known project
inspection/build/test commands without confirmation. Relative changes in the
materialized workspace are staged. Unknown, escaping, absolute-path, and
high-risk commands open the confirmation pane with a warning: the host process
may access paths, credentials, processes, or network resources outside that
workspace, and those external effects cannot be detected or rolled back.
The known-command classifier is a usability policy, not an OS security
boundary: build and test commands can execute repository-supplied scripts with
the user's permissions. Projects requiring isolation should select `oci`.

## Workspace validation and commit binding

Workers write to an in-memory `WorkspaceRepository` overlay. Before a
filesystem commit:

1. `WorkspaceView` rejects duplicate, reserved, escaping, rename, and malformed
   create/modify/delete operations.
2. Modify/delete operations must include the original Blake3 content hash.
3. The base repository is copied to an isolated temporary directory while
   links, reparse points, `.git`, `target`, and `.koteli/store` are excluded.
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
original under `.koteli/store/transactions/<id>`, and restore originals if an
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

koteli does not currently detect or sanitize all prompt-injection patterns.
System prompts are not a security boundary. Authorization must remain in code
even when an LLM is instructed to behave safely.

## Network and secret boundary

Configured LLM requests may send prompts, repository excerpts, and tool results
to the selected provider. There is no per-agent network capability firewall.
Provider credentials are resolved by configuration/application code and are
not intentionally inserted into prompts or public provider-status DTOs, but
authorized child processes can inherit environment variables.

Agent-initiated egress is limited to the `web_search` and `web_fetch` tools,
which are composed only under the `web` permission. Both reject non-http(s)
schemes, URL credentials, and hosts that resolve to non-public addresses, pin
the checked addresses against DNS rebinding, bound redirects, and cap response
size and time. Their output is third-party data and is labelled untrusted; it
carries the same prompt-injection exposure described above. See
[Web tools](web-tools.md).

`create_image` sends its prompt to the `[image]` endpoint only, never to a
host the model names. Its key comes only from an environment reference, and
the daemon refuses a literal key in `koteli.toml`. An endpoint that answers
with a URL is fetched without the key, and the answer is bounded (20 MiB) and
must be a PNG. The tool is destructive, so every call, which costs money,
goes through the same confirmation as other destructive calls.

Review provider, endpoint, retention, and environment policy before using
remote models with sensitive code.

## Audit and known gaps

Capability denials and important repository failures are traced, and runtime
events provide operational history. There is not yet a durable,
tamper-evident audit record of every allowed and denied operation.

Not currently implemented:

- a microVM or syscall sandbox around the daemon/provider process;
- syscall-level prevention of filesystem races;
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
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
