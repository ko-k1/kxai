# Resolve the `/details` and bash-preview review findings

Status: complete — 2026-11-09

## Goal

Close the review findings on the `/details` preference and the settled bash
preview: an outputless running call follows `/details`, a manually collapsed
streamed thought stays collapsed, the docs match the new-tab behavior, and the
failed-command test checks the accent it claims.

## Scope

- In: the TUI chat model and event handling, the command-preview test, the
  interaction docs, and this plan.
- Out: the four-row tail shape, the `/details` command name and help text, the
  GUI, persisted data, and the `P17` agent-instruction proposal.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/src/model/chat/mod.rs` | Let `/details` toggle a tool action even when it has no output yet, so the first output follows the preference. |
| `apps/tui/src/model/chat/events.rs` | Preserve a manual collapse of a streamed thought when it completes; otherwise follow `/details`. Add regression tests for both directions between `ToolCallMade` and `ToolOutput`. |
| `apps/tui/src/view/chat/tool_calls.rs` | Assert the failed command's accent bar, matching the test comment and plan. |
| `docs/agents/interaction-model.md` | Say `/details` covers an outputless running call, and that a new blank tab inherits the choice. |
| `.agents/plans/2026-11-09-bash-settled-tail-preview.md` | No change; its accent claim is now checked. |

## Behavior and compatibility

No wire, persisted, public API, config, or CLI change. An outputless running
call now follows `/details` when its first output arrives. A streamed thought
the user collapsed stays collapsed when it completes; an untouched streamed
thought still collapses by default and stays expanded when `/details` is on.
A new blank tab inherits the choice; a tab opened for a saved session starts
folded.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| `/details` between `ToolCallMade` and `ToolOutput` expands the call; its first output and result stay expanded | unit | `details_between_a_call_start_and_its_first_output_expands_it` |
| `/details` off in that window folds the call; its first output and result stay folded | unit | `details_off_between_a_call_start_and_its_first_output_folds_it` |
| A manually collapsed streamed thought stays collapsed on completion | unit | `completing_a_streamed_thought_keeps_a_manual_collapse` |
| An untouched streamed thought still collapses with `/details` off | unit | `completing_a_streamed_thought_collapses_it_when_details_are_off` |
| A failed finished command keeps the error accent | unit | `finished_bash_keeps_the_last_four_rows_and_expands` |

## Verification

Focused TUI tests, `python scripts/check_markdown_links.py`, and the full gate
with `python .agents/skills/verify-change/scripts/gate.py`.

## Risks and rollback

Toggling an outputless running call changes only its `expanded` flag; no output
exists yet, so the visible block stays one heading line until the first chunk.
Rollback is restoring the empty-output guard in the two helpers and the
completion assignment.

## Approvals needed

None.

## Progress log

- 2026-11-09 — Implemented the four fixes. Focused tests and the full TUI
  suite pass: 667 passed, 2 ignored.
