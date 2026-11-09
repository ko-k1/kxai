# Keep `/details` for calls started later

Status: complete — 2026-11-09

## Goal

`/details` in the TUI becomes a per-tab verbose preference: it still toggles the
entries already shown, and a thought or tool call created afterwards starts
expanded and stays expanded when it settles.

## Scope

- In: the TUI chat model and event handling, its interaction docs, and the
  changelog.
- Out: the collapsed/expanded row shapes themselves, the four-row running live
  tail, the four-row settled head preview, GUI behavior, and persisted session
  data.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/src/model/chat/mod.rs` | Hold `details_expanded` on `ChatModel`; make `toggle_all_details` set it from the entries (expand when anything is collapsed, collapse when everything is expanded, otherwise flip the stored preference); inherit it into a new blank chat. |
| `apps/tui/src/model/chat/events.rs` | Initialize a new running tool action and a completed thought from `details_expanded`. |
| `apps/tui/src/model/chat/entry.rs` | No change expected; the field is set after `ToolActionState::running`. |
| `docs/agents/interaction-model.md` | Say `/details` also sets the default for later entries. |
| `CHANGELOG.md` | Record the fix under `[Unreleased] > Fixed`. |
| `apps/tui/tests/bash_preview_investigation.rs` | Scratch PTY proof only; run it, then remove it. |

## Behavior and compatibility

No wire, persisted, public API, config, or CLI change. The default stays
collapsed; `/details` keeps its current expand-or-collapse target but now
carries forward to new thoughts and tool calls in the same tab.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| `/details` with no entries flips the preference; a later running bash call starts expanded and stays expanded after success | unit | `cargo test -p koteli details_before_a_tool_call_expands_it` |
| `/details` before a completed thought keeps it expanded | unit | `cargo test -p koteli details_before_a_thought_keeps_it_expanded` |
| Existing `/details` collapse/expand behavior is unchanged | unit | `cargo test -p koteli detail_toggles_cover_thoughts_and_tools` |
| Real TUI: `/details`, then a bash call, then completion shows the whole result | runtime PTY | scratch `bash_preview_investigation` before removal |

## Verification

Focused `cargo test -p koteli` for the chat model/view tests, the PTY harness for
the real transition, `python scripts/check_markdown_links.py`, and the full gate
with `python .agents/skills/verify-change/scripts/gate.py`.

## Risks and rollback

A manual per-entry toggle can disagree with the stored preference; `/details`
resolves by the entries' current state and then stores its target. Rollback is
reverting the small model/event diff; no data migration.

## Approvals needed

None.

## Progress log

- 2026-11-09 — Plan agreed. Reproduced the defect in the PTY harness: `/details`
  before the call left the settled block at four head rows.
- 2026-11-09 — Implemented and verified. The PTY harness then rendered all
  `L1..L8` with `show less`; the scratch harness was removed after the run.
  `cargo test -p koteli --bin koteli`: 663 passed, 2 ignored.
