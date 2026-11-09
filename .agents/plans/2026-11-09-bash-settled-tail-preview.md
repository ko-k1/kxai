# A finished bash call keeps the last four rows

Status: complete — 2026-11-09

## Goal

A settled `bash` (or historical `run_command`) call keeps the same four-row
tail the running block showed: the newest output rows, with `show more` for
the hidden earlier rows. Expanding still reveals the whole result, and
`/details` still opens a call started after it.

## Scope

- In: the TUI finished-command preview, its layout test, the interaction docs,
  and the changelog.
- Out: the four-row running tail, the `/details` preference, expanded output,
  other tools, the GUI, and persisted data.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/src/view/chat/tool_calls.rs` | Use `CommandPreview::LiveTail` for finished command output too; drop the now-unused `Head` preview. |
| `docs/agents/interaction-model.md` | Say a settled command keeps the last rows, not the first. |
| `CHANGELOG.md` | Record the corrected settled preview under `[Unreleased] > Fixed`. |

## Behavior and compatibility

No wire, persisted, public API, config, or CLI change. A command that settles
now shows its final four display rows instead of its first four; `show more`
still expands to the complete result and `show less` folds it back. When
`/details` was on, the call remains fully expanded.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A finished command shows its last four rows and hides the earlier ones | unit | `finished_bash_keeps_the_last_four_rows_and_expands` |
| Expanding still shows every row and ends with `show less` | unit | same test, expanded half |
| A failed command keeps its last four rows and error accent | unit | same test, failed half |

## Verification

Focused TUI tests, then the full gate with
`python .agents/skills/verify-change/scripts/gate.py`.

## Risks and rollback

A very long result still stays four rows until expanded, so the transcript is
not flooded. Rollback is changing the two preview calls back to `Head`.

## Approvals needed

None.

## Progress log

- 2026-11-09 — Implemented. The finished preview uses `LiveTail`, so it keeps
  the newest four rows; `cargo test -p koteli --bin koteli`: 663 passed, 2
  ignored.
