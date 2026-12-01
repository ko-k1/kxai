# I-082 S11: Semantic World linked scenarios

Status: complete — 2026-12-01

## Goal

The linked layer gains a file per Adaptive Orchestration part, starting with
`apps/cli/tests/end_to_end/semantic_world.rs`: every way a file changes (a
task's merge, a chat turn's own write, an outside edit) is recorded by the
real daemon and read back through `world status`, `world entity`, and
`world why`, and a rejected change records nothing.

## Scope

- In: the linked test layer, the fixture model, the testing-strategy page, the I-082 tracker.
- Out: production code; rewriting existing scenarios (the merge scenario's `world entity` check stays); other parts (policy, verification), which can follow in the same layout; assertions on model output.

## Changes

| File | Change and why |
|---|---|
| `apps/cli/tests/end_to_end/main.rs` | `mod semantic_world;`: a child module reuses the private helpers without moving them |
| `apps/cli/tests/end_to_end/semantic_world.rs` | new: the four scenarios |
| `apps/cli/tests/end_to_end/fixture_model.rs` | a chat prompt `WRITE: <path>` calls the chat's `write_file` with `CHAT_WRITE`; no chat-turn edit was scriptable |
| `docs/quality/testing-strategy.md` | the per-part layout and the Semantic World scenario table |
| `dev/now.md`, `dev/tasks.md` | S11 in I-082's scope and queue, T-346 |

## Behavior and compatibility

None: tests only.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| a merged task is its file's recorded cause | runtime | `a_merged_task_is_the_recorded_cause_of_its_file` / fails with a task's commit left out of the world |
| a chat turn's write is the chat's | runtime | `a_chat_turns_own_write_is_recorded_as_the_chats` / fails with the session dropped |
| an outside edit is observed before the next task | runtime | `an_edit_outside_koteli_is_observed_before_the_next_task_reads_it` / fails with the observation skipped |
| a rejected change leaves the world unchanged | runtime | `a_rejected_change_leaves_the_world_unchanged` / fails with the `Tests` check skipped |

## Verification

`cargo test -p koteli-cli --test end_to_end`, the docs checks, the gate.

## Risks and rollback

Tests only; revert the commit.

## Approvals needed

S11 added to I-082's scope: approved by the user 2026-12-01.

## Progress log

- 2026-12-01 — Plan approved. Four scenarios written; two first drafts asserted too much (the unedited `helper` entity rightly stays the first task's; a rejection's failed check is rightly kept as evidence at v0) and were narrowed to the claim. Each scenario seen failing under its break, then passing. Complete.
