# Agent development flow

Status: complete — 2026-11-05

## Goal

Unassigned development work follows Design > Not Yet Documented > Partial > Done through a `select-work` skill and a single active Initiative in `dev/now.md`, instead of drifting to the easiest Partial items. Policy: [agent development flow](../../docs/quality/agent-development-flow.md).

## Scope

- In: the canonical policy page, `select-work`, `plan-change`, `AGENTS.md`, `.agents/README.md`, `dev/` trackers and index, glossary, `scripts/check_agent_files.py` and its tests. The user allowed agent-file edits for this task.
- Out: runtime code; building the proposed Initiative.

## Changes

| Commit | Change and why |
|---|---|
| A — policy and wiring | `docs/quality/agent-development-flow.md` (one override list, "actionable", Slice ≠ Execution Slice, tracker ownership); `select-work`; `AGENTS.md` rule and routing row (65/70 lines); `plan-change` Initiative exception; `.agents/README.md`; `dev/INDEX.md`; `docs/INDEX.md`; glossary; `dev/now.md` = `None`. |
| B — tracker migration | `gaps.md` four classes, rows re-checked against their documents (below); `tasks.md` split into Active/Backlog/Completed/Cancelled; `now.md` proposes I-001; tracker invariants in the validator. |
| C — adoption check | this plan. |

### Gap review

Every Design and Not-started row was checked for a design in `docs/` (by its owning page, then a repository-wide search):

- Not started → Not Yet Documented: rate limiting (no design).
- Design → Not Yet Documented (only named as a current limit or "not selected"): domain resource limits, complex priority scoring (`scheduler.md#current-limits`), distributed event bus (ADR-0001 selects no technology).
- Removed, no document designs them: Ownership Graph, 5-level conflict detection, `GitRepository`, `VirtualRepository`, container sandbox repository, both worktree sandbox rows (superseded by overlays and OCI `bash`). Listed under "Removed rows" in `gaps.md`.
- Impact Analysis Engine stays Design: `world-state.md#impact-analysis` designs it; the row now links there.
- No Stub rows existed. `✅ Current/Done/Closed` and the two `Removed` cells became `🟢 Done`.
- The remaining Design, Partial, and Done rows were not re-derived from code: the ledger is edited in the same commit as each feature (latest: `b1d945d`), so their Reality text was kept.

## Adoption check

The acceptance cases from the policy, against the trackers as committed:

| # | Case | Exercise | Result |
|---|---|---|---|
| 1 | Resume before unrelated work | `now.md` holds I-001; `select-work` step 2 and the `AGENTS.md` rule send a session there first | Wired; a real unassigned session is UNVERIFIED until the next one runs |
| 2 | Design beats unrelated Partial | Ranking ran on the live ledger: Impact Analysis (Design) chosen over Partial rows such as "Commit proposal + merge" | Pass — `now.md` I-001 |
| 2b | Non-actionable Design skipped | Ordered plan steps (S6) waits for timing data (`execution-runtime.md`, slice table) | Pass — skipped with the reason in I-001 "Why now" |
| 3 | Not Yet Documented beats Partial | With every Design row non-actionable, step 3 lands on the four Not Yet Documented rows | Pass by procedure; no such state exists today |
| 4 | Research before code | `select-work` step 6; policy P2 action | Wired |
| 5 | Partial only through a recorded override | Override list in the policy, `gaps.md` priority note, and the skill's Gotchas; e.g. the open `fix/stream-usage` defect fix is override 2/4 | Wired |
| 6 | Easy Partial does not displace the Initiative | Step 2 forbids switching; "easy"/"almost done" are named non-overrides | Wired |
| 7 | Done not routine, reopenable | P4 action and "Reopening Done" triggers | Wired |
| 8 | User request wins | Step 1; this task itself was user-specified and did not go through ranking | Pass |
| 9 | One approval per Initiative | `plan-change` step 4 exception; hard-rule approvals kept | Wired; first use UNVERIFIED (I-001 is still `proposed`) |
| 10 | First slice exposed for feedback | I-001 feedback checkpoint after S1; skill step 8 | UNVERIFIED until S1 ships |
| 11 | Done with ongoing research | Policy "Implementation state and research"; `gaps.md` Done definition | Wired |
| 12 | No closed task under Active | Validator; `tasks.md` Active is empty | Pass — test `test_rejects_a_done_task_under_active` |
| 13 | One Initiative, no stale queue | Validator | Pass — tests for a second ID and a stale queue |
| 14 | Approval, security, verification rules intact | Hard rules unchanged; README states Initiative approval never covers agent instructions | Pass by diff |
| 15 | Checks pass, tracker checks tested | See verification | Pass |

## Verification

```text
$ python3 scripts/check_agent_files.py
checked 10 skills, 5 rules, 5 learned lessons, 22 pending proposals, and 87 files
$ python3 scripts/check_markdown_links.py
checked 935 local links across 167 Markdown files
$ python3 -B -m unittest discover -s scripts/tests
Ran 80 tests ... OK
```

Mutants of `tracker_errors` (Active check, gap classes, stale queue, open slice outside Active, one Initiative): 5/5 killed by `test_check_agent_files.py`. No Rust changed, so the cargo steps of the gate were not run.

## Risks and rollback

The tracker checks fail the gate if someone edits `now.md` or `tasks.md` by hand without matching tasks; the messages name the fix. Rollback: revert commits B and A.

## Approvals needed

None beyond the user's allowance to modify agent files. I-001 needs the user's approval before S1 starts.

## Progress log

- 2026-11-05 — commits A and B landed; adoption check above; I-001 proposed and awaiting approval.
