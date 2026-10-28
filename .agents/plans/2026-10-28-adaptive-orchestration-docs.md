# Adopt adaptive orchestration (docs)

Status: complete — 2026-10-28

## Goal

The owner's Adaptive Orchestration proposal becomes koteli's recorded
direction for the orchestration system: an accepted ADR, one Future design
page that owns it, and a roadmap that orders its slices by their
dependencies on the Semantic World state, the agent-to-agent permission
model, and the cognition model.

## Scope

- In: `docs/adr/0013-adaptive-orchestration.md` (new),
  `docs/core/adaptive-orchestration.md` (new), `docs/vision/roadmap.md`
  (Phase 4, S5), `dev/gaps.md`, `docs/INDEX.md`, `docs/glossary.md`,
  `docs/agents/agent-model.md` (a pointer), and
  `.agents/plans/2026-10-28-recursive-spawning.md` (put on hold behind the
  permission model).
- Out: any code. The owner's source file stays where they put it.

## Changes

| File | Change and why |
|---|---|
| ADR-0013 | the owner's words verbatim; the decision; dependencies; consequences |
| `core/adaptive-orchestration.md` | the design: modes, decision sequence, plan, agent network, authority, state deltas, verification, adaptation, responsibilities mapped onto today's runtime, dependencies per slice, open questions |
| roadmap | Phase 4 led by the AO1–AO8 slices; 4.1 spawning follows the permission model; S5 points at ADR-0013 |
| gaps | an Adaptive Orchestration section, including that non-Rust proposals merge on content checks only |
| index, glossary | register the pages and terms |

## Behavior and compatibility

None (docs only).

## Verification

`python scripts/check_markdown_links.py` and `python scripts/check_agent_files.py`;
every "today" claim checked against the code.

## Approvals needed

None.

## Progress log

- 2026-10-28 — the owner: "yes, i want adopt this, this part of feature that
  orchestration sys. semantic state world, a2a permission model, cognition
  model are might dependency of this feature". Writing on
  `docs/adaptive-orchestration`.
- 2026-10-28 — written as planned. Verified: local links (799 across 131
  files), agent files, and every heading anchor in the changed pages (0
  problems; the link script skips anchors). The plan is complete.
