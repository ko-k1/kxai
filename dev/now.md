---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-050
- **Status**: approved (by the user 2026-11-24, "approve")
- **Outcome**: a `0.2.0-rc.1` pre-release that meets the [release plan](../docs/operations/release.md#release-milestones)'s readiness list: every row in release scope Done (true), the consistency and polish Initiatives closed (I-048, I-049), the full gate green including the Windows-only checks, a changelog a user can read, and a tag whose workflow builds the binaries.
- **Why now**: the user chose it on 2026-11-24 ("Prepare the pre-release") when `now.md` was None after I-049; release scope is complete and the polish passes are closed, so the plan's next step is the pre-release, early by commit count (1,739 of about 2,500): a recorded override by the user.
- **Source gaps**: none (release work); owning page: [release](../docs/operations/release.md), with [`CHANGELOG.md`](../CHANGELOG.md).
- **Scope**:
  - S1 (audit, no release action): the readiness list checked item by item: the full gate on Linux; which Windows-only checks apply (the GUI build, `terminal_acceptance` since terminal and daemon wiring changed) and where they can run; the compatibility bridges a version bump trips (`removed_path_guidance_lasts_one_migration_release`, and any other version-pinned test), tried on a scratch bump that is not committed; the `[Unreleased]` changelog (349 entries under repeated `Changed`, `Added`, and `Fixed` headings); the release workflow's triggers and outputs; and the docs that name the version. Saved in `.agents/plans/` with each blocker and the user's decision.
  - S2 onward (set by S1): regroup the changelog into one section per kind with the user-facing changes first; resolve each bridge the bump trips as its test says; any blocker the audit finds.
  - Last slice: bump to `0.2.0-rc.1`, rename the changelog section, run the gate, and open the PR; tagging `v0.2.0-rc.1` and pushing the tag are the user's call, asked for explicitly then.
- **Non-goals**: Linux and Windows binaries (the release [Limits](../docs/operations/release.md#limits); the official release's list); a GitHub Release page; new features.
- **Decisions to make**: the version (`0.2.0-rc.1` proposed); where the Windows-only checks run (a Windows host of the user's, or recorded as UNVERIFIED for the rc); recording this release as the migration release or removing the bridges now; tagging and pushing (ask first, outward-facing).
- **First Vertical Slice**: S1's readiness audit.
- **Dependencies**: a Windows host for the Windows-only checks, if the user has one.
- **Verification**: the gate before and after the bump; the scratch bump's failures recorded; the release workflow's run on the tag (after the user tags).
- **Feedback checkpoint**: after S1 (the decisions), and before tagging.
- **Exit criteria**: `0.2.0-rc.1` is on `dev` with its changelog section and a green gate, and the user has tagged it or chosen not to yet.
- **Deferred**: Linux and Windows binaries; the official release.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | An audit in `.agents/plans/` checks each readiness item (gate, Windows-only checks, version-pinned tests on a scratch bump, changelog shape, release workflow, docs naming the version) with its state and blocker; the user decides each open item; `check_agent_files.py` passes. | T-227 | done |
| S2 | The [audit](../.agents/plans/2026-11-24-pre-release-readiness.md)'s decisions: `[Unreleased]` regrouped into one section per kind (every entry kept, a highlights summary on top); the migration-release test compares `major.minor`, so the 0.2 line is the migration release, seen passing at `0.1.0` and failing on a scratch `0.3.0`; docs checks and the gate pass. | to create | pending |
| S3 | `0.2.0-rc.1`: version bumped, changelog section renamed and dated, the Windows-only checks recorded as UNVERIFIED in the release notes, gate green, PR opened; tagging `v0.2.0-rc.1` asked of the user. | to create | pending |

## Last closed

I-049 (GUI on screen) closed 2026-11-24 on its exit criteria; the user
picked every defect the walk found and moved on after each slice ("next",
"approved, next"). S1 (T-222): the GUI walked on the user's display, 14
flows and 11 defects ([checklist](../.agents/plans/2026-11-24-gui-on-screen.md)).
S2 (T-223): a live conversation list (newest first), a lost connection shown
as a state in the shared wording, remotes named, no "thread" left. S3
(T-224): a readable tasks table with short times, `Ctrl+L` back to the last
conversation, rows that say `awaiting you` and when. S4 (T-225): every view
reachable from the keyboard (`Alt+Up`/`Alt+Down`, `Ctrl+G`, `Ctrl+R`,
`Alt+1`–`Alt+4`). S5 (T-226): `default_agent`, which the TUI, GUI, and
`koteli-cli ask` start with. Each fix was seen on screen; two captures that
showed one of the user's terminals were deleted, and P45 now guards
captures. UNVERIFIED: the GUI on Windows; `Ctrl+R` on screen.

## Overrides in force

None.
