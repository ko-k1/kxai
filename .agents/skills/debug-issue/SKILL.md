---
name: debug-issue
description: Debugs and fixes a koteli bug, failing test, or failing gate step. Use when something is broken, a user reports wrong behavior, or a check fails. Enforces reproduce, regression test, root-cause fix, and a re-check on the real binaries, because passing tests do not prove a fix.
---

# Debug an issue

A green suite proves only what its assertions check — not that the reported bug, the real entity (binary, daemon, session, persisted file), or the user's scenario works. Done means the original symptom is gone where it was observed. A step you could not do is reported as NOT DONE, never replaced by a guess.

1. Reproduce: get the actual failure and keep the verbatim error or output.
   - Failing gate step → rerun that exact command. It blocks the change and any release until fixed.
   - Reported behavior → reproduce it on the real binaries; how to observe them: [runtime](../../reference/runtime.md).
   - A provider error seen only live → find the request shape it refuses with [reproduce-provider-error](../reproduce-provider-error/SKILL.md), after the user approves the calls.
   - Cannot reproduce → stop and ask for the exact steps, environment, and output. Do not fix blind.
2. Locate: check history first — `git log --oneline -i --grep="<area>"` shows whether this broke and was fixed before. Then read the code path and its doc, and test one hypothesis at a time against evidence (logs, `trace`, a minimal input) before editing.
3. Pin: write a regression test that fails for the reported reason, not one that is red for some other reason.
4. Fix the root cause in the implementation. Never turn a check green by weakening assertions, widening timeouts, adding retries or `#[ignore]`, or editing expected output; if the test itself is wrong, say so and why.
5. Prove: rerun the regression test, then the original reproduction, then the gate ([verify-change](../verify-change/SKILL.md)). Report anything you could not re-check as unverified. Prove the fix of a race, or of anything that waits for a time limit, by running the old and the new test binary side by side, calm and then starved (`nice -n 19` beside about four busy loops a core, about a minute). Reason: a fix that only moved the time limit passed every test and still lost the output of 30 in 200 commands once starved.

## Gotchas

- A failure that comes and goes is a real bug — ordering, a race, or a bound. Never retry it into green.
- A daemon from an older build, a daemon started for another checkout, and locked `.exe` files all look like code bugs: [runtime](../../reference/runtime.md).
- Run `cargo build -p koteli -p kotelid` before a live check. Reason: `cargo test` builds only test binaries and `target/debug` keeps the old executables, so a live probe ran the old TUI and reported a working fix as absent.
- A test that fails only in the gate: loop the binary `cargo test --workspace --all-targets` built (path on its `Running` line), not `cargo test -p`. Reason: workspace feature unification builds a different test binary, and a race may show only there.
