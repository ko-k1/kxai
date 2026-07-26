---
title: Conversational Agent
tags: [architecture, agent, conversational, tool-use, interactive]
related: [../core/security-model.md, ../core/workflow.md, ../architecture/architecture.md]
priority: required
---

# Conversational Agent

Status: **Current CLI/TUI chat behavior** as of 2026-07-26.

## Current implementation

`ConversationalAgent` is the shared tool loop used by the CLI chat command and
the TUI chat workspace. The GUI does not currently expose this chat flow.

The implementation is split across these boundaries:

- `crates/core/src/chat.rs` owns conversation state, confirmation events,
  retries, token/context telemetry, and the shared tool loop.
- `crates/core/src/tool.rs` owns the transport-neutral `Tool` interface.
- `crates/infrastructure/src/tools/` implements project file, search, and
  process adapters.
- `crates/application/src/chat_tools/` composes local adapters with
  daemon-backed child-task tools.
- `apps/cli/src/commands/chat.rs` composes the self-contained CLI chat.
- `apps/tui/src/app/config.rs` composes TUI tools from the active agent
  profile's `ToolPermissions`.

Provider-native tool calls are converted to the shared `ToolCall` and
`ChatEvent` types before either UI renders them.

## Tool availability and authorization

Tool presence is authorization. Confirmation is a separate interaction step:

- `read = false` omits `search_files`, `grep_code`, and `read_file`.
- `write = false` omits `write_file` and `run_agent_task`.
- `execute = false` omits `run_command`.
- A destructive tool that is present still emits `ConfirmRequest` unless the
  session has already authorized it.

Granting confirmation does not add an omitted tool and cannot override a
profile permission. TUI profile prompts are loaded with the same profile whose
permissions compose the tool catalog; fallback prompts only describe their
fallback catalog.

The self-contained CLI chat currently composes search, read, write, and
in-process `run_agent_task`. It does not expose `run_command`. The TUI can
expose daemon-backed `run_agent_task` only when it is connected to the same
project root and the profile has write permission.

## Built-in tool contracts

| Tool | Current arguments | Boundary |
|---|---|---|
| `search_files` | `{ pattern, max_results? }` | Returns project-relative paths; ignores Git, session, internal store, and configured agent-ignore entries |
| `grep_code` | `{ pattern, path_glob?, max_results? }` | Reads bounded regular files under the project |
| `read_file` | `{ path, max_lines? }` | Reads a bounded regular file under the project |
| `write_file` | `{ path, content, create_parents? }` | Writes bounded content under the project |
| `run_command` | `{ program, args?, workdir?, timeout_secs? }` | Runs an allowlisted program directly; no shell command string is accepted |
| `run_agent_task` | `{ description, targets?, kind?, agent? }` | Submits a child task through the local runtime or same-project daemon |

There is no implemented `ask_llm`, `run_coding_task`, chat undo store, or GUI
chat tool catalog. Historical TUI sessions may still render old tool names, but
that renderer compatibility does not make those tools available.

## Project path boundary

Interactive file operations use `ProjectPathResolver`:

1. Inputs must be logical project-relative paths.
2. Parent traversal, absolute/prefixed paths, non-portable path components,
   and `.kxai/store` are rejected.
3. Existing paths are canonicalized and must stay under the canonical project
   root.
4. Symlink or Windows reparse aliases that escape the root or resolve into
   `.kxai/store` are rejected.
5. Repository traversal rejects links and reparse points rather than following
   them.
6. Read, grep, prompt, ignore-file, and write inputs have explicit size limits.

Search and grep output is project-relative. Callers that previously parsed
absolute search output must migrate.

## Process boundary

`run_command` accepts a program plus an argument array. It does not invoke a
shell, so shell syntax and pipelines are not interpreted. `CommandPolicy`
currently permits only `cargo`, `git`, and `rustc`, caps the timeout, rejects
absolute/parent-relative path-bearing arguments, rejects response files, and
resolves the working directory through `ProjectPathResolver`.

This is an application authorization policy, not an operating-system sandbox.
An authorized compiler, Cargo build script, Git hook, or executable found via
the process environment runs with the kxai process's OS permissions and may use
the network or other host resources. Use an external container/VM boundary for
untrusted repositories. Confirmation means the user authorized the operation;
it does not create filesystem, network, credential, or child-process isolation.

## Child-task workflow

Worker writes go to a private `WorkspaceRepository` overlay. The workflow then:

1. forms a validated `WorkspaceView`;
2. requires original hashes for modifications and deletions;
3. materializes the base tree plus proposed create/modify/delete operations in
   a temporary directory;
4. runs configured validation against that materialized view;
5. compares the validated proposed-file hashes with the bytes to be committed;
6. submits the same changes to the repository, whose optimistic hash preflight
   rejects stale base content;
7. applies the multi-file transaction or restores all changed files on an
   ordinary installation failure.

Validation failure leaves the base repository unchanged. An interrupted
filesystem transaction is preserved under `.kxai/store/transactions` and
repository startup fails with `RepoError::InterruptedTransaction` so partial
state is not silently presented as healthy.

## Events and continuation limits

`ChatEvent` includes streamed tokens and thoughts, retry status, tool calls and
results, confirmation requests, token/LLM telemetry, context warnings,
completion, and structured failure.

`ChatConfig::max_turns` is the size of one tool-loop chunk.
`max_turn_continuations` allows additional chunks before the final loop limit.
The default is 50 turns per chunk and four continuations. Context capacity is
tracked separately through the optional model context window and TUI
compaction settings.

## Known limits

- File/path checks reduce accidental escape but do not defend against a
  hostile same-user process racing filesystem entries after validation.
- Process authorization is not an OS sandbox.
- Repository crash recovery currently reports and preserves transaction
  residue; it does not automatically replay a transaction manifest.
- The TUI session/compaction subsystem remains a separate persistence boundary
  scheduled for the later TUI refactor phase.

## Related documents

- [Security model](../core/security-model.md)
- [Workflow](../core/workflow.md)
- [Repository model](../core/repository-model.md)
- [Architecture](../architecture/architecture.md)
- [Phase 2 migration guide](../migrations/phase-2-workspace-security.md)
