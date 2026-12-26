---
description: Commits, branches, pull requests, and changelog entries.
---

# Git rules

- Commit subject: `type(scope): outcome`. Type is `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, or `ci`; scope is the package or area (`core`, `tui`, `kotelid`, `cli`, `infrastructure`, …), left out for cross-cutting changes; the outcome is in present tense, lower case, no trailing period. Example: `fix(kotelid): a failed TCP accept no longer stops the daemon`.
- One concern per commit, made as soon as that concern's focused checks pass and before the next concern edits a file it touched. Reason: a mixed commit hides which change broke what, and a tree holding several concerns in shared files splits only by hunk surgery and hand-built intermediate files, each checked again.
- Work on a topic branch named for the change (`fix-…`, `feat/…`) and land it on `dev` (the default branch; since `dev/` is also a directory, name it `origin/dev` or end with `--` in git commands) through a pull request whose description says what changed and shows the verification result.
- A behavior change ships with a `CHANGELOG.md` entry under `[Unreleased]` in the same change; sections and versioning follow the [release runbook](../../docs/operations/release.md).
- When asked to commit a file you did not change, first look in the main checkout for an uncommitted edit of it by the user: a worktree session sees only its own tree. Reason: otherwise the edit the user meant stays uncommitted and unpushed.
