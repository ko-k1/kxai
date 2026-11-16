# Contributing to koteli

Thanks for helping. This guide covers setup, the change workflow, and what a
change needs before it lands on `master`. Contributors working through an AI
coding agent should point it at [AGENTS.md](AGENTS.md), which holds the same
rules in the form agents follow.

## Setup

- **Rust 1.100.0:** pinned with rustfmt and Clippy in
  [`rust-toolchain.toml`](rust-toolchain.toml); rustup installs it on first use.
- **Python 3:** runs the repository checks in `scripts/` and the full gate.
- **Linux GUI:** `koteli-gui` needs windowing libraries; `nix develop` (or
  direnv with `.envrc`) provides them. Everything else builds with no setup:

  ```bash
  cargo build --workspace --exclude koteli-gui
  ```

The default `mock` provider runs offline, so no API key, database, or service
is needed to build, test, or run koteli. See [Self-Contained](docs/operations/self-contained.md).

## Before you change code

- Read the crate you are changing and its page in [`docs/`](docs/INDEX.md).
  Many pages describe Future work; trust each page's `Status` line and
  [`dev/gaps.md`](dev/gaps.md) over its prose.
- Keep to the crate layering in [architecture rules](.agents/rules/architecture.md);
  CI enforces it with `scripts/check_dependency_boundaries.py`.
- For a change that touches more than two files, or changes behavior, agree on
  a short plan (files, behavior changes, tests) in an issue first.
- Ask before adding a production dependency, deleting or renaming files,
  changing a persisted schema, or adding a migration guide.

## Making a change

1. Work on a topic branch named for the change: `feat/…`, `fix-…`, `docs/…`.
2. Write tests with the change: each behavior change gets a direct success and
   a direct failure assertion. Tests run offline with the `mock` provider and
   temporary directories; see [Rust rules](.agents/rules/rust.md#tests).
3. Update the `docs/` pages for behavior you changed, following the
   [document manifest](docs/document-manifest.md).
4. Add a `CHANGELOG.md` entry under `[Unreleased]` for any behavior change.
5. Commit with a subject of the form `type(scope): outcome`: type is `feat`,
   `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, or `ci`; the outcome is
   present tense, lower case, with no trailing period. One concern per commit.

## Verifying

Run the focused checks first, then the full gate:

```bash
cargo check -p <package> --all-targets
cargo test -p <package>
python .agents/skills/verify-change/scripts/gate.py
```

The gate runs `cargo fmt --check`, `cargo check`, strict Clippy
(`-D warnings`), all tests and doctests, and the repository checks (dependency
boundaries, generated dependency graph, Markdown links, docs pages and their
index, agent files, script tests). A Markdown-only change needs only
`python scripts/check_markdown_links.py` and `python scripts/check_docs.py`.
Fix lints instead of adding `#[allow]`.

The gate proves only what its checks execute, so also show each behavior change
where it happens — by running the binaries when the behavior lives there
([what a passing check proves](docs/quality/testing-strategy.md#what-a-passing-check-proves)).

CI runs the same steps on Linux without `koteli-gui`; the GUI is checked
locally.

## Pull requests

Open a pull request into `master` that says what changed, shows the gate result
and how each behavior change was observed, and names anything left unverified.
Keep it to one task.

## Never commit

- `.koteli/` (project state) or files under `docs/generated/` edited by hand;
  regenerate those with the scripts in `scripts/`.
- Secrets, credentials, or personal data, in code, comments, docs, logs, or
  agent files.
- `Mock*` types in production code; fakes live under `#[cfg(test)]` or
  `test_support`.

## Getting help

See [SUPPORT.md](SUPPORT.md). Report security problems privately, as described
in [SECURITY.md](SECURITY.md). Everyone taking part agrees to the
[Code of Conduct](CODE_OF_CONDUCT.md).
