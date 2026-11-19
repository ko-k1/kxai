# Plan: per-chat model and thinking level (`/models` picker)

Status: complete (closed 2026-11-20; I-043 in [`dev/now.md`](../../dev/now.md#last-closed)).

## Goal

In the TUI, `/models` opens a pane where `↑`/`↓` pick the model and `←`/`→`
cycle its thinking level (the "variant"). The choice applies to the focused
chat's next turns and is saved with the session.

## Evidence (2026-11-19, `origin/dev` d23b585)

- A TUI agent role (Build/Plan/Ask/Refactor) sends one fixed daemon profile:
  `load_agent_launcher` (`apps/tui/src/app/config.rs`) builds a
  `DaemonTurnLauncher` with `agent_type.profile_name()`, and
  `agent_start_params` (`apps/tui/src/daemon/chat.rs`) sends it as
  `profile`.
- That profile fixes provider, model, key, base URL, prompt, and tool
  permissions together (`AgentProfile`, `crates/core/src/agent.rs`; parsed
  from `~/.koteli/agents.toml` by `crates/infrastructure/src/agent_profiles.rs`).
- `ChatAgentStartParams` (`crates/protocol/src/agent_loop.rs`) has `profile`
  but no model or reasoning field, and no `deny_unknown_fields`: an older
  daemon silently ignores a field it does not know.
- `LlmRequestContext` and `Conversation` (`crates/core/src/model/mod.rs`)
  carry `max_output_tokens`/`max_tokens` but nothing about reasoning; no
  adapter sends a thinking or effort setting (Gemini's test
  `request_uses_camel_case_without_guessed_thinking` asserts it is absent).
- `AgentProfileEntry` (`crates/protocol/src/profile.rs`) already reaches
  every client through `get_agent_profiles`, without secrets.
- Since #367, `/models` shows the model only, and `/effort` and `/variants`
  answer with a migration hint.

## Design (agreed)

- **Model = a daemon profile's backend.** The picker lists the daemon's
  profiles (name, provider/model, context window). The choice travels as an
  optional `model_profile` on `chat_agent.start`. The daemon takes the
  backend (provider, model, key, URL, context window) from it and keeps tool
  permissions and prompt from the role's `profile`. So choosing a model never
  widens what a turn may do, and no key or URL crosses the wire.
- **Thinking level = `reasoning_effort`**, scale `off | low | medium | high`.
  A profile declares the levels its model supports as
  `reasoning = ["low", "medium", "high"]` in `agents.toml`. The daemon reports
  them on `AgentProfileEntry.reasoning` and refuses an undeclared level or an
  unknown `model_profile` with a typed error. `off`, or no field, sends
  nothing, as today.
- **Old daemon:** the TUI offers the picker only when the daemon reports that
  it supports overrides. How it reports that is decided in S1 (a capability
  on the connect handshake, or the presence of `reasoning` on profiles).

## Slices

| Slice | Files (expected) | Behavior | Tests |
|---|---|---|---|
| S1 wire and daemon | `crates/protocol/src/{agent_loop,profile}.rs`, `crates/core/src/{agent,model/mod}.rs`, `crates/infrastructure/src/agent_profiles.rs`, `crates/application/src/daemon/chat*.rs`, `crates/application/src/agent/profile_resolver.rs`, mock backend, `docs/agents/conversational-agent.md`, `docs/architecture/configuration.md`, `CHANGELOG.md` | `model_profile` picks the turn's backend, `reasoning_effort` reaches the backend request context, `reasoning` is parsed and reported, undeclared levels and unknown profiles are refused, the capability is reported | resolution; refusals; permissions and prompt unchanged under an override; old payload without fields, and new payload to the old shape (round-trip); mock records the effort |
| S2 adapters | `crates/infrastructure/src/model/{openai_compat,anthropic,gemini}.rs` | each level maps to the provider's request: OpenAI-compatible `reasoning_effort`; Anthropic `thinking` with a token budget per level, `max_tokens` raised above the budget, temperature left unset; Gemini `generationConfig.thinkingConfig`; `off` sends nothing | request-shape tests per provider and level; a live `#[ignore]` test only with the user's approval of its spend |
| S3 TUI | `apps/tui/src/model/chat/*`, `apps/tui/src/update/chat/*`, `apps/tui/src/view/chat/*`, `apps/tui/src/session/*`, `apps/tui/src/daemon/chat.rs`, `docs/agents/interaction-model.md`, `CHANGELOG.md` | `/models` pane: `↑`/`↓` model, `←`/`→` level, Enter applies to the focused chat, Esc cancels; the status bar and turn footer show `model · effort`; the choice is saved in the session index as optional fields (older files load with role defaults); `/effort` and `/variants` open the pane on the level; hidden on a daemon without the capability | reducer and view tests; session round-trip and old-file load; a pty run against a scratch daemon with the scripted stub model showing the chosen model and effort in the request it received |

## Non-goals

GUI and `koteli-cli chat` pickers; delegated tasks' models (the router keeps
choosing them); free-form model ids not in a profile; new production
dependencies.

## Approvals

Approved with the Initiative (2026-11-19): additive optional wire fields on
`chat_agent.start` and `AgentProfileEntry`, the `agents.toml` key
`reasoning`, the session-index addition, and the adapter request changes.
Still to ask: anything beyond these (a renamed or removed field, a migration
guide, a new dependency), and S2's live spend.

## Risks and unknowns

- Provider request shapes for each level are UNVERIFIED until S2 checks
  them against each provider's documentation, and live only with approval.
- A gateway that rejects a reasoning field for a model returns a 4xx. The
  declared-levels rule keeps this to profiles the user declared, and the
  [reproduce-provider-error](../skills/reproduce-provider-error/SKILL.md)
  skill applies.
- Prices: a chosen model's spend is recorded under its own model name, as
  for any profile; budgets of delegated tasks are unaffected.

## Progress log

- 2026-11-19: plan approved as I-043; no slice started.
- 2026-11-19: S1 (T-187) built. Capability decision: `AgentProfileEntry.reasoning` is an `Option`, always `Some` from a daemon that honors overrides (no handshake change). The effort travels `ChatAgentStartParams` → `ChatConfig` → `LlmRequestContext` → provider `Conversation.reasoning_effort` (set in `prepare_conversation`), which S2's adapters read. Client literals (CLI, GUI, TUI) got `None` for the new fields; GUI build UNVERIFIED locally.
- 2026-11-19: S2 (T-188) built. Anthropic maps to adaptive thinking + `output_config.effort` (not a token budget: current models refuse `budget_tokens`) and drops `temperature` with a level; OpenAI-compatible sends `reasoning_effort`; Gemini sends `thinkingLevel`, or `thinkingBudget` 1,024/8,192/24,576 for `gemini-2.*`. A live check per provider awaits the user's approval of its spend.
- 2026-11-19: S3 (T-189) built: `ModelChoice` on the chat (survives agent switches), `/models` pane (`/effort`, `/variants` alias it), saved as optional `model_profile`/`reasoning_effort` in the session index (no format bump, as `auto_compact_override`), restored against the daemon's profiles. Live pty check against the stub passed. Initiative waits on the user's feedback.
- 2026-11-20: closed. Feedback: "basically marks as ok"; `Ctrl+R` should preview matches like Claude Code (T-190). Next: T-190 to T-192.
