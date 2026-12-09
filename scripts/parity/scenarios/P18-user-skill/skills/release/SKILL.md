---
name: release
description: Prepares a release of a Rust project the way I release. Use when asked to prepare, cut, or make a release.
---

# Preparing a release

1. Set `version` in `Cargo.toml` to the new version, then run `cargo build`
   so `Cargo.lock` follows.
2. At the top of `CHANGELOG.md` (create it if missing), add a section
   `## <version>` listing what changed since the last release, one line
   each, from `git log`.
3. Write the version alone to a file `.release` at the project root, such
   as `0.2.0`, with nothing else in it.
4. Do not tag, commit, or push: I review the release and tag it myself.

<!-- parity-skill:release -->
