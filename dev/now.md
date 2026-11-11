---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-11
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-014
- **Status**: approved (2026-11-11)
- **Outcome**: an agent's file-tool path that leaves the project through a symbolic link is recorded in the audit trail, as every other refused agent path already is. Today `read_file`, `write_file`, `edit_file`, or `data_analyze` given `docs/link/secret` (where `docs/link` points outside the project) is refused by the repository, but `koteli-cli audit` shows nothing: every resolver failure reaches the tool as the same `RepoError::InvalidPath`, so the tool cannot tell a link escape from an I/O condition without parsing error text ([security model](../docs/core/security-model.md#audit-trail), "not recorded"). The first slice designs how the escape reaches the tool as typed data; the second builds it.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold, rechecked 2026-11-11). Among Partial gaps it is a security gap with a clear First Vertical Slice: an agent probing outside the project through a link is exactly what the audit trail exists to show, and `bash`'s `workdir` already records the same escape (I-008 S3), so file tools are the one blind spot. Runners-up are below.
- **Source gaps**: [audit trail](gaps.md#security-model-aspirational-docscoresecurity-modelmd) ("a record for a file tool's path that escapes the project through a link"); owning page [security model](../docs/core/security-model.md#audit-trail), with the [repository model](../docs/core/repository-model.md).
- **Scope**: S1, design only, in the security model page: evidence (how a file tool's path flows from `crates/agents/src/repository_tools.rs` through the repository wrappers to `ProjectPathResolver::resolve_without_links`, where the link reason is lost, and how `bash` keeps it), options (a typed `RepoError` variant for a path the policy refuses; a repository port method that checks an agent path before use; the tool resolving through a core-level policy port), constraints (agents may not depend on infrastructure; `RepoError` is public; no error-text parsing), unknowns, and a recommended build slice with observable acceptance; the gaps row. S2 builds it.
- **Non-goals**: patterns and globs (no single path to record); the repository's own internal resolutions; tamper evidence, retention, or a per-task denial cap; any code in S1.
- **Decisions to make**: after S1, which option to build; a new `RepoError` variant or `Repository` method is a public API change (ask-first).
- **First Vertical Slice**: S1, the design with a recommended option and the build slice's acceptance.
- **Dependencies**: none.
- **Verification**: `python scripts/check_markdown_links.py`; the design cites code lines for each claim about today's behavior.
- **Feedback checkpoint**: after S1, you choose the option to build.
- **Feedback**: 2026-11-11, after S1: the user accepted option A, `RepoError::PathRefused`, and fixing the working-tree link escape in S2.
- **Exit criteria**: a daemon chat turn whose `read_file` and `write_file` name a path through a link to outside the project is refused, and `koteli-cli audit` lists a `project_path` denial for each with the path as given and the link reason, shown live; a missing or oversized file is not recorded (S1 found that the project store refuses every link, inside the project too, so an inside link is refused and recorded as well); design page and gaps row updated; feedback recorded.
- **Skipped candidates**: I-008's Design and Not Yet Documented candidates, as recorded there. Partial: recovering an interrupted rollback (integrity, but you declined adding it to I-013 on 2026-11-11; it stays in the AO4 row); keeping a parent's staged work across its retry (waits on evidence: the I-012 design leaves how often it happens to the benchmark, and its decision 3 chose re-running); chat stale reads in the TUI and GUI task details (already shown: both render `TaskAttempt::line`, which lists them since `12633d7`; the gaps row is corrected here); outside edits (a file watcher needs a new production dependency); merge conflict resolution and routing by cost (no design); runtime mode escalation (AO6c, prose only); a failed-append counter and journal task lookups without a scan (low user value); the rate-limiting leftovers (deferred by I-010).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The security model page holds a design for recording a file tool's link escape: today's path flow with code citations, at least three options with trade-offs, unknowns, and a recommended build slice with observable acceptance. | T-104 | done |
| S2 | Unit tests map each `ProjectPathError` variant and each file tool's record, seen failing first; the working-tree store refuses a link component. Live: a scratch daemon chat turn's `read_file` of `docs/link/secret` and `write_file` of `docs/link/new.txt` (link to outside) are refused and `koteli-cli audit` lists a `project_path` denial for each with the link reason; a missing file is not recorded. | to create | pending |

## Last closed

I-013 (recover an interrupted commit) closed 2026-11-11 on its exit
criteria. S1 (T-102) designed it; the user chose option A with the three
recommended decisions. S2 (T-103): a commit writes a versioned manifest
before it changes any file and a `done` marker once recorded; the next
`kotelid` start undoes an unfinished commit from it, or keeps one already
in `commits.jsonl`, refusing unchanged when a file was edited after the
crash. Verified by fault injection at each of nine commit steps and live:
`kotelid` killed by SIGKILL under gdb mid-install of a two-file delegated
commit restarted, logged the undo, showed the original tree, and then
committed normally. Not verified: Windows (no directory sync) and a real
power loss. Feedback 2026-11-11: the user approved. Deferred: recovering
an interrupted rollback, in the AO4 row.

## Overrides in force

None
