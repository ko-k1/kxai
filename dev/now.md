---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-10
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-006
- **Status**: approved (2026-11-10)
- **Outcome**: a design, accepted by the user, for stable snapshot reads in task workers: what a worker's reads are pinned to (the base at attempt start, per file at first read, or a project-wide version), how that fits the impact notices that today tell a running worker to re-read, what a resumed worker reads, and what it costs in memory and disk. Then a first slice in which a task worker keeps reading one version of the project through a model turn while another task commits underneath it, and sees the commit, with a notice, only at its next turn.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the next class is Partial. Among Partial rows, file-level snapshot isolation enables the most: [consistency model](../docs/core/consistency-model.md#current-limits) names stable snapshot reads as the missing base for automatic rebase, consistency levels, and later semantic locking, and its absence is an integrity gap. Uncached reads fall through to the live base, so a worker can reason over a mix of versions, and the `reads_unchanged` check finds that only at commit, after the model run is spent. The runner-up, the audit trail's tool-level decision points, has direct security value but unblocks nothing else.
- **Source gaps**: [File-level snapshot isolation](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd); owning page [consistency model](../docs/core/consistency-model.md#future-design), which lists stable snapshot reads as Future with no design.
- **Scope**: S1 researches and writes the design in `docs/core/consistency-model.md` (evidence: the overlay's read path, how often `reads_unchanged` retries happen in benchmark runs, the impact-notice flow; options; constraints; unknowns) with no production code. S2 builds the first pinned-read behavior from that design, if you accept it.
- **Non-goals**: automatic rebase, semantic or symbol locks, configurable consistency levels, chat-turn overlays (they already check against their last read), and distributed transactions.
- **Key decisions the design will put to you**: the pin point (attempt start, first read, or a project version); whether an impact notice moves a worker's pin forward or only warns it; where pinned bytes live (memory, a copy-on-write store under `~/.koteli/runtime/<project-hash>/`, or a git object store), and whether that is a persisted schema; and whether `reads_unchanged` stays as a backstop.
- **First Vertical Slice**: S1.
- **Dependencies**: S1 none. S2 may need a persisted snapshot format (ask-first); no new dependency is expected.
- **Verification**: S1, the design page with links that pass the checks and your acceptance. S2, a scratch daemon running two tasks where one commits to files the other reads mid-turn: the rest of that turn reads the pinned versions (a created file absent, a deleted one present), and the next turn gets the notice and the new versions. Under the design's rule S, `reads_unchanged` still guards the commit.
- **Feedback checkpoint**: after S1, you accept, change, or drop the design before any code. Status: 2026-11-10 design drafted ([stable snapshot reads design](../docs/core/consistency-model.md#stable-snapshot-reads-design)); it found that pinning alone does not save a retry, so S2's acceptance now asks for consistent reads, not a commit without `reads_unchanged`; 2026-11-10 the user accepted the recommended shape (option B, rule S, advance at the next turn, memory only). Chat turns commit through their own per-turn repository, out of the shared commit hook's reach; the user chose to keep S2 to task commits and leave chat turns to a later slice. 2026-11-10 S2 built and verified live (task commits); awaiting the user's feedback on S2 before closing.
- **Exit criteria**: the design accepted, S2 verified where it happens, and feedback recorded.
- **Skipped candidates**: spawn conditions (needs your call on using complexity, per the adaptive-orchestration policy); ordered plan steps (waits on evidence of long coupled chains); semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing); deadlock detection (no locks); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, interaction routing, MVCC rebase, and consistency levels (proposed designs with no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); microVM sandbox, signed grants, MCP nodes, A2A, distributed log store, log-driven context, input messages and mailboxes, and ADR-0014's later phases (distributed or unplanned); domain resource limits (no domain model) and complex priority scoring (no consumer: every delegated task is still submitted at priority 100). Partial runners-up: the audit trail's tool-level points, the HTTP connection bound, and merge conflict resolution, each narrower.

## Last closed

I-005 (daemon throttling) closed 2026-11-10 on its exit criteria. S1
(T-087, the design) accepted with all four decisions; S2 (T-088, at most 64
TCP connections waiting to authenticate, the oldest evicted) verified live
against a flood under a 256-descriptor limit; feedback 2026-11-10: the user
accepted S2. Its deferred items (the same bound on HTTP connections, a
config key, a per-connection request rate, and a cap on authenticated
connections) stay in the
[Daemon](gaps.md#daemon-kotelid) rate-limiting row.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `docs/core/consistency-model.md` holds a stable-snapshot-read design with evidence, options, constraints, and unknowns, and you accept it. | T-089 | done |
| S2 | A scratch daemon running two tasks, one committing to a file the other already read, shows the second task reading its pinned versions for the rest of that turn and the new ones, with a notice, at its next turn. | T-090 | done |

## Deferred

- Chat-turn commits pinned and noticed (S3, after S2): route chat turns through the shared pinning repository.
- Automatic rebase on a pinned snapshot, and rule SI.

## Overrides in force

None
