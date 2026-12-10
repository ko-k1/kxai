---
title: Implementation Gaps
subtitle: What the docs describe vs. what actually exists
last_updated: 2026-12-07
---

# Implementation Gaps

This ledger is the one place that records the **current implementation
reality** of each component, grouped by subsystem. It is not a work queue or a
completion checklist: work is chosen through [`now.md`](now.md) and the
[agent development flow](../docs/quality/agent-development-flow.md).

Each section starts with a `Pages:` line linking the `docs/` pages that own
its design. `python scripts/check_docs.py` holds the rows against those pages'
`Status` labels ([status labels](../docs/document-manifest.md#status-labels)):
a page labelled Future cannot own a Done row, and any other label needs a
Partial or Done row. That is all the check decides; whether a row is true is
checked against the code. When adding a row, link a fact that another section
already records instead of repeating it.

**Classes** (the only Status values; `scripts/check_agent_files.py` checks them):
- ⚪ **Design** — an accepted design exists in an owning document; the behavior is not implemented
- ❌ **Not Yet Documented** — a concrete, accepted gap with no authoritative design yet
- 🟡 **Partial** — some real behavior exists; the documented scope is incomplete (scaffolding-only is Partial too, and its Reality says so)
- 🟢 **Done** — the current scope is implemented and evidenced; research may continue

**Priority:** unassigned work takes the highest class with an actionable
candidate — Design, then Not Yet Documented, then Partial; Done is reopened
only on a trigger. Ease or near-completion never lifts a lower class. Only a
recorded override changes the order: security or integrity, a verified defect
blocking the active Initiative, a needed dependency, or the user
([overrides](../docs/quality/agent-development-flow.md#overrides)). A row's
class says what exists, not that it must be built next. Speculative ideas stay
out of this ledger; superseded rows are removed with a note.

---

## Agent Hierarchy

Pages: [Agent Model](../docs/agents/agent-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Root Coordinator agent | 🟡 Partial | `CoordinatorAgent` reconciles multi-file code-task children through `RuntimeHandle`. I-078 S1: the hierarchy's root is the delegation's top-level task, its coordinator the root coordinator ([design](../docs/agents/agent-model.md#the-root-and-the-semantic-handoff-design-i-078)). I-078 S2: a child is handed what the world does not hold (the parent's words, the gateway's unknowns, a parent worker's open assumptions), shown in `task status` ([built so far](../docs/agents/agent-model.md#built-so-far)). I-078 S3: a staged step's assumptions roll up to the ancestor that commits, whose `assumptions` check refuses a commit whose combined change or another commit broke one. Missing: a root that plans across delegations, long-lived Domain Leads, telling a running step when a sibling stages a change. |
| Domain Lead agent | 🟢 Done | Since I-052 S4 a plan with at least four steps across two or more areas runs one Domain Lead per area: a coordinator that plans its area from the analysis and coordinates its steps, its children building on what its own dependencies staged ([design](../docs/core/adaptive-orchestration.md#specialist-agent-roles-design)). Long-lived, per-session leads with domain context and peer sync stay design ([agent model](../docs/agents/agent-model.md)). |
| Code worker agent | 🟢 Done | `CodeWorkerAgent` executes validated file-scoped tasks, with any number of writable targets, through an injected `SamplingBackend`, uses the shared tool loop and a capability-scoped repository, and reports deterministic changes. A target above 32 KiB is preloaded as an outline of its definitions, not whole (I-027 S2; [design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)). A `read_file` result that a later read of the same file returns again is re-sent as one line (I-029 S2; [design](../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)). No generic/mock worker alias remains. |
| Reviewer / Planner / Tester agents | 🟢 Done | The Tester (I-052 S2) writes integration tests as an elevated or high-risk Rust task's last step; the Planner (S3) is the policy gateway on the `planner` profile, its `before` pairs ordering steps; the reviewer is the independent review stage on the `reviewer` profile (AO7a/b) ([design](../docs/core/adaptive-orchestration.md#specialist-agent-roles-design)). |
| Suspension mechanism | 🟢 Done | A human can pause a code worker (`agent.steer` interrupt) and resume it; the wait is off the task deadline and bounded at 30 minutes. Since I-051 S3 the runtime suspends a task whose provider stays unavailable (`Suspended`, tried again every 60 s for up to 30 minutes, off its budget and the delegation's deadline); the agent lifecycle states `suspended` and `resuming` stay unused by design (ADR-0017, amended: each try runs a new agent). |
| Spawn conditions (complexity, impact) | 🟢 Done | The [AO2 policy](../docs/core/adaptive-orchestration.md#decision-sequence) decides whether a task is split from its target count, code-graph coupling, and risk (file impact, dependencies, parallelizability). The complexity score is not an input, by the user's choice on 2026-11-13: it is built from the same inputs and picks the model tier ([model router](../docs/operations/model-router.md)). |

## Memory

Pages: [Semantic memory](../docs/semantic/semantic-memory.md), [ADR-0019](../docs/adr/0019-taught-memory.md)

The earlier memory hierarchy (Global/Domain/Task/Ephemeral layers, L1–L3
cache, 7-step context assembly) was superseded by semantic memory in ADR-0010
and is no longer tracked.

| Component | Status | Reality |
|-----------|--------|---------|
| Project memory (failures, decisions, unknowns from task outcomes) | 🟡 Partial | I-054 S2: recorded when a task ends, kept in `memory.jsonl`, superseded by a later decision, listed with staleness by `koteli-cli memory list`, given to each worker for its files and their dependents (S3), superseded by a merged decision covering its files and trimmed stale-first (S4). Chat turns read the memory of the files their message names (I-062). Not built: searching the targets' dependencies. The old `MemoryLayer` trait was removed. |
| Semantic memory beyond the project memory (blocks, entities, evidence) | 🟡 Partial | I-055: memory items name the definitions they are about (S5), entities with blocks (S2), evidence (S3); workers get items about definitions their targets use. Missing: semantic blocks beyond code, entity state and history, retrieval beyond one dependency hop. |
| Taught memory (what the user states for later) | 🟢 Done | [ADR-0019](../docs/adr/0019-taught-memory.md) (I-093): the user's `~/.koteli/MEMORY.md` and the project's `MEMORY.md` under its runtime directory, one item a line with its session and date; `remember` (scope and one line), offered on turns that may write and confirmed as a write, appends an item and keeps the user's edits; every daemon turn and every attempt of a task's code workers gets both files after `AGENTS.md` (the reviewer and the coordinator get none), at most 8 KiB each with the newest lines kept, as the user's own instruction since D23, untrusted before (S2, [conversational agent](../docs/agents/conversational-agent.md#taught-memory)); seen in linked tests on the fixture model (an item kept in each scope's file with its session and date; a new session after a daemon restart given both, after `AGENTS.md`; a deleted line gone from the next turn; `team` refused, nothing written; a delegated worker given the user's memory). S3: `/memory` in the TUI and `koteli-cli chat` (in-process and `--resume`) lists the items numbered across both files and `/memory remove <n>` removes one through `memory.remove`, refused when the item's text changed since it was listed; `koteli-cli memory list` shows them (`kind: taught` in JSON); the in-process chat reads and writes the user's real files (D22); seen in linked tests (`memory list` in text and JSON; a resumed chat listing and removing item 1, the file keeping the other; the in-process chat listing the user's `~/.koteli/MEMORY.md`). Live (S4, [parity baseline](../docs/quality/parity-baseline.md#taught-memory-live-2026-12-09)): P15 and P16 pass on LM Studio and Kilo nemotron with D23, `remember` called once each and the preference kept in its scope's file; P16 on Kilo read PARTIAL before D23, the preference refused as untrusted; no run of P1–P12 called `remember`. Left as found: two daemons writing the user's file at one moment can lose one item; a task's reviewer and coordinator get no memory. Measured in S1 (2026-12-08, [parity baseline](../docs/quality/parity-baseline.md#p15-and-p16-2026-12-08)): a preference for this project reached a new session on every harness, four by writing the project's `AGENTS.md` and Claude Code by its auto memory, and koteli only by editing README.md in the first session (PASS on LM Studio, PARTIAL on Kilo); one for every project reached another project only on Codex (2 of 2, through `~/.codex/AGENTS.md`), never on koteli (0 of 3), whose model once wrote an unread `~/.koteli/preferences.md` and twice answered that it had recorded a rule it had not. |

## Semantic World

Pages: [Semantic architecture overview](../docs/semantic/overview.md), [ADR-0010](../docs/adr/0010-semantic-world-direction.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Context Compiler | 🟡 Partial | The worker code map is the first projection: bounded, provenance-tagged, and explicit about what it could not cover. I-060 S2: worker hints (instructions, code map, memory, recent events) are compiled under one budget from the model's window, in that order, with a header stating the world version and what was `Omitted` or `UNKNOWN`. I-060 S3: a Semantic World section lists the target definitions with the version their code last changed at and their latest evidence, `STALE` when it predates the code, `UNKNOWN` when none or untracked. I-060 S4: the independent reviewer's request is compiled the same way, with the changed files' memory and world facts. I-062 S2: a chat turn naming files or definitions gets their memory and world facts compiled as per-turn guidance. I-062 S3: with their recent events too. I-065: the policy gateway's question too, so every model koteli asks gets a compiled projection (the coordinator itself calls no model). I-069 S2: semantic compaction begins: each chat turn starts with the conversation's ledger (its tasks, their outcomes and changed definitions, what is open), derived from the runtime's records, so compaction cannot lose it. I-069 S3: the compactor is told outcomes are in the ledger. Missing: `STALE` for sources other than evidence. |
| Semantic World, world state, world versions | 🟡 Partial | I-055 S2: one world version per commit (task or chat) with the entities it changed, in `world.jsonl`; `koteli-cli world status`. I-061 S2: edits made outside koteli are observed at start and before each attempt and advance the world (`outside`), so older evidence reads `STALE`. Missing: cognitive state, world snapshots for reasoning. |
| Semantic blocks and entities | 🟡 Partial | I-055 S2: file and non-test Rust-symbol entities with stable ids, a code block each (span, hash), versioned in `entities.json`; `koteli-cli world entity`. I-080 S2: a rename or move whose block is equal but for its name (a file: equal content) is recorded as `renamed_to`, named by `world entity` and walked by `world why` ([built so far](../docs/semantic/semantic-world.md#built-so-far-i-080)). I-080 S3: open assumptions and memory follow a rename. Missing: renames that also change the body, locks and the entity-conflict check following renames (conservative as they are), other block types, entity state and relations. |
| Cognitive state and cognitive transactions | 🟡 Partial | I-055 S4: a commit whose moved file's touched definitions also changed is refused (`entities`) and retried on the current file. I-061 S3: a chat turn's `.rs` write of a definition that also changed since the turn read it is refused as a tool error. I-077 S2: a code worker states assumptions about definitions it relies on with `assume` / `withdraw`, bound to world and entity versions, kept with each attempt and listed by `task status`; I-077 S3: a commit or an outside edit changing an assumed definition invalidates it, tells the worker, and the soft `assumptions` check refuses the commit until it is restated or withdrawn ([cognitive state](../docs/semantic/cognitive-state.md#what-exists-today)). Missing: other cognitive state (beliefs, hypotheses, plans, intents), assumptions about evidence or capabilities, carrying assumptions across a fresh attempt or a handoff, derived assumptions. |
| Evidence graph and verification | 🟡 Partial | I-055 S3: each finished task's check outcomes, review verdicts, and commit kept as evidence linked to entities in `evidence.jsonl`, shown by `koteli-cli world entity`. I-061 S3: the world names who last changed each block (task, chat session, or outside koteli) in `world entity` and the Semantic World section. I-070 S2: a claim per acceptance criterion (proven only by a passing check that covers it, refuted, reviewed, unchecked) in each report and kept as evidence. I-070 S3: adversarial verification: a falsifier request tries to refute each criterion only a model found met, and a grounded refutation sends the attempt back. I-081 S2: a chat turn's commit and an observed outside edit leave a commit item with its `source`, read by the Semantic World section, `world entity`, and `world why` ([built so far](../docs/semantic/evidence-graph.md#built-so-far-i-081)). I-081 S3: a chat turn's run of the project's exact validation command is a check item about the committed files that hold the bytes it ran on; a run its later edits made out of date is dropped. Missing: evidence from peers, checks for projects whose validation is not Cargo's, memory from chat turns (decided against in I-081 S1). |
| Causal graph | 🟡 Partial | I-055 S3: `caused_by`, `verified_by`, `triggered_by`, `supersedes` edges written by the runtime in `causal.jsonl`. I-061 S4: task records keep their commit id, so `caused_by` names the version a task's own commit made (older records still match by files). I-077 S3: `invalidated_by` from an assumption to the world version that made it out of date; I-078 S3: to the task whose staged change did. I-079 S2: `koteli-cli world why` (`world.why`) walks back from a definition, file, or task through versions, makers, evidence, retries, and invalidated assumptions, bounded ([built so far](../docs/semantic/causal-graph.md#built-so-far)). I-079 S3: a human's steers kept with the attempt and recorded as `interrupted_by`, shown in the chain; the chat agent's read-only `world_why`. Missing: the other edge kinds (`depends_on`, `observed_after`, `derived_from`), forward queries, a query across peers. |
| Interaction routing | 🟡 Partial | I-056 S5: a deterministic router classes each chat turn (`new_task` with targets, `answer`, `control`) from the files and definitions it names, advises the model (`[router] mode`), and under `decide` withheld the turn's writing tools (until I-087 S1). I-063 S2: a message sent while a turn waits on a task it delegated joins that task when it names its files (or the task is the only one), as a steering ask to its worker, with a notice. I-063 S3: questions, ended tasks, coordinated tasks, and several running tasks seen live. I-066: under `decide` a `new_task` turn delegated without a chat model call (until I-087 S2). I-074 S2: a message that is only `stop`/`wait`/`go on`/`instead, …` (and Japanese forms) pauses, resumes, or redirects the running task, the pause kept across a restart. I-074 S3: each routed turn has a scope, and an ephemeral turn's messages leave later requests after 3 turns and compaction. A plain short or common word names no definition (T-316). Auto mode (T-338): with no agent named, a turn runs with no role profile, routed as under `decide` until I-087 S2, reading but never writing itself ([migration](../docs/migrations/2026-11-auto-mode-default.md)) until I-087 S1, and checks the project with `run_checks` (I-085 S3). I-086 S1: in an empty project (only dot-entries at its root) a change naming nothing is `new_task` over `.`, delegated without a model call until I-087 S2. I-086 S2: in a project with files such a change is `new_task` with no targets, its note telling the turn's model to choose them and delegate, scope `project`, no notice, seen in a linked test (the fixture model received the note; nothing stored ephemeral). I-086 S3 (live, 2026-12-06): on Kilo nemotron and LM Studio `qwen4-35b-a3b` the greenfield prompt was delegated over `.` with no chat call, and "add a --verbose flag that prints each step" was delegated to the file the model chose, merged, and passed a hidden test; LM Studio's greenfield task built a working tool. Missing: on Kilo nemotron the routed greenfield task builds nothing (2 of 2 runs): one worker over `.` spends the 200,000-token task budget on each attempt, its code does not build (undeclared crates, an older dependency API), and the 600 s budget refuses a further retry, where the chat model's own split built three tools on 2026-12-05 ([I-086 plan](../.agents/plans/2026-12-05-i086-a-request-to-build-is-built.md#progress-log)); deferred out of I-086 by the user on 2026-12-06. I-087 S1: an auto turn reads, writes, and runs commands itself, each write and each command confirmed unless the session allowed them (even one the shell's risk check runs unasked for a `build` turn), `decide` no longer withholds a turn's writing tools, its prompt and `run_coding_task`'s description both keep small and coupled changes with the turn, and a change naming nothing is noted `new_task (asks to fix but names no project file or definition; scope project)` with no instruction to delegate; seen in linked tests (`ask --yes "fix the off-by-one bug"` wrote `src/util.rs` itself with no task; without `--yes` the write was denied, nothing changed, and `ask` exited 5; without `--yes` an auto turn's `ls` was denied where a `build` turn's ran; a `build` turn under `decide` wrote the file itself). I-087 S2: every message reaches the turn's model, `[router] mode` defaults to `advise`, an auto turn follows it, and a `decide` setting is read as `advise` with a warning in the daemon's log and from `config validate` ([migration](../docs/migrations/2026-12-the-root-edits.md)); seen in linked tests (in auto mode, "now fix that in src/util.rs" after a first turn reached the model with that turn and its routing note, and no task started; the greenfield prompt in an empty project and a change naming a new file reached the model with their notes; a `build` turn under no setting and under `decide` answered on its model; the daemon and `config validate` warned of `decide`). I-087 S3: a chat turn's `run_coding_task` whose targets are one file, or files that use each other (the plan's coupling, a build manifest and the files under it, a file and the new module it declares), is refused before any task starts, naming the files and what joins them, and the turn goes on to make the change itself; two groups that use nothing of each other are delegated; seen in linked tests (`TARGETS: src/util.rs` refused as one file, `src/lib.rs src/util.rs` as `src/lib.rs` uses `src/util.rs`, `Cargo.toml src/bin/qol.rs` as `Cargo.toml` builds `src/bin/qol.rs`, each with no task and the file unchanged; `src/util.rs notes/a.md` split into two steps and merged). I-087 S4 (live, 2026-12-06): on Kilo `nemotron-3.5-super-vl:free` and LM Studio `qwen4-35b-a3b`, in auto mode with `ask --yes`, the root made every change itself (no task in 10 runs): a coupled two-file change (a new variant and its `match`) passed its hidden test on both, a question was answered with nothing changed on both, a client killed mid-turn re-attached with `chat --resume` and followed the turn to its end on both, the greenfield prompt was built and ran by hand on both (Kilo's `tq` in 85 s, LM Studio's `qol` in 43 min), and Kilo's one-file fix passed in 15 s ([plan](../.agents/plans/2026-12-06-agentic-core-reset.md#progress-log)). I-087 S5: a chat turn runs at most two calls in a row of one tool with the same arguments, a third is refused unrun with a result naming the repetition, and a model that keeps repeating is stopped by the failed-rounds guard after 7; a turn that reaches the turn limit commits its work and answers naming the limit and "go on", and `ask` exits 0; seen in linked tests (a fixture model repeating one `read_file` after a write: 2 ran, 7 asked, the write on disk, exit 0; one alternating two reads: 250 model turns, the write on disk, the limit answer, exit 0) and live (LM Studio `qwen4-35b-a3b`'s one-file fix, which looped to the limit in S4, passed its hidden test in 3 of 3 runs, 46–87 s each, exit 0, no task; the guard did not fire there, as the model repeated no call). Live in I-096 S4: a P11 run on LM Studio alternated two `grep_code` calls 112 times each to the 250-turn limit, 1,141 s and 9.34M tokens, which no guard stops before the limit ([parity baseline](../docs/quality/parity-baseline.md#mcp-live-2026-12-10)). Missing: the `transactional_host` shell runs each call at a new `/tmp` path, so a path one call prints is gone in the next and a model that `cd`s to it concludes it cannot run the project; after building the greenfield prompt's tool, the answer on both models ends with a menu of more features to add (I-087 S4 F4). Both left out of I-087 by the user. A change asked without one of the router's change words is routed `answer` ("asks for no change") with the ephemeral scope, which leaves the change's exchange out of compaction and out of requests more than three user turns later: in the [parity baseline](../docs/quality/parity-baseline.md)'s P8, "also accept the shape names in upper case" (I-089 S3); the model made the change all the same and the hidden tests passed. A turn the failed-rounds guard stops answers with the stop notice alone, without what the turn found: in the baseline's second runs on LM Studio, P11's turn had found `crates/core/src/tool_loop.rs`, then asked for its first 200 lines 7 times in a row (no answer, FAIL), and P12's stopped the same way before its tests ran (3 of 16 failing, PARTIAL) (I-089 S3). |

## Semantic Analysis

Pages: [Semantic indexing](../docs/operations/semantic-indexing.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `koteli-semantic` crate | 🟢 Done | Pure syntactic code graph; `koteli-application`'s code-graph service is its one consumer (ADR-0007). |
| AST Parser (tree-sitter) | 🟢 Done | `tree-sitter` 0.27 with `tree-sitter-rust` 0.24; Rust only; size-, time-, and file-count-bounded. |
| Symbol Table | 🟢 Done | Built from parsed definitions; answers `find_symbol`. |
| Dependency Graph | 🟡 Partial | Each file's `use` imports are extracted with their scope and resolve plain calls (`import` edges) and aliased qualifiers, following globs and up to four `pub use` re-exports; a workspace crate's name (from its `Cargo.toml`) reaches its `src/lib.rs`, and `crate`, `self`, and `super` resolve from where the `use` is declared (in qualified calls too); a path from a crate name or keyword stays in that crate. Workspace dependencies a crate renames in its `Cargo.toml` resolve under the new name in that crate. The `module_graph` tool answers a file's or crate's dependencies and dependents, walking each `use` and qualified path to the one file it names ([module graph](../docs/operations/semantic-indexing.md#module-graph)). Module edges follow `pub use` re-exports, named and glob, to the module that defines the item. Missing: `#[path]` and macro- or `cfg`-made modules. |
| Call Graph | 🟡 Partial | Syntactic edges tagged with provenance; plain calls follow `use` imports, globs, and re-exports; method calls on other values match by name only; no type resolution. |
| Impact Analysis Engine | 🟡 Partial | File level: a task's commit tells every running task whose worker read a changed file, or read a file that names a changed `.rs` file (one hop of `module_graph` dependents, with the edge), before its next model turn, and records it (`TaskStale`, `task status`) ([consistency model](../docs/core/consistency-model.md#current-behavior)). A second hop reaches a worker that read a file naming such a dependent and not the middle file, at most 5 per notice, with the middle file as `via` (`c.rs:7 uses b.rs → a.rs`), in two index scans per commit (I-044 S2; [design](../docs/core/consistency-model.md#transitive-impact-design)). Not built: impact past two hops, symbol-level impact, `invalid` and `affected plan` branches ([world state](../docs/semantic/world-state.md#impact-analysis)). |
| Semantic Index Cache | 🟢 Done | Built in the background at daemon start and refreshed by file stamp; kept between runs in `~/.koteli/runtime/<project-hash>/code-graph.json` (versioned, rebuilt when stale), so a restart parses only changed files ([semantic indexing](../docs/operations/semantic-indexing.md#stored-index)). |

## Model Router

Pages: [Model router](../docs/operations/model-router.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Model tier definitions (Fast/Balanced/Powerful/Specialized) | 🟢 Done | `koteli_core::task_complexity::ModelTier` (fast, balanced, powerful) is selected from the complexity score by the design's thresholds and shown in `task status` and the TUI and GUI task details; optional `fast`/`balanced`/`powerful` profiles run tasks of that tier, below a declared risk profile ([configuration](../docs/architecture/configuration.md#agentstoml-and-prompts)). The `Specialized` tier is built as profile `capabilities` (I-053 S3): `vision`, `long-context`, and languages, with a task's needs read from its files. |
| Task-to-model mapping | 🟡 Partial | Optional `low-risk`, `elevated-risk`, and `high-risk` profiles in `agents.toml` run delegated tasks of that assessed risk on their provider and model; the prompt and tools stay the task's profile's, and a risk profile that cannot be built fails the attempt. Without them every task runs on its turn's profile. A rejected change whose written files raised the risk leaves the task at the raised risk, so its retry is routed by it. Optional `fast`, `balanced`, and `powerful` profiles run tasks by the tier of their complexity score when no risk profile for their risk is declared. A spend budget that would cap a worker attempt's routed model runs it on a cheaper declared, priced tier or own profile instead, shown as `plan.routed` in `task status` ([routing by cost](../docs/operations/model-router.md#what-exists-today), I-040 S2; seen live in S3). Since I-053 S2 an attempt whose context window fills continues from its checkpoint on the declared profile with the next larger window, once per task. I-075 S2: a stalled attempt (failing calls, a repeated call, a writer without edits) continues from its checkpoint on the next stronger declared tier, once per task; with none it is warned once with what it repeats, and its attempt ends at the next stall (I-083 S10). Missing: nothing further is designed for this row. |
| Complexity scoring (10 factors) | 🟢 Done | Each attempt's plan carries a rule-based 0.00–1.00 score over files, code-graph dependents and coupling, security and persisted/build risk factors, areas, kind, the files of other packages that name a target (public API, I-031 S2), and the targets no test covers (coverage gap, I-031 S3), with each factor's share; a change scoring 0.80 or more below `VERIFIED` asks a human at the completion gate (I-031 S4); a retry also counts its rejected attempt's lines changed and public-API break (I-031 S5); `task status` and the TUI and GUI task details show it ([model router](../docs/operations/model-router.md#what-exists-today)). Since I-053 S5 files importing a non-Rust target count as its dependents (the reference scanner, bounded at 2,000 files), and since I-076 S2 those in another package count as its public API and a target no test file imports as a coverage gap. The design's architecture-decision factor was dropped as already counted by other factors ([design](../docs/operations/model-router.md#measuring-the-missing-factors-design), I-031 S1). |
| Cost tracking + escalation | 🟢 Done | Each task attempt records its model usage, priced at the configured prices; finished tasks go to a usage log, and `koteli-cli task cost` reports cost per task over it. A profile's `escalate` names the profile whose model a task retries on after a rejected attempt, one link per rejection. A profile's `budget-usd` caps what a task and the sub-tasks under it cost across their attempts: an attempt is refused once a budget that covers it is spent, and otherwise capped at the tokens the least rest buys ([configuration](../docs/architecture/configuration.md)). A budget too small for the routed model routes the attempt down to a cheaper declared one (I-040 S2). Since I-053 S4 spend drives escalation too: a retry after an attempt that cost half of what was left moves one more link up its chain, and is refused when the rest cannot pay for it there. |
| Multi-provider routing | 🟢 Done | A profile's `fallback` profiles answer, in order, a call its provider could not serve (rate limit, quota, network, timeout, server, not ready), after one brief retry (the chain's last profile keeps the full retries), announced in the stream (discarding a partly streamed answer); an unavailable profile is passed over for a minute. Fallback calls are priced at their own model. Task status and the task and chat metrics by model count them under it too. A delegated task an outage failed, split or not, is resumed by the delegation after 30, 60, and 60 s, unless a step of it failed for another reason ([provider outages](../docs/agents/conversational-agent.md#provider-outages), I-026 S1; seen live in S2). Since I-053 S3 a task is routed across providers by what it needs (profile `capabilities`); routing by tier and by cost are in [Task-to-model mapping](#model-router). |

## Node Graph

Pages: [Node graph](../docs/operations/node-graph.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `AgentNodeSpawned` event | 🟢 Done | Carries `id`, `parent_id`, `label`, and `task_id`. |
| `AgentNodeThinking` event | 🟢 Done | Published after each AI think turn and carries `task_id` for task filters. |
| `AgentNodeToolCall` event | 🟢 Done | Published per tool execution and carries `task_id` for task filters. |
| `AgentNodeOutput` event | 🟢 Done | Published on agent completion and carries `task_id` for task filters. |
| `Mode::Graph` in koteli | 🟢 Done | Canvas of draggable agent cards with ports and wires, mouse and key panning, and an agent pane that steers workers. Starts from the daemon's graph snapshot on each connect and loads an agent's history when its pane opens; rebuilt from the retained history against an older daemon. |
| Web dashboard canvas/SVG graph | 🟢 Done | Draggable agent cards with ports and wires on a pannable, zoomable canvas, per task and across tasks; an agent pane that loads the agent's history and steers workers; starts from the daemon's graph snapshot and goes on live over SSE. |
| Agent steering (ask, interrupt, take control) | 🟢 Done | `agent.steer` and `POST /api/agents/{id}/steer`; workers act at tool-loop boundaries; the web, TUI, and GUI agent panes and `koteli-cli agent steer` drive it; coordinators ignore steering (the call still succeeds). |
| gpui graph view in koteli-gui | 🟢 Done | The GUI draws the overview, session, and task graphs from `koteli-graph` with movable, collapsible cards, pan, keys, and an agent pane that steers workers; no zoom, and no screen-reader access (GPUI 0.2 has no accessibility API). |
| AgentNodeStore (graph state) | 🟢 Done | `koteli-graph` is one Rust model of agent nodes, sessions, and tree placement; the daemon keeps one for its whole life and serves it (`graph.snapshot`, `graph.node`, `GET /api/graph`, `/api/graph/nodes/{id}`), and the TUI, the GUI, and the dashboard start from its snapshot. The dashboard keeps its own JS fold of live events (`graph.js`), mirroring the Rust rules by hand. Kept between daemon runs in `~/.koteli/runtime/<project-hash>/agent-graph.json`, stored at shutdown ([node graph](../docs/operations/node-graph.md#the-daemons-graph)). |
| Expandable detail panels | 🟢 Done | TUI, web, and GUI cards collapse and open an agent pane. |
| Live arrow-key navigation | 🟢 Done | TUI selects with j/k and moves cards with H/J/K/L; web and GUI cards are reached with Tab, opened with Enter, and moved with arrow keys. |

## Sessions and Task Ownership

Pages: [ADR-0012](../docs/adr/0012-sessions-own-orchestration.md), [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md)

The owner's intent, verbatim in [ADR-0012](../docs/adr/0012-sessions-own-orchestration.md):
the graph is a session's orchestration, shown and controlled per session; a
task is a unit of work inside a session; only agents create tasks. Planned in
`.agents/plans/2026-10-22-session-graph.md` (S1–S3).

| Component | Status | Reality |
|-----------|--------|---------|
| Task records its session | 🟢 Done | A delegated task records its turn's conversation id as `Task.session`; `TaskSummary` carries `session` and `parent_id` (S1). |
| Children and retries inherit the session | 🟢 Done | The runtime sets a child's `parent` and its parent's session, overriding any claim; a retry keeps its task's session (S1). |
| Task lists show the session and nest child tasks | 🟢 Done | Web, TUI, GUI, and CLI lists order children after their parent through one rule (`task_tree`) and show a short session id (S1). |
| Graph per session | 🟢 Done | TUI `/graph` and Ctrl+G open the chat's session graph; the dashboard sidebar lists sessions; the overview groups agents under one root per session (S2). |
| Chat agent as the root card | 🟢 Done | A synthetic root card per session, built from the task list and the daemon's `ChatTurnStarted`/`ChatTurnEnded` events; every client shows the turn's state (S2, chat-turn events). A turn waiting for a tool approval is announced (`ChatTurnAwaiting`), so every client's root card says `waiting for approval`; only the client running the chat can answer it. |
| Steering the root (interrupt the turn, ask the chat) | 🟢 Done | TUI: Alt+i interrupts the turn, Tab goes to the chat's composer, when that TUI runs the chat. The web root card is view-only (S2). |
| Only agents create tasks | 🟢 Done | All eight human paths are removed (`submit_task` RPC, `POST /api/tasks`, dashboard `+ New`, client `submit_task`, CLI `task create`, TUI and GUI forms); old callers get guidance for one release, and `scripts/check_dependency_boundaries.py` keeps task creation out of `apps/` and `crates/client` (S3). |
| Migration guide for the removal | 🟢 Done | `docs/migrations/2026-10-session-owned-tasks.md` (S3). |
| Asking for work without a terminal | 🟢 Done | `koteli-cli ask "<prompt>"` runs one turn in the daemon's chat, in a new session, and exits when it ends; `--yes` allows delegation. |
| Reporting an asked turn's tasks | 🟢 Done | `ask` lists the tasks its turn delegated and exits 5 when one failed. Cancelling the turn (`ask --timeout`, Ctrl+C, a TUI interrupt) cancels the task it was waiting on. |
| Daemon-owned conversations every client shares | 🟢 Done | The daemon stores each conversation per project and runs every turn; a turn outlives its client and survives a restart as `interrupted` with its retry; compaction and undo happen in the daemon; unattended `wait` (24 h) and `automate` modes; several clients follow one turn, see who asked (`UserMessage`) and who answered (`PromptResolved`), and get prompts typed (`Prompt`); the TUI detaches on quit and catches up, `koteli-cli chat --resume` and `conversation list`, the GUI lists, opens, and follows conversations and answers in text (I-045 S2 to S6, [conversational agent](../docs/agents/conversational-agent.md#current-implementation); seen live in S6). The TUI's session picker lists the daemon's conversations with `awaiting you` and opens one it never had (I-046 S1); the TUI, GUI, and `koteli-cli ask --unattended` show and switch the unattended mode (I-046 S2); the TUI shows a worker's question as a question and quits while a prompt is open (I-046 S3); an automated merge-gate or worker-question answer is published as `PromptResolved` by `automation` (I-046 S4); seen live (I-046 S5): `koteli-cli ask --unattended wait` left its prompts, a fresh TUI listed the conversation `awaiting you`, opened it, allowed the delegation, answered the worker's question in text, and the task merged. The GUI on screen is UNVERIFIED (reducer tests); remote access stays designed in ADR-0015, not built. |
| Removed-path guidance | 🟢 Done | The guidance errors last one migration release: a version-pinned test in `koteli-protocol` fails at the release that ships them until it is recorded, and at the next bump lists the code to remove ([migration guide](../docs/migrations/2026-10-session-owned-tasks.md#what-was-removed-and-what-old-callers-see)). |

## Session Task List

Pages: [ADR-0018](../docs/adr/0018-session-task-list.md)

The session's own list of work, which its root writes and its user steers by talking (I-090); not the delegated task records under [Sessions and Task Ownership](#sessions-and-task-ownership).

| Component | Status | Reality |
|-----------|--------|---------|
| Session task list | ⚪ Design | [ADR-0018](../docs/adr/0018-session-task-list.md) (I-090 S1): the root writes a list of tasks with one `update_tasks` tool, kept in the session's record (`schema_version` 3) and given to every turn, done evidenced by the files it committed and the last check on them, shown by every client and steered by talking. Nothing is built: the user deferred the build (I-090 S2–S4) on 2026-12-08, after S1. Measured in S1 (2026-12-08, [parity baseline](../docs/quality/parity-baseline.md#p13-and-p14-2026-12-08)): on P13 (six asks in one message) and P14 (planned, steered, then done) no harness called a list tool in 14 runs; koteli passed both on LM Studio and Kilo, opencode, Claude Code, and pi passed both, and Codex (the hour limit) and Kilo (its model's output limit) failed P14 for reasons a list does not touch. |

## Skills

Pages: [ADR-0020](../docs/adr/0020-skills.md)

`SKILL.md` packages in the project's and the user's skill folders, which the root is shown by name and description and loads on use (I-095).

| Component | Status | Reality |
|-----------|--------|---------|
| Skills | 🟢 Done | [ADR-0020](../docs/adr/0020-skills.md) (I-095): S2 built finding skills in the user's `~/.koteli/skills/` and `~/.agents/skills/` and the project's `.agents/skills/` and `.claude/skills/` (the user's winning a name, a project's links refused, a malformed `SKILL.md` skipped and logged), the catalog in every root turn after taught memory, and the `skill` tool, a user's skill returned as the user's instruction and a project's as untrusted data; with no skill a turn is unchanged ([conversational agent](../docs/agents/conversational-agent.md#skills)). S1 measured the need: koteli read PARTIAL on P17 and P18 in 3 of 3 runs each where the five reference harnesses passed ([parity baseline](../docs/quality/parity-baseline.md#p17-and-p18-2026-12-09)). Seen informally on Kilo nemotron with this build (S4 measures): P18 PASS (127 s), `skill` called once and the user's `release` loaded, where 3 of 3 runs before S2 read PARTIAL; P17 1 of 2: run 1 PARTIAL, the catalog and tool sent (about 300 more input tokens) and `add-command` not loaded; run 2 PASS (808 s), `SKILL.md` read through `read_file` and its convention followed, a project skill's text followed as untrusted data, the first evidence on D26. S3 built `skills.list`, a turn's skill, `/skills` and `/<name>` in the TUI and `koteli-cli chat` (a client asking which skills exist first, another name answered as an unknown command), and `koteli-cli skills list` ([interaction model](../docs/agents/interaction-model.md)). Live (S4, [parity baseline](../docs/quality/parity-baseline.md#skills-live-2026-12-09)): P17 and P18 pass on LM Studio and Kilo nemotron, where S1 read PARTIAL in 3 of 3; with three unrelated skills installed P1–P10 pass in less time than the baseline, each call 322 tokens larger, and no run loads a skill; a client killed mid-turn re-attached and followed a turn that loaded a user's skill. Left as found: the TUI's `/skills` and `/<name>` not seen on a screen. |

## Extensions

Pages: [ADR-0021](../docs/adr/0021-extensions-mcp-first.md)

What the user adds to koteli's turns beyond its own tools: MCP servers first, then extensions that bundle skills, servers, and command tools (I-096).

| Component | Status | Reality |
|-----------|--------|---------|
| MCP client | 🟢 Done | [ADR-0021](../docs/adr/0021-extensions-mcp-first.md) (I-096): S2 built `[mcp_servers]` (checked at start), koteli's own stdio client (paged tool lists, a timeout, cancellation, no new dependency), and the servers a daemon runs (started on first use and kept, started again after an exit, a failed start logged and retried after a minute), their tools in root turns that grant `bash` as `mcp__<server>__<tool>`, each call confirmed unless `allow` names it, each result untrusted data labelled `mcp:<server>:<tool>`, a server given `PATH`, `HOME`, the locale, and its `env` only ([conversational agent](../docs/agents/conversational-agent.md#mcp-servers)). S1 measured the need: koteli read FAIL on P19 in 3 of 3 runs where the five reference harnesses passed ([parity baseline](../docs/quality/parity-baseline.md#p19-2026-12-09)). Seen informally on Kilo nemotron with this build (S4 measures): P19 PASS in 181 s and 21.6k tokens, `mcp__release_info__release_codename` called once and the codename written, where koteli read FAIL in 3 of 3 before S2, on Kilo after 1,860 s and 1.08M tokens of searching. S3 built `mcp.list`, `/mcp` in the TUI and `koteli-cli chat`, and `koteli-cli mcp list`, each server with its state and tools, the `/mcp` hint gone ([interaction model](../docs/agents/interaction-model.md)). Live (S4, [parity baseline](../docs/quality/parity-baseline.md#mcp-live-2026-12-10)): P19 passes on LM Studio (43 s) and Kilo nemotron (82 s), where S1 read FAIL in 3 of 3; with a server configured P1–P10 pass in less time than the baseline, each call about 108 tokens larger, and no run calls it; a client killed mid-turn re-attached and followed a turn that called a server's tool. Left as found: a server's annotations in the confirmation; the TUI's `/mcp` not seen on a screen. |
| Extensions and plugins | ⚪ Design | [ADR-0021](../docs/adr/0021-extensions-mcp-first.md) decisions 6 and 7: a folder with `koteli-extension.toml` adding skills, MCP servers, and command tools, installed by `koteli-cli extension add`, nothing running inside koteli; a project's `.mcp.json` servers read only once the user approves each. Built in a later Initiative; `/plugins` is a hint. |

## Adaptive Orchestration

Pages: [Adaptive Orchestration](../docs/core/adaptive-orchestration.md), [ADR-0013](../docs/adr/0013-adaptive-orchestration.md)

The owner's decision is quoted in the ADR.

| Component | Status | Reality |
|-----------|--------|---------|
| Task descriptor and risk model (AO1) | 🟢 Done | `Task.brief`: acceptance criteria, constraints, and a rule-based risk from writable targets; a high-risk delegation without criteria is refused; workers see the criteria. Not assessed: reversibility, external effects, ambiguous descriptions. |
| Policy engine and mode selection (AO2) | 🟡 Partial | `koteli_core::task_policy` picks Single, Small Multi-Agent, or Full Orchestrated from target count, code-graph coupling groups, and risk. An LLM gateway answers unknown coupling with groups of targets that the policy may only join. Targets that link to or name another target's path are coupled too, whatever the gateway answers. So are Python, JS/TS (relative and `@/`, `~/`, `#/` alias imports), Rust (also through other workspace crates), Go (one package, or an imported one), and C/C++ (quoted includes) targets that import each other. The gateway's and the independent review's tokens come out of the task's budget (a review's from the attempt after it), and the report counts them. `task status` and the TUI and GUI task details show each task's plan. Rust dependencies renamed in a target crate's `Cargo.toml` resolve under their new name in that crate. Java/Kotlin targets couple through imports and their package, Ruby targets through `require_relative`/`require`/`load`. A build manifest joins every target under its directory (I-083 R2), and a Rust module the index has not read (a new one) joins the targets that may declare it (I-084 S2). I-087 S3: before a chat turn's delegation becomes a task, `task_policy::delegation_refusal` refuses one file, or targets these joins make one group, naming the files and the joins that connect them; it reads the coupling the factory plans from (one function for both), and a lone directory or a paired peer's delegation is not refused; seen in linked tests. Missing: imports in other languages (C#, Scala, Swift, …), Rails autoloading, other aliases, Rust re-exports below a crate root or chained (crate-root `pub use`, glob ones by declaration, resolve). |
| Execution plans per mode (AO3) | 🟡 Partial | `koteli_core::execution_plan` compiles one step per group of coupled targets; the coordinator runs one child per step. Steps carry targets only: the steps share the task's token budget by target count (at least 16 000 each); no roles or per-step permissions, or Full Orchestrated shape. |
| Authority protocol (AO4) | 🟡 Partial | `koteli_core::authority` compiles each agent's role and typed grants (`read:`, `write:`, `execute`, `network`, `spawn:implementer`) from its task and plan; the repository enforces the file grants, and the runtime admits a child only inside its parent's authority, until the task's deadline or the agent's end, and no deeper than `[orchestration] max_depth` tasks (default 3). The implementer of a directory step holds `spawn:implementer` and hands files to sub-agents with `spawn_subtask`; handed-off files are no longer writable by the parent, an attempt starts at most `max_children_per_task` (default 4) sub-agents, each takes half of what the parent has neither spent nor given to earlier ones and the parent's loop may not spend what they took until they end and give back what they left, none outlives its parent, and an attempt that ends without a commit cancels its unfinished children (Roadmap 4.1). `approve:unverified-merge` exists and only the completion gate's human approver holds it. Missing: other `approve:` grants, A2A message grants, a chat-root authority, narrower reads, recovering an interrupted rollback that replaced a directory (an interrupted commit is undone at the next `kotelid` start, I-013 S2, including one by a chat turn rooted in a subdirectory, which stages at the project root, I-017 S2, and so is an interrupted rollback, I-037 S1; [recovery](../docs/core/repository-model.md#recovering-an-interrupted-commit-design), [subdirectory turns](../docs/core/repository-model.md#commits-staged-outside-the-project-root-design)), keeping a parent's staged sub-task work across its retry (it re-runs them). Under `kotelid` a split task lands in one commit or not at all: an implementer's sub-agents and a coordinator's steps stage their change, and the parent's one commit lands it ([one commit per split task](../docs/core/adaptive-orchestration.md#one-commit-per-split-task-design), I-012 S2, S3). |
| State deltas and evidence store (AO5) | 🟡 Partial | `koteli_core::state_delta` classifies a delegated task's journaled events into progress, critical, and evidence deltas, numbered per root by journal cursor; the delegating chat gets critical lines at once, folded routine progress at 1 Hz, a resync after a retention gap, and evidence and critical lines in the tool result. The runtime keeps each task's check results (`RuntimeSnapshot::checks`) and the report quotes them, skipped checks with their reason. `list_tasks` / `get_task` carry each task's risk, verification state, and checks, and `koteli-cli task status` and `task list`, the TUI, and the GUI show them. Missing: decision deltas, deltas to a coordinator, acknowledgments, a persistent evidence store. A task's checks survive a restart in its task record, a stopped task's too. |
| Evidence-based completion (AO6) | 🟡 Partial | `koteli_core::verification` derives `VERIFIED`, `PARTIAL`, `UNVERIFIED`, or `FAILED` per task from recorded checks (a task with sub-tasks takes the weakest of every descendant's and of its own, unless its sub-tasks took all its targets and none staged its change); the runtime logs it and the delegation report states it, warning on a high-risk merge below `VERIFIED`. Before a high-risk change below `VERIFIED` commits, the workflow's completion gate asks the human whose chat delegated it (a `merge_unverified` confirmation); a deny, a timeout, or no human to ask discards it. A split task whose sub-task fails with checks naming another step's target re-plans once: the coupled steps run as one joined sub-task while unrelated steps continue. Before a change commits, its risk is re-assessed with the files it wrote, so a directory-scoped change that writes a security-sensitive or persisted-format file is reviewed and gated as high-risk; when such a change is rejected, the task keeps the raised risk for its retry. Acceptance criteria are reviewed (not verified) by an independent model for high-risk tasks and elevated-risk tasks that state them (AO7). Criteria written as `test: <name>`, `file: <path>`, `no file: <path>`, or `pub: <file>::<item>` are checked by the system at every risk level, as a soft `Criteria` check (I-032 S2, S3; [design](../docs/core/adaptive-orchestration.md#system-checked-acceptance-criteria-design)). The independent review leaves those criteria out (I-032 S4). A check that ran out of time makes the state `UNKNOWN` (I-033 S2), a contested review finding `CONFLICT` (I-033 S3), and a merged task whose committed file changed since reads as `STALE` (I-033 S4; [design](../docs/semantic/verification-model.md#deriving-stale-conflict-and-unknown-design)). A new Rust file no module declares fails `TypeCheck`, which passed it unread (I-084 S3). Two attempts failing the same way on one model stop the retries (I-034 S2), but never for a failed test: its message's `thread '…' (<id>) panicked` differs every run, so the exact comparison misses the repeat (seen 2026-12-05, I-085 S2 live: 4 attempts); a worker past 80 % of its token budget is told once to write now (S3); a retry the time or tokens left cannot cover is refused (S4). A worker may ask its delegating human mid-task (`ask_human`): 2 questions per task, 300 s each off the deadline, recorded per attempt and shown in `task status` ([asking mid-task](../docs/core/adaptive-orchestration.md#what-exists-today), I-041 S2; seen live in S3). Missing: escalation of the mode, a typed reply from the dashboard (the GUI and `koteli-cli` answer in text since I-045 S5), and more than one re-plan (not recommended by the [design](../docs/core/adaptive-orchestration.md#re-evaluation-from-progress-and-budget-design)). A delegated task that only runs a check ("verify the workspace builds by running cargo check") writes no file, fails `files_written`, and fails its turn (exit 5) though the work it checks merged (2026-12-05, [I-084 plan](../.agents/plans/2026-12-05-i084-split-validates-its-claims.md)); since I-085 S3 a chat turn checks the project with `run_checks` instead, and live on 2026-12-05 both Kilo nemotron-3-ultra and LM Studio `qwen4-35b-a3b` picked it in auto mode for "verify the workspace builds" (no task, exit 0). |
| Full Orchestrated specialists (AO7) | 🟡 Partial | High-risk changes, and elevated-risk changes that state acceptance criteria (I-011), get an independent review after every validation check passed: the task profile's model sees only the task's words, criteria, constraints, and the changed files (never the implementer's reasoning) and rates each criterion; an unmet criterion counts only when it quotes a line of a changed file, and then sends the change back to its implementer as a soft `Review` failure. A review never raises the verification state. An optional `reviewer` profile in `agents.toml` runs the review on its own model, and the report names which model reviewed. The review adds system-written `[security]` and `[persisted format]` checks for the risk factors present. After a review found criteria unmet, the implementer's next attempt may dispute each once with a quoted line of its change (`dispute_review`, Roadmap 4.2); the system drops a dispute that quotes no line of the change, the next review sees the rest, and a finding the reviewer still grounds becomes a skipped `ReviewDispute` check quoting both sides, so the completion gate asks the delegating human of a high-risk change; an elevated-risk one merges `PARTIAL` and the check says no human is asked. Missing: specialist implementers and contexts, a model or prompt per specialist, a falsifier on its own model (I-070 S3 runs it on the review's), other conflict resolution (voting, an LLM judge, sibling sub-tasks). A resumed worker keeps the dispute state its checkpoint saved. |
| Evaluation (AO8) | 🟡 Partial | An offline benchmark of fifteen scripted scenarios runs end to end through delegation, policy, coordinator, workflow, review, gate, and re-plan, and scores outcome, mode, verification, retries, re-plans, model calls, human questions, quality, missed critical errors, and cost in money at test prices from the tokens the scripted models bill for what they were sent, checked against what they billed (`orchestration_benchmark`). Each run also counts push-backs, empty changes, outlined targets, reads of them, the lines they asked for and asked for again, and staged sub-tasks run again, and lists each outlined read's range ([signals](../docs/core/adaptive-orchestration.md#benchmark-signals), I-028 S1, I-029 S2). `koteli-cli task stats` sums the real tasks the daemon keeps: modes, failed attempts by class and check, split tasks and re-plans, parents that failed after a sub-task passed, time, and cost (I-015 S2). Each task's plan is kept in its task record, so the split-task numbers survive a restart (I-021). Task set 1 runs against the real model of a `~/.koteli` profile under a required dollar cap, as an ignored test that refuses without a profile, key, price, or budget (`orchestration_benchmark_live`, I-024 S2). Task set 2 replays six past koteli changes on checkouts of their parents with the real code graph, typecheck, and lint; one recorded run showed no long chains of coupled steps (14 of 18 plans one coupled step, splits at most 2 steps; [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2), I-024 S3); a second run agreed, held 3 of 3 push-backs, and read outlined targets 39 times, but merged nothing ([recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2), I-028). A parity runner (`scripts/parity/run.py`, I-089 S1) runs a scenario on koteli and on opencode, each in a scratch home on one model, and judges the run by what it produced (an answer's facts, the files changed, the built binary's output); its self-test proves each scenario's checks fail on the fixture and pass on a reference solution. Live on 2026-12-07, on LM Studio `qwen4-35b-a3b`, both passed P1–P3 (a question, a one-file fix, a coupled change), koteli each time slower. Twelve scenarios now exist (I-089 S2: a flag, a failing test, a rename, two changes, a follow-up turn, a check only, Python, this repository, greenfield), each judged FAIL on its fixture and PASS on its reference offline, and the runner also drives Claude Code, Codex, pi, and Kilo, each of which passed P1 on the same model. The [parity baseline](../docs/quality/parity-baseline.md) of 2026-12-07 ran P1–P12 on all six on that model, and on koteli on Kilo `nvidia/nemotron-3.5-super-vl:free` (I-089 S3): every run passed P1–P11, so those compared time and tokens only, koteli slower than the median reference on P7, P8, and P11; on P12, judged by its rubric, koteli passed, three others PARTIAL and two stopped at the hour limit. P13 and P14 (I-090 S1, 2026-12-08) add many asks in one message and a session planned, steered, then done, koteli's daemon restarted before its last turn: koteli passed both on both models, as did opencode, Claude Code, and pi, with Codex and Kilo failing P14; a batch now stops when the model server stops answering. P15 and P16 (I-093 S1) add a preference stated in one session and checked in a new one, in the same project and in another: all six passed P15 on LM Studio, and only Codex passed P16, koteli losing it in 2 of 2 runs (owner: I-093 S2). Missing: re-plan and staged-work numbers (no retry finished: the provider failed 51 of 64 attempts, then 34 of 71), trends across runs, and tuning thresholds against it. |

## Durable Execution Runtime

Pages: [Execution Runtime](../docs/core/execution-runtime.md), [ADR-0014](../docs/adr/0014-durable-execution-runtime.md)

The owner's request is quoted in the ADR.

| Component | Status | Reality |
|-----------|--------|---------|
| Lifecycle model (R1, S2b) | 🟢 Done | `LifecycleState` (in `koteli-shared`) validates ten states; the runtime drives `created`, `ready`, `running`, `waiting`, and the three endings, and publishes `AgentLifecycleChanged`. `suspended` and `resuming` are unused until S7. The TUI, GUI, and web graph cards say `waiting for sub-agents` for a waiting parent, and `koteli-cli agent inspect` prints the lifecycle. |
| Execution snapshots and store (R1, S2b) | 🟢 Done | `kotelid` saves a snapshot per lifecycle move under `~/.koteli/runtime/<project-hash>/` and removes it when the agent ends. Since I-051 S2 the next start reads leftovers as the tasks to resume, resumes each whose checkpoint is clean, and posts its end to the delegating conversation; a gate it reaches is asked in that conversation or by `koteli-cli task approve` ([ADR-0017](../docs/adr/0017-interrupted-work-resumes.md)). |
| Per-task timing (S1) | 🟢 Done | The runtime records each task's queue wait and, per attempt, its agent run, human wait, workflow time, every check's duration and timeout, and how it ended; `get_task`/`list_tasks` carry it and `koteli-cli task status` shows it. The TUI and GUI task details show the same rows. A finished task keeps its timing across a daemon restart in its task record; an interrupted one keeps its earlier attempts and the interrupted one, without that attempt's durations. |
| Validation corpus (S1) | 🟢 Done | Seven real-cargo scenarios pin `TypeCheck` and `Tests` verdicts, including the ones a stale build would get wrong (`crates/infrastructure/tests/validation_corpus.rs`). |
| Overlapping writes wait (S2a) | 🟢 Done | A queued task whose writable targets overlap a running task's (outside its own ancestry) waits for it, announced once as `TaskBlocked`. Overlap is by path only. |
| Human gate answer off the deadline (S2a) | 🟢 Done | The workflow runs on a `HumanWaitClock`; the completion gate's question is a human wait. Validation itself is still charged. |
| Unknown-event tolerance (S2b) | 🟢 Done | The typed client skips an event frame it cannot decode when its envelope is well formed, and counts it. |
| Warm validation (S3a) | 🟢 Done | `kotelid` validates in one persistent checkout and build directory per project; validations take turns, the wait is off the deadline, and the first build gets a cold limit. One slot per project. The validation corpus holds warm and cold verdicts equal. |
| Timeouts are not verdicts, slot eviction (S3b) | 🟢 Done | A timed-out check resumes in the warm slot up to twice; a soft one that never finishes is skipped with the reason, a hard one fails as unfinished; no model run is spent on either. Slots idle longer than `idle_slot_days` are deleted at start. |
| Worker change check (S4) | 🟢 Done | A writing worker under `kotelid` can run `check_change` (cargo check on its overlay, in the warm slot, five per attempt) before it finishes. Each attempt records its checks (`change_checks` in `task status`); whether they lower TypeCheck failures needs real-model runs to read off. |
| Concurrent safe tool calls (S5) | 🟢 Done | Consecutive `Shared` calls (reads, searches, web, delegations) run together, at most 8; others run alone. Workers batch only while unsteered. Delegation progress carries its call id; gate questions are asked one at a time; the CLI labels each progress line with its task. |
| Ordered plan steps (S6) | 🟢 Done | Since I-051 S4b, coupled targets split into steps by call direction (cycles kept whole); a step waits for the steps it calls into, builds on their staged changes, and defers its hard checks to the split task's combined validation when later steps wait for it; the plan shows `after` ([design](../docs/core/adaptive-orchestration.md#ordered-plan-steps-design)). |
| Tasks survive a restart (S7a) | 🟢 Done | `kotelid` records each task under `~/.koteli/runtime/<project-hash>/tasks/`; the next start lists unfinished ones as failed, interrupted (`task retry` runs them again), and the newest 200 finished ones with their checks, timing, and plan (I-021). The event journal is kept separately. |
| Resume an interrupted worker (S7b) | 🟢 Done | Code workers under `kotelid` checkpoint after each completed turn; `task retry` resumes an interrupted one when its edited files are unchanged, else starts over and says why. Coordinators re-plan; a model or tool call in flight at the stop runs again. Agents are still in-memory futures between turns (no execution slices). |
| Input messages, deduplication, async tool dispatch, mailboxes, distributed runtime | 🟡 Partial | I-059 S4a: deduplication: a request with an `idempotency_key` (`chat.agent.start`, `conversation.send`, `peer.run_task`) runs once; repeats get the first answer, kept 24 h in `idempotency.jsonl` across restarts. I-059 S4b: mailboxes: steering asks are kept with the task's checkpoint and reach the worker a retry resumes after a restart, none lost or repeated. I-059 S4c: async tool dispatch: `check_change {"wait": false}` builds in the background, its result joins a later turn, and an answer waits for a running check. I-072 S2: `ask_human {"wait": false}`: the worker works on and the answer joins a later turn. I-072 S3: `interrupt` and `take_control` are kept in `<task>.control.json` and a resumed worker starts paused or controlled; a question asked without waiting and lost to a restart is noted to the resumed worker. Missing: `spawn_subtask` without waiting, a distributed runtime. |

## Workflow Pipeline

Pages: [Workflow](../docs/core/workflow.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Task creation + scheduling | 🟢 Done | Full lifecycle: create → queue → dispatch → spawn → execute → complete/fail. |
| Repository snapshot | 🟢 Done | `FilesystemRepository::snapshot()` works. |
| LLM-based AI Think | 🟢 Done | Task execution uses the configured `SamplingBackend`; the `mock` selector uses deterministic `OfflineBackend`. |
| Validation pipeline | 🟢 Done | `CommandValidationPipeline` materializes the exact proposal and runs UTF-8, Cargo check, Clippy, source policy, tests, and an explicit limited semantic policy. `BaselineValidationPipeline` truthfully reports unavailable commands as skipped. Every Cargo check selects the whole workspace (`--workspace`, I-085 S1), so a member a root package does not depend on is compiled, linted, and tested ([current checks](../docs/core/workflow.md#current-checks)). A test that also fails without the change does not fail it: `Tests` (with `--no-fail-fast`) compares its failed tests by target with a run on the project without the change (I-085 S2). |
| Commit proposal + merge | 🟢 Done | `WorkflowDriver` validates and commits a task's change, and the runtime publishes `CommitAccepted`. `ChangeProposed` and `CommitRejected` are declared without a producer by decision: the task's checks carry a rejection, and a `CommitRejected` would name a commit that never happened ([event system](../docs/core/event-system.md), [consistency model](../docs/core/consistency-model.md); user, I-038 S3, 2026-11-19: "Done, events declared-only"). A change whose written file moved on is merged by line onto the new version and validated again (`rebased`, I-036 S3), or, when it cannot be merged, fails the retryable `writes_unchanged` check and starts over (S2) ([design](../docs/core/consistency-model.md#commit-conflict-resolution-design)). A worker's attempt that wrote no file gets one push-back, then fails a soft `files_written` check and retries; it is never committed or reported merged ([design](../docs/core/workflow.md#an-attempt-that-wrote-no-file-design), I-025 S2; seen live in S3). |
| Rollback | 🟢 Done | A commit that fails part-way restores every file it changed, and `Repository::rollback` restores a snapshot's scope ([repository model](../docs/core/repository-model.md#snapshot-and-rollback)). The task workflow never rolls back a merged commit, and `RollbackInitiated` is declared but never published. |
| Container sandbox | 🟢 Done | The `bash` tool can run in an OCI container (`[agent_shell].mode = "oci"`, see `docs/core/security-model.md`); with `[validation] sandbox = "oci"` so do validation's cargo checks (I-019 S2); and so does a worker's `check_change` (S3). Repository operations stay on the host by the user's decision (I-051 S5, 2026-11-25): they are in-process file operations behind the path policy and run no project code, while everything that does runs in the container ([design](../docs/core/security-model.md#validation-in-a-container-design)). |

## Scheduler

Pages: [Scheduler](../docs/core/scheduler.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Basic priority queue | 🟢 Done | Tasks scheduled by priority order. |
| Dependency-aware scheduling | 🟢 Done | `TaskBlocked` event when deps not met, auto-dispatch when deps complete. |
| Parallel execution | 🟢 Done | `dispatch_pending` (`crates/core/src/runtime/dispatch.rs`) starts every ready task up to the global limit (`workers`, default 5, or `kotelid --workers`); a task whose targets overlap a running writer's waits, and an orchestration parent yields its slot to its children ([scheduler](../docs/core/scheduler.md)). Checked by I-038 S2: the scheduler's tests (the limit holds a second task until the first yields) and runtime tests with two and three tasks running at once pass. Domain limits and deadline scoring are deferred (release scope). |
| Semantic conflict detection in scheduler | 🟡 Partial | I-056 S2: tasks on one file run together when the definitions their descriptions name there are disjoint, else wait. Missing: dependents of locked definitions, non-Rust definitions, locks the worker discovers. |
| Domain resource limits | 🟡 Partial | I-057 S2: a task's domain is its first target's area; `[scheduler] domain_limit` and `[scheduler.domains]` cap running tasks per domain, a full domain's task waits. I-073 S2: `[scheduler.spend]` caps a domain's tokens or dollars over a window, and a spent domain refuses new delegations. I-073 S3: `[scheduler.named_domains]` names domains by path prefix, and every limit uses the name. Missing: counting a running attempt before it ends. |
| Complex priority scoring (deadline urgency, depth, etc.) | 🟡 Partial | I-057 S3: the queue runs by a score of priority, waiting, depth, dependents, risk, and deadline parts, shown in `task status`. Missing: tunable or learned weights, cost-aware scoring. |
| Deadlock detection | 🟡 Partial | I-057 S4: a wait-for graph (write, domain, dependency waits) shown by `koteli-cli task waits`, and a guard that fails a cycle's youngest task; proven by unit tests only, since no cycle can form among scheduled tasks. Missing: waits outside the scheduler (staging, human approvals). |

## Consistency Model

Pages: [Consistency model](../docs/core/consistency-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| File-level snapshot isolation | 🟡 Partial | Workers have private write overlays and original-content hashes. A task worker under `kotelid` reads one version per model turn: a task's or a chat turn's commit first pins the versions it replaces into running task workers' overlays, and each worker drops its pins before its next turn ([stable snapshot reads](../docs/core/consistency-model.md#current-behavior)); a chat turn's commit also sends the stale-read notice (`TaskStaleByChat`, `chat_stale` in `task status`). A daemon chat undo pins and notifies the same way (I-009); outside edits are still read live. A task worker's commit fails a retryable `reads_unchanged` check when a file it read and left unchanged moved on, so stale reads are detected, not prevented, and the retry continues the attempt from its checkpoint when nothing else failed; pins across a whole attempt and rebase are not implemented. The TUI and GUI task details list chat stale reads in each attempt's line, as `koteli-cli task status` does. A chat turn's change is checked against the version of the file the turn last read, so a rewrite from a stale read conflicts instead of erasing a newer edit. |
| Semantic locking | 🟡 Partial | I-056 S2: in-memory definition locks from a task's description (`DefinitionLocks`), held while it runs. Missing: locks on read definitions, lock upgrades, persisted locks. |
| MVCC semantics with rebase | 🟡 Partial | I-056 S3: each attempt records the world version it read; a rebase names the versions it crossed (`read at world vM, merged onto vK`), shown in `task status` and kept as evidence. Missing: snapshot reads at a world version, rebase of reads, multi-version storage. |
| Consistency levels (Strong/Eventual/Causal) | 🟡 Partial | I-056 S4: `[consistency] level` (`causal` default, `strong`, `eventual`) and a profile override decide how a moved written file is committed. Missing: levels for reads, chat-turn commits, distributed meaning. |

## Event System

Pages: [Event system](../docs/core/event-system.md)

| Component | Status | Reality |
|-----------|--------|---------|
| EventBus (in-process broadcast) | 🟢 Done | Bounded cursor journal plus observational broadcasts. |
| EventRecord with timestamp + reasoning | 🟢 Done | Each record carries its id, timestamp, agent, optional reasoning, and parent event. Where records are kept is the journal row below. |
| TCP/SSE event streaming | 🟢 Done | Cursor frames, retained replay, explicit gaps, and snapshot-resync contract. |
| Application event service | 🟢 Done | Connection-owned filtered subscriptions; no global socket fan-out registry. |
| In-process event filters | 🟢 Done | Exact/task/agent/failure filters are observational; runtime correctness uses reliable outcomes. |
| Durable or distributed event journal | 🟡 Partial | `kotelid` journals events in JSON Lines segments under the project's runtime directory, with memory as a 4096-record cache: cursors continue across a restart, `trace` and replay reach events from before it, retention by age and size, known secrets masked before storing or sending, owner-only files, one daemon per journal ([durable journal](../docs/core/event-system.md#durable-journal)); a failed append is counted on `GET /metrics` (I-038 S1); a task or agent lookup whose records left the cache reads only the segments since its creation, on a blocking thread (I-039 S2; a task from before a restart still reads every segment). Missing: distributed or shared journals ([ADR-0001](../docs/adr/0001-event-driven-runtime.md)). |

## Repository

Pages: [Repository model](../docs/core/repository-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `FilesystemRepository` | 🟢 Done | Working with read/write/snapshot/rollback. |
| `InMemoryRepository` | 🟢 Done | Used by volatile self-contained paths and tests. |
| Per-worker write overlay | 🟢 Done | `WorkspaceRepository` keeps tool writes private until validation and workflow commit. |
| Tree store | 🟢 Done | Content-addressed blob store with path→hash mapping. `kotelid` keeps it under `~/.koteli/runtime/<hash of the root>/store/`, and a runtime without a home in a temporary directory, so a chat turn, a daemon chat undo, or a task leaves no store in the project (I-016 S2, I-017 S3; [repository model](../docs/core/repository-model.md#filesystemrepository)). A runtime without a daemon (`koteli-cli chat`) commits an undo through a store under its temporary directory. Only a commit's staging directory appears in the project, while it runs, under the project root, wherever the turn is rooted; every chat turn and chat undo uses the project's store (I-017 S2, S3). Stores older builds wrote under the hash of a subdirectory are no longer read and stay. The store is never cleaned up. |

## Observability

Pages: [Observability](../docs/operations/observability.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `tracing` spans + structured logging | 🟢 Done | Structured INFO/WARN/ERROR log events (`tracing` macros) at key lifecycle points; no code opens a span (I-042 S1 found none). |
| Daemon HTTP dashboard | 🟢 Done | SPA with session list, task list + detail, and the agent canvas; no task creation (ADR-0012). |
| Agent tree visualization | 🟢 Done | The TUI, web, and GUI render live per-session and per-task node graphs; every client starts from the daemon's canonical graph; a full graph drops finished agents first; the dashboard canvas works by keyboard in tree order and announces workers that need a human. The GUI canvas is not exposed to screen readers (GPUI 0.2 has no accessibility API). |
| Per-agent metrics (tokens, latency, etc.) | 🟢 Done | The TUI, web, and GUI graphs show each agent's model calls, tokens, model, and run time from `LLMCallCompleted` and `AIThinkCompleted` ([node graph](../docs/operations/node-graph.md#agent-metrics)). `graph.node` and `GET /api/graph/nodes/{id}` return one agent's metrics with its timeline. `GET /metrics` sums the tasks' calls and tokens, counts chat turns' own calls and tokens, and counts agents by state, with no per-agent series. |
| Reasoning log viewer | 🟡 Partial | CLI trace and TUI task/graph surfaces expose selected event reasoning; there is no dedicated queryable reasoning-log product. |
| Distributed tracing (OpenTelemetry) | 🟡 Partial | With `[telemetry] otlp_endpoint` (or `OTEL_EXPORTER_OTLP_ENDPOINT`) set, `kotelid` exports each chat turn's delegated tasks as one OTLP/HTTP JSON trace of nested spans (turn, task, attempt, agent, model and tool calls, workflow, checks), built from the journal with allowlisted attributes, bounded, and counted on `GET /metrics` ([trace export](../docs/operations/observability.md#trace-export), I-042 S2), and seen received by a live OpenTelemetry Collector ([live check](../docs/operations/observability.md#live-check-2026-11-19), I-042 S3). Missing: traces across hosts, OpenTelemetry metrics and logs. |
| Prometheus/metrics endpoint | 🟢 Done | `kotelid` serves `GET /metrics` (Prometheus text format, bearer token): uptime, events, subscribers, tasks by state, the tasks' model calls, tool calls, tokens and cost, chat turns' own calls and tokens, and agents by state ([observability](../docs/operations/observability.md#metrics-endpoint)). Histograms of the tasks' queue waits, agent runs, workflows, and checks; task and chat calls and tokens per model. Chat turns timed by outcome. Chat totals and turn times restart at zero with the daemon. The journal's failed appends (I-038 S1). Checked by I-038 S2: a scratch daemon's scrape serves every family the page documents (21; the two cost families only with prices, as documented and tested). The page's "Metrics Collection" list is Future and no row tracks it. |

## Security Model

Pages: [Security model](../docs/core/security-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Tool permissions (read/write) | 🟢 Done | `ToolPermissions` on `Task`, enforced by application-owned capability wrapping, permission-specific worker context/tools, and repository checks. |
| Sandbox isolation (temp dir) | 🟡 Partial | Workers use an in-memory write overlay with file/capability scope enforcement; this is not OS-, temp-directory-, worktree-, or container-level isolation. |
| Sandbox (container) | 🟢 Done | OCI isolation covers `bash` (`[agent_shell].mode = "oci"`) and, with `[validation] sandbox = "oci"`, validation's cargo checks and `check_change` (I-019 S2, S3). Seen working under rootful Docker (I-023 S1) and rootless Podman 6.2 (I-051 S5). Repository operations stay on the host by decision (no project code runs in them). |
| Sandbox (Firecracker microVM) | 🟡 Partial | I-058 S3: `[validation] sandbox = "firecracker"` runs each cargo check in a microVM booted from the user's kernel and rootfs, refused at start with each missing piece named. Missing: a real microVM run seen (no KVM on the build host), a provided rootfs, the agent shell in a microVM. |
| Capability-based agent permissions | 🟢 Done | `CapabilityEnforcer` wraps worker overlays, denies empty grants by default, and checks proposal actions according to task file scopes. |
| Signed capability grants | 🟡 Partial | I-058 S2: each worker's grants are signed by the node (keyed BLAKE3) and verified before each write; `KOTELI_GRANT` reaches host-run checks, redacted from output; `koteli-cli grant check`. Missing: public-key signatures for other nodes, grants in the OCI sandbox, revocation before expiry. |
| Remote sessions (per-client tokens, remote listener) | 🟢 Done | A user's clients on another machine connect to their daemon ([ADR-0016](../docs/adr/0016-remote-daemon-clients.md)): `koteli-cli pair` issues a named, expiring client token kept as a hash, `koteli-cli clients` lists and revokes them and a revoked or expired token's connections close (I-047 S2); `koteli-cli remote add` stores a daemon and `--daemon` / `KOTELI_DAEMON` on `koteli-cli`, `koteli`, and `koteli-gui` connects to it, through a loopback forward (S3) or the opt-in `[remote]` TLS 1.3 listener with a pinned certificate fingerprint, client tokens only, at most `max_clients` distinct tokens (S4); clients name the token on another client's message and answer (S5). Seen live from a client in its own network namespace over TLS and `ssh -L`, answering a waiting prompt and refused after revocation (S6; [remote daemons](../docs/agents/interaction-model.md#remote-daemons)). Not built: the dashboard over the remote path and multi-user identities (non-goals). |
| Audit trail (security events) | 🟡 Partial | Denials and human-mediated allows are journaled as `SecurityDecision` events and listed by `koteli-cli audit` ([audit trail](../docs/core/security-model.md#audit-trail)), including a daemon chat turn's shell or command tool refused by policy (`shell_policy`, I-008 S1), a command tool value it refuses (`command_value`, I-008 S2), and an agent-supplied path a file tool or `bash` workdir refuses (`project_path`, I-008 S3). Missing: retention longer than the journal's, a per-task cap on repeated denials, tamper evidence, and authenticated approver identity. A daemon chat turn's file-tool path refused through a link is recorded (I-014 S2), and so are the file-tool refusals in a `workspace.*` workspace a daemon client opens (I-020 S1). |

## MCP / Distributed Protocol

Pages: [MCP architecture](../docs/mcp/architecture.md)

| Component | Status | Reality |
|-----------|--------|---------|
| MCP Node hierarchy (NodeId/Rank) | 🟡 Partial | I-058 S2: each daemon has a node id and `[node] rank` in `~/.koteli/node.json`, shown by `koteli-cli status`. Missing: a hierarchy of nodes, rank-based routing. |
| Signed Capability/CapabilityGrant | 🟡 Partial | I-058 S2: `SignedGrant` (node, agent, task, grants, expiry, MAC), verified by its node; see Security Model. Missing: grants verified by another node. |
| A2A peer connections | 🟡 Partial | I-059 S2: two daemons pair (`pair --peer`, `peer add`); one asks the other to run a coding task (`peer run`), Ed25519-signed and replay-protected, the key bound to the token on first use; the peer runs it through its own pipeline and answers the report. I-059 S3: it reads that task and its events. I-064 S1: peers on other machines over the TLS listener with a pinned fingerprint; a non-loopback peer without one is refused. Missing: more than two nodes. |
| Log Store (distributed) | 🟡 Partial | I-059 S3: a paired peer reads the journal records about the tasks it asked for, from a cursor (`peer events`), and their state (`peer task`), signed and checked as `peer run`. I-064 S2: `peer events --follow` keeps printing new records by reading from the last cursor every 2 s. Missing: a log store shared across more than two nodes; a server-pushed stream. |
| Log-driven context assembly | 🟡 Partial | I-059 S3: each worker attempt gets a `Recent events` block about its target files from the journal (other tasks' writes and outcomes, security decisions, conflicts; 10 lines, 1.5 KiB). I-062 S3: chat turns get the recent events about the files their message names. I-065: the policy gateway gets them too (the coordinator calls no model; reviewers get memory and world facts, not recent events). I-068: reviewers get them too. Missing: events about files the task only reads. |

## Daemon (kotelid)

Pages: [Interaction model](../docs/agents/interaction-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| TCP IPC protocol | 🟢 Done | Versioned length-prefixed JSON frames with bounded bodies and typed methods/results. |
| HTTP REST + SSE | 🟢 Done | Axum server on `--http-port`. |
| TCP listener + connection handler | 🟢 Done | Focused connection/dispatch/chat/subscription/response adapters. |
| Task/agent listing RPCs | 🟢 Done | Calls immutable application services. |
| Cancel/retry (TCP + HTTP) | 🟢 Done | Sends real CancelTask / re-submit. |
| SSE event stream | 🟢 Done | Cursor replay, Last-Event-ID, and explicit resync gaps. |
| Event subscriptions | 🟢 Done | Connection-owned streams; no global SubscriberRegistry. |
| Event filtering | 🟢 Done | Application-owned all/task/agent filters. |
| Real LLM agent execution | 🟢 Done | Uses the configured `SamplingBackend`; `OfflineBackend` completes locally when the `mock` provider is selected. |
| Config loading | 🟢 Done | Strict application resolver, CLI/file/env precedence; no model until one is set up, `mock` only when named (I-088 S1; seen live on LM Studio and Kilo, S3). |
| Endpoint discovery | 🟢 Done | Each daemon writes its record atomically to `~/.koteli/runtime/<project-hash>/daemon.json` and the user-wide `~/.koteli/daemon.json`, nothing into the project (I-016 S3); clients take the records whose project root holds their directory, nearest first, then an older daemon's `.koteli/daemon.json`, the user record, and the default; legacy reads and instance-safe cleanup ([endpoint discovery](../docs/agents/interaction-model.md#endpoint-discovery)). |
| Typed client strictness | 🟢 Done | Complete endpoints are retained for every socket; mismatched IDs/types/versions/results and disconnects are explicit errors. An event variant the client does not know is skipped and counted, not an error (S2b). |
| Chat turns | 🟢 Done | CLI, TUI, and GUI turns run in the daemon with its tools; one turn per conversation at a time (ADR-0005). |
| Project instructions | 🟢 Done | A daemon turn sends the project root's `AGENTS.md` ahead of the conversation on every model call, as untrusted data (at most 32 KiB, no links, not stored in the transcript); `/init` writes a starting file (I-016 S5; [project instructions](../docs/agents/conversational-agent.md#project-instructions)). A delegated task's code workers receive the task repository's file through the same loader, after the task on every call and never in a checkpoint (I-018 S1; [worker agent](../docs/agents/worker-agent.md#boundaries)); the independent reviewer receives it after the change it reviews, read for each review (I-018 S2). |
| Code search in a turn (`grep_code`) | 🟡 Partial | A turn's and a worker's `grep_code` (`RepositoryGrepCode`) matches a regular expression line by line in the project's files, at most `max_results` (30) matches, narrowed by an optional `path_glob` ([tool contracts](../docs/agents/conversational-agent.md#built-in-tool-contracts)). Missing: it reads only the first 100 files of the project's sorted listing (`MAX_GREP_FILES`) and answers "No matches found across 100 files" without saying it stopped there. In the [parity baseline](../docs/quality/parity-baseline.md)'s P11, this repository at about 1,000 files, a turn's 11 searches saw only `.agents/`, and the model went on with `bash grep`: 22 model calls and 374,673 tokens, where opencode's `grep` searched the whole tree and needed 5 calls; in a second run, a search narrowed to `crates/**/*.rs` read the first 100 of its matches (`crates/agents/` and part of `crates/application/`), never `crates/core/`, and the answer named the worker's stall watch instead of the chat turn's guard in `crates/core/` (FAIL) (I-089 S3). |
| Chat → task delegation | 🟢 Done | `run_coding_task` submits a scoped coding task, streams its progress into the turn as display-only `ToolProgress` lines, and returns its outcome (ADR-0006). |
| HTTP origin guard | 🟢 Done | Non-loopback `Host` or foreign `Origin` is refused with 403; no CORS headers. |
| Authentication | 🟢 Done | A per-start client token readable by the daemon's user only; TCP connections authenticate first, HTTP takes a bearer token or a session cookie from a `koteli dashboard` link (ADR-0009). |
| Rate limiting | 🟢 Done | At most 64 TCP connections wait to authenticate, and 64 HTTP connections that have not made an authenticated request; on each listener a new one closes the oldest, and `GET /metrics` counts it per listener ([daemon throttling](../docs/core/security-model.md#daemon-throttling)). By the [design's decisions](../docs/core/security-model.md#daemon-throttling-design), the defaults are fixed with no config key until someone needs another value, authenticated connections are not capped, and there is no per-connection request rate; a need for one reopens the row (user, I-038 S3, 2026-11-19: "Done"). |

## CLI (koteli-cli)

Pages: [Interaction model](../docs/agents/interaction-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| `koteli-cli` (default — chat) | 🟢 Done | Opens interactive chat on the picked model; with none, its banner says so and it exits 3 with how to set one up (I-088 S1, S2). |
| `koteli-cli chat` (explicit) | 🟢 Done | Interactive session that reads prompts line by line from stdin, on a runtime in the CLI's own process. |
| `koteli-cli task list/status/cancel/retry` | 🟢 Done | Typed gateway operations with validated IDs and text/JSON output. |
| `koteli-cli config/trace` | 🟢 Done | Strict config plus text/JSON or NDJSON contracts. |
| `koteli-cli agent list/kill` | 🟢 Done | Typed daemon operations. |
| `/undo` command | 🟡 Partial | The TUI takes back the last daemon turn (files through `chat_agent.undo`, then the transcript); `koteli-cli chat` has `/undo` too (files, then history); undo records survive a daemon restart under `~/.koteli/runtime/<project-hash>/undo/` (not for `koteli-cli chat`, whose in-process daemon has no koteli home and whose conversation id is new per process). |
| `koteli-cli agent inspect` | 🟢 Done | Prints the agent's card and timeline from the daemon's graph (`graph.node`); `--output json` gives the detail unchanged; an agent the graph does not hold exits 2. |

## Compaction

Pages: [Chat compaction](../docs/architecture/smart-compaction.md)

| Component | Status | Reality |
|-----------|--------|---------|
| Production chat compaction | 🟢 Done | Whole-turn split, token estimate, LLM summary, shrink check, structured local fallback, versioned archive, and transactional message/index persist. |
| Compaction prototypes | 🟢 Done | Removed: uncalled crusher, router, CCR, offload, auto-tune, progressive, skeleton, and related experimental modules are absent from production. |
| Cross-package bounded chat streaming | 🟢 Done | Core/client/provider/agent/application/CLI/TUI chat events and deltas use bounded channels; GUI EventFrame forwarding now uses a 256-item channel and retains at most 200 event lines. |

## TUI (koteli)

Pages: [Interaction model](../docs/agents/interaction-model.md)

| Component | Status | Reality |
|-----------|--------|---------|
| State/effect ownership | 🟢 Done | Grouped App state and reducer tests cover disconnected/manual/task/graph input without a terminal or daemon. |
| Daemon connect + subscribe | 🟢 Done | Bounded owned command/result service; task/event/chat connections retain the active full endpoint. |
| Task list view | 🟢 Done | Table with ID, session, description, kind, state, verification state, and created time; children sit under their parent. |
| Task detail view | 🟢 Done | Info pane + 100-event log. |
| Chat mode | 🟢 Done | Conversation pane + collapsible tool log; once the session has agents, tabs above the composer show one agent's timeline in the transcript's place ([node graph](../docs/operations/node-graph.md#tui-koteli)). |
| Node graph view (`Mode::Graph`) | 🟢 Done | Per-session, per-task, and overview graphs started from the daemon's graph snapshot, with an agent pane that loads the agent's history and steers workers. |
| Session persistence | 🟢 Done | Versioned dual-read migration, multi-file transactions, Windows atomic replacement, and startup recovery fixtures. |
| Shell ownership | 🟢 Done | Bounded input queue and retained/joined PTY workers. |
| IDE layout (terminal pane, sidebar) | 🟢 Done | The shell opens as a bottom terminal pane and `Ctrl+B` a right sidebar with Files and Changes (diff) tabs over the opened directory, behind draggable line separators; split panes are divided the same way. Sizes and visibility are not kept between runs. |
| Chat render/domain split | 🟢 Done | Transcript/tool caches, overlay/detail/input geometry, and workspace tab/pane hit areas live in `RenderState`; session and shell views use immutable snapshots. |
| Phase 10 interactive matrix | 🟢 Done | The three explicit Windows ConPTY scenarios start on chat and pass (2026-09-23). |
| Automatic compaction | 🟢 Done | Cuts to half its trigger, so it is not due again on the next turn, and is skipped with a one-time notice when the request's fixed part leaves compaction nothing to gain. |
| Project chat settings | 🟢 Done | `allow_destructive` applies from `~/.koteli/koteli.toml`, the project's shared `.koteli/koteli.toml` (which may only set it false; a true there is ignored with a notice), and the personal `.koteli/koteli.local.toml`, where "allow for this directory" writes; `/init` writes `.koteli/.gitignore` (I-016 S7; [configuration levels](../docs/architecture/configuration.md#configuration-levels)). `koteli-cli config show` names the file each key came from and what a file sets that does not apply (I-022 S1). |
| Keyboard navigation | 🟢 Done | In the task views: j/k or arrows, Enter, Esc (back to chat), r, c or Delete, t, g (graph), q. |
| Auto-refresh | 🟢 Done | 5-second timer. |
| Per-chat model and thinking level | 🟢 Done | `chat_agent.start` takes `model_profile` (another profile's model answers, the role's tools and prompt stay) and `reasoning_effort`, checked against the answering profile's `reasoning` list in `agents.toml` (I-043 S1; [design](../docs/agents/conversational-agent.md#choosing-the-model-and-thinking-level)). The OpenAI-compatible, Anthropic, and Gemini adapters send the level in their documented shape, nothing for `off` (S2; live provider calls UNVERIFIED). The TUI's `/models` pane (also `/effort`, `/variants`) picks the model with `↑`/`↓` and the level with `←`/`→`, saves the choice with the session, and shows `model · level` in the input title and turn footers; a daemon from before I-043 gets a notice instead (S3; [interaction model](../docs/agents/interaction-model.md)). The GUI and `koteli-cli chat` offer no choice (I-043 non-goals). |

---

## Release scope

Pages: [Release](../docs/operations/release.md)

The pre-release ([release milestones](../docs/operations/release.md#release-milestones))
waits on every Design, Not Yet Documented, and Partial row above reaching
Done, unless the row is listed below. A row, or part of a Partial row's "Missing" list, is deferred
past the official release only when the user approves it. The approval is
recorded here with its reason. Deferring a row does not change its class: it
stays Design or Partial and describes what exists.

The scope below was approved by the user on 2026-11-19. Rows not named here
are in pre-release scope with everything their Reality says is missing.

**Taken back into pre-release scope by the user on 2026-11-24** (after I-050
S3, "these still cant create tag, there are so many important feature left"):
semantic memory and the Semantic World (the [Memory](#memory) and
[Semantic World](#semantic-world) rows, the general Context Compiler), more
agent roles (Domain Lead, Reviewer / Planner / Tester agents, the generic
root hierarchy, and domain resource limits with them), smarter routing and
cost (every missing part of the [Model Router](#model-router) rows), and
runtime robustness (resuming from execution snapshots, ordered plan steps,
the runtime suspending agents, repository operations in a container, and
Podman). Their rows below no longer list them as deferred.

**Taken back into alpha scope by the user on 2026-11-26** ("still so many
design and not documented feature left. these have to partial implementation
for alpha release. it must needed behavior for this harness runtime"): every
Design and Not Yet Documented row gets at least a partial, single-process
build seen live. The user chose all four areas: Scheduler + domains (domain
resource limits, complex priority scoring, deadlock detection); Semantic
World core (world versions, blocks and entities, evidence, causal graph,
cognitive transactions, memory beyond the project memory); Consistency +
interaction routing (semantic locking, scheduler conflict detection, MVCC
rebase, consistency levels, deterministic interaction routing); Security +
distributed (signed capability grants, Firecracker sandbox, the MCP /
Distributed Protocol rows, durable input messages, deduplication, mailboxes).
The table below records the 2026-11-19 deferrals this replaces; a row leaves
it as its Initiative builds it.

**Kept in pre-release scope by the user on 2026-11-28** (after I-071 S1
found 14 Partial rows whose missing parts no deferral covers; the user chose
to build all four groups): the Semantic World depth (the [Memory](#memory)
and [Semantic World](#semantic-world) rows, the Context Compiler's `STALE`),
routing and hierarchy (the Root Coordinator, interaction routing's scopes
and interruption, the [Model Router](#model-router) rows), the durable
runtime's other tools without waiting and steering across a restart, and
domain limits on cost or tokens. None of their missing parts is deferred.

**Whole rows deferred**: none since 2026-11-28 (I-071 S2). The 2026-11-19
deferrals of whole rows, replaced on 2026-11-26 as above, all received a
partial build; with the user's approval (I-071 S1) their remaining parts
moved to the table below with refreshed reasons, so what each row already
does is in pre-release scope.

**Partial rows whose missing parts are deferred**: what each row already
does is the pre-release scope, and the rest of its Reality is deferred.

| Row | Section | Deferred |
|-----|---------|----------|
| Dependency Graph | [Semantic Analysis](#semantic-analysis) | `#[path]` and macro- or `cfg`-made modules. |
| Call Graph | [Semantic Analysis](#semantic-analysis) | Type resolution. |
| Impact Analysis Engine | [Semantic Analysis](#semantic-analysis) | Transitive and symbol-level impact, `invalid` and `affected plan` branches (stretch: transitive impact). |
| Policy engine and mode selection (AO2) | [Adaptive Orchestration](#adaptive-orchestration) | Imports in other languages, aliases, and Rust re-exports it misses. |
| Execution plans per mode (AO3) | [Adaptive Orchestration](#adaptive-orchestration) | Roles, per-step permissions, the Full Orchestrated shape. |
| Authority protocol (AO4) | [Adaptive Orchestration](#adaptive-orchestration) | Everything still missing. Keeping a parent's staged sub-task work across its retry: in two real-model runs no sub-task passed (0 of 12 parents failed after one did), so the work it would save is UNVERIFIED and a retry re-runs its sub-tasks; deferred by the user 2026-11-19 (I-039 S3). Recovering an interrupted rollback is built (I-037 S1), except one that replaced a directory. |
| State deltas and evidence store (AO5) | [Adaptive Orchestration](#adaptive-orchestration) | Decision deltas, deltas to a coordinator, acknowledgments, a persistent evidence store. |
| Evidence-based completion (AO6) | [Adaptive Orchestration](#adaptive-orchestration) | Escalation of the mode, asking a human mid-task (stretch; built by I-041 S2, and a typed reply from the GUI and `koteli-cli` by I-045 S5, except from the dashboard), more re-plans. |
| Full Orchestrated specialists (AO7) | [Adaptive Orchestration](#adaptive-orchestration) | Specialists, a falsifier on its own model (I-070 S3 runs it on the review's), other conflict resolution. |
| Evaluation (AO8) | [Adaptive Orchestration](#adaptive-orchestration) | Re-plan and staged-work numbers, trends, threshold tuning. |
| File-level snapshot isolation | [Consistency Model](#consistency-model) | Pins across a whole attempt, and outside edits read live. |
| Durable or distributed event journal | [Event System](#event-system) | Distributed or shared journals only. |
| Reasoning log viewer | [Observability](#observability) | A dedicated queryable product. |
| Sandbox isolation (temp dir) | [Security Model](#security-model) | OS-level isolation, which the container row covers. |
| Audit trail (security events) | [Security Model](#security-model) | Tamper evidence and authenticated approver identity; retention longer than the journal's and a per-task cap on repeated denials, which their [design](../docs/core/security-model.md#audit-trail) builds on a request or on denial loops showing, and neither has (the local journals hold no `SecurityDecision`), deferred by the user 2026-11-19 (I-039 S3). |
| `/undo` command | [CLI (koteli-cli)](#cli-koteli-cli) | Undo records for `koteli-cli chat` across processes. |
| Semantic conflict detection in scheduler | [Scheduler](#scheduler) | Dependents of locked definitions, non-Rust definitions, locks the worker discovers: they need a deeper semantic index than definitions named in a task's description. |
| Complex priority scoring (deadline urgency, depth, etc.) | [Scheduler](#scheduler) | Tunable or learned weights, cost-aware scoring: agents create every task (ADR-0012), so weights have no workload to be tuned on. |
| Deadlock detection | [Scheduler](#scheduler) | Waits outside the scheduler (staging, human approvals): each already ends at its own timeout. |
| Semantic locking | [Consistency Model](#consistency-model) | Locks on read definitions, lock upgrades, persisted locks: they need the deeper semantic index. |
| MVCC semantics with rebase | [Consistency Model](#consistency-model) | Snapshot reads at a world version, rebase of reads, multi-version storage: a moved written file is merged at commit (I-036, I-056), which covers a single process. |
| Consistency levels (Strong/Eventual/Causal) | [Consistency Model](#consistency-model) | Levels for reads, chat-turn commits, distributed meaning: only matter for a distributed runtime. |
| Distributed tracing (OpenTelemetry) | [Observability](#observability) | Traces across hosts, OpenTelemetry metrics and logs: one host's tasks are traced, and `GET /metrics` and the journal cover metrics and logs. |
| Sandbox (Firecracker microVM) | [Security Model](#security-model) | A real microVM run seen, a provided rootfs, the agent shell in a microVM: OCI containers cover isolation, and a run needs a KVM host. |
| Signed capability grants | [Security Model](#security-model) | Public-key signatures for other nodes, grants in the OCI sandbox, revocation before expiry: they matter across nodes, and grants expire. |
| MCP Node hierarchy (NodeId/Rank) | [MCP / Distributed Protocol](#mcp--distributed-protocol) | A hierarchy of nodes, rank-based routing: distributed; two paired nodes cover the pre-release. |
| Signed Capability/CapabilityGrant | [MCP / Distributed Protocol](#mcp--distributed-protocol) | Grants verified by another node: distributed. |
| A2A peer connections | [MCP / Distributed Protocol](#mcp--distributed-protocol) | More than two nodes: distributed. |
| Log Store (distributed) | [MCP / Distributed Protocol](#mcp--distributed-protocol) | A log store shared across more than two nodes, a server-pushed stream: distributed. |
| Log-driven context assembly | [MCP / Distributed Protocol](#mcp--distributed-protocol) | Events about files the task only reads: the events of its written files cover the pre-release. |

The three Partial rows that stated no missing part were checked by I-038 S2
(2026-11-19): Parallel execution and Prometheus/metrics endpoint are Done,
and Structural memory (tree-sitter) was removed as a restatement of the
Semantic Analysis rows.

**Stretch**, taken back into scope in this order if the pace allows: routing
by cost or tier, asking a human mid-task (AO6), OpenTelemetry, transitive
impact analysis.

---

## Removed rows

Removed on 2026-11-05 because no document designs them and the current
architecture covers or supersedes the need. Reopen one as Not Yet Documented
only with an accepted need.

| Row | Why |
|-----|-----|
| Ownership Graph | No design in [semantic indexing](../docs/operations/semantic-indexing.md); ownership is not a planned index. |
| 5-level conflict detection | No design; the [consistency model](../docs/core/consistency-model.md#future-design) replaces fixed levels with world-version preconditions. |
| `GitRepository`, `VirtualRepository`, container sandbox repository | The [repository model](../docs/core/repository-model.md) is Current and plans no such adapters. |
| Sandbox (git worktree), in Workflow and Security | Superseded: workers write to a private `WorkspaceRepository` overlay and `bash` can run in OCI ([security model](../docs/core/security-model.md)). |

Removed on 2026-11-11 because another row or file already owns the fact.

| Row | Why |
|-----|-----|
| Task submission via RPC (Daemon), `task create` (CLI), Submit form (TUI) | They described the human task-creation paths as working. ADR-0012 removed those paths; the "Only agents create tasks" row under [Sessions and Task Ownership](#sessions-and-task-ownership) records it. |
| The "Documents with Future Scope" table | It restated each page's `Status` line and had drifted from them; the [documentation index](../docs/INDEX.md) lists every page's label. |

Removed on 2026-11-19 because another row owns the fact.

| Row | Why |
|-----|-----|
| Agent lifecycle FSM (9 states) | `AgentState` is deprecated; `LifecycleState` (ADR-0014) supersedes it, and the Lifecycle model row under [Durable Execution Runtime](#durable-execution-runtime) records it. |
| Structural memory (tree-sitter), in Memory | [Semantic memory](../docs/semantic/semantic-memory.md) designs no structural tier ("No memory layer is built"); the row restated the syntactic code graph (ADR-0007) and its worker code map (ADR-0008), which the rows under [Semantic Analysis](#semantic-analysis) and the Context Compiler row track. Found by I-038 S2. |
