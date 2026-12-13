---
title: The change agents migration
tags: [migration, compatibility, config, agents, subagents, delegation, behavior]
related: [../adr/0024-subagents.md, ../agents/conversational-agent.md, ../architecture/configuration.md, 2026-12-the-root-edits.md]
priority: required
reading_order: 17
---

# The change agents migration

Status: **Current — migration for the release in which chat turns hand
parts of a change to change agents** as of 2026-12-13.

Until this release a chat turn that may write and run commands could hand
a change to the worker pipeline with `run_coding_task`: a task per group of
targets, each with its own worker, validation, review, and commit. Now such
a turn is offered the `agent` tool instead
([ADR-0024](../adr/0024-subagents.md),
[change agents](../agents/conversational-agent.md#change-agents)): one
agent per part of the change, each writing only its part's files into the
turn's own changes, each write and command confirmed as the turn's are, and
the project's checks run once when every agent is done. `run_coding_task`
stays, off a default turn, behind one setting.

## What changed

| Before | Now |
|---|---|
| A turn granted `write` and `bash` was offered `run_coding_task` | It is offered `agent`; `run_coding_task` only under `[subagents] run_coding_task = true` |
| A delegated change merged as a task, outside the turn's changes | An agent's writes are the turn's: kept on a stop, taken back by one `/undo`, with no task, review, or commit of their own |
| Delegated workers ran on the daemon's task scheduler | A local model (`lm-studio`, `ollama`) runs one agent at a time unless `[subagents] local_at_once` raises it; any other provider at most 3 at once |
| The auto prompt named `run_coding_task` | It names `agent`, for a change the user asks agents for or whose parts can be made at the same time |
| `koteli-cli ask` exited 5 when `run_coding_task`, `write_file`, or `edit_file` was denied | `agent` counts too |
| A client counted `run_coding_task` in a turn's tool definitions | It counts `agent`; `run_coding_task` is not counted, since only the daemon knows whether it is offered |

Unchanged: `run_checks`, the task pipeline, `koteli-cli task`, and every
task a turn delegated before; on a daemon whose `[agent_shell].mode` is
`"disabled"` a turn has no `bash`, so its `agent` tool offers only the
`explore` kind, never `change`.

## What you need to do

Nothing, to take the new behavior.

To keep delegating with `run_coding_task`, add to `~/.koteli/koteli.toml`:

```toml
[subagents]
run_coding_task = true
```

A turn is then offered both tools. On a daemon whose shell is disabled this
is the only way an auto turn hands work off, as `agent` needs the turn's
shell.

Mixed versions: an older daemon offers `run_coding_task` and no `agent`,
and refuses `[subagents]` in `koteli.toml` as an unknown table; a newer
client's estimate of the turn's context then counts `agent` where the turn
has `run_coding_task`. An older `koteli-cli ask` exits 0 when an `agent`
call is denied.

## Related documents

- [ADR-0024: Subagents](../adr/0024-subagents.md)
- [Conversational agent](../agents/conversational-agent.md#change-agents)
- [Configuration](../architecture/configuration.md)
- [The root edits migration](2026-12-the-root-edits.md)
