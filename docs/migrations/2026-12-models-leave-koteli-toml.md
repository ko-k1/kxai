---
title: Models leave koteli.toml migration
tags: [migration, compatibility, config, providers, models]
related: [../architecture/configuration.md, ../agents/interaction-model.md, ../agents/conversational-agent.md]
priority: required
reading_order: 14
---

# Models leave koteli.toml migration

Status: **Current — migration for the release in which `koteli.toml` no
longer chooses the model** as of 2026-12-01.

Until this release `koteli.toml` chose the daemon's model with
`llm_provider`, `llm_model`, `llm_api_key`, and `llm_base_url`. Now a model
is chosen the way other agent harnesses choose one (I-082): you log in to a
provider once, and pick any model it serves; `koteli.toml` keeps daemon and
runtime settings only ([listing models](../architecture/configuration.md#listing-models),
[choosing a model](../architecture/configuration.md#choosing-a-model)).

## What changed

| Before | Now |
|---|---|
| `llm_provider`, `llm_model`, `llm_api_key`, `llm_base_url` in `koteli.toml` | Refused: `kotelid`, `config validate`, and `config show` stop with `<file>: llm_provider, … no longer choose the model in koteli.toml`, naming the commands below and this guide (exit 2 for the CLI) |
| A key lived in `koteli.toml` or the environment | `koteli-cli login <provider>` or the TUI's `/login` keeps it in `~/.koteli/credentials.json` (owner-only); environment variables still work and win |
| The daemon ran on the file's model | It runs on `--llm-provider`/`--llm-model` when given, else on the model you chose last (`/models`, `/model`, `ask --model`, kept in `~/.koteli/runtime/model.json`), else on `mock` |
| `/models` offered only `agents.toml` profiles | It lists every model your logged-in providers serve, by typing to filter |

Unchanged: `llm_temperature` and `context_window` in `koteli.toml`; the
daemon's `--llm-provider`, `--llm-model`, `--llm-api-key`, `--llm-base-url`
flags; `KOTELI_LLM_API_KEY` and `<PROVIDER>_API_KEY`; agent profiles that
pin their own `provider` and `model` in `agents.toml`.

## What you need to do

Move the four keys out of `~/.koteli/koteli.toml` (and any project
`.koteli/koteli.toml`). For a file that read:

```toml
llm_provider = "kilo"
llm_base_url = "https://api.kilo.ai/api/gateway"
llm_model = "nvidia/nemotron-3.5-super-vl:free"
llm_api_key = "<your key>"
```

1. Log in, giving the key on stdin so it stays out of shell history (a
   preset such as `openai` or `groq` needs no `--base-url`; `lm-studio` and
   `ollama` need only it):

   ```text
   koteli-cli login kilo --key - --base-url https://api.kilo.ai/api/gateway
   ```

   Or use `/login` in the TUI.
2. Pick the model once, so the daemon starts on it from now on:

   ```text
   koteli-cli ask --model kilo/nvidia/nemotron-3.5-super-vl:free "hello"
   ```

   Or `/model kilo/nvidia/nemotron-3.5-super-vl:free` (or `/models`) in the
   TUI or GUI.
3. Delete the four lines from `koteli.toml` and restart `kotelid`.

`koteli-cli config validate` passes once the keys are gone.

## Rollback

Downgrade koteli and put the four keys back; the login file and the kept
model are ignored by an older daemon.

## Related documents

- [Configuration](../architecture/configuration.md): logging in, listing and choosing models
- [Interaction model](../agents/interaction-model.md): the TUI's `/login` and `/models`
- [Conversational agent](../agents/conversational-agent.md): how a chosen model answers a turn
