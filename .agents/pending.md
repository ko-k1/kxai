# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P30: rules/rust.md: under Concurrency add: Never lock a std Mutex twice in one statement, as in a struct literal that calls lock() for two fields: a guard made in an expression lives to the end of the statement, so the second lock deadlocks silently. Copy the data into a let first. Reason: an offline benchmark hung for an hour on exactly this.
- P31: .agents/reference/commands.md: add: Run the full gate and the koteli-application test suite (it holds the orchestration benchmark) in the background under timeout (for example timeout 3000), never as a foreground command. Reason: a hung test held foreground commands for about an hour and ended the session twice; a timeout turns a hang into a failure that can be debugged.
- P32: live-check-delegation or debug-issue: approve the skill draft .agents/pending/skills/reproduce-provider-error, and link it from debug-issue step 1 for a provider error seen only live. Reason: finding the 400 took about a dozen calls of a workflow no skill covers (key from $env:/.env, variant replay, correlating with scorecard signals), and provider issues recur.
<!-- pending:end -->
