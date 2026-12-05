---
title: Removed CLI commands migration
tags: [migration, compatibility, cli]
related: [../agents/interaction-model.md, ../architecture/architecture.md]
priority: required
reading_order: 15
---

# Removed CLI commands migration

Status: **Current — migration for the release that removes `koteli-cli`
commands with nothing of their own to do** as of 2026-12-05.

`koteli-cli` keeps one command for each thing a user does. A command that
did nothing a user could use, or the same thing as another command, is
removed. For this release each removed command still parses every old
invocation, and is hidden from `--help`; after it, the command is unknown.

## What was removed, and what old callers see

| Removed | Instead | Old callers now get |
|---|---|---|
| `koteli-cli start [--workers] [--repo-path] [--llm-*]` | `kotelid`, the daemon every client connects to | Any invocation, whatever its flags, prints `` `koteli-cli start` was removed: … `` naming `kotelid`, and exits with status 2 (invalid input) |
| `koteli-cli metrics` | `koteli-cli status` | It runs `status` after the stderr line `koteli-cli metrics is now koteli-cli status; …`: stdout gains the `LLM` provider rows `metrics` left out, and `--output json` prints the same document as before |
| `koteli-cli log <task-id>` | `koteli-cli trace <task-id>`, which now shows each event's time | It runs `trace` after the stderr line `koteli-cli log is now koteli-cli trace; …`: the text says `Events for task …` and `(stream closed)` where `log` said `Log for task …` and `(end of log)`, and `--output json` prints the same records as before |

`koteli-cli start` built a runtime in its own process with no listener: no
client could reach it, and since only agents create tasks
([ADR-0012](../adr/0012-sessions-own-orchestration.md)), nothing gave it
work.

## Rollback

Downgrade `koteli-cli`; nothing persisted changed.

## Related documents

- [Interaction model](../agents/interaction-model.md): the CLI's commands
- [Architecture](../architecture/architecture.md): which commands reach the daemon
