---
title: No mock by default migration
tags: [migration, compatibility, config, providers, cli]
related: [../architecture/configuration.md, ../agents/interaction-model.md, 2026-12-models-leave-koteli-toml.md]
priority: required
reading_order: 17
---

# No mock by default migration

Status: **Current — migration for the release in which the daemon has no
model until one is set up** as of 2026-12-07.

Until this release a daemon started with no `--llm-provider` and no model
picked ran on `mock`, the deterministic offline backend, so every message
of a fresh install was answered `[mock response to: …]` without saying that
no model was set up. Now such a daemon has no model: it starts and serves
clients, so a user can log in and pick one, but a turn that names no model
reaches no model and fails with one line saying how to set one up
([configuration](../architecture/configuration.md#defaults)). `mock` runs
only when it is named.

## What changed

| Before | Now |
|---|---|
| No `--llm-provider` and no model picked: the daemon ran on `mock` | The daemon has no model; its status shows no provider and its readiness `invalid_config`, with the setup line as the message |
| A turn on such a daemon was answered by `mock` | It runs nothing and fails: "No model is set up: log in to a provider with `koteli-cli login <provider>` (TUI: /login), then pick a model with /models or `koteli-cli ask --model <provider>/<model>`." When providers are logged in to, the line names them and says to pick one of their models |
| `koteli-cli ask` on such a daemon exited 0 with the offline answer | It exits 3 (unavailable) with that line on stderr |
| A logged-in provider was not used until a model was picked; turns ran on `mock` meanwhile | The same, but the turn says so instead of answering offline; nothing is picked for you |
| Agent profiles with no provider ran on `mock` | They run on the daemon's model, and with none they fail the same way |

Unchanged: `--llm-provider`, the model picked last (`/models`, `/model`,
`ask --model`), and `koteli-cli login` work as before; `mock` stays listed
by `koteli-cli models` and `/models`, and `ask --model mock/mock` and
`kotelid --llm-provider mock` answer offline.

## What you need to do

Nothing, if you have picked a model. Otherwise log in and pick one:
`koteli-cli login <provider>` (TUI `/login`), then `/models` or
`koteli-cli ask --model <provider>/<model>`, which is kept for later turns.

A script or CI job that relied on the offline default names it:
`kotelid --llm-provider mock` (or `koteli-cli start --llm-provider mock`),
or `koteli-cli ask --model mock/mock`.

Mixed versions: an older daemon still runs on `mock` and answers. A newer
`koteli-cli` against an older daemon exits as the older daemon's turn
does; an older `koteli-cli` against a newer daemon reports the refused turn
as a failed request and exits 1, not 3.

## Related documents

- [Configuration](../architecture/configuration.md#defaults)
- [Interaction model](../agents/interaction-model.md)
- [Models leave koteli.toml migration](2026-12-models-leave-koteli-toml.md)
