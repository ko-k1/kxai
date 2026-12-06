---
title: The root edits migration
tags: [migration, compatibility, config, agents, routing, behavior]
related: [../semantic/interaction-routing.md, ../agents/conversational-agent.md, ../architecture/configuration.md, 2026-11-auto-mode-default.md]
priority: required
reading_order: 16
---

# The root edits migration

Status: **Current — migration for the release in which every message
reaches the model** as of 2026-12-06.

Until this release the daemon delegated a change naming project files to
the worker pipeline itself, without a chat model call: always in auto mode,
and for a named agent under `[router] mode = "decide"`, the default. An auto
turn could read and delegate, but not edit files or run commands. Now
every message reaches the turn's model, with the turns before it, and an
auto turn makes a change itself or delegates it with `run_coding_task`
([interaction routing](../semantic/interaction-routing.md#what-exists-today)).
This replaces what the [auto mode by default migration](2026-11-auto-mode-default.md)
says of how an auto turn is routed and what it may do.

## What changed

| Before | Now |
|---|---|
| `[router] mode` unset meant `decide` | Unset means `advise`: the turn's model reads the route in a `Routing:` note, and the user sees a task's route as a notice |
| `[router] mode = "decide"` delegated a change naming project files with no model call | It is read as `advise`; the daemon logs a warning, and `koteli-cli config validate` prints it |
| An auto turn was routed as under `decide`, whatever `[router] mode` said | It follows `[router] mode`, as a named agent's turn does |
| An auto turn could read and delegate, but not edit files or run commands | It reads, writes, edits, runs commands, and delegates; each write and each command asks first unless the session allowed them (`/permissions`, `koteli-cli ask --yes`) |
| `koteli-cli ask` exited 0 when a `write_file` or `edit_file` was denied | It exits 5 and says to rerun with `--yes`, as for a denied delegation |

Unchanged: a named agent runs on its profile's prompt, tools, and model;
`[router] mode = "off"` routes nothing; on a daemon whose
`[agent_shell].mode` is `"disabled"` an auto turn has no shell.

## What you need to do

Nothing, to take the new behavior. Remove a `[router] mode = "decide"`
line from `koteli.toml`: it is read as `advise` until the next release.

A script that runs `koteli-cli ask` for a change without `--yes` now fails
when the turn's own write is denied, where a delegated change failed the
same way before; pass `--yes` to allow it.

Mixed versions: an older daemon still delegates a change naming project
files without a model call, and a newer `koteli-cli ask` still shows that
turn's failed report once. The exit status and `config validate`'s warning
come from the CLI: an older `koteli-cli` exits 0 on a denied write and
accepts `decide` without a warning.

## Related documents

- [Interaction routing](../semantic/interaction-routing.md#what-exists-today)
- [Conversational agent](../agents/conversational-agent.md#routing)
- [Configuration](../architecture/configuration.md)
- [Auto mode by default migration](2026-11-auto-mode-default.md)
