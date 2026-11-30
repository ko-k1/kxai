# I-082 S6–S10: connect a provider, pick any model

Status: agreed — 2026-11-30 (the user: key storage "0600 file", old keys
"Remove now", scheduling "Fold into I-082")

## Goal

Choosing a model works like opencode, Claude Code, and Codex: a provider is
connected once (`koteli-cli connect`, TUI `/connect`), `/models` lists every
model the connected providers serve and picks one by typing to filter, and
the choice follows the conversation and becomes the default. `agents.toml`
profiles describe roles (prompt, tools, optionally a pinned model);
`koteli.toml` holds daemon and runtime settings only.

## Why

The user, 2026-11-30: "slash model command currently useless and not
expected ux, i want models command like opencode claude codex like generic
agent harness … so there have to opencode connect like provider connection
needed. so koteli.toml is not agent configuration". Today `/models` offers
only profiles declared in `agents.toml`, keys come from env vars or a literal
`llm_api_key`, and the model is set in both `koteli.toml` (`llm_*`) and each
profile.

## Scope

- In: `crates/infrastructure` (credential store, model catalog), `crates/protocol`
  (additive RPCs and a `model` field), `crates/application` (key resolution,
  per-conversation model, config schema), `apps/cli` (`connect`,
  `disconnect`, `models`, `--model provider/model`), `apps/tui` (`/connect`,
  `/models`, `/model <id>`), `apps/gui` (model picker), docs and migration.
- Out: OS keyring; OAuth logins; changing tier, risk, or fallback routing;
  the `[default]` table of `agents.toml` beyond what S10 decides with the user.

## Slices

| Slice | Observable acceptance |
|---|---|
| S6 | `koteli-cli connect <provider> [--key …] [--base-url …]` stores the provider in `~/.koteli/credentials.json` (mode 0600 on Unix), `koteli-cli connect --list` shows connected providers without keys, `disconnect` removes one; the daemon resolves a key flag → env var → store, held by a linked test where a stored key reaches the fixture model. |
| S7 | `model.list` and `provider.list` RPCs; `koteli-cli models` lists `provider/model` for each connected provider from its `/models` endpoint, falling back to preset defaults offline; `mock` is always connected. |
| S8 | TUI `/connect` pane; `/models` is a filterable list grouped by provider with thinking levels and recent models first; `/model <provider/model>` sets one directly; seen in the pty check at 80 columns. |
| S9 | `ChatAgentStartParams.model` (additive) carries `provider/model`; the conversation keeps it daemon-side and the last pick is the default (`~/.koteli/runtime/model.json`); the GUI picks a model; `ask --model provider/model`. |
| S10 | `llm_provider`, `llm_model`, `llm_api_key`, `llm_base_url` removed from `koteli.toml` (`config validate` names the move), migration guide, configuration and model-router pages, CHANGELOG. |

## Behavior and compatibility

- New persisted files: `~/.koteli/credentials.json` (`{"version":1,"providers":{"<name>":{"api_key"?,"base_url"?}}}`), `~/.koteli/runtime/model.json`.
- New RPCs and the `model` field are additive; older daemons ignore the field and clients hide what an older daemon does not report.
- S10 is a breaking config change, approved by the user: a migration guide under `docs/migrations/` and a CHANGELOG entry ship with it.

## Tests

Unit: resolution order, store round trip and file mode, catalog fallback,
picker filtering. Linked (`apps/cli/tests/end_to_end/`): a stored key reaches
the fixture model (S6), `models` lists the fixture's models (S7), `ask
--model` answers on the chosen model (S9), an old `llm_*` key fails
`config validate` (S10). Pty check for S8.

## Risks and rollback

Keys at rest in a plain 0600 file (the user's choice; same as opencode's
`auth.json`); on Windows the file inherits the profile directory's ACL. Each
slice is its own pull request and reverts alone; S10 is last so nothing is
removed before its replacement exists.

## Progress log

- 2026-11-30 — plan agreed; S6 started (T-339).
