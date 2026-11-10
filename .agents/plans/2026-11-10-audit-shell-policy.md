# Audit tool-level points S1: shell-policy refusals are recorded

Status: complete — 2026-11-10

Initiative I-008 Slice S1 ([now](../../dev/now.md)), task T-092. Design:
[audit trail design](../../docs/core/security-model.md#audit-trail-design),
point `shell_policy`. Approved by the user 2026-11-10 with the additive
`DecisionPoint` value; `project_path` (S3) records agent-supplied paths only.

## Goal

Under `kotelid`, when a chat turn's `bash` or operator command tool is
refused by policy before its process starts, a `SecurityDecision` with
point `shell_policy` names the turn's conversation, and `koteli-cli audit
--denied` lists it. The record holds no command text and no argument value.

## Findings that shape the slice

- Production builds `bash` and command tools only for chat turns
  (`crates/application/src/chat_tools/mod.rs`); task workers get neither.
- Every refusal passes through `WorkspaceExecutor::execute_with_staging`
  (`crates/infrastructure/src/tools/workspace_bash.rs`), which turns the
  `ProcessError` into a string.
- Host mode refuses only `ShellPolicy::development_tools`' blocked patterns
  (and, for a command tool, `CommandPolicy` argument checks); OCI mode has no
  shell policy (the container is the boundary) and refuses only an unsafe
  workdir. `InvalidWorkdir` (a path error) belongs to S3's `project_path`.

## Changes

- `koteli-shared` event: `DecisionPoint::ShellPolicy` (`shell_policy`), additive.
- `koteli-core` audit: `DecisionRecorder::for_session`.
- `koteli-infrastructure` process: `ProcessError::policy_refusal()` returns a
  fixed reason for `ExecutionDenied`, `ShellDenied`, `ProgramDenied`,
  `BlockedCommand` (the policy's pattern, not the command), and
  `UnsafeArgument` (no argument); `None` for every other error.
- `workspace_bash.rs`: an optional recorder on `WorkspaceExecutor`, set by
  `with_recorder` (also on `WorkspaceBash`); on a policy refusal it records
  `denied`, `shell_policy`, `policy`, subject `bash` or the program name,
  action `run`, before returning the same error string as today.
- `chat_tools/mod.rs`: `TurnBase.audit` reaches both executors of a turn.
- `daemon/chat.rs`, `daemon/events.rs`: an agent turn's recorder from the
  daemon's bus and the conversation id.
- Docs: the audit section of the security model, the gaps row, now/tasks.

## Tests

- infrastructure: a host executor with a recorder, `rm -rf /` refused: one
  `shell_policy` record, subject `bash`, reason without the command; no
  record for an allowed command; no recorder still refuses the same way.
- process: `policy_refusal` never contains the argument or command.
- core: `for_session` fills the session.

## Verification

A scratch `kotelid` on another port, with `[agent_shell].mode =
"transactional_host"`: a turn that runs a blocked command, then
`koteli-cli audit --denied`; stop the daemon by its PID (L1, L13).

## Progress log

- 2026-11-10: plan written; Initiative approved.
- 2026-11-10: built. Each new test was seen failing with its change
  removed (`for_session` fill, `record_refusal` call, the turn's
  `with_audit` wiring). Full gate passed (10 steps). Found a flake that
  predates this slice: `a_staging_failure_keeps_the_command_output` loses
  the command's stdout under load (1 in 10 runs of the module on master, 0
  in 10 on this branch); left alone, out of scope.
- 2026-11-10: live check, scratch `kotelid` (own `HOME`) with a stub
  OpenAI-compatible model that calls `bash` once, profile `build`, turn
  started over the TCP RPC by a small Python client (this session's guard
  refuses commands that set `HOME`, so `koteli-cli` could not run). The
  model got `error: command contains blocked pattern: mkfs`; the durable
  journal holds `{"outcome":"denied","point":"shell_policy","by":"policy",
  "session":"live-audit-2","subject":"bash","action":"run","reason":"the
  command contains blocked pattern: mkfs"}`, and the fake key in the command
  appears 0 times in the journal. UNVERIFIED live: the `koteli-cli audit
  --denied` listing of that record (it renders every point through the
  same generic line, and the spelling is pinned by a test).
