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

- **ID**: I-042
- **Status**: approved ("approve", 2026-11-19)
- **Outcome**: a delegated task can be followed as one trace in a standard OpenTelemetry viewer: the chat turn, the task, each attempt, its model calls, tool calls, checks, and commit as nested spans with their durations, tokens, and outcome, exported over OTLP when a collector is configured and costing nothing when none is.
- **Why now**: every in-scope row of the [release scope](gaps.md#release-scope) is built or deferred, and I-040 and I-041 built the first two **Stretch** items; the third is OpenTelemetry ([Distributed tracing (OpenTelemetry)](gaps.md#observability), Design). The pace allows it: `git rev-list --count origin/dev` is 1,571, against about 2,300 for the end of the implementation phase ([release milestones](../docs/operations/release.md#release-milestones)). The design does not decide a build: the [tracing architecture](../docs/operations/observability.md#tracing-architecture-future) sketches a `TraceSpan` struct and a staged rollout ("structured logging + in-memory traces → durable trace storage + basic dashboard → OTel export"), with no span tree, exporter, configuration, or dependency choice, so S1 designs it. The code has no spans to export yet: `info_span!` and `#[instrument]` appear nowhere in `crates/` or `apps/`; `kotelid` logs events through `tracing-subscriber` (`apps/kotelid/Cargo.toml`), and no OpenTelemetry crate is in the workspace. What exists to build on: the durable event journal with parent event ids ([event system](../docs/core/event-system.md#durable-journal)), per-attempt timing, usage, and checks ([task system](../docs/core/task-system.md#timing)), and `GET /metrics` ([metrics endpoint](../docs/operations/observability.md#metrics-endpoint)).
- **Source gaps**: [Distributed tracing (OpenTelemetry)](gaps.md#observability). Owning page: [observability](../docs/operations/observability.md).
- **Scope**:
  - S1 (design): a section in the observability page with the evidence and code citations (where a turn, task, attempt, model call, tool call, check, and commit start and end today; what the journal and timing already record), options (for example `tracing` spans with `tracing-opentelemetry` and an OTLP exporter; spans built from journal events after the fact; a hand-written OTLP/HTTP JSON exporter with no new crates), the span tree and attributes, configuration (an endpoint in `koteli.toml` or the standard `OTEL_EXPORTER_OTLP_ENDPOINT`, off by default), cost when off, what must never leave the machine (secrets, prompt and file text), constraints, unknowns, and a recommended S2 with observable acceptance.
  - S2 (code): build the accepted recommendation, with a test seen failing first against a local fake collector.
  - S3 (live): one delegated task through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) exported to a local collector, the received trace recorded in the page.
- **Non-goals**: a trace viewer or dashboard of koteli's own; durable trace storage; distributed traces across hosts (deferred with the distributed runtime); OpenTelemetry metrics or logs export (`GET /metrics` stays); the Reasoning log viewer.
- **Decisions to make**: S1's recommendation, by the user; any new production dependency (OpenTelemetry crates) and any new config key are ask-first ([hard rules](../AGENTS.md#hard-rules), [compatibility](../.agents/rules/compatibility.md)).
- **First Vertical Slice**: S1: the design section names the span tree, the exporter and its dependencies, the configuration, what is redacted, and the acceptance S2 must show.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: code citations, check_docs and the link check; S2: a test seen failing first, a delegated task's spans received by a fake collector (commands and output), off-by-default shown to export nothing, focused tests, the full gate; S3: the live run's commands and the collector's received trace verbatim.
- **Feedback checkpoint**: after S1 (the design and the dependency need acceptance), and after S3. S1: the user accepted the recommendation ("confirm recommendation"): option B with no new dependency, the span tree and attribute allowlist without target paths, and the user-level `[telemetry] otlp_endpoint` key with `OTEL_EXPORTER_OTLP_ENDPOINT` as fallback, 2026-11-19.
- **Exit criteria**: S1 to S3 done; a delegated task's trace, with nested spans for its attempt, model calls, and checks, is received by a local OTLP collector, seen live; feedback recorded.
- **Deferred**: the rest of the Observability rows; the last Stretch item (transitive impact analysis), ranked next.
- **Skipped candidates**:
  - Design and Not Yet Documented: every row is deferred past the official release by the user ([release scope](gaps.md#release-scope)).
  - Partial: every in-scope Partial row's remaining parts are deferred there too.
  - Stretch: routing by cost or tier (I-040) and asking a human mid-task (I-041) are built, so OpenTelemetry is next in the recorded order; transitive impact analysis follows it.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [observability](../docs/operations/observability.md) page has a design section with code citations, options, the span tree, configuration, redaction, constraints, unknowns, and a recommended S2 with observable acceptance; the user accepts it and any new dependency; `check_docs.py` and the link check pass. | T-184 | done |
| S2 | The accepted recommendation is built: a test seen failing first; a delegated task's nested spans reach a fake OTLP collector, and with no endpoint nothing is exported; docs, the Observability row, and `CHANGELOG.md` updated; gate passes. | to create | pending |
| S3 | A live delegated task through the stub-model check is exported to a local collector, the received spans recorded in the observability page. | to create | pending |

## Last closed

I-041 (ask the delegating human mid-task) closed 2026-11-19 on its exit
criteria. The user approved it ("approve I-041"). S1 (T-181, #356)
designed it; the user accepted the recommendation ("confirmed
recommendation"): an `ask_human` worker tool over the delegating turn's
confirmation channel, 2 questions per task, 300 s each off the deadline,
and an optional per-attempt `questions` field as a persisted and wire
addition. S2 (T-182, #357) built it, with every client's attempt line
showing the questions. S3 (T-183, #358) saw it live: a stub worker asked,
a typed answer sent over `chat_agent.confirm` reached it, it wrote the
answer, and the task merged with the question, answer, and a 73 ms wait in
`task status` and both daemon log lines; a control through `ask --yes`
read `approved` and still merged. Feedback: none ("close, no feedback").
Deferred: a typed reply from the GUI, the dashboard, or `koteli-cli ask`
(they reach the no-answer path); sub-tasks two levels below the delegated
task; whether real models ask well, too often, or never (UNVERIFIED, the
stub always asks); the 300 s expiry seen live (covered offline); escalation
of the mode and more re-plans.

## Overrides in force

None
