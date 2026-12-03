---
title: Worker Agent
tags: [agent, worker, coordinator, code-task, tool-loop]
related: [agent-model.md, ../adr/0008-graph-projected-worker-context.md, ../core/workflow.md, ../core/security-model.md, ../migrations/phase-12-compatibility-release.md]
priority: required
reading_order: 5
last_updated: 2026-09-29
---

# Worker Agent

Status: **Current — file-scoped worker/coordinator behavior; large targets preloaded as an outline; superseded reads re-sent as stubs** as of 2026-11-17.

## Current Implementation

`CodeWorkerAgent` is the concrete file-scoped model/tool behavior. It accepts
only an immutable `WorkerContext` built by the agent-owned
`CodeBehaviorFactory`. The worker snapshots its scope, runs the shared tool
loop, records repository writes, emits observation events, and returns
`AgentOutput`. Writes stay in a private `WorkspaceRepository` until the
workflow validates and commits the resulting `FileChange` values.

`koteli-application::ApplicationBehaviorFactory` does not construct provider or
repository adapters inside the agent crate. It resolves the profile/backend,
creates a capability-scoped workspace and explicit tool catalog, selects the
prompt/context window, and passes a complete `CodeWorkerInput` to
`CodeBehaviorFactory`.

When the daemon's task repository is on disk, the factory also adds a code
map of the task's Rust targets: each definition's callers and callees from the
syntactic code graph, with how each call was matched and the headers of
definitions in other files. The worker receives it as untrusted text after its
files. See [ADR-0008](../adr/0008-graph-projected-worker-context.md).

## Architecture

Common loop/runtime contracts live in `koteli-core`; application composition and
concrete adapters stay outside `koteli-agents`.

| Module | Responsibility |
|--------|----------------|
| `koteli-core::tool_loop` | Generic model/tool turn loop over `ChatBackend`, `Tool`, `ToolDef`, `ToolCall`, and `ToolResult` |
| `koteli-core::chat` | Interactive conversation state, destructive-tool confirmation, and chat UI event mapping |
| `koteli-agents::repository_tools` | Repository-backed `read_file`, `write_file`, `edit_file`, `search_files`, `grep_code`, and `data_analyze` tools |
| `koteli-agents::worker::context` | Task-shape/path/resource validation and immutable context assembly |
| `koteli-agents::worker::factory` | Agent-owned `CodeBehaviorFactory` and injected monotonic clock |
| `koteli-agents::worker` | `CodeWorkerAgent` execution, backend adapter, event observer, deterministic change extraction, steering, and the `spawn_subtask` and `dispute_review` tools |
| `koteli-agents::ask_human` | The `ask_human` tool: a worker asks its delegating human, within the system's limits |
| `koteli-agents::check_change` | The `check_change` tool: a worker builds its own edits before it finishes |
| `koteli-agents::assume` | The `assume` and `withdraw` tools: a worker records what it relies on about definitions it does not change (I-077) |
| `koteli-agents::coordinator` | One child per step of the task's plan, with runtime-snapshot outcome reconciliation |
| `koteli-application::agent` | Profile resolution, backend cache/health, repository scope, and `ApplicationBehaviorFactory` routing |

## Boundaries

- `koteli-agents` depends only on `koteli-core` and `koteli-shared`. It has no
  provider environment/API-key lookup, filesystem adapter, or daemon client.
- Empty descriptions, zero token budgets, missing/non-file scope, invalid
  and repository paths fail before execution with `CodeWorkerBuildError`.
  A worker accepts any number of writable targets; whether several run on
  one worker or a coordinator is the routing policy's choice.
- Worker tools keep the existing names and core argument schemas:
  `read_file`, `write_file`, `edit_file`, `search_files`, `grep_code`, and
  `data_analyze` (CSV/JSON summary, read-gated like the other read tools). A
  worker granted `read` in a daemon whose task repository is on disk also
  gets `find_symbol`, `find_references`, `call_graph`, and `module_graph`,
  which answer over its
  private overlay and so see its own unmerged edits.
- Four more tools depend on the task: a writing worker under `kotelid` gets
  `check_change` ([workflow](../core/workflow.md#worker-change-check)); the
  implementer of a directory step gets `spawn_subtask`, which hands files to
  a sub-agent ([authority](../core/adaptive-orchestration.md#what-exists-today));
  an implementer whose last attempt a review sent back gets
  `dispute_review`; and a worker whose task a chat delegated, while that
  delegation runs, gets `ask_human`, which asks that chat's human and waits
  off the deadline ([asking mid-task](../core/adaptive-orchestration.md#what-exists-today)),
  or, with `"wait": false`, returns at once and lets the worker work on
  while the human answers (I-072).
  Under `kotelid`, where the project has a Semantic World, every code
  worker also gets `assume` and `withdraw`: it records what its change
  relies on about a definition or file it does not change, bound to the
  world version and the entity's version then, and `task status` lists it.
  When another commit or an outside edit changes that entity, the worker is
  told before its next turn, and its commit is refused by the `assumptions`
  check until it assumes it again or withdraws it
  ([cognitive state](../semantic/cognitive-state.md#what-exists-today)).
  A worker whose task was split off another gets what its parent handed it
  (the parent's words, its planning's unknowns, and a parent worker's open
  assumptions, held as its own) in one untrusted `handoff from task T-…`
  block after its instruction ([semantic handoff](agent-model.md#built-so-far)).
  Workers have no shell.
- A worker whose model answers with no file written is told once per
  attempt that its result is the change written to its targets, and runs
  on; if it still writes nothing, the workflow refuses the empty change
  ([workflow](../core/workflow.md#an-attempt-that-wrote-no-file-design)). A
  coordinator's output is marked `coordinated`, so its own empty change,
  when its children committed theirs, is not refused.
- Write enforcement stays layered: task writable paths are checked by the
  worker tool and repository capabilities are still enforced by
  `CapabilityEnforcer`.
- Read permission controls both eager repository context and the read/search
  tool catalog. Snapshot hashes remain available for optimistic write
  conflict checks without exposing file content to a write-only worker.
- Eager context is bounded to 1 MiB per repository file and 4 MiB in total.
  A file above 32 KiB is shown as an outline of its definitions with line
  numbers, or its first 200 lines, and the worker reads the rest with
  `read_file` ([design](#large-targets-and-the-token-budget-design)).
  The hints after the files are compiled
  ([Context Compiler](../semantic/context-compiler.md#what-exists-today),
  I-060 S2, S3): project instructions, the code map (at most 16 KiB), the
  project memory, the Semantic World facts about the target definitions,
  and recent events share one byte budget, filled in that order, and a compiled-context header (source `worker_context_header`)
  states the world version and names what was left out or unreadable; they
  no longer count toward the 4 MiB, which bounds the files alone.
  A worker that may read gets the
  [project memory](../semantic/semantic-memory.md#what-exists-today) of its
  files, their dependents, and the definitions its targets use from the
  files they depend on (labelled untrusted data, source `worker_project_memory`, at most
  8 items and 2 KiB), on every fresh attempt, when the daemon keeps one and
  anything is relevant; it is cut at whole items when the budget runs out,
  and a memory that cannot be read is logged and named `UNKNOWN` in the
  header.
  Repository tool reads/writes are limited to 1 MiB, search output to 200
  paths, and grep output to 50 bounded lines from at most 100 files.
- Under `kotelid` with an on-disk task repository, every code worker (a
  single worker, a small multi-agent step, a coordinator's child) receives
  that directory's `AGENTS.md` as the
  [chat turn's project instructions](conversational-agent.md#project-instructions)
  are read: one loader, at most 32 KiB, no links, labelled untrusted data
  with the source `project_instructions:AGENTS.md`. It follows the task
  instruction on every model call but is not part of the worker's
  conversation, so a checkpoint never saves it and a resumed or retried
  attempt gets the file as it is when that attempt is built. On a fresh
  attempt it is the first hint compiled under the budget, and is left out
  (named in the header) when it does not fit. It
  grants nothing: the task's capabilities stay as they were. The independent
  reviewer receives the same file after the change it reviews
  ([AO7a](../core/adaptive-orchestration.md#what-exists-today), I-018 S2).
- Worker write isolation is real, but stable snapshot reads are still partial:
  reads not already in the overlay fall through to the live base repository.
  Original content hashes prevent a later commit from silently overwriting a
  concurrently modified target, and the files a worker read and left
  unchanged must still hold what it read when its change commits; otherwise
  the attempt fails a retryable `reads_unchanged` check
  ([consistency model](../core/consistency-model.md#current-behavior)), and
  the retry continues the worker's conversation and edits, told to read the
  changed files again.

## Coordinator behavior

`ApplicationBehaviorFactory` routes a task by its execution plan
(`koteli_core::execution_plan`, [adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today)):
a plan of several steps goes to a `CoordinatorAgent`, which submits one child
per step. A step is a group of targets the code graph shows calling one
another, so a child may write several targets; a target with no call to or
from the others is a step of its own. Shared read-only contexts and execution
settings are copied to each child, except the token budget: the steps share
it by their target counts (`execution_plan::split_tokens`, at least 16 000
each), so a split task spends what it was granted, not a multiple of it.

The coordinator queries reliable runtime snapshots every 50 ms. Observation
event delivery is not part of its correctness path. It fails on an incomplete
snapshot, cancels submitted work after submission/query errors or parent
shutdown, and cancels unfinished siblings as soon as one child reaches a
non-merged terminal state — except once per coordinator, when the failed
child's recorded failed checks name another step's target
(`koteli_core::re_evaluation`): it then cancels only the named unfinished
siblings, submits one child for the failed and named steps' targets joined,
and keeps waiting for it and the other steps; a second failure fails it. A
cancelled child, a refused completion gate, or a failure naming no sibling
fails it as before. A waiting coordinator yields scheduler capacity so
children can progress even when runtime concurrency is one.

## Large targets and the token budget (design)

**Accepted by the user 2026-11-17 (I-027 S1: Option 1 as recommended); built by I-027 S2.**
Where Evidence describes the code, it describes it before S2. What runs now:
`assemble_context` preloads a context file above 32 KiB through
`worker::outline::preload`. The file's header reads `file: <path> (<lines>
lines, <bytes> bytes: over the 32 KiB preloaded whole, so only an outline of
its definitions follows, …; read the ranges you need with read_file offset and
limit before you edit them)`, followed by `<line>: <text>` entries, at most
16 KiB of them, then a line saying how many were cut. With fewer than ten
entries the header says only the first 200 lines follow, and the body is
`read_file`'s default window. The 1 MiB and 4 MiB bounds still count the full
size. Rerunning S1's measurement on the built code (same script, so it does
not model the extra reads a worker now makes) billed A 60,533 tokens
(332,021 before), B 169,740 (402,444), C 87,892 (616,786), and D 51,155
(50,801; its file is `worker/context.rs`, which S2 lengthened); every
scenario's change still merged. In B, re-sent tool results are now 59% of
what remains, which is Option 2's question for S3.

I-027 S3 added an offline scenario to the orchestration benchmark
(`orchestration_benchmark`, *a large target is read by range and edited*):
a 165 KB target of 1,500 functions, one line of which the worker must
change, through the real factory, runtime, and workflow. Its 1,500
definitions outrun the 16 KiB outline, which stops near the 470th, so the
scripted worker looks the definition up with `grep_code`, reads 20 lines
from there, edits, and answers: 4 worker calls, 21,519 input tokens, merged.
Before S2, with the threshold raised so the file was preloaded whole, the
same task failed before its first call (`Context overflow: 49648 tokens,
limit 32000`); in a 1,000,000-token window it merged in 2 calls and 99,122
input tokens. That is 78% fewer, inside the 62–92% preloaded share
measured above. The test fails if the worker's calls bill more than the
file whole (46,320 tokens), which the whole-file run does. With the preload
cut, re-sent tool results in this scenario are small (one 20-line read), so
Option 2 waits until a real run shows long read chains.

A delegated task's tokens run out on a large target file, not on its change.
In I-024 S3's
[recorded run](../core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2)
three attempts went over the 200,000-token task budget while working on
koteli's large files, and failed as `budget`.

### Evidence

- **The budget counts every turn's whole prompt.** The tool loop adds each
  response's `token_usage` to a running total and fails the attempt with
  `TokenLimit` once it passes `max_total_tokens`
  (`crates/core/src/tool_loop.rs:341-356`). Providers report it as their
  total (`LlmUsage::legacy_total`), cached input included, so prompt
  caching does not relieve the budget.
- **Every target is preloaded in full and re-sent on every turn.**
  `assemble_context` puts each context file's whole text, and the root
  `Cargo.toml` for a code task, into the worker's first messages
  (`crates/agents/src/worker/context.rs:403-480`), bounded only at 1 MiB a
  file and 4 MiB in total. ADR-0008's context names this as the starting
  point; its decision adds the code map and leaves the files as they are.
- **Reading part of a file already exists.** `read_file` pages by `offset`
  and `limit` (200 lines by default, 2,000 at most,
  `crates/shared/src/text_window.rs:9-11`). On a preloaded target it
  re-reads text the worker already holds.
- **Measured 2026-11-17** with the real worker (context assembly, tools, and
  tool loop) on koteli's own files, and a scripted model that bills each
  turn `estimate_tokens` of the prompt it was sent (system prompt, tool
  definitions, messages). Each scenario greps once, reads the given windows,
  edits one line, and answers. Project instructions and the code map were
  not included; under `kotelid` they add to the preloaded share. Command:
  `cargo test -q -p koteli-agents --lib rebill_measure -- --ignored
  --nocapture` (a throwaway test, kept in the
  [I-027 plan](../../.agents/plans/2026-11-17-large-target-budget.md)).

  | Scenario | Targets | Turns | Billed | Preloaded files | Re-sent tool results | Each message billed once |
  |---|---|---|---|---|---|---|
  | A: `runtime/mod.rs`, four 200-line reads | 157 KB | 7 | 332,021 | 88% | 6% | 51,304 (15%) |
  | B: the same, 2,000-line reads | 157 KB | 6 | 402,444 | 62% | 25% | 85,492 (21%) |
  | C: three targets, one 400-line read each | 358 KB | 6 | 616,786 | 92% | 4% | 108,554 (17%) |
  | D: `worker/context.rs`, two 200-line reads | 23 KB | 5 | 50,801 | 65% | 14% | 12,261 (24%) |

  A, verbatim, turn by turn (tokens):

  ```text
  turn | billed | system+tools | preloaded files | assistant | new tool results | re-sent tool results
     0 |  43082 |         1040 |           42042 |         0 |                0 |                    0
  ...
     6 |  51416 |         1040 |           42042 |       205 |               33 |                 8096
  total 332021 input tokens over 7 turns (worker reported 332230): system+tools 2%, preloaded files 88%, assistant 0%, new tool results 2%, re-sent tool results 6%
  ```

  One 157 KB target costs 42,042 tokens a turn before the model does
  anything, so the 200,000-token budget is gone after five turns however the
  worker reads. Re-sent tool results are the second cost (4% to 25%).

### Options

| Option | Effect on A / C (estimated) | Cost and risk |
|---|---|---|
| 1. **A large target is preloaded as an outline.** Above a size threshold, a target's preloaded message is its path, size, line count, and a numbered outline of its definitions, with "read the ranges you need with `read_file`"; smaller targets stay whole. | A: about 4,300 preloaded tokens a turn instead of 42,042, so roughly 64,000 in all, plus the extra reads the worker now makes; C: about 9,900 a turn instead of 95,318. `runtime/mod.rs`'s outline is 183 entries, 10,428 bytes (about 2,600 tokens). | The worker must read before it edits. A guessed `edit_file` fails with "not found" and costs a turn. One threshold to choose. |
| 2. Superseded tool results become a stub: a `read_file` result whose range a later read or edit of the same file covers is replaced by one line. | At most the re-sent share: A 6%, B 25%, C 4%. | The model loses text it may still need. A checkpoint saves the shortened conversation. |
| 3. Cached input is charged apart from new input. | None in the scripted runs; with a caching provider the preloaded prefix would be cheap. | It changes what the budget means. It helps only providers that cache and report it, and the context window still fills. |
| 4. The budget grows with the targets' size. | The attempt passes, at the same cost. | It hides the cost instead of cutting it; a dollar cap still stops it. |

### Recommendation

Option 1, alone first.

- **Threshold 32 KiB a file** (about 8,000 tokens). D (23 KB) and most
  targets stay whole, and so does behavior for them. 157 KB and 47 KB
  targets get an outline.
- **The outline is deterministic and language-agnostic.** Each line whose
  indentation is at most four spaces and that starts with a definition
  keyword (`fn`, `struct`, `enum`, `impl`, `trait`, `mod`, `type`, `const`,
  `class`, `def`, `func`, `interface`, `function`, `export`, optionally after
  `pub`, `async`, or a visibility modifier), with its line number, capped at
  16 KiB. If it finds fewer than ten entries, the message carries the first
  200 lines instead. `koteli-agents` builds it, so no new dependency and no
  boundary change.
- **Unchanged:** the 1 MiB and 4 MiB bounds, the code map, project
  instructions, `read_file`'s window, and a worker resumed from a checkpoint
  (its conversation is saved with what it was built with). A retried attempt
  is built again, with the outline.
- Option 2 waits on S3's numbers: once the preload is cut, the re-sent share
  is what remains, and S3 shows whether it matters.

Decisions for the user: Option 1; the 32 KiB threshold; the outline's
fallback (the first 200 lines).

### Unknowns

- How often a small model edits a large target without reading the range
  first. A paid replay of task set 2 on `ministral-3b-2512`
  ([recorded run](../core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2))
  read outlined targets 39 times, in 9 of 18 runs, but no change merged, so
  how often it edits without reading is still unknown.
- Whether 200 lines is the right fallback for files whose definitions the
  keywords miss (deeply indented or keyword-less languages).
- Whether a real model finds a definition past a cut outline. The outline
  says how many definitions it left out, but not which; S3's scripted
  worker greps for it, a real one may not. The 2026-11-17 paid replays
  counted `read_file` calls, not the lines they read, so they cannot say;
  since I-029 S2 each scorecard row lists its outlined reads' ranges, to
  hold against where the outline was cut, so the next real run can
  (UNVERIFIED).

## Read chains and re-sent tool results (design)

**Accepted by the user 2026-11-17 (I-029 S1: Option 2, with Option 6);
built by I-029 S2.** Where Evidence describes the code, it describes it
before S2. What runs now: after each turn's tool calls answer, and before
the turn is saved, `worker::superseded` replaces each `read_file` result
whose lines a later successful read of the same file asks for again with
`[superseded: read_file <path> lines <first>-<last>: a later read_file
result shows these lines again]`, through the tool loop's
`ToolLoopObserver::shorten_tool_results`. An error result, a stub, or a
call id used twice never covers, and a call id used twice is never
stubbed. A checkpoint saves the conversation as sent. The orchestration
benchmark's *a large target read again and again is sent once* reads a
165 KB target's 400-line window 5 times and merges at 63,208 worker input
tokens. It read it 13 times (134,565 tokens; with the stubbing turned off
it overflowed the 32,000-token window after 8 reads) until the same call a
third time became a stall that warns the worker and ends the attempt at the
next one (I-083 F33). Its signals record the reads' lines (Option 6: 2,000
asked for, 1,600 again) and ranges.

With a large target preloaded as an outline, a worker reads what it needs
with `read_file`, and every result stays in the conversation, re-sent on
each later turn. On the Kilo gateway's free `cohere/north-mini-code`
([recorded run](../core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2)),
10 of 12 budget failures followed 7 to 13 reads of outlined targets; in
*split retry charged its children* the worker read its one outlined
target (`factory.rs` at the change's parent, 74,638 bytes, 1,992 lines)
13 times in 14 calls and stopped at 218,947 tokens. The run counted the
reads but not their ranges, so which pattern below it followed is unknown
(UNVERIFIED).

### Evidence

Measured 2026-11-17 with I-027's method (the real worker's context
assembly, tools, and tool loop; a scripted model that bills each turn
`estimate_tokens` of the prompt it was sent) on that scenario's two
targets at the change's parent: 13 `read_file` calls of `factory.rs`, one
edit, one answer, 15 calls. Project instructions and the code map were
not included. Command: `cargo test -q -p koteli-agents --lib
read_chain_measure -- --ignored --nocapture` (a throwaway test, kept in
the [I-029 plan](../../.agents/plans/2026-11-17-read-chains.md)). "Covered"
is a re-sent result whose lines a later read of the same file returns
again: what Option 2 would replace with a one-line stub.

| Scenario | Billed | Re-sent tool results | Covered | With Option 2 | Over 200,000 at call |
|---|---|---|---|---|---|
| E: 13 disjoint 150-line pages | 217,201 | 62% | 0% | 217,201 (0% less) | 15 (15 with Option 2) |
| F: 150-line windows, each starting 75 lines on | 219,326 | 62% | 0% | 219,326 (0% less) | 15 (15) |
| G: four 200-line windows, read again in turn | 260,235 | 66% | 39% | 158,936 (39% less) | 13 (never) |
| H: the default window (lines 1–200), 13 times | 255,554 | 66% | 65% | 90,521 (65% less) | 14 (never) |
| I: two 1,000-line halves, read again in turn | 1,070,211 | 82% | 69% | 325,849 (70% less) | 7 (10) |

- **Re-sent tool results are now the main cost**: 62% to 82% of what is
  billed, where the outline and the system prompt together are 3,905
  tokens a turn. I-027 measured 4% to 25% while targets were preloaded
  whole.
- **Paging through a file costs as much as the budget.** E reads 1,950 of
  the file's 1,992 lines once each and bills 217,201 tokens, within 1% of
  the live run's 218,947, without one line read twice.
- **Option 2 helps only re-reads.** With disjoint or sliding windows no
  later read covers an earlier one, so it saves nothing (E, F); with
  windows read again it saves 39% to 70% and keeps G and H under the
  budget.

### Options

| Option | Effect (measured above) | Cost and risk |
|---|---|---|
| 2. **A covered read result becomes a stub** (I-027's Option 2): a re-sent `read_file` result whose lines a later read of the same file returns again is sent as one line naming the file and range. | E, F: none. G 39%, H 65%, I 70% less. | Loses nothing: the same lines are in the later result. A checkpoint saves the conversation as sent. |
| 5. Old read results become stubs: a re-sent `read_file` result older than the last *k* reads is sent as one line, covered or not. | Would cut E and F too; not measured. | Lossy: the model must read again what it still needs, which costs a call and may repeat. One more number to choose. |
| 3. Cached input charged apart (I-027's Option 3). | None in these runs; with a caching provider the re-sent prefix would be cheap. | Changes what the budget means; helps only providers that cache and report it. |
| 6. Record each read's range in the benchmark's signals. | Saves nothing itself. | Tells the next real run which of E to I it follows, and so whether Option 2 or 5 fits. |

### Recommendation

Option 2 with Option 6 in S2.

- Option 2 is the only measured option that loses nothing, and it removes
  the cost of reading the same lines again, which small models are prone
  to.
- It cannot fix a worker that pages once through a whole large file (E):
  that worker needs the file's text either way, and the budget is the
  limit doing its job. Option 5 would trade that cost for repeated reads
  and is not measured; it waits on Option 6's ranges from a real run.
- Option 6 makes the outline-read signal count lines as well as calls,
  which also answers I-027's open question of whether a real worker reads
  past a cut outline.

Decided by the user 2026-11-17: Option 2 and Option 6, built by I-029 S2.
Option 5 stays unmeasured until a real run's ranges ask for it.

### Unknowns

- Which pattern a real worker follows. The Kilo run counted 13 reads but
  not their lines; a run since S2 reports `outline_lines_again` and each
  read's range, so the next real run answers it (UNVERIFIED until one
  does). Pages through new lines (E, F) are untouched by the stubs.
- Whether a real model reads a stubbed range again because it no longer
  sees the earlier text. The stub names the later result that shows the
  lines; the scripted worker does not need it. A real run's
  `outline_lines_again` after S2 would show it (UNVERIFIED).

### Written files and reads a change made stale (I-083 S5)

Measured on a live Kilo nemotron attempt that created a four-file crate (14
calls, 213k tokens, over its 200 000 budget): every call re-sent the whole
conversation, input growing from 5.6k to 19.7k tokens; the four files the
worker wrote in its first call (~5k tokens, as `write_file` arguments) rode
in all 13 later calls (~60k), and reads an edit had made stale stayed too.
The user chose cheaper attempts over a larger budget (2026-12-02). Since
then the worker's `shorten_tool_results` also stubs, from the call after
the one that first showed them whole:

- a successful `write_file` call's `content` (200 bytes or more) as
  `[written: N lines to PATH; read_file shows its current text]`;
- a successful `read_file` result whose file a later successful
  `write_file` or `edit_file` changed, as `[stale: read_file PATH lines
  A-B: a later change to PATH replaced this text; …]`.

WHY one call late: a model often works on the text it just wrote or read in
its very next call.

`write_file` refuses content that is only a `[written: …]` stub and names
the file as unchanged (I-083 S11): live, a worker copied the stub it saw in
its own earlier calls as the whole content of new files. Tokens per attempt after the change are UNVERIFIED until
a live run measures them.

## Verified Behavior

Tests cover plain responses, tool turns, cancellation, unknown tools,
permission-specific catalogs/context, provider failures, context/path/turn
limits, deterministic clock telemetry, output changes, and overlay isolation.
Superseded-read tests cover a covered read becoming a stub once, and disjoint,
sliding, other-file, error-covered, not-yet-answered, and duplicate-id reads
staying whole (`worker::superseded`); a tool-loop test covers a shortened
result being saved and sent as shortened.
Coordinator tests cover decomposition, capability/profile/budget propagation,
completion without events, failure/cancellation cleanup, incomplete queries,
and one-worker runtime progress.

See the [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md) for
the breaking Rust API mapping.

## Related documents

- [Agent Model](agent-model.md)
- [ADR-0008: Graph-Projected Context for Task Workers](../adr/0008-graph-projected-worker-context.md)
- [Workflow](../core/workflow.md)
- [Security Model](../core/security-model.md)
- [Phase 12 compatibility release migration](../migrations/phase-12-compatibility-release.md)
