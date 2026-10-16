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

- Success: {direct assertion}
- Failure: {direct assertion}

## Verification

{Focused commands, the full gate, and manual checks on the real binaries.}

## Risks and rollback

{What can go wrong and how to back it out.}

## Approvals needed

{New production dependencies, file deletions or renames, persisted schemas, migration guides — or "none".}

## Progress log

- {YYYY-MM-DD} — {what was done, verification result, what is next}
