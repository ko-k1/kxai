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

I-043 (choose a chat's model and thinking level from the TUI) closed
2026-11-20 on its exit criteria. The user approved it ("Approve as an
Initiative"), an explicit instruction after the migration slash commands of
#367. S1 (T-187, #369) let `chat_agent.start` name a `model_profile` and a
`reasoning_effort`, checked against the answering profile's `reasoning` list
in `agents.toml`, with the role's tools and prompt kept; the capability is
`AgentProfileEntry.reasoning` being present. S2 (T-188, #370) sent the level
to OpenAI-compatible (`reasoning_effort`), Anthropic (adaptive thinking with
`output_config.effort`, not the planned token budget, which current models
refuse), and Gemini (`thinkingLevel`, or `thinkingBudget` on 2.5) requests.
S3 (T-189, #371) built the TUI `/models` pane, saved per session; a pty run
against the scripted stub showed `request model=stub-large
reasoning_effort=high`. #372 then dropped `/model` for an alias of `/models`.
Feedback: "basically marks as ok"; `Ctrl+R` history search (#373) should
show a preview, as Claude Code's does (T-190). Deferred: GUI and CLI
pickers; per-task model choice; live calls to real providers (T-191,
UNVERIFIED); the intermittent `orchestration_benchmark` failure seen in the
gate (T-192). The user named these open items next.

## Overrides in force

None
