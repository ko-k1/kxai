# Commands

PowerShell on Windows; bash differs only where noted.

## Fast checks

```powershell
cargo check -p <package> --all-targets
cargo test -p <package>          # e.g. cargo test -p koteli-core, cargo test -p koteli
cargo clippy -p <package> --all-targets -- -D warnings
cargo build -p kotelid
```

Package names per directory: [workspace](workspace.md).

## Full gate

[`gate.py`](../skills/verify-change/scripts/gate.py) runs exactly these steps: the `cargo` ones, the quick checks, and the script tests are three lanes that run at once, and each lane goes in order and stops at its first failure. It prints each step's exit and time, and runs nothing on a [low disk](#host-notes).

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo check -p koteli --features phase0-bench --benches   # the TUI benchmarks build only with this feature
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo test --workspace --doc        # --all-targets skips doctests
python scripts/check_dependency_boundaries.py
python scripts/generate_dependency_graph.py --check
python scripts/check_markdown_links.py
python scripts/check_docs.py        # docs/ pages, the generated index, dev/gaps.md against Status labels, the code's lists against their pages
python scripts/check_agent_files.py
python -B -m unittest discover -s scripts/tests
```

- `--workspace` = all packages; `--all-targets` = lib + bins + tests + benches + examples. `fmt --check` is read-only; fix with `cargo fmt --all`.
- CI ([`rust.yml`](../../.github/workflows/rust.yml)) runs the same steps on Linux with `--locked` and `--exclude koteli-gui`.
- Low memory: `$env:CARGO_BUILD_JOBS=1; $env:RUSTFLAGS='-C debuginfo=0'; cargo test --workspace` (bash: `CARGO_BUILD_JOBS=1 RUSTFLAGS='-C debuginfo=0' cargo test --workspace`).
- Run the full gate and the `koteli-application` tests (they hold the orchestration benchmark) in the background under `timeout` (for example `timeout 3000`), never as a foreground command. Reason: a hung test held foreground commands for about an hour and ended the session twice; a timeout turns a hang into a failure that can be debugged.
- `terminal_acceptance` is not part of the gate: [run-terminal-acceptance](../skills/run-terminal-acceptance/SKILL.md).

## Host notes

- Any host: make multi-line source edits with an exact-match edit tool, not `perl -0pi`. Reason: with `|` as the delimiter an escaped `\|` becomes regex alternation and rewrites matches across the whole file (was L3).
- Any host: check free space (`df -h .`) before any cargo build, a focused `cargo test` included; the gate checks for itself. Under about 20 GB, build and run the gate with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`, with which the whole gate needs about 5 GB. Under about 3 GB, build nothing there: when `/tmp` is a tmpfs with room, build a focused test with `CARGO_TARGET_DIR` under `/tmp` (one crate with its dependencies took about 0.7 GB) and remove that directory after. Reason: a full disk fails a build midway, which reads as a compile error, and starves every other session on it.
- Any host: what fills the disk is old build output. `du -sh target .claude/worktrees/*/target` names it: `target/debug` grows with every session that builds there (it reached 120 GB, `incremental` 37 GB of it), and each worktree with a `target` of its own keeps 5 to 50 GB after its pull request merged. It is all rebuilt on the next build, so empty it once nothing runs or builds from it and, outside your own worktree, after the user agrees.
- Windows: a running `kotelid` or `koteli` locks its `.exe`, so stop it before any build step ([runtime traps](runtime.md#traps)).
- NixOS only — `which -a cargo` lists a Nix profile path: run cargo from `$HOME/.cargo/bin` with `RUSTFLAGS='-C link-arg=-fuse-ld=bfd'`, because the Nix profile's cargo and Clippy versions differ and rustup's lld wrapper is missing. On any other host use the `cargo` on `PATH`: `$HOME/.cargo/bin` may not exist there, and a missing `cargo` piped through `tail` still exits 0, which reads as a pass.
- Linux hosts whose `/tmp` is a RAM tmpfs: put extra `cargo --target-dir` builds under the repository's ignored `target/` (for example `target/perf-<name>`), never in `/tmp` or the session scratchpad, because one release target filled a 7.6 GB `/tmp`; the one exception is the low-disk focused test in the free-space note above.

## Run the daemon and clients

```powershell
cargo run -p kotelid -- --http-port 8080    # override; defaults are TCP 42137, HTTP 42138
cargo run -p koteli-cli                      # chat, the default command
cargo run -p koteli-cli -- chat
cargo run -p koteli-cli -- task list            # tasks come from agents (ADR-0012)
cargo run -p koteli-cli -- ask --yes "<prompt>"  # one daemon chat turn; it may delegate tasks
cargo run -p koteli-cli -- dashboard         # login link for the daemon's web dashboard
cargo run -p koteli                          # TUI
```

Observing a running system: [runtime](runtime.md).
