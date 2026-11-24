# Pre-release readiness (I-050 S1)

Status: complete — audit written and decided 2026-11-24 (T-227); S2 and S3 carry it out.

The [release plan](../../docs/operations/release.md#release-milestones)'s readiness list and [steps](../../docs/operations/release.md#steps-to-cut-a-release), checked against the repository on 2026-11-24 (dev at 1,739 commits, version `0.1.0`).

| # | Item | State | Blocker or decision |
|---|---|---|---|
| R1 | Every row in release scope is Done; every other row deferred with the user's approval | Met: `dev/gaps.md` has no non-deferred row below Done (I-047 made the last added row Done) | — |
| R2 | The consistency and polish Initiatives are closed | Met: I-048 and I-049 closed | — |
| R3 | The full gate on Linux | Green on every slice today, last on #422 (12 steps) | Run again after S2 and after the bump |
| R4 | The Windows-only checks (the GUI build on Windows; `terminal_acceptance`, since terminal and daemon wiring changed in I-045 to I-049) | Not run: no Windows host here, and CI runs Linux only | **Decision W**: run them on a Windows host of the user's before tagging, or tag the rc with them recorded as UNVERIFIED |
| R5 | Version-pinned tests on a bump | A scratch bump to `0.2.0-rc.1` (reverted, not committed) fails exactly one: `removed_path_guidance_lasts_one_migration_release` asks to set `MIGRATION_RELEASE` to `"0.2.0-rc.1"`. No other test reads the version. | **Decision B**: the removal of human task creation (and the nine deprecated Rust paths that share its release) ships in the 0.2 line; record `0.2.0-rc.1` as its migration release, or make the test compare the `major.minor` line so the guidance lasts through `0.2.0` final and goes at `0.3.0` |
| R6 | Other one-release bridges | Kept "for one migration release" by their docs: the project `.koteli/daemon.json` read, `chat_agent.start` with `history`, the removed `submit_task` guidance, nine `#[deprecated]` Rust paths | Covered by Decision B's rule; nothing to remove before the rc |
| R7 | `CHANGELOG.md` `[Unreleased]` | 349 entries under `Changed` ×3, `Added` ×2, `Removed`, `Fixed` ×2, `Security`, `Deprecated`: the sections repeat because entries were added at the top of `[Unreleased]` over many Initiatives | **S2**: regroup into one section per kind (Added, Changed, Deprecated, Removed, Fixed, Security), keeping every entry's text, with a short summary of the release's highlights at the top |
| R8 | The release workflow | `macos-binaries.yml` runs on a `v*` tag push (and by hand): two macOS tarballs (aarch64, x86_64), no tests, no GitHub Release, no Linux, Windows, or GUI binaries (the runbook's Limits) | Accepted for an rc by the runbook; Linux and Windows binaries stay deferred to the official release |
| R9 | Docs that name the version | Only links to the 0.1.0 migration guide; no page claims the current version | — |
| R10 | Tagging | `v0.2.0-rc.1` on the bump commit, pushed by the user or at their explicit request | **Decision T** at S3 |

## User's decisions

Recorded 2026-11-24 at the S1 checkpoint:

- **W**: tag the rc with the Windows-only checks recorded as UNVERIFIED; run them before the official release.
- **B**: the migration release is the 0.2 line: the test compares `major.minor`, so the guidance and the deprecated paths last through `0.2.0-rc.1` and `0.2.0`, and go at `0.3.0` (S2).
- **Changelog**: regroup `[Unreleased]` into one section per kind, every entry kept word for word, with a short highlights summary at the top (S2).
- **T**: asked at S3.
