# {Title}

Status: {draft | agreed | in progress | complete} — {YYYY-MM-DD}

## Goal

{What is true when this is done, in one or two sentences.}

## Scope

- In: {crates, files, surfaces}
- Out: {explicit non-goals}

## Changes

| File | Change and why |
|---|---|
| `{path}` | {change} |

## Behavior and compatibility

{User-visible behavior changes. Wire, persisted, public API, config, or CLI changes and their migration (rules/compatibility.md). "None" if none.}

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| {what a caller, user, or file sees} | {unit, integration, runtime, or acceptance} | {test or command} / {test or command} |

## Verification

{Focused commands, the full gate, and the runtime or acceptance checks the table needs; what cannot be checked where it happens, and why.}

## Risks and rollback

{What can go wrong and how to back it out.}

## Approvals needed

{Every item on the AGENTS.md ask-first list that this plan touches — or "none".}

## Progress log

- {YYYY-MM-DD} — {what was done, decisions made and why, verification result or UNVERIFIED, what is next or still open}
