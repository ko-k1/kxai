# Cut whole-project snapshot and shell staging cost

Status: complete — 2026-11-08

## Goal

Make the first local turn and every `bash` call proportional to the turn's
source changes, not the whole project: read-only turns take no snapshot,
ignored/build/VCS files are never read into the snapshot store, and a shell
command's output survives a staging problem instead of being replaced by
`failed to stage sandbox changes`.

## Scope

- In: agent-ignore defaults and snapshot filtering, snapshot VCS/runtime
  exclusion, read-only turn snapshot skip, transactional shell materialize
  and reconcile behavior, tests, docs, and the user's local config/cleanup.
- Out: daemon-side model preload/warmup, CLI `--profile`, profile/agent prompt
  concatenation, tool-schema reduction for simple chat (tracked as follow-up),
  new production dependencies, wire/persisted schema changes, broad changes to
  `is_reserved_repository_path` (it would break `.koteli/.agentignore` reads).

## Changes

| File | Change and why |
|---|---|
| `crates/infrastructure/src/tools/ignore_policy.rs` | Always seed the matcher with `DEFAULT_AGENTIGNORE` so a project without `.agentignore` still hides `.env`, keys, `target/`, `node_modules/`; add `.claude/` and `.direnv/`. Expand an empty snapshot scope to the policy-allowed file list before calling the inner repository, so ignored files are never read/hashed/stored. |
| `crates/infrastructure/src/repository/store/snapshot.rs` | Exclude `.git/` and `.koteli/` from the snapshot walk; a direct snapshot must never store VCS/runtime metadata. |
| `crates/core/src/repository.rs` | Add `WorkspaceTurnTransaction::without_begin_snapshot()`; `begin` skips the whole-project snapshot when set. Existing `new` keeps snapshotting. |
| `crates/application/src/chat_tools/mod.rs` | Carry `permissions.write` into `TurnWorkspace`; seal read-only turns with `without_begin_snapshot()`. |
| `crates/infrastructure/src/tools/workspace_bash.rs` | Skip symlinks in reconcile (prevents following a command-created link out of the sandbox); tolerate files that vanish during reconcile; return command output plus staging warnings instead of discarding output. Add `execute_with_staging` while keeping `execute` compatible. |
| `crates/infrastructure/src/tools/command_tool.rs` | Render staging warnings for operator command tools too. |
| `crates/infrastructure/src/repository/filesystem/tests.rs`, `crates/infrastructure/src/repository/store/snapshot.rs` tests, `crates/infrastructure/src/tools/ignore_policy.rs` tests, `crates/infrastructure/tests/workspace_transaction.rs`, `crates/infrastructure/src/tools/workspace_bash.rs` tests | Direct success/failure coverage for each behavior. |
| `docs/core/repository-model.md`, `docs/core/security-model.md` | State the new snapshot boundary and read-only turn behavior. |
| `~/.koteli/agents.toml` (user config, not repo) | Make `[agent.build]` the existing inferx DeepSeek profile; point local planner/architect/reviewer/default at qwen 35B; temperature 0.2; context-window 65536. |
| `/home/koki/repo/kxai/.agentignore` (user project, not repo) | Ignore `target/`, `.claude/`, `.direnv/`, the two local binaries, secrets. |
| `/home/koki/repo/kxai/koteli`, `kotelid` | Move the 556 MB local binaries to `~/.local/bin`, leave symlinks; snapshot and shell walkers skip symlinks. |

## Behavior and compatibility

- A project without `.agentignore` now gets the documented default ignore
  policy. `.env`, `.env.*` (examples excepted), `*.pem`, `*.key`, `target/`,
  `node_modules/`, `.claude/`, and `.direnv/` are hidden from agent tools by
  default. A root `.agentignore` can still negate a default rule.
- `AgentIgnoreRepository::snapshot` returns the same filtered snapshot as
  before, but ignored files are no longer read, hashed, or stored. Undo and
  rollback therefore do not cover ignored files.
- `.git/` and `.koteli/` are no longer stored in snapshot trees; they were
  already hidden from the returned snapshot by the policy.
- Read-only chat turns no longer create a snapshot or `.koteli/store` entries.
  A read-only turn that somehow stages a change fails its commit with the
  existing "workspace transaction was not begun" error rather than committing
  without a base.
- `bash` reports command output and a staging warning when staging is
  incomplete; it no longer replaces the output with only a staging error.
  Symlinks a command creates are not followed or staged.
- Public API: `WorkspaceTurnTransaction::new` is unchanged; the new
  `without_begin_snapshot` builder is additive. `WorkspaceExecutor` gains
  `execute_with_staging`; `execute` keeps its signature and still returns an
  error when staging is incomplete.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A project with no `.agentignore` hides `.env`, keys and `target/` | unit | `ignore_policy` test asserts denied/allowed paths |
| An ignored file is absent from the snapshot tree and blob store | unit | `AgentIgnoreRepository::snapshot` test reads the tree JSON and asserts no ignored paths |
| `.git/` and `.koteli/` are absent from a direct snapshot tree | unit | `FsSnapshotStore` test reads the tree JSON |
| A read-only transaction creates no store; a writable one does | integration | `workspace_transaction` test inspects `.koteli/store` |
| A read-only transaction that stages a change fails its commit | integration | test expects the "not been begun" error |
| `bash` does not materialize an ignored file | unit | command `test -e secret.txt` reports absent |
| A command-created `target/` is not staged | unit | `bash` test asserts the overlay has no `target/...` |
| A command-created symlink is not followed or staged | unit | `bash` test creates a link to an outside file and asserts no staged copy |
| Staging failure keeps the command output | unit | unreadable directory during reconcile; result text contains both output and staging warning |
| A command-created `.env` is not staged | unit | `bash` test asserts no overlay/root `.env` |

## Verification

- `cargo test -p koteli-infrastructure` and `cargo test -p koteli-core`
- `cargo test -p koteli-application`
- `cargo check -p koteli-infrastructure --all-targets`
- `python .agents/skills/verify-change/scripts/gate.py` before calling the code done
- Real check after rebuild: start a scratch or restarted daemon in
  `/home/koki/repo/kxai`; take one read-only Ask turn and one Build turn with
  `ls`; confirm the session footer shows the expected model, the bash duration
  drops below ~0.3 s, and the turn creates no 590 MB store growth.
- `lms load qwen...` before the run; confirm LM Studio shows a loaded instance.

## Risks and rollback

- Default ignore is stricter; a user who needs `.env` can add `!.env` to the
  project `.agentignore`. Rollback: remove the default seeding and the extra
  patterns.
- Read-only turns skip the snapshot; if a future read-only profile gains a
  write tool, its commit fails closed. Rollback: remove the builder call.
- Snapshot VCS/runtime exclusion means undo cannot restore `.git`/`.koteli`;
  neither is agent source. Rollback: remove the exclusion.
- Staging warnings turn a hard tool error into a warning; the model sees the
  output and the warning. Rollback: return `Err` with the output appended.
- Environment moves are reversible: move the binaries back and delete the
  symlinks; the old `.koteli/store` blobs are disposable runtime history.

## Approvals needed

- Security-boundary change: default-hidden secrets/builds, `.git`/`.koteli`
  excluded from snapshots, symlinks skipped in reconcile, read-only snapshot
  skip. The user approved the high-level remediation on 2026-11-08.
- Public API addition: `WorkspaceTurnTransaction::without_begin_snapshot`,
  `WorkspaceExecutor::execute_with_staging`, and the defaulted
  `Repository::empty_snapshot` / `SnapshotStore::empty_snapshot` methods.
  Additive only; an all-ignored project still gets a real stored empty
  snapshot so its first allowed create can commit.
- No new production dependencies, no file deletions/renames in the repo, no
  persisted schema change, no migration guide.

## Progress log

- 2026-11-08 — Plan written after measuring 590 MB project, 3.2 s turn
  snapshot, 10.4 s LM Studio load, 11.2 s cold prefill, 1.8 s `ls`, and
  `target/` staging failures. Next: Phase 0 environment cleanup, then code.
- 2026-11-08 — Phase 0 done: moved the two 280 MB binaries to
  `~/.local/bin` (symlinked back), added the project `.agentignore`, preloaded
  qwen 35B at 65,536 context with a 24 h TTL, and set the default/planner/
  architect/code-reviewer profiles to qwen at temperature 0.2; `build` is the
  inferx DeepSeek profile.
- 2026-11-08 — Code done: defaults apply without `.agentignore`; ignored files
  are filtered before the snapshot reads them; `.git/` and `.koteli/` are
  snapshot-reserved; read-only turns take no snapshot; bash keeps output with
  staging warnings and refuses to stage a symlink replacing a tracked path.
- 2026-11-08 — The first empty-snapshot attempt returned a synthetic id and
  two daemon-turn tests failed at commit; replaced it with a stored empty
  snapshot (`Repository::empty_snapshot` / `SnapshotStore::empty_snapshot`),
  including a create-after-empty-snapshot test. Re-ran the gate: 10/10.
- 2026-11-08 — Verification: full gate 10/10 (Linux, `--exclude-gui`).
  Final binaries: read-only Ask 1.805 s end to end, 0 store bytes; qwen 35B
  reused 99% of the prompt (424 ms / 15 tokens) and generated 24 tokens in
  1.68 s. Build `ls`: 3.429 s, bash 191 ms, 0 new store bytes (tree
  deduplicated); the first writable turn wrote one 74,483-byte tree with 619
  entries and no `.git`, `target`, `.claude`, `.direnv`, `.env`, `env`,
  `koteli`, `kotelid`, or `.koteli` paths. Remaining: qwen generates ~14–15
  tokens/s; `koteli-cli status` still names the daemon default `mock` while
  per-turn profiles use the real provider.
