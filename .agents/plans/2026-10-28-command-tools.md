# Operators declare their own tools as commands

Status: complete — 2026-10-28

## Goal

Close Phase 3.3's "Plugin system for custom tools" with the smallest
system that is useful and safe. An operator declares a tool in the daemon's
`koteli.toml` as a name, a description, string parameters, and a program
with an argument template. Daemon chat turns offer it like a built-in tool
and run it the way `bash` runs: in the turn's materialized workspace, on the
host or in the OCI sandbox, with file changes staged into the turn's overlay
(so `/undo` covers them). The model fills in the parameters and never writes
a shell command.

## Today (checked in code)

- `WorkspaceBash` (`crates/infrastructure/src/tools/workspace_bash.rs`)
  copies the turn's overlay into a temp directory, runs a shell command
  there (`ProcessRunner::run_shell` on the host, `OciSandboxRunner::run`
  in OCI), and writes the changed files back into the overlay. The
  copy-run-reconcile logic is private to that tool.
- `OciSandboxRunner::run` takes only a shell string (`/bin/sh -lc
  <command>`), with no argv form. `ProcessRunner::run` runs a bare program
  with argv under a `CommandPolicy`: an allowlist of single-component
  program names, and arguments refused when absolute or `..`-relative
  (`argument_escapes_root`).
- Turn tools beyond the `planned_turn_tools` table are added in
  `daemon/chat.rs` from `AgentWorkspaceSettings` (the image tools, the
  code-graph tools, `run_coding_task`). `DaemonFileConfig` denies unknown
  keys.
- `bash` is offered only under the `bash` grant and a shell mode other than
  `disabled`; a turn with no named profile never gets `bash`.

## Scope

- In: a `[[command_tool]]` config list with startup validation, an argv
  form for the OCI runner, a shared workspace executor (extracted from
  `WorkspaceBash`), the command tool, wiring into daemon turns, and docs.
- Out: Model Context Protocol servers; optional, typed, or array
  parameters (all parameters are required strings); per-tool network
  access in OCI (the sandbox stays networkless); task workers; tools a
  client declares; the TUI context estimate (`tool_definitions` cannot
  see the daemon's config, as with `create_image`); hot reload (config is
  read at daemon start).

## Configuration

```toml
[[command_tool]]
name = "convert_units"            # ^[a-z][a-z0-9_]{0,47}$, unique, not a built-in tool name
description = "Convert a quantity between units."
program = "python3"               # a bare program name on PATH (or in the image)
args = ["scripts/convert.py", "{value}", "--to", "{unit}"]
timeout_secs = 30                 # default 60, at most 120
destructive = false               # default true: each call is confirmed

[command_tool.parameters]
value = "The quantity, such as 12kg"
unit = "The unit to convert to"
```

Each `{name}` in `args` is replaced by that parameter's string value. A
placeholder may sit inside a longer argument (`--to={unit}`). The argument
list is passed to the program as argv, with no shell. The daemon refuses
to start, naming the tool and the reason, when:
- a name is malformed, repeated, or a built-in tool's name;
- a placeholder names no declared parameter, or a declared parameter is
  never used;
- `program` has a path separator or is empty;
- `timeout_secs` is 0 or over 120.

## File changes

| File | Change and why |
|---|---|
| `crates/infrastructure/src/process/oci.rs` | `OciSandboxRunner::run_program(materialization, program, args, workdir, timeout)`; `arguments` takes the container command as a list, so the shell form passes `["/bin/sh", "-lc", command]` and the argv form passes `[program, args…]`. Test: the argv form puts the program and arguments after the image, unquoted |
| `crates/infrastructure/src/process.rs` | `argument_escapes_root` becomes `pub(crate)`, so the command tool checks substituted values with the same rule |
| `crates/infrastructure/src/tools/workspace_bash.rs` | extract the copy-run-reconcile steps into `WorkspaceExecutor` with `execute(Invocation, workdir, timeout)`, where `Invocation` is `Shell(command)` or `Program { program, args }`. `WorkspaceBash` keeps its definition, confirmation rule, and output, built on the executor (behavior-preserving; its tests stay as they are) |
| `crates/infrastructure/src/tools/command_tool.rs` (new), `tools/mod.rs` | `CommandToolConfig` (serde, `deny_unknown_fields`), `validate_command_tools(&[CommandToolConfig], reserved_names)`, and `CommandTool`. Its definition is the configured name and description, with one required string property per parameter. `call` checks every parameter is present and a string, refuses a value with NUL, a leading `-` (argument injection), or an absolute or `..` path form, then substitutes and runs through the executor. Output is rendered like `bash` output. `requires_confirmation` follows `destructive`. Tests below |
| `crates/application/src/daemon/config.rs` | `DaemonFileConfig.command_tool: Option<Vec<CommandToolConfig>>`, carried to `ResolvedDaemonConfig`, validated in `resolve_daemon_config` (a startup error names the tool) |
| `crates/application/src/chat_tools/mod.rs` | the list of built-in turn tool names, used as `reserved_names`, next to `planned_turn_tools`. A test keeps it equal to the names the daemon can offer |
| `crates/application/src/daemon/chat.rs`, `daemon/bootstrap.rs` | `AgentWorkspaceSettings.command_tools`. A turn gets every configured tool when it has `bash` and the shell mode is not `disabled`, on the same runner as its `bash` (OCI or host) |
| `docs/architecture/configuration.md`, `docs/agents/conversational-agent.md`, `docs/core/security-model.md`, `docs/vision/roadmap.md`, `dev/progress.md`, `CHANGELOG.md`, the `koteli.toml` template in `crates/infrastructure/src/agent_profiles.rs` | the section, the gate, argument handling, the security notes; the roadmap box ticked as command-defined tools, with MCP named as not built |

## Behavior and compatibility

- A new optional config list; an existing `koteli.toml` is unchanged in
  meaning. No protocol, persisted-format, or CLI change; no migration
  guide.
- The tools need the `bash` grant: they run an operator-chosen program on
  the host (or in the sandbox), which is the capability `bash` stands for.
  A turn without a named profile does not get them, as it does not get
  `bash`.
- `WorkspaceBash` behavior does not change.

## Tests

- Config: a valid section parses and resolves; each startup refusal above,
  one case each; an unknown key in an entry is refused.
- Tool, on the host runner in a temp workspace:
  - success: a program (`sh` on Unix, a portable stand-in on Windows)
    receives the substituted argv, including a value with spaces and
    shell metacharacters, unchanged as one argument;
  - a file it writes lands in the overlay, not in the project;
  - failure: a missing or non-string parameter, a leading `-`, `..` and
    absolute values, and a nonzero exit (reported as output, as `bash`
    does);
  - `requires_confirmation` follows `destructive`.
- OCI: the argument list of the argv form (no container runtime needed).
- Turn gate: with `bash` and a non-disabled shell the tools are offered;
  without `bash`, or with shell `disabled`, they are not.
- `WorkspaceBash`'s existing tests stay green after the extraction.

## Verification

`cargo test -p koteli-infrastructure -p koteli-application`, then the full
gate and strict Clippy on the newer stable. Live: a scratch daemon with a
`[[command_tool]]` running `python3` on a scratch script, with the stub
model calling it:
- with `ask --yes`, the script's output comes back, and a file it writes
  appears in the project only through the turn's commit;
- a value like `$(touch pwned)` arrives literally and creates nothing;
- a bad `[[command_tool]]` stops the daemon with the reason.

## Risks and rollback

- The extraction touches the `bash` tool's path. That is why it is its own
  commit, with the existing tests unchanged, before the new tool.
- Host-mode command tools run with the daemon's privileges, as host `bash`
  does; the docs say so. `destructive = true` is the default.
- One PR to revert.

## Approvals needed

- New config key: `[[command_tool]]` in `koteli.toml`.
- No new dependency, deletion, rename, persisted schema, or migration
  guide.

## Progress log

- 2026-10-28 — drafted on master 8616cef after #65, after the user chose
  "command-defined tools" for Phase 3.3. Next: agreement.
- 2026-10-28 — agreed ("go ahead"). Built on `feat/command-tools`.
  Changes from the draft: no test exercised `bash` staging, so a host
  characterization test was added first and passed on the original and the
  extracted code, and the extraction was committed alone; host runs use a
  new `CommandPolicy::single_program`; `TurnWorkspace` keeps the executor
  behind its `bash` (one detected OCI runner serves both), so a turn gets
  command tools exactly when it gets `bash`; fixed arguments are checked
  at startup against the same absolute/parent rule the host policy
  applies to every argument; a value starting with `@` (a response file)
  is refused too; the Phase 3 status line, stale since I2, now names the
  image tools and command tools. Verified: 1 characterization and 1 argv
  test in `koteli-infrastructure` plus 6 command-tool tests; 2
  `chat_tools` tests (built-in names, the `bash` gate) and 1 config test
  in `koteli-application`; full gate (10 steps); strict Clippy on Rust
  1.99.0. Live, scratch daemon on a stub model, `count_words` running
  `python3 scripts/count.py {text}`: offered with its schema; denied
  without `--yes`; with `--yes` the script got
  `$(touch pwned) hello \`id\` world` as one argument, no `pwned` file
  appeared, and `counts.txt` reached the project through the turn's
  commit; a `[[command_tool]]` named `bash` stopped the daemon naming it.
  Not live: OCI mode (argv form tested as arguments; no container runtime
  used). The plan is complete.
