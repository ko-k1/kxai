# Audit tool-level points S2: refused command tool values are recorded

Status: complete — 2026-11-10

Initiative I-008 Slice S2 ([now](../../dev/now.md)), task T-093. Design:
[audit trail design](../../docs/core/security-model.md#audit-trail-design),
point `command_value`; the subject is the tool and argument name, never the
value (design constraint).

## Goal

Under `kotelid`, when a chat turn's operator command tool refuses a value
the model gave one of its parameters, a `SecurityDecision` with point
`command_value` names the turn's conversation, `<tool>.<parameter>`, and
the check that failed. The value never enters the record.

## Changes

- `koteli-shared` event: `DecisionPoint::CommandValue` (`command_value`), additive.
- `workspace_bash.rs`: `WorkspaceExecutor::recorder()`, so a command tool
  records through the recorder S1 gives the turn's shell executor (no
  application change).
- `command_tool.rs`: `values` returns a `Refusal` (malformed, or a policy
  value refusal with a fixed reason per check: NUL, leading `-`, leading
  `@`, absolute or parent path, length); only value refusals are recorded.
  The error text the model sees is unchanged.
- Docs: the audit section of the security model, the gaps row, CHANGELOG,
  now/tasks.

## Tests

- Every value check records one `command_value` decision with subject
  `echo_args.text` and its reason, none containing the value; malformed
  calls and an accepted value record nothing.
- The decision-point spelling test gains `command_value`.

## Verification

Scratch `kotelid` with a `[[command_tool]]` in the scratch home's
`koteli.toml` and a stub model that calls it once with a refused value; the
journal shows the record. Stop both by saved PID.

## Progress log

- 2026-11-10: plan written; S1 merged (#205).
- 2026-11-10: built; the new test was seen failing with the `record` call
  removed (`left: []`). Full gate passed (10 steps, after one `cargo fmt`).
- 2026-11-10: live check, scratch `kotelid` with `[[command_tool]]
  cat_file` (`cat {path}`) in the scratch home's `koteli.toml` and a stub
  model calling it with `{"path": "../sk-not-a-real-key-5678"}`, turn
  started over the TCP RPC. The model got the unchanged refusal text; the
  journal holds `{"outcome":"denied","point":"command_value","by":"policy",
  "session":"live-audit-s2","subject":"cat_file.path","action":"run",
  "reason":"the value names an absolute or parent path"}`, and the fake key
  appears 0 times in the journal. UNVERIFIED live, as in S1: the
  `koteli-cli audit --denied` listing (the session cannot run the CLI with
  a scratch `HOME`).
