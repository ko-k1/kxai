# Audit tool-level points S3: refused agent paths are recorded

Status: complete — 2026-11-10

Initiative I-008 Slice S3 ([now](../../dev/now.md)), task T-094. Design:
[audit trail design](../../docs/core/security-model.md#audit-trail-design),
point `project_path`. User decision 2026-11-10: agent-supplied paths only,
not the repository's internal resolutions.

## Findings that shape the slice

- An agent's path never reaches `ProjectPathResolver` first: the file tools
  hand it to the overlay, which runs core's `validate_workspace_path`.
- Every resolver failure becomes the same `RepoError::InvalidPath`, so a
  file tool cannot tell a link escape from an I/O condition without parsing
  text (forbidden by the rust rule). Link escapes through file tools stay
  unrecorded (a documented limit).
- `bash`'s `workdir` is resolved by the resolver with its typed error
  (`ProcessError::InvalidWorkdir`), so a link escape there is recorded.

## Changes

- `koteli-shared` event: `DecisionPoint::ProjectPath` (`project_path`), additive.
- `koteli-infrastructure`: `ProjectPathError::policy_refusal()` (InvalidPath,
  EscapesRoot); `WorkspaceExecutor` records a refused workdir.
- `koteli-agents` repository tools: `refuse_invalid_path` at the entry of
  `read_file`, `data_analyze`, `write_file`, `edit_file` (before the write
  scope check), with the repository's error text; read tools take the
  recorder too.
- `koteli-application` chat tools: turns use `code_repository_tools_recorded`
  with the turn's recorder.
- Docs: security model audit section, gaps row, CHANGELOG, now/tasks.

## Behavior change

A write to a traversing or absolute path in a worker with a narrow scope was
answered "not in the writable scope" and recorded `capability`; it is now
answered with the repository's path error and recorded `project_path`.

## Tests

- agents: every file tool with an invalid path records one `project_path`
  (subject the path as given, action read or write); a valid missing file
  records none; the existing capability test still records `capability`
  for valid out-of-scope paths; no recorder, same refusal.
- infrastructure: a `../elsewhere` workdir records `project_path`; a
  missing workdir records none.

## Verification

Scratch `kotelid`, stub model calling `read_file` with an escaping path in
a daemon turn; the journal shows the record.

## Progress log

- 2026-11-10: plan written; S2 merged (#206).
- 2026-11-10: built; both new tests were seen failing with their change
  removed (the file tools' `record`, the workdir branch). Full gate passed
  (10 steps). The workdir record names the relative path as given
  (`../elsewhere`), not the temporary copy's path.
- 2026-11-10: live check, scratch `kotelid`, stub model calling `read_file`
  with `../outside-secret.txt` in a daemon turn. The model got `read_file
  error: Invalid repository path ../outside-secret.txt: path traversal is
  not allowed`; the journal holds `{"outcome":"denied","point":
  "project_path","by":"policy","session":"live-audit-s3","subject":
  "../outside-secret.txt","action":"read","reason":"path traversal is not
  allowed"}`. UNVERIFIED live, as in S1 and S2: the `koteli-cli audit
  --denied` listing; the workdir and write paths (unit-tested only).
