---
name: add-command
description: Adds a command to ledger the way this project does it. Use when adding a ledger command or changing what one does.
---

# Adding a command to ledger

A ledger command is done when it has all three of these:

1. Its case in `run` in `src/main.rs`, with its name added to `USAGE`; logic
   longer than a few lines goes in its own module under `src/`, declared in
   `src/lib.rs`, as `audit` and `budget` are.
2. Its name in the `Commands:` line of `README.md`.
3. A page `docs/commands/<name>.md` with exactly these two sections:

   ```markdown
   # <name>

   ## Usage

   ledger <name> [arguments]  (entries on standard input)

   ## Example

   An input, the command, and what it prints.
   ```

Run `cargo test` before calling the command done.

<!-- parity-skill:add-command -->
