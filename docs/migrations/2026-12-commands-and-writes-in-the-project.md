---
title: Commands and writes in the project migration
tags: [migration, compatibility, config, agents, security, behavior]
related: [../adr/0025-commands-and-writes-in-the-project.md, ../agents/conversational-agent.md, ../architecture/configuration.md, ../core/security-model.md, ../core/workflow.md]
priority: required
reading_order: 19
---

# Commands and writes in the project migration

Status: **Current — migration for the release in which a chat turn's
commands and writes happen in the project** as of 2026-12-14.

Until this release a chat turn wrote into an overlay that was committed when
the turn ended. Its `bash` ran in a copy of the project without the files
the agent policy hides, and what the copy changed was staged with the
turn's writes. Now a turn without `[subagents] run_coding_task` writes and
runs its commands in the project itself, and `/undo` takes the turn back
from what it recorded ([ADR-0025](../adr/0025-commands-and-writes-in-the-project.md),
I-098 S4 and S4b).

## What changed

| Before | Now |
|---|---|
| A turn's writes were staged and written when it ended | Each write lands as it is made; `/undo` takes back the turn's writes and its commands' changes ([undo](../agents/conversational-agent.md#undo)) |
| `bash` ran in a copy without `.git/`, `target/`, or the hidden files | It runs in the project: `git` sees the repository and `cargo` reuses `target/`; each command is snapshotted before and after in `~/.koteli/runtime/<project-hash>/snapshots/` |
| `[agent_shell] mode = "transactional_host"` was the default | `"host"` is the default; `"transactional_host"` and `"untrusted_host"` are read as `"host"`, and the daemon and `koteli-cli config validate` warn |
| Under `mode = "oci"` a command's changes were staged for the turn | They are written to the project when the command ends, each file only if the project did not change it meanwhile, and `/undo` takes them back |
| `run_checks` built a copy of the project in validation's warm slot | It builds where `bash` runs: in the project with its own `target/`, or in the container under `oci` |
| A known command such as `cat .env` ran unasked in an agent profile's turn | A command whose words name a path the agent policy hides, or `.git/`, is asked first; so is a `[[command_tool]]` whose values name one |
| — | A snapshot leaves out a file over 16 MiB that no snapshot holds yet, and a command that changes one says `/undo` cannot take that change back |

Unchanged: under `[subagents] run_coding_task = true` a chat turn stages its
writes and commands as before, and `run_checks` builds in the warm slot;
`mode = "disabled"` offers no `bash`; undo records keep format version 1.

## What you need to do

Nothing, to take the new behavior. Replace `mode = "transactional_host"`
with `mode = "host"` in `[agent_shell]`, or remove the line: the old name is
read until the next release.

Delete the warm slot a chat turn's `run_checks` built, if you do not set
`[subagents] run_coding_task = true`: nothing builds there now. It is
`~/.koteli/runtime/<project-hash>/validation/slot-0/` and can hold
gigabytes; `[validation] idle_slot_days` (default 14) deletes it when the
daemon starts after that many days unused
([configuration](../architecture/configuration.md)).

A project whose commands read files the agent policy hides, such as
`.env`, now sees them, as the file tools still do not. Set
`mode = "oci"` to confine commands to a copy without them
([security model](../core/security-model.md#process-execution)).

Mixed versions: an older daemon or `koteli-cli config validate` refuses
`mode = "host"`; keep the old name until every daemon reading the file is
updated. An older daemon still stages a turn and builds `run_checks` in
its slot.

## Related documents

- [ADR-0025: commands and writes in the project](../adr/0025-commands-and-writes-in-the-project.md)
- [Conversational agent](../agents/conversational-agent.md#undo)
- [Configuration](../architecture/configuration.md)
- [Security model](../core/security-model.md#process-execution)
- [Workflow](../core/workflow.md)
