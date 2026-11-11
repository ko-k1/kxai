---
title: Session-owned tasks migration
tags: [migration, compatibility, protocol, http, cli, tui, gui, task, session]
related: [../adr/0012-sessions-own-orchestration.md, ../agents/interaction-model.md, ../core/task-system.md]
priority: required
reading_order: 10
---

# Session-owned tasks migration

Status: **Current — migration for the release that removes human task
creation** as of 2026-10-26.

[ADR-0012](../adr/0012-sessions-own-orchestration.md) decides that only
agents create tasks: a task is a unit of work inside a chat session, and an
agent splits the session's work into tasks by its own judgment. Every way a
human created a task directly is removed. The owner approved this break as an
exception to the [compatibility rule](../../.agents/rules/compatibility.md).

## What to do instead

Ask for the work in a chat: open the `koteli` TUI in the project and describe
the change. The chat agent delegates it as tasks (`run_coding_task`), which
appear in every task list under that chat's session; `/graph` or Ctrl+G shows
them as the session's graph.

Humans keep the controls on tasks agents created: list, status, cancel, and
retry (`koteli-cli task list|status|cancel|retry`, the dashboard, the TUI task
list, and the GUI).

There is no non-interactive replacement yet: `koteli-cli chat` is interactive
and runs self-contained, not through the daemon, so a script cannot ask the
daemon's chat for work. [`dev/gaps.md`](../../dev/gaps.md#sessions-and-task-ownership)
tracks this.

## What was removed, and what old callers see

For this release each removed path answers with guidance that names the
alternative; after it, the paths answer like anything else unknown.

The test `removed_path_guidance_lasts_one_migration_release` in
`crates/protocol/src/method.rs` holds that schedule: cutting the release
that ships the removal fails it until its `MIGRATION_RELEASE` names that
version, and the version bump after that fails it again, listing the guidance
code to remove.

| Removed | Old callers now get |
|---|---|
| TCP RPC `submit_task` | Error code `method_not_found`, message `submit_task was removed: tasks are created by agents: …` (no task is created) |
| HTTP `POST /api/tasks` | `405 Method Not Allowed`, `Allow: GET`, body `{"code": "method_not_found", "message": "POST /api/tasks was removed: …"}`; `GET /api/tasks` is unchanged |
| `koteli-cli task create …` (daemon `--connect` and self-contained) | Any old invocation, whatever its flags, prints `` `koteli-cli task create` was removed: … `` and exits with status 2 (invalid input); the command is hidden from help |
| Dashboard `+ New` and its form | Gone; the empty detail panel says where tasks come from |
| TUI submit form and the `n` key in task menus | Gone; `n` does nothing in task menus |
| GUI `New task` button and form | Gone; the empty task list says where tasks come from |

## Rust API

| Removed | Instead |
|---|---|
| `koteli_protocol::RpcMethod::SubmitTask` | None; `koteli_protocol::removed_method_guidance("submit_task")` returns the guidance |
| `koteli_protocol::SubmitTaskParams` | `koteli_application::daemon::TaskRequest`, delegation's internal request (no serde, and only `description`, `targets`, `kind`, `profile`, `retry_limit`) |
| `koteli_protocol::TaskCreatedResult` | None |
| `koteli_client::DaemonClient::submit_task` | None |
| `koteli_application::daemon::TaskService::submit_task` | None; tests start a task with `DaemonApplication::create_test_task`, behind the application crate's `test-support` feature |

`scripts/check_dependency_boundaries.py` fails when production code under
`apps/` or `crates/client` names `submit_task`, `create_test_task`,
`build_task`, or `TaskRequest`.

## Tests

The Windows ConPTY acceptance scenarios no longer create a task with the TUI
form. The controlled-provider scenario asks its chat for the work, and its
scripted provider delegates it with `run_coding_task`. The mock-provider
scenario no longer creates a task, since the offline mock never delegates.
Its task-merge, detail, and graph steps have no terminal replacement; unit
tests cover them.

## Related documents

- [ADR-0012](../adr/0012-sessions-own-orchestration.md)
- [Interaction model](../agents/interaction-model.md)
- [Task system](../core/task-system.md)
