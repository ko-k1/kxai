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

None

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

None
