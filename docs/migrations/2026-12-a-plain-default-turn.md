---
title: A plain default turn migration
tags: [migration, compatibility, config, agents, routing, tools, behavior]
related: [../agents/conversational-agent.md, ../semantic/interaction-routing.md, ../semantic/context-compiler.md, ../architecture/configuration.md, 2026-12-the-root-edits.md]
priority: required
reading_order: 18
---

# A plain default turn migration

Status: **Current — migration for the release in which a default turn
sends its model only what it needs** as of 2026-12-13.

Until this release every turn's model got the router's verdict about the
user's message, a block compiled from the Semantic World about the files
the message named, and 18 tools, seven of which the parity runs almost
never called. A turn whose calls all failed for five rounds in a row
stopped, and a narrowed check run in `bash` was told its result was not
kept. The [process audit](../../.agents/plans/2026-12-13-process-audit.md)
measured each, and the user took each off the default turn (I-098 S2). On
the parity project, P1's first request went from 15,885 bytes to 10,168.

## What changed

| Before | Now |
|---|---|
| `[router] mode` unset meant `advise`: each turn's model read a `Routing:` note, the user saw a task's route as a notice, and a turn routed as an ephemeral answer left later requests | Unset means `off`: no note, no notice, nothing marked ephemeral. `[router] mode = "advise"` keeps the old behavior |
| A turn whose message named project files got their compiled history (source `chat_context`) | Only on a daemon with `[subagents] run_coding_task = true`, which writes what it compiles |
| Every turn that could read was offered `world_why` | Only under `[subagents] run_coding_task = true` |
| Every turn that could read was offered `find_symbol`, `find_references`, `call_graph`, `module_graph`, `data_analyze`, and `describe_image` | Only those a new `[tools] extra` list names; explorers keep the four code-graph tools, workers keep `data_analyze` |
| Five rounds in a row whose calls all failed ended a turn, or an agent, with the last error as its answer | It goes on to its turn limit (250 model calls for a turn, 50 for an agent) and answers with it, its writes kept; a third identical call in a row is still refused unrun |
| A `bash` run of a narrowed check command (`cargo test --lib util::tests`) got a note on stderr asking for the exact command | Its own output only; only the exact command's run is still kept as a check of the commit |

Unchanged: `[router] mode = "decide"` is still read as `advise` with a
warning, and a named agent's grants are its profile's. The TUI's context
estimate counts what a default turn is offered, so it no longer counts the
six extra tools.

## What you need to do

Nothing, to take the new behavior. To keep any part of the old one, add to
`~/.koteli/koteli.toml`:

```toml
[router]
mode = "advise"               # the route note and notice

[subagents]
run_coding_task = true        # the compiled context and world_why, with the old pipeline

[tools]
extra = ["find_symbol", "find_references", "call_graph", "module_graph", "data_analyze", "describe_image"]
```

`[tools] extra` takes only those six names; any other stops the daemon at
startup with the list.

Mixed versions: an older daemon refuses a `koteli.toml` with a `[tools]`
section, as it refuses any key it does not know. A newer client's context
estimate is smaller than an older daemon's real request by the six tools'
schemas.

## Related documents

- [Conversational agent](../agents/conversational-agent.md#routing)
- [Interaction routing](../semantic/interaction-routing.md#what-exists-today)
- [Context Compiler](../semantic/context-compiler.md#what-exists-today)
- [Configuration](../architecture/configuration.md)
- [The root edits migration](2026-12-the-root-edits.md)
