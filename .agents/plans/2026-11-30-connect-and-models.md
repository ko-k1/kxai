# I-082 S6–S10: connect a provider, pick any model

Status: agreed — 2026-11-30 (the user: key storage "0600 file", old keys
"Remove now", scheduling "Fold into I-082")

## Goal

Choosing a model works like opencode, Claude Code, and Codex: a provider is
connected once (`koteli-cli login`, TUI `/login`), `/models` lists every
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
  per-conversation model, config schema), `apps/cli` (`login`,
  `logout`, `models`, `--model provider/model`), `apps/tui` (`/login`,
  `/models`, `/model <id>`), `apps/gui` (model picker), docs and migration.
- Out: OS keyring; OAuth subscription logins (pi's Claude Pro / Copilot flow); changing tier, risk, or fallback routing;
  the `[default]` table of `agents.toml` beyond what S10 decides with the user.

## Slices

| Slice | Observable acceptance |
|---|---|
| S6 | `koteli-cli login <provider> [--key …] [--base-url …]` stores the provider in `~/.koteli/credentials.json` (mode 0600 on Unix), `koteli-cli login --list` shows connected providers without keys, `logout` removes one; the daemon resolves a key flag → env var → store, held by a linked test where a stored key reaches the fixture model. |
| S7 | `model.list` and `provider.list` RPCs; `koteli-cli models` lists `provider/model` for each connected provider from its `/models` endpoint, falling back to preset defaults offline; `mock` is always connected. |
| S8 | TUI `/login` pane; `/models` is a filterable list grouped by provider with thinking levels and recent models first; `/model <provider/model>` sets one directly; seen in the pty check at 80 columns. |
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
- 2026-11-30 — the user: "connect instead login like pi": the commands are `login` and `logout` (CLI and TUI), as in pi; API keys and base URLs only, OAuth subscription logins stay out of scope.
- 2026-11-30 — S6 done (T-339): `credentials.json` store, `koteli-cli login`/`logout`, daemon and profile fill after flags, config, and env; linked test seen failing without the fill; gate passed. Next: S7, the model catalog.
- 2026-11-30 — S7 done (T-340): one `model.list` request instead of `model.list` plus `provider.list`, since each entry names its source; `koteli-cli models`; linked test seen failing with the list URL sabotaged; the linked harness drops `*_API_KEY` so a developer's keys never reach a real provider. Next: S8, the TUI `/login` and `/models`.
- 2026-11-30 — S9 done before S8 (T-341): the TUI picker needs a daemon that runs a turn on a named model. The default model applies to auto-mode turns only, so an agent profile that pins a model keeps it; any thinking level is passed to a named model; the GUI picker moves to S8 with the other client pickers. Next: S8.
- 2026-12-01 — S8 split: S8a (T-342) the TUI `/models` pane over every model and `/model provider/model`, seen live in a pty; S8b the `/login` pane and the GUI picker. Letters now filter the pane, so `k`/`j`/`h`/`l` no longer move in it.
- 2026-12-01 — S8b done (T-343): TUI `/login` and `/logout`; the login rules moved to `koteli_application::provider_login` for the CLI and TUI; seen live in a pty with no restart. The GUI picker is S8c. Next: S8c, then S10.
- 2026-12-01 — S8c done (T-344): the GUI's `/model` completes from `model.list` like `/agent` completes profiles (the clients rule's completion list), rather than a separate pane; the window itself UNVERIFIED. Next: S10.
- 2026-12-01 — S10 done (T-345): the keys are refused with the way to move them; the daemon starts on the model chosen last, since with no file keys nothing else would name a model for delegated workers. Open, for the user: a model picked while `kotelid` runs reaches delegated workers only after a restart.
