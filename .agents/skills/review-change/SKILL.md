---
name: review-change
description: Reviews a koteli diff or pull request. Use when asked to review code or before merging. Reports only verified findings CI cannot catch — boundary drift the script misses, missing success/failure tests, unbounded channels, dropped errors, unmigrated breaks — never formatting.
---

# Review a change

Produces findings the author can act on without re-deriving them: each one verified, located, and tied to a concrete failure. A review that finds nothing says so plainly; that is a complete result.

1. Read the whole diff (`git diff`, or the pull request) and the rules for the touched paths.
2. Look only for what CI cannot catch:
   - boundary drift the boundary script misses — logic in thin `kotelid` controllers, I/O in pure layers outside the checked TUI and GUI modules ([architecture](../../rules/architecture.md));
   - a behavior change without direct success and failure checks where it happens ([tests](../../rules/rust.md#tests)), or a verification claim wider than the checks that ran;
   - unbounded channels outside the TUI and GUI (CI checks only those), and silently discarded or defaulted errors ([rust](../../rules/rust.md));
   - a project path or process workdir built by an ad-hoc join instead of the path policy, a durable file replaced without temp file → sync → rename, or a secret reaching a log or public DTO ([I/O and security](../../rules/rust.md#io-and-security));
   - `Mock*` types in production code outside `crates/infrastructure` (CI checks only there), secrets, or personal data;
   - a wire, persisted, or public API break without its migration ([compatibility](../../rules/compatibility.md));
   - docs that describe unshipped behavior as Current.
   - an approved decision (an ADR Decision or a plan D-row) whose words the diff does not carry out: set each decision the change implements beside the mechanism that ships, including what happens when a client closes, cancels, or goes away. Reason: an Initiative review passed a side question that ran its model call to the end after its asker closed the request, though the approved decision said closing stops it and no test exercised it.
3. Do not flag formatting or lints — `cargo fmt` and Clippy own style.
4. Verify each finding before reporting it: read the surrounding code or reproduce the failure, and drop what you cannot support. Problems that predate the diff go in a short separate note, not in the findings.
5. Report each finding with `file:line`, the rule it breaks, and a concrete failure scenario, most severe first. Say plainly when there is nothing to flag.

Example finding:

```text
apps/tui/src/view/status_bar.rs:88 — breaks rules/architecture.md: a view reads SessionStore directly.
Failure: rendering now waits on session file I/O, so a slow save freezes the terminal mid-frame.
```
