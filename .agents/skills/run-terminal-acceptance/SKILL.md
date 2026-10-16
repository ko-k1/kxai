---
name: run-terminal-acceptance
description: Runs koteli's Windows-only ConPTY terminal acceptance suite (apps/tui/tests/terminal_acceptance.rs) against a real, isolated daemon. Use only after changing TUI terminal handling or daemon wiring, or before a release that touched them — never as a routine test.
compatibility: Windows only (ConPTY and Windows PowerShell); needs a built kotelid.
---

# Run terminal acceptance

The suite drives the real `koteli` binary through ConPTY against an isolated `kotelid` on loopback ports, with a temporary project that doubles as the child processes' home. Every scenario takes minutes; run them serially.

1. Build the daemon the harness launches:
   ```powershell
   cargo build -p kotelid
   ```
2. Run the suite:
   ```powershell
   cargo test -p koteli --test terminal_acceptance -- --ignored --nocapture --test-threads=1
   ```
   To run one scenario, append its name: `disconnected_chat_theme_resize_and_terminal_restoration`, `daemon_tasks_chat_sessions_compaction_shell_and_reconnect`, or `controlled_provider_cancellation_confirmation_and_interrupt`.
3. A failure prints the text it waited for and the screen it saw. Fix it with [debug-issue](../debug-issue/SKILL.md); never loosen a wait to make it pass.

## Gotchas

- The harness launches the `kotelid.exe` next to the test binary (`KOTELI_TEST_DAEMON_EXE` overrides the path). Rebuild it after every daemon change, or the suite tests the old daemon.
- A running `kotelid` or `koteli` locks its `.exe`: stop it before building ([runtime traps](../../reference/runtime.md#traps)).
- Scenarios that merge a task wait up to 120 s for cargo validation; a quiet scenario is not necessarily hung.

What the suite proves: [testing strategy](../../../docs/quality/testing-strategy.md).
