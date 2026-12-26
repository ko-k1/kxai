---
title: Release
tags: [release, versioning, ci, binaries, changelog]
related: [../../CHANGELOG.md, self-contained.md, ../quality/testing-strategy.md]
priority: recommended
reading_order: 8
---

# Release

Status: **Partial — `v0.2.0-rc.2` is published as a pre-release; its GitHub Release was made by hand** as of 2026-12-27.

## Goal

Describe how a version of koteli is cut today, what the automation does, and
what is not automated, so nobody has to reverse-engineer the workflows, and
the milestones that lead to the pre-release and the official release.

## Release milestones

Milestones are counted in commits on `dev`, the default branch
(`git rev-list --count origin/dev`), not in dates. The user set them on
2026-11-19, when the default branch (then named `master`) had 1,491 commits,
and postponed the pre-release (alpha) line on 2026-12-06, at 2,459 commits:
the features built so far had not made koteli work as well as the harnesses
it is measured against, so the [agentic core
reset](../../.agents/plans/2026-12-06-agentic-core-reset.md) comes first.

| Phase | Commits | What it is for |
|-------|---------|----------------|
| Reset | now to about 3,000 | Make koteli work the way opencode, Claude Code, Codex, and pi do, and better where the system adds something measurable: the reset's Initiatives, each approved by the user, then the consistency and polish Initiatives (names, options, and messages that agree across `koteli-cli`, the TUI, and the GUI; docs that state shipped behavior). |
| Comparison | about 3,000 | The user compares koteli with opencode, Claude Code, pi, and Codex. If it is not comparable, the pre-release is postponed again and the reset goes on. |
| Pre-release | after the comparison | Cut a pre-release version (such as `0.2.0-rc.1`; the number is chosen when it is cut) by the [steps below](#steps-to-cut-a-release). |
| Feedback and operational testing | after the pre-release | Fix what user feedback and real-world runs find. No new systems: a row deferred past the official release stays deferred. |
| Official release | after feedback and testing | Cut the first version that is not a pre-release. |

The user judged koteli comparable on 2026-12-25, at 3,080 commits, after I-103
brought its time and tokens to pi's.

The pre-release is ready when:

- the user has judged koteli comparable to opencode, Claude Code, pi, and
  Codex, at about 3,000 commits or later;
- every `dev/gaps.md` row in release scope is Done, and every other row is
  deferred there with the user's approval;
- the consistency and polish Initiatives are closed;
- the [full gate](../../.agents/skills/verify-change/SKILL.md) is green,
  including the Windows-only checks.

The official release is ready when:

- nothing that feedback or operational testing found is still open as
  blocking;
- each item under [Limits](#limits) is either resolved or accepted by the
  user for this release, for example binaries for Linux and Windows, where
  the GUI runs;
- the full gate is green, and `CHANGELOG.md` lists the release.

## Readiness checklist

Each pre-release condition, and how to check it today. The state lives with
its owner, never here: run the check, and record a dated result in the
Initiative's task entry.

| # | Condition | How to check |
|---|-----------|--------------|
| 1 | Every Partial row in [release scope](../../dev/gaps.md#release-scope) is Done, or its missing parts are deferred there with the user's approval | `grep -c "🟡 Partial" dev/gaps.md`; for each Partial row, find it in the release scope's two deferral tables; a row in neither blocks |
| 2 | No deferral is stale: a row an Initiative built since its deferral says what stays deferred (the 2026-11-26 rule: a row leaves the whole-row table as its Initiative builds it) | compare each whole-row deferral with its row's Reality cell |
| 3 | The consistency and polish Initiatives are closed ([milestones](#release-milestones)) | `dev/now.md` "Last closed" and `dev/tasks.md` |
| 4 | The full gate is green | `python .agents/skills/verify-change/scripts/gate.py` |
| 5 | The Windows-only checks pass: the GUI build, and `terminal_acceptance` when terminal or daemon wiring changed | on Windows, per [run-terminal-acceptance](../../.agents/skills/run-terminal-acceptance/SKILL.md); a Linux or macOS session reports them UNVERIFIED |
| 6 | Each page's `Status` line and "what exists today" match the code | `python scripts/check_docs.py` checks form only; read the pages an Initiative changed against the code they name |
| 7 | `[Unreleased]` in `CHANGELOG.md` has highlights and each kind's section once, in order | the [versioning](#versioning) rules below |
| 8 | Each item under [Limits](#limits) is resolved or accepted for this release | the list below |
| 9 | The milestone is reached | `git rev-list --count origin/dev` against [milestones](#release-milestones) |

## Versioning

- Every crate inherits one version from `[workspace.package]` in the root
  `Cargo.toml` (currently `0.2.0-rc.2`). Bump it there, never per crate.
- `CHANGELOG.md` collects changes under `## [Unreleased]`: an optional short
  highlights list, then one section per kind, each once and in this order:
  `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, `Security`. Add an
  entry in the same change that alters behaviour, at the top of its kind's
  existing section, never as a new heading (repeated headings piled up until
  I-050 regrouped them); at release time rename `[Unreleased]` to the version
  and date.
- The first tag is `v0.2.0-rc.1` (2026-12-26), the newest `v0.2.0-rc.2`; 0.1.0
  and older have none.

## Building release binaries

`.github/workflows/macos-binaries.yml` runs on a pushed `v*` tag or manually
(`workflow_dispatch`). For `aarch64-apple-darwin` and `x86_64-apple-darwin`,
on GitHub's runners, and for `x86_64-unknown-linux-gnu`, on the self-hosted
runner `rust.yml` uses, it:

1. builds `cargo build --release --locked --workspace --exclude koteli-gui`;
2. checks that `koteli-cli`, `kotelid`, and `koteli` (the TUI) exist;
3. packs them into `koteli-<target>.tar.gz`, unpacks that, and starts each
   program (`scripts/check_release_binaries.py`): `koteli-cli` and `kotelid`
   print the version, and the TUI draws on a terminal made for it;
4. uploads the tarball as a workflow artifact.

A Linux program runs only where the C library (glibc) is at least as new as
the newest symbol it uses, which the job prints: 2.39 for all three on
2026-12-25, as Ubuntu 24.04 and Debian 13 have. On an older system, build from
source.

## Steps to cut a release

1. Confirm the [full gate](../../.agents/skills/verify-change/SKILL.md) is green,
   including the Windows-only checks CI does not run (GUI build,
   `terminal_acceptance` when terminal or daemon wiring changed).
2. Bump `[workspace.package].version`, rename the changelog section, commit.
   A bump can fail a test that tracks a compatibility bridge's migration
   release, such as `removed_path_guidance_lasts_one_migration_release`:
   its message says whether to record this release as the migration release
   or to remove the bridge now. Run the gate again after the bump.
3. Tag `v<version>` on that commit and push the tag.
4. Download the three tarballs from the workflow run. They are uploaded as they
   are, so `gh run download`, which expects a zip, refuses them; with the run's
   id in `$run`:

   ```bash
   gh api "repos/ko-k1/kxai/actions/runs/$run/artifacts" -q '.artifacts[]|"\(.id) \(.name)"' |
     while read -r id name; do gh api "repos/ko-k1/kxai/actions/artifacts/$id/zip" > "$name"; done
   ```

5. With the user's word, publish them, since the workflow run's files expire:
   write the first commands to run, the changelog's highlights, and the
   checksums into `notes.md`, make a draft with `gh release create v<version>
   --draft --prerelease --verify-tag --notes-file notes.md *.tar.gz`, read it,
   then `gh release edit v<version> --draft=false`. Leave `--prerelease` out for
   a version that is not one.

## Limits

- The release workflow runs no tests; step 1 is the only gate.
- It uploads workflow artifacts, which expire; it does not create the GitHub
  Release (the workflow has `contents: read` only), which step 5 does by hand.
- No Windows binaries, no Linux binaries but x86-64 ones, and no GUI binary
  are built.
- The Linux binaries need glibc 2.39 or newer, the runner's own, so they do not
  start on Ubuntu 22.04 or Debian 12.
- The Linux build waits while the self-hosted runner is busy or offline, and a
  macOS one is cancelled when GitHub finds no machine for it within 15 minutes;
  `gh run rerun <run> --failed` asks again for the cancelled ones alone.
- The Rust toolchain is pinned to 1.100.0 in `rust-toolchain.toml`, and every
  crate inherits the matching `rust-version`, so a rebuild of an old tag uses
  the same compiler. Bump the pin, the workspace `rust-version`, and this note
  together.

## Related documents

- [Changelog](../../CHANGELOG.md)
- [Self-contained operation](self-contained.md)
- [Testing strategy](../quality/testing-strategy.md)
