---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-19
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-043
- **Status**: approved ("Approve as an Initiative", 2026-11-19)
- **Outcome**: in the TUI, `/models` picks the focused chat's model from the daemon's profiles with `↑`/`↓` and its thinking level (`off`, `low`, `medium`, `high`, as the profile declares) with `←`/`→`; the next turns run on that model at that level, the choice is saved with the session, and the turn's permissions stay its agent role's.
- **Why now**: an explicit user instruction (override 4): after the migration slash commands of #367, the user asked for a model pane that changes variants and thinking with the arrow keys. `chat_agent.start` carries only `profile`, which fixes the model, and no adapter sends a reasoning setting ([plan evidence](../.agents/plans/2026-11-19-tui-model-picker.md#evidence-2026-11-19-origindev-d23b585)).
- **Source gaps**: [Per-chat model and thinking level](gaps.md#tui-koteli), Not Yet Documented. Owning pages: [conversational agent](../docs/agents/conversational-agent.md) (S1) and [interaction model](../docs/agents/interaction-model.md) (S3).
- **Scope**:
  - S1 (code and design): optional `model_profile` and `reasoning_effort` on `chat_agent.start`, the `reasoning` key on `agents.toml` profiles and `AgentProfileEntry`, the effort in the backend request context, daemon resolution with permissions and prompt kept from the role's profile, typed refusals, and a reported override capability.
  - S2 (code): each level mapped onto the OpenAI-compatible, Anthropic, and Gemini requests; `off` sends nothing.
  - S3 (code and live): the TUI pane, status bar and footer, the session-index fields, `/effort` and `/variants` opening the pane, and a pty run against the scripted stub model.
- **Non-goals**: GUI and `koteli-cli chat` pickers; delegated tasks' models (the router keeps choosing them); model ids outside a profile; new production dependencies.
- **Decisions to make**: S1 picks how the daemon reports the override capability; S2's live provider spend, by the user. Approved with the Initiative: the additive wire fields, the `reasoning` key, the session-index addition, and the adapter request changes; anything beyond them is ask-first ([hard rules](../AGENTS.md#hard-rules)).
- **First Vertical Slice**: S1: a `chat_agent.start` naming another profile and a level runs the turn on that profile's backend with the level in its request context, offline, with the role's permissions.
- **Dependencies**: #367 (the `/models`, `/effort`, and `/variants` commands S3 replaces).
- **Verification**: tests seen failing first in each slice; S2 request-shape tests per provider; S3 the pty run's commands and the request the stub received, verbatim; the full gate per slice.
- **Feedback checkpoint**: after S3, the user tries the pane. S3 is built (2026-11-19); feedback pending.
- **Exit criteria**: S1 to S3 done; a TUI chat switched with `/models` sends the chosen model and level, seen in the stub's received request; feedback recorded.
- **Deferred**: GUI and CLI pickers; per-task model choice; live checks against each real provider beyond any the user approves.
- **Skipped candidates**: the default order (the last Stretch item, transitive impact analysis) waits behind this explicit instruction.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | An override in `chat_agent.start` runs the turn on the named profile's backend with the level in its request context and the role's permissions; unknown profiles and undeclared levels are refused; old and new payloads decode; docs, `CHANGELOG.md`; gate passes. | T-187 | done |
| S2 | Each level reaches the OpenAI-compatible, Anthropic, and Gemini requests in their documented shape, `off` sends nothing; gate passes. | T-188 | done |
| S3 | `/models` switches the focused chat's model and level, saved with the session; a pty run shows them in the stub model's received request; gate passes. | T-189 | done |

## Last closed

I-042 (export a delegated task as an OpenTelemetry trace) closed
2026-11-19 on its exit criteria. The user approved it ("approve"). S1
(T-184, #361) designed it; the user accepted the recommendation ("confirm
recommendation"): spans built from the event journal and posted as
OTLP/HTTP JSON over the existing `reqwest`, no new dependency, an attribute
allowlist without target paths, and the user-level `[telemetry]
otlp_endpoint` key with `OTEL_EXPORTER_OTLP_ENDPOINT` as fallback. S2
(T-185, #364) built it, bounded and counted on `GET /metrics`. S3 (T-186,
#366) saw it live: a stub-model delegated task reached `otelcol` 0.165.0
as one trace of 14 spans (`chat.turn` → `task` → `attempt` → `agent` → two
`model.call` and one `tool.call`, `attempt` → `workflow` → six `check`),
with no path, file text, request, or key; its first run found one
`model.call` per think loop, fixed in #365. Feedback: none ("close, no
feedback"). Deferred: Jaeger and Grafana Tempo (UNVERIFIED); traces across
hosts; OpenTelemetry metrics and logs; the in-process daemon of
`koteli-cli chat`, which exports nothing; the last Stretch item
(transitive impact analysis), ranked next.

## Overrides in force

- I-043 ahead of the Stretch order: explicit user instruction (override 4), 2026-11-19.
