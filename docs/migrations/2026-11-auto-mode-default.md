---
title: Auto mode by default migration
tags: [migration, compatibility, config, agents, routing, behavior]
related: [../architecture/configuration.md, ../semantic/interaction-routing.md, ../agents/interaction-model.md]
priority: required
reading_order: 13
---

# Auto mode by default migration

Status: **Current — migration for the release in which no agent is chosen
by default** as of 2026-11-29.

Until this release every client started a conversation on the `build`
agent unless `default_agent` named another. Now no agent is chosen by
default: a conversation runs in **auto mode**, where the daemon decides each
turn's shape. A change naming project files or definitions is delegated to
the worker pipeline, without a chat model call. Anything else is answered by
a turn that can read the project and delegate changes, but cannot edit files
or run commands itself ([interaction routing](../semantic/interaction-routing.md#what-exists-today)).
Naming an agent works as before.

## What changed

| Before | Now |
|---|---|
| `default_agent` unset meant `build` | Unset means `auto`; `default_agent = "auto"` says so explicitly |
| `koteli-cli ask` without `--agent` ran `build` | It runs in auto mode; `--agent auto` names it |
| A blank TUI tab started on Build (Ask before it connected) | It starts on **Auto**, first in the agent picker and the `Tab` rotation |
| A new GUI conversation started on `build` | It starts on `auto`; `/agent auto` returns to it |
| A turn naming no profile ran with no role prompt, reading and writing files itself | It runs in auto mode, unless `default_agent` names a profile |
| A profile could be named `auto` | `[agent.auto]` in `agents.toml` stops `kotelid` from starting: `"auto" names auto mode; rename the profile` |

Unchanged: a named agent (`--agent build`, the TUI picker, GUI `/agent
<name>`, or `default_agent = "<profile>"`) runs on its profile's prompt,
tools, and model, routed by `[router] mode` as before. An auto turn is
routed as `[router] mode = "decide"` routes, whatever that setting says.

## What you need to do

To keep the old behavior, name the agent in `~/.koteli/koteli.toml`:

```toml
default_agent = "build"
```

Rename any profile called `auto` in `~/.koteli/agents.toml` before
upgrading `kotelid`.

Mixed versions: an older client talking to this daemon starts on the
daemon's `auto` (an older `koteli-cli` sends it as the profile name, and the
daemon reads it as auto mode). A newer client talking to an older daemon
starts on the older daemon's `build`.

## Related documents

- [Configuration](../architecture/configuration.md)
- [Interaction routing](../semantic/interaction-routing.md#what-exists-today)
- [Interaction model](../agents/interaction-model.md)
