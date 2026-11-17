---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-17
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

I-029 (superseded read results stop eating the token budget) closed
2026-11-17 on its exit criteria: Option 2 built, with a long read chain
shown to bill less offline. S1 (T-143, #294) measured 13-read chains of
the Kilo run's outlined target through the real worker: re-sent tool
results were 62–82% of the billed tokens, and Option 2 saved 0% on
disjoint or sliding pages and 39–70% when windows were read again
([design](../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)).
The user accepted Option 2 with Option 6. S2 (T-144, #295) built
`worker::superseded` through `ToolLoopObserver::shorten_tool_results`,
and the benchmark's line counts and read ranges; a 13-read scenario
merges at 134,565 worker input tokens, where without stubs it overflowed
the 32,000-token window after 8 reads. S3 (T-145) recorded the decision
and the unknowns. Feedback: the user said "continue" after S2, with no
change asked. Deferred: Option 5 (stubbing old reads by age) until a real
run's ranges show workers paging through new lines; a real-model re-check
(the user's call); the provider `400` ("thinking must be followed by
text") the Kilo run hit; I-028's deferrals (re-plan and staged-work
numbers, S6, staged-work retention, I-024's deferrals).

## Overrides in force

None
