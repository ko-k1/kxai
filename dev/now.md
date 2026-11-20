---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-20
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-044
- **Status**: approved ("yes right", 2026-11-20)
- **Outcome**: when a commit changes a file, a running task whose worker read a file that depends on it through other files, not only directly, is told so before its next model turn, with the chain of edges that connects them, and only as far as the change can reach.
- **Why now**: every in-scope row of the [release scope](gaps.md#release-scope) is built or deferred, and I-040, I-041, and I-042 built the first three **Stretch** items; the fourth and last is transitive impact analysis ([Impact Analysis Engine](gaps.md#semantic-analysis), Partial; deferred except "stretch: transitive impact"). `git rev-list --count origin/dev` is 1,625, against about 2,500 for the pre-release ([release milestones](../docs/operations/release.md#release-milestones)). Today the runtime asks `CodeGraphService::file_dependents` (`crates/application/src/code_graph/dependents.rs`, through `BehaviorFactory::file_dependents`) for the files that name a changed `.rs` file: one hop of the module graph, and the [consistency model's limits](../docs/core/consistency-model.md#current-limits) list "files that depend through another file" as giving no notice. No design decides how far to follow the chain, what bounds it, or how a notice names a chain: the [world state](../docs/semantic/world-state.md#impact-analysis) page has only the branch diagram. So S1 designs it.
- **Source gaps**: [Impact Analysis Engine](gaps.md#semantic-analysis). Owning pages: [consistency model](../docs/core/consistency-model.md) (the notice), [world state](../docs/semantic/world-state.md#impact-analysis) (impact analysis).
- **Scope**:
  - S1 (design): a section in the consistency model page with evidence and code citations: where `file_dependents` is asked and its notice built; how the module graph's `dependents_of` walks; how many files a real change reaches at 1, 2, and n hops in this repository (measured with the code graph, not guessed); and what one-hop notices missed in recorded runs, if anything shows it. Then options (a bounded transitive walk over the same edges; only `pub use` re-export chains; depth or fan-out caps; ranking by distance), how a notice names a chain (`a.rs → b.rs → c.rs`), its cost while the runtime handles a commit, constraints, unknowns, and a recommended S2 with observable acceptance.
  - S2 (code): build the accepted recommendation, with a test seen failing first: a running task that read a file two hops from a changed one gets the notice with the chain, and one beyond the bound does not.
  - S3 (live): one commit through the [live delegation check](../.agents/skills/live-check-delegation/SKILL.md) that reaches a running task's read file through a chain, with the notice and `task status` line recorded in the page.
- **Non-goals**: symbol-level impact (a changed function's callers); type-, trait-, or macro-driven dependencies; non-Rust files; the `invalid` (suspend) and `affected plan` (re-plan) branches; failing `reads_unchanged` for a dependent read (notices stay advice); refreshing the index before answering.
- **Decisions to make**: S1's recommendation, accepted ("accept", 2026-11-20: option C with its cap, and `via` on `ReadDependency` as a persisted and wire addition); a change to the `TaskStale` event or the persisted attempt record (a chain where one edge is now) is a wire and persisted change, ask-first ([compatibility](../.agents/rules/compatibility.md)).
- **First Vertical Slice**: S1: the design section names the walk, its bound, the notice's wording, the event and record changes if any, and the acceptance S2 must show.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: code citations and the measured fan-out (commands and output), check_docs and the link check; S2: tests seen failing first, focused tests, the full gate; S3: the live run's commands and output verbatim.
- **Feedback checkpoint**: after S1 (the design and any wire change need acceptance), and after S3.
- **Exit criteria**: S1 to S3 done; a running task is told about a change two hops from a file it read, with the chain, seen live; feedback recorded.
- **Deferred**: symbol-level impact and the other branches, as recorded in the [release scope](gaps.md#release-scope).
- **Skipped candidates**:
  - Design and Not Yet Documented: every row is deferred past the official release by the user ([release scope](gaps.md#release-scope)).
  - Partial: every in-scope Partial row's remaining parts are deferred there too.
  - Stretch: routing by cost or tier (I-040), asking a human mid-task (I-041), and OpenTelemetry (I-042) are built, so transitive impact analysis is next and last in the recorded order. Not taken: a typed reply to `ask_human` from the GUI, the dashboard, or `koteli-cli ask`, which I-041 left out of its scope.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The [consistency model](../docs/core/consistency-model.md) page has a design section with code citations, the measured fan-out by hop count, options, the notice's wording, constraints, unknowns, and a recommended S2 with observable acceptance; the user accepts it and any wire change; `check_docs.py` and the link check pass. | T-193 | done |
| S2 | The accepted recommendation is built: a running task that read a file two hops from a changed one gets the notice with the chain, one beyond the bound does not, each test seen failing first; docs, the Impact Analysis row, and `CHANGELOG.md` updated; gate passes. | T-194 | in_progress |
| S3 | A live delegated task is told about a commit that reaches its read file through a chain, the notice and `task status` line recorded in the consistency model page. | to create | pending |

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
