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

I-030 (the TUI and GUI show a task's complexity score) closed 2026-11-18
on its exit criteria. S1 (T-148, #301) added a `Complexity:` line under
`Plan:` in the TUI task detail, seen live in the real `koteli` on a stub
daemon as `Complexity: 0.08 fast: files 1 (+0.03), new work 1 (+0.05)`.
S2 (T-149) added the same row to the GUI task detail through
`koteli_gui::model::plan_rows`; its live sight is UNVERIFIED (GPUI cannot
open a window under Xvfb, and the user's own display was not used).
Feedback: after S1 the user said "approve P33 and P34, start S2", with no
change asked. Deferred: `koteli-cli chat` and `ask` resolving
`allow_destructive` from the same three `koteli.toml` layers as the TUI
(I-022); more complexity factors (needs a design slice); the `Specialized`
tier; I-029's deferrals (Option 5, a real-model re-check) and I-028's
(re-plan and staged-work numbers, S6, staged-work retention, I-024's
deferrals). The provider `400` I-029 listed was fixed by T-146.

## Overrides in force

None
