---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-12-13
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-091
- **Status**: approved (2026-12-13, the user: "go ahead", with D48–D52 as recommended); changed at S1's checkpoint (2026-12-13, the user: "go ahead with the three changes")
- **Outcome**: **Subagents**: the root hands a broad read to an explore agent, which reads in a context of its own and returns its answer, and two or more parts of a change to change agents, which write only their part's files through the root turn's staged writes; each starts from a brief the system compiles, coupled parts told in it what they share and parts sharing a file refused, agents run one at a time on a local model, and one check runs when they are done. The last Initiative of the [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13), restated as its first outcome waited on I-090's deferred task list.
- **Why now**: [override](../docs/quality/agent-development-flow.md#overrides) 4: the reset program's one Initiative left, and the user's first point of 2026-12-06 ("learn from other harnesses' subagent systems first"; agents dividing the work, each doing its part). No Design row is actionable (the session task list's build is deferred by the user) and no row is Not Yet Documented. Four of the five reference harnesses have subagents, the most used a read-only explorer, and none stages a subagent's edits through a pipeline; koteli's one handoff, `run_coding_task`, runs the old pipeline whose worker never sees the conversation, and no koteli run of the baseline used it. S1 measures P27–P29 on all six harnesses before anything is built. The alternative is to drop I-091 and go to the consistency and polish phase.
- **Source gaps**: [Root Coordinator agent](gaps.md#agent-hierarchy), [Context Compiler](gaps.md#semantic-world), [AO3, AO4, AO7](gaps.md#adaptive-orchestration) (Partial). Owning pages: a new ADR, the [conversational agent](../docs/agents/conversational-agent.md), [adaptive orchestration](../docs/core/adaptive-orchestration.md), and the [agent model](../docs/agents/agent-model.md).
- **Scope**: S1, each harness's subagent count in the runner, P27 (a broad question), P28 (independent parts, agents asked for), and P29 (coupled work, a split asked for), with P13 rerun, on all six harnesses, and the design; S3, change agents, `run_coding_task` off the default turn, built before S2, explore agents (S1's checkpoint); S4, live on both models; S6, S4's fixes (an agent's reading bounded, its tokens in the turn's, `parts` sent as a string taken); S5, the review.
- **Non-goals**: the session task list; telling a running agent of a sibling's change; the Semantic World as a shared record; custom agent definitions; background agents and follow-ups to a running one; nesting; agents on another daemon; deleting the old pipeline; the GUI and the web dashboard.
- **First Vertical Slice**: S1.
- **Dependencies**: decisions D48–D52 in the plan (D51 restates D6); the ask-first items there (a new ADR, the `agent` tool on the model's path, `run_coding_task` leaving the default turn with a config key and a migration guide, any new event or field for a subagent's steps); LM Studio with `qwen4-35b-a3b` at 65536 (about 28 runs for S1); the Kilo gateway; the harnesses as installed (opencode 2.4.6, Claude Code 2.1.346, Codex 0.174.0, pi 1.8.0, Kilo 7.8.18).
- **Verification**: `run.py --self-test` and the runner's unit tests (S1); linked tests on the fixture model, each seen failing first, the TUI's reducer and view tests, drive-cli-chat, and the gate (S2, S3); live runs judged by outcome (S1, S4), with the greenfield prompt and a re-attach while a subagent runs (S4); review-change over the whole implementation (S5).
- **Feedback checkpoint**: after S1, the user reads who spawned subagents, whether it helped, and the design, and S2 and S3 are built as designed, changed, or dropped. Held 2026-12-13 ("go ahead with the three changes"): S3 before S2; coupled parts run with their coupling in each brief, only parts sharing a file refused (ADR-0024 Decision 2); one agent at a time on a local model unless `[subagents] local_at_once` raises it (Decision 5).
- **Exit criteria**: S1–S6 done: on both models koteli passes P28 with each part made by its own agent, and P29 made whole (P27's criterion, the root's largest request smaller than in S1, dropped by the user 2026-12-13 after S4: "drop the P27 criterion"); koteli's P1–P10 no worse than the baseline; each verified review finding fixed or deferred by the user; or each blocker is named and deferred by the user.
- **Deferred**: see the plan's I-091 Out list.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `run.py --self-test` judges P27's, P28's, and P29's fixtures FAIL and their references PASS; each adapter counts its harness's subagent calls (a test per adapter on a recorded transcript); live on LM Studio, P27–P29 and P13 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page with each run's subagents and the root's largest request; the design in a new ADR with D48–D52. | T-414 | done |
| S3 | First since S1's checkpoint. On the fixture model, linked: the change kind with two independent parts runs one agent per part at once on a remote provider and one after the other on a local one (`local_at_once` raising it), each writing only its part's files into the root turn's staged writes, each write confirmed and named by agent, undone by one `/undo`; coupled parts run, each brief naming the other parts' files it uses; fewer than two parts, or two naming one file, refused; one check when all are done, its result the call's; `run_coding_task` not in a default turn's tools. | T-415 | done |
| S2 | On the fixture model, linked: an `agent` call of the explore kind runs a second loop with the brief (D50) and reading tools only; its tool output never enters the root's request, its final answer is the call's result; a write, a command, or a nested `agent` call refused; a stopped turn stops it. The TUI and `koteli-cli chat` show its steps folded under the call, screens captured. | T-416 | done |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P27–P29 rerun on koteli and compared with S1; koteli's P1–P10 rerun once and compared with the baseline; the greenfield prompt judged by its rubric; a client detached while a subagent runs re-attaches and follows the turn to its end. | T-417 | done |
| S6 | Added after S4 (the user, 2026-12-13: "go ahead with the fix slice"). On the fixture model, linked: an explorer that reads on is told at its token budget to answer from what it found, its later tool calls not run, its answer the call's result saying it stopped; the turn's tokens, as `koteli-cli chat` shows them, hold its agents' model calls; a `change` call whose `parts` is a string holding the JSON list runs its agents. | T-418 | in_progress |
| S5 | review-change over the Initiative's whole implementation (the diff from before S1 to S6's merge); each verified finding fixed with a test seen failing first or deferred by the user, recorded in its task. | to create | pending |

## Last closed

I-097 (extensions and a project's servers) closed 2026-12-13 by the user
("close it") on its exit criteria, after its review Slice, with P25 on Kilo
nemotron passing in 2 of 3 runs kept as a known limit: S1 (T-409) measured
P25 (a package the task needs) and P26 (a project's server, approved) on
six harnesses, where opencode, Codex, and pi passed P25 and koteli, with no
extensions, read FAIL, and koteli's model ran P26's server itself with
`bash`; the design in ADR-0023 (D43–D47, changed at S1's checkpoint to
Claude Code's plugin folder only and a project's servers first); S2
(T-410) built a project's `.mcp.json` servers, pending until `/mcp
approve` or `koteli-cli mcp approve`, the approval a hash of the command
line, each pending one named to the turn; S3 (T-411) built extensions in
`~/.koteli/extensions/`, `koteli-cli extension`, `extension.list`, and
`/plugins`, the next turn having an extension's skills and confirmed
server tools with no restart; S4 (T-412), live, saw P25 pass on LM Studio
and on Kilo in 2 of 3 runs, P26 pass on both and its unapproved run ask for
`/mcp approve`, P1–P10 pass with an extension installed in 1,514 s against
the baseline's 2,040 s, and a client killed mid-turn re-attach; S5 (T-413),
the review, fixed `extension` changes made here with `--daemon` naming a
remote, an extension's server failing unseen, the start-time wording, the
TUI's `/mcp` losing pending command lines, and `extensions.toml` changed
with no lock. Not built: marketplaces, npm and archive sources, `update`;
an extension's hooks, commands, and agents; HTTP and OAuth servers; the
GUI.

I-094 (`/btw` and `/fork`) closed 2026-12-12 by the user ("close it") on
its exit criteria, after its review Slice: S1 (T-403) measured the fork on
P23 (two flags named in conversation, a fork asked for one, the first
session then for the other) on six harnesses, where the five reference
harnesses passed with their own forks and koteli, with none, read FAIL in
3 of 3; the design in ADR-0022 (D38–D42); S2 (T-404) built `session.fork`
and `/fork` in the TUI (a new focused tab) and `koteli-cli chat`, the copy
carrying the conversation and model but never "allow for this session";
S3 (T-405) built `session.side_question` and `/btw`, a running turn sharing
its completed tool batches, one call with no tools, the answer in the TUI's
side panel or under a `btw ›` row, stored nowhere; S4 (T-406), live, saw
P23 and P24 pass on LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron,
P1–P10 pass in 1,702 s against the baseline's 2,040 s, P12 PARTIAL on LM
Studio within the hour and PASS on Kilo, and a client killed mid-turn
re-attach; S5 (T-407), the review, fixed a side question sending tool
output as the user's own words, `/btw` refused right after a bare `/fork`
in the in-process chat, and the new methods' missing wire fixture. Left as
found, deferred by the user: a side answer that copies the transcript's
`[called ...]` notation as text. Not built: forking from an earlier
message; `/btw` mid-turn in the in-process chat; the GUI.

I-092 (interruptions do not lose a session) closed 2026-12-11 by the user
("next with clear session", after asking for a review before closing) on its exit criteria:
S1 (T-397) measured the need on P20 (interrupted, then go on), P21
(stopped from outside, then go on), and P22 (a model stream cut mid-answer)
on six harnesses: the five reference harnesses kept 2 to 4 files at each
stop and finished, koteli kept none and dropped the request, and its CLI
clients hung on a cut link; S2 (T-398) made a stopped or failed turn keep
its completed tool calls and commit their writes, the daemon's interrupt
giving it 10 s; S3 (T-399) made a stopping daemon do the same for its
running turns and `ask` and `chat --resume` reconnect on a link that
errors or closes; S3b (T-400, the user's D37) added heartbeats on the
attach stream so a silent link is noticed in 45 s; S4 (T-401), live, saw
P20 and P21 pass on LM Studio `unsloth/qwen4-35b-a3b` and Kilo nemotron with
3 or 4 files kept at each stop, P22 pass, the link-cut check reconnect
through a silent link and a closing one, P1–P10 pass, and P12 on Kilo pass
by the rubric. The review (T-402), asked by the user before closing, found
two interrupt races the slices had passed, fixed in #696. Left with their
owners: P11's guard stop (the baseline's cause); P12 on LM Studio running
out of the hour on the model's long calls, now with its work kept. Left as
found: a kill or crash still loses a running turn's staged writes (D34).

I-096 (extensions and plugins, MCP first) closed 2026-12-10 by the user
("close, and start next work") on its exit criteria: S1 (T-393) measured the need on P19 (a
codename only a local stdio MCP server knows), where the five reference
harnesses passed, each calling the tool once, and koteli, with no client,
read FAIL in 3 of 3; S2 (T-394) built koteli's own MCP client
(`[mcp_servers]`, stdio, tools as `mcp__<server>__<tool>` in root turns
that grant `bash`, each call confirmed unless allowed, results untrusted,
a server given only `PATH`, `HOME`, the locale, and its `env`); S3 (T-395)
built `mcp.list`, `/mcp` in the TUI and `koteli-cli chat`, and `koteli-cli
mcp list`; S4 (T-396), live, saw koteli pass P19 on LM Studio
`unsloth/qwen4-35b-a3b` (43 s) and Kilo nemotron (82 s), P1–P10 pass with
a server configured in less time than the baseline, each call about 108
tokens larger and the server never called, and a client killed mid-turn
re-attach and follow a turn that called the server's tool; extensions and
a project's servers are designed in ADR-0021 for a later Initiative. Left
with their owners by the user: P11's second run alternating two
`grep_code` calls to the 250-call limit (9.34M tokens), on the Interaction
routing row; P12 on LM Studio running out of the hour, with I-092. Left as
found: a server's annotations in the confirmation; the TUI's `/mcp` not
seen on a screen.

I-095 (skills) closed 2026-12-09 by the user ("yes", to closing it with
P12's loss left with I-092) on its exit criteria: S1 (T-389) measured the
need on P17 (a project skill the task needs, beside a decoy) and P18 (a
user skill), where the five reference harnesses passed and koteli read
PARTIAL in 3 of 3 of each; S2 (T-390) built skills found in the project's
`.agents/skills` and `.claude/skills` and the user's `~/.koteli/skills` and
`~/.agents/skills`, their catalog in every root turn, and the `skill` tool,
a user's skill returned as the user's instruction and a project's as
untrusted data (ADR-0020, D24–D26); S3 (T-391) built `skills.list`, a turn's
skill, `/skills` and `/<name>` in the TUI and `koteli-cli chat`, and
`koteli-cli skills list` (D27), a client asking which skills exist before
running one; S4 (T-392), live, saw koteli pass P17 and P18 on LM Studio
`qwen4-35b-a3b` and Kilo nemotron, P1–P10 pass with three unrelated skills
installed in less time than the baseline, each call 322 tokens larger and no
skill loaded, P11 1 of 2, and a client killed mid-turn re-attach and follow a
turn that loaded the user's skill. Left with I-092 by the user: P12 on LM
Studio ran out of the hour in 2 of 2, each after one model call of about 34
minutes, the cut-off turn's staged writes lost, as in I-093 S4 with no
skills; on Kilo it read PARTIAL (no tests). Left as found: the TUI's
`/skills` and `/<name>` not seen on a screen.

I-093 (memory changes the next session) closed 2026-12-09 by the user
("yes, close I-093 and record it for I-092") on its exit criteria: S1 (T-385) measured the need on P15 (a
preference for this project) and P16 (one for every project, checked in
another), where koteli kept no preference a new session read and lost
P16 2 of 2 while Codex
passed it through `~/.codex/AGENTS.md`; S2 (T-386) built
`~/.koteli/MEMORY.md` and the project's `MEMORY.md`, `remember`, and the
memory in every turn and a task's code workers (ADR-0019); S3 (T-387)
built `/memory` and `memory.remove` (D21) and the in-process chat's real
memory (D22); S4 (T-388), live, found a preference sent as untrusted data
refused on Kilo nemotron, and the user chose D23, memory as the user's own
instruction, after which koteli passed P15 and P16 on LM Studio
`qwen4-35b-a3b` and Kilo nemotron, `remember` called once each; P1–P11
passed in less time and fewer tokens than the baseline, no run of P1–P12
called `remember`, P12 passed by its rubric on Kilo and on LM Studio's
second run, and a client killed mid-turn re-attached and followed the turn
to its end. Recorded for I-092 by the user: a turn cut off from outside
(a limit stopping the client and the daemon) leaves its staged writes off
the disk, so LM Studio's first P12 left an empty project. Left as found:
two daemons writing the user's memory file at one moment can lose one
item; a task's reviewer and coordinator get no memory; the TUI's `/memory`
not yet seen on a screen.

I-090 (tasks are the session's work list) closed 2026-12-08 by the user
("as recommended") after S1, its build deferred: S1 (T-384) added P13
(six asks in one message) and P14 (four changes planned, one dropped and
one added by talking, then made, koteli's daemon restarted before the last
turn) to the parity runner and ran them on all six harnesses on LM Studio
`qwen4-35b-a3b`: koteli passed both, as on Kilo nemotron, and so did
opencode, Claude Code, and pi, with Codex (the hour limit) and Kilo (its
model's output limit) failing P14. No run of the 14 called a list tool,
as none of the I-089 baseline's 60 did, so no measured need put a list on
the model's path. The design stays accepted and unbuilt in
[ADR-0018](../docs/adr/0018-session-task-list.md); S2–S4 (the record and
`update_tasks`, evidence of done and the clients, the live runs) were
deferred by the user. Found and fixed in S1: a batch now stops when the
model server stops answering. Not measured: a session long enough to be
compacted.

I-089 (a parity baseline) closed 2026-12-08 by the user ("yes", to
closing it with the owners proposed) on its exit criteria: twelve
scenarios, each judged FAIL on its fixture and PASS on its reference
offline, and a runner that drives koteli, opencode, Claude Code, Codex,
pi, and Kilo, each in a scratch home on one model (S1, T-381; S2, T-382);
the [parity baseline](../docs/quality/parity-baseline.md) of 2026-12-07,
P1–P12 on all six on LM Studio `qwen4-35b-a3b` and on koteli on Kilo
nemotron, every cell judged by outcome and recorded with the commit and
versions, rerun with one command (S3, T-383). Every run passed P1–P11, so
those compared time and tokens: koteli faster than the median reference
on 8 of 11. P12 by its rubric: koteli PASS then PARTIAL, three others
PARTIAL, two at the hour limit. koteli's one loss, P11 (1 of 3 runs,
opencode and pi 2 of 2), went to its owners: `grep_code` reading only the
first 100 files its glob matches, to the new "Code search in a turn" row,
and a turn the failed-rounds guard stops answering with the stop notice
alone, to the Interaction routing row, beside the router noting "accept"
as no change. Left as found: two reference runs reached outside their
scratch homes, since contained by the runner; Claude Code's own home was
in use and not compared.

I-088 (real models by default) closed 2026-12-07 by the user ("and
close") on its exit criteria: a daemon with no model named or picked
starts with none, and a turn on it calls no model and says in one line how
to set one up, `ask` exiting 3; `mock` answers only when named, and a
migration guide states the new default (S1, T-378); `koteli-cli chat`'s
banner, `status`, the TUI's first screen, and the GUI's sidebar say no
model is set up and the line, then the model's name after a pick (S2,
T-379). Live (S3, T-380) from a fresh scratch home on Kilo
`nemotron-3.5-super-vl:free` and LM Studio `qwen4-35b-a3b`: nothing set
up, and a login with no pick, each exited 3 with its line; a pick answered
and was kept for later turns; a client killed mid-turn re-attached and
followed the turn to its end; the greenfield prompt was built and ran by
hand on both, with flaws. Left as found: the GUI's sidebar not yet seen on
a screen; a refused turn showing the provider's raw error in the TUI and
the GUI; no `koteli-cli chat` row in the migration guide; and, seen in the
code only, a `--llm-provider` daemon's auto turns running on the
remembered pick while its status shows the flag's model.

I-087 (the root does the work) closed 2026-12-07 by the user ("close
I-087") on its exit criteria: an auto-mode turn reads, writes, and runs
commands itself, each confirmed (S1, T-373); every message reaches the
model, `[router] mode` defaulting to `advise` (S2, T-374); a delegation of
one file or one coupled group is refused (S3, T-375); a repeated tool call
is stopped, and a turn at its turn limit keeps its work and exits 0 (S5,
T-377). Live (S4, T-376; S5) on LM Studio `qwen4-35b-a3b` and Kilo
`nemotron-3.5-super-vl:free`, the root made every change itself, no task
in 13 runs: the one-file fix (LM Studio 3 of 3 after S5) and a coupled
two-file change passed their hidden tests, a question was answered with
nothing changed, a client killed mid-turn re-attached, and the greenfield
prompt was built and ran by hand on both. Left out by the user, in
`dev/gaps.md`: the `transactional_host` shell's per-call `/tmp` path (F3)
and the menu of more features after a greenfield build (F4). Left as found:
the repeat guard not yet seen firing on a real model (no live run repeated
a call), and a failed turn reaching `ask` as a failed daemon request (exit
1, not the documented 5), outside I-087.

I-086 (a request to build something new is built, not answered) closed
2026-12-06 by the user ("deferring") on its exit criteria: in an empty
project a change naming nothing is delegated over `.` with no chat model
call (S1, T-370); elsewhere it is a task whose targets the turn's model
chooses (S2, T-371). Live (S3, T-372), the user's greenfield prompt was
delegated on both models and no run answered with a menu; on LM Studio
`qwen4-35b-a3b` it built `tq`, which built and ran by hand, and
"add a `--verbose` flag that prints each step" merged and passed its hidden
test on both. Deferred by the user: on Kilo nemotron-3-ultra the routed greenfield
task built nothing in 2 of 2 runs (B1, the 200,000-token and 600 s remote
task budget; B2, code that does not build; B3, refused stub writes), in
`dev/gaps.md`. Left as found: a chat model's unmeetable `pub:` criterion on
a binary's `main`, and the `Budget exceeded: duration limit …` wording when
the token budget ran out first.

I-085 (the whole workspace is checked, and asking for a check fails nothing)
closed 2026-12-05 by the user ("close it") on its exit criteria: every
Cargo check selects the whole workspace (S1, T-367); a test already failing
without a change does not fail it (S2, T-368); `run_checks` runs the
project's checks for a chat turn with no task (S3, T-369). Live in auto
mode on a scratch root-package workspace whose member did not compile,
"verify the workspace builds" was answered through `run_checks` with the
member's `E0308`, no task, exit 0, on Kilo nemotron-3-ultra and LM Studio
`qwen4-35b-a3b`; a delegated change to that member merged `VERIFIED` on
both and passed its hidden tests. Left as found: a repeated test failure
never stops the retries early (its panic line's thread id differs every
run), the greenfield `answer` routing gap (both in `dev/gaps.md`), and
`kotelid`'s `every_answer_keeps_its_code_and_message` failing in a
workspace build with the GUI.

I-084 (a split change validates what it claims) closed 2026-12-05 by the
user ("close it") on its exit criteria: the policy gateway asks the task's
own model when the `planner` profile is on `mock` (S1, T-364); a new Rust
module joins the target that declares it (S2, T-365); `TypeCheck` fails a new
`.rs` file no module declares (S3, T-366). Live, the 2026-12-05 multi-agent
scenario passed its hidden tests on Kilo nemotron-3-ultra (109 s) and LM
Studio `qwen4-35b-a3b` (450 s), each on one worker, where Kilo had merged
`VERIFIED` without the module; the gateway answered on the picked model.
Left as found: a greenfield request routed `answer`, a check-only delegation
failing `files_written` (both in `dev/gaps.md`), and `kotelid`'s
`every_answer_keeps_its_code_and_message` failing in a workspace build with
the GUI (`serde_json/preserve_order` from `gpui`).

I-083 (a real model builds a new tool from one sentence) closed 2026-12-04
by the user ("run kilo too, then close") on its exit criteria: S1–S12
(T-352 to T-363) done, and the user's prompt in an empty directory yielded
a tool that builds and runs, built and run by hand, on LM Studio 35B (run
U, `qcmd`: command history, aliases, presets) and on Kilo nemotron (run S,
keyless, `wd`: directory bookmarks; run V, the user's key, `tqol`: notes,
cheat sheets, timer, sysinfo). Each such run still ended in exit 5, its
earlier tasks failing on a limit. Seen live: S10's Budget usage (F35),
S11's stub refusal (F36), S12's budget-stopped change validated (F39).
Still UNVERIFIED live: F33 (a stall warning), F34 (an entry-file target),
F37 (a project's own lint bar). Left as found: F38 (a worker cannot read a
dependency's API), F40 (a time-limited task reports 0 tokens), and the 20B,
which makes no tool calls through LM Studio.

I-082 (alpha hardening: what a user runs works, proven by linked tests)
closed 2026-12-01 by the user ("close") on its exit criteria: the linked
layer in the gate (S1, T-336); a fresh install answers offline (S2, T-337);
the TUI reads whole (S3, T-347); a status in the user's words (S4, T-348);
routed changes reach the pipeline by default (S5a, T-349); the LM Studio
run's findings F17–F26 fixed and rechecked live (S5, T-350); connect a
provider and pick any model (S6–S10, T-339 to T-345); the Semantic World's
linked scenarios (S11, T-346); and ignored live linked scenarios on a real
model (`live_model.rs`, T-351). Left as found: F3 (an ancestor `.koteli`
outside `$HOME` taken as the project's) and F6 (`ctx 0/?` while no profile
declares a context window).
Still UNVERIFIED: the GUI on Linux.

I-081 (evidence from every change, not only tasks) closed 2026-11-29 on its
exit criteria: the design (S1, T-333); a chat turn's commit and an observed
outside edit kept as commit items with a `source`, read by the Semantic
World section, `world entity`, and `world why` (S2, T-334); a chat turn's
run of the project's exact validation command kept as a check of the
committed files holding the bytes it ran on, a run its later edits made out
of date dropped (S3, T-335), each seen live. The user agreed the Evidence
graph row's Missing list (evidence from peers, checks for non-Cargo
validation, no memory from chat turns). Still UNVERIFIED: whether a real
model runs the exact validation command.

I-080 (renamed and moved definitions keep their history) closed 2026-11-29
on its exit criteria: the design (S1, T-330); renames and moves detected as
a block equal but for its name, recorded as `renamed_to`, and followed by
`world entity` and `world why` (S2, T-331); open assumptions and project
memory following a rename (S3, T-332), each seen live. The user agreed the
Semantic blocks row's Missing list. Measured: 2 of 47 `.rs` file renames in
this repository's history were byte-identical. Still UNVERIFIED by a unit
test: the factory's memory expansion (seen live). Noted: a change whose
worker ended before a rename is refused once and follows it on the retry.

I-079 (causal queries, with interruption as a cause) closed 2026-11-29 on
its exit criteria: the design (S1, T-327); `koteli-cli world why`, a typed
and bounded walk back through versions, makers, evidence, retries, and
invalidated assumptions (S2, T-328; 13 ms at the 10,000 edges kept); a
human's steers kept with the attempt as `interrupted_by` causes, and the
chat agent's read-only `world_why` (S3, T-329), each seen live. The user
agreed the Causal graph row's Missing list. Still UNVERIFIED: a chat turn as
a version's maker, live; a real model choosing `world_why`. Not kept: which
chat session sent a steer.

I-078 (a root of the agent hierarchy that hands work down semantically)
closed 2026-11-29 on its exit criteria: the design, the root as the
delegation's top-level task (S1, T-324); a child handed the parent's words,
the gateway's unknowns, and a parent worker's open assumptions (S2, T-325);
a staged step's assumptions rolled up to the ancestor that commits, refused
when a sibling's staged change rewrote one (S3, T-326), each seen live. The
user agreed the Root Coordinator row's Missing list. Still UNVERIFIED: a
real model's use of the handed unknowns; the cost of a refused ancestor
when its retry splits again (the live retry ran on one worker). Noted:
`koteli-cli world entity` does not list an `invalidated_by` edge that ends
at a task.

I-077 (a task's assumptions, kept and revalidated) closed 2026-11-29 on its
exit criteria: the design (S1, T-321); `assume` / `withdraw`, kept with each
attempt and listed by `task status` (S2, T-322); invalidation by a commit or
an outside edit, the notice, the `invalidated_by` edge, and the soft
`assumptions` commit check, seen live (S3, T-323). The user agreed the
Cognitive state row's Missing list. Still UNVERIFIED: a chat turn's commit
invalidating an assumption live, and a real model's answer to the notice.

I-076 (the public-API and coverage-gap factors for non-Rust targets) closed
2026-11-29 on its exit criteria: the design (S1, T-319) and the build seen
live (S2, T-320); the Complexity scoring row is Done.

I-075 (re-routing a stalled attempt) closed 2026-11-29 on its exit criteria:
the design (S1, T-317) and the build seen live (S2, T-318). Refined with the
user during S2: with no stronger tier, a stall is only logged and the
attempt runs on (the benchmark's 13-read scenario still merges).

I-074 (interaction scopes and interruption) closed 2026-11-29 on its exit
criteria: the design (S1, T-313); pause, resume, and redirect from chat (S2,
T-314); scopes, with ephemeral turns kept out of later requests and
compaction (S3, T-315). Found in S3's live check and fixed
(T-316): the router matched definition names however short or common.

I-073 (domain spend limits and named domains) closed 2026-11-29 on its exit
criteria: the design (S1, T-310); `[scheduler.spend]` refuses delegations to
a spent domain (S2, T-311); `[scheduler.named_domains]` by path prefix, the
longest winning (S3, T-312). Still missing in its row: counting a running
attempt before it ends.

I-072 (tools without waiting, steering across a restart) closed 2026-11-28
on its exit criteria: the design (S1, T-306); `ask_human {"wait": false}`
(S2, T-307); interrupt and take-control kept across a restart, and the note
for a question the restart lost (S3, T-308). Still missing in its row:
`spawn_subtask` without waiting (decision 3), a distributed runtime. Found in
S3's live check and fixed (T-309): a graceful daemon stop removed the
snapshots resuming at start reads, so its tasks were not resumed.

I-071 (release readiness) closed 2026-11-28 on its exit criteria: a
readiness checklist in the release runbook and an audit (S1, T-303); the
docs drift fixed and the whole-row deferrals rewritten as missing-parts
deferrals (S2, T-304); changelog highlights for I-054 to I-070 (S3, T-305).
Deferred by the user: Linux binaries in the release workflow (S4), to the
polish phase, decided with the Windows and GUI binaries. Open for a later
decision: the 14 Partial rows whose missing parts no deferral covers (T-303).

I-070 (claims and adversarial verification) closed 2026-11-28 on its exit
criteria: the design (S1, T-300); a claim per criterion in each report and
kept as evidence (S2, T-301); the falsifier, seen live refuting a criterion
and the attempt retrying (S3, T-302). Deferred: a `falsifier` profile on
its own model (needs a persisted change to record two model calls per check).

I-069 (semantic compaction) closed 2026-11-28 on its exit criteria: the
design (S1, T-297); every chat turn starts with the conversation's ledger,
derived from task records and the world, so compaction cannot lose it (S2,
T-298); the compactor is told outcomes are in the ledger (S3, T-299).

I-068 (recent events for reviewers) closed 2026-11-28 on its exit criteria:
the reviewer's compiled history carries the changed files' recent events
after their memory and world facts (S1, T-296).

I-067 (rough edges) closed 2026-11-28 on its exit criteria: the journal
lock a fork briefly holds is retried in-process, which explained the
gate's restart-test flake (S1, T-293); `chat --resume` sends what is typed
while a turn runs, so it injects into the turn's task (S2, T-294); the
conflict wording is neutral, and the running-task lookup has a unit test
(S3, T-295).

I-066 (routing without a model call) closed 2026-11-28 on its exit
criteria: under `decide` a `new_task` turn delegates through a routed
backend with no chat model call, and a refused delegation is said to the
user (S1, T-292).

I-065 (the policy gateway's compiled context) closed 2026-11-28 on its
exit criteria: the gateway's question carries its targets' compiled
memory, world facts, and recent events (S1, T-291), so every model koteli
asks gets a compiled projection. (The coordinator itself calls no model.)

I-064 (peers across machines) closed 2026-11-28 on its exit criteria: peers
on other machines over the TLS listener with a pinned fingerprint, a
non-loopback peer without one refused (S1, T-289); `peer events --follow`
(S2, T-290). Noted: a plain `peer events` page stops after 200 matching
records, so following from its cursor first catches up on older history.

I-063 (task injection) closed 2026-11-28 on its exit criteria: the design
(S1, T-286); a message sent while a turn waits on a task it delegated
joining that task as a steering ask, with `joined_task` and a notice (S2,
T-287); its edge cases seen live with no change needed — a question
refused, an ended task routed as a new turn, a coordinated task's child
step chosen over the coordinator, several running and none named refused
(S3, T-288). Still UNVERIFIED by a unit test: the runtime's lookup of a
conversation's running tasks; `chat --resume` cannot itself inject.

I-062 (the chat agent gets the project's history) closed 2026-11-28 on its
exit criteria: the design (S1, T-283); a chat turn naming files or
definitions given their project memory and Semantic World facts as
compiled, unstored guidance (S2, T-284); and their recent events (S3,
T-285). A delegated task compiles its own (decided in S1). Noted: the
guidance wiring is covered live, the guidance mechanism by its own test.

I-061 (the Semantic World sees every change) closed 2026-11-28 on its exit
criteria: the design (S1, T-279); edits made outside koteli observed at
start and before each attempt, so older evidence reads `STALE` (S2, T-280,
the first `STALE` seen live); a chat turn's conflicting `.rs` write refused
and each block attributed to its task, chat session, or an outside edit
(S3, T-281); task records keeping their commit id for exact `caused_by`
edges (S4, T-282). Noted: the refusal's wording says "this task"; one
gate run hit a journal-lock flake in `a_conversation_survives_a_daemon_restart`.

I-060 (a Context Compiler for worker context) closed 2026-11-27 on its
exit criteria: the design (S1, T-275); workers' hints compiled under one
budget from the model's window with a header naming the world version and
what was `Omitted` or `UNKNOWN` (S2, T-276); the Semantic World section
with `STALE`/`UNKNOWN` (S3, T-277); the reviewer's request compiled the
same way (S4, T-278). Still UNVERIFIED live: a `STALE` line, and a list cut
at whole lines.

I-059 (peer daemons, a log store, and durable inputs) closed 2026-11-27 on
its exit criteria, its four rows Partial as the alpha scope asks, which
leaves no Design row in [`gaps.md`](gaps.md): the design (S1, T-269); two
paired daemons delegating a coding task with Ed25519-signed,
replay-protected requests (S2, T-270); a peer reading its tasks and events,
and the `Recent events` worker block (S3, T-271); idempotency keys (S4a,
T-272), steering asks kept across a restart (S4b, T-273), and
`check_change` without waiting (S4c, T-274). Still UNVERIFIED: peers over
the TLS listener (loopback only), `peer.delegate`'s resend after a dropped
connection.

I-058 (node identity, signed capability grants, and a Firecracker sandbox)
closed 2026-11-27 on its exit criteria, its four rows Partial as the alpha
scope asks: the design (S1, T-266); a node identity and node-signed grants
checked before every write, carried to host-run checks as `KOTELI_GRANT`,
with `koteli-cli grant check` (S2, T-267); the Firecracker runner and its
start-up refusal (S3, T-268). Still UNVERIFIED: a real microVM run (the host
has no KVM), grants inside the OCI sandbox.

I-057 (scheduler domains, priority scoring, and deadlock detection) closed
2026-11-27 on its exit criteria, its three rows Partial as the alpha scope
asks: the design, documenting the two Not Yet Documented rows (S1, T-262);
domain limits (S2, T-263); the priority score with its parts in `task status`
(S3, T-264); the wait-for graph, `koteli-cli task waits`, and the deadlock
guard (S4, T-265). Still UNVERIFIED: the guard live (no cycle can form).

I-056 (definition-level consistency and interaction routing) closed
2026-11-27 on its exit criteria, its five rows Partial as the alpha scope
asks: the designs (S1, T-257); definition locks and the scheduler's conflict
rule (S2, T-258); attempts' world versions and the versions a rebase crossed
(S3, T-259); `[consistency] level` with a profile override (S4, T-260); a
deterministic router advising or constraining chat turns (S5, T-261; `decide`
withholds writing tools instead of delegating without a model call). Still
UNVERIFIED: real models under the router's note and `decide`.

I-055 (Semantic World core) closed 2026-11-27 on its exit criteria, its six
rows Partial as the alpha scope asks: the design (S1, T-252); a world version
per commit with file and Rust-symbol entities and their blocks, `koteli-cli
world` (S2, T-253); evidence from checks, reviews, and commits and four
causal edge kinds (S3, T-254); a commit refused when a touched definition
changed under it (S4, T-255, by comparing three versions of the moved file);
memory items linked to definitions and retrieved by the definitions a task
uses (S5, T-256). Still UNVERIFIED: real models with the commit check and
entity memory; the cost of entity hashing on a large crate.

I-054 (project memory) closed 2026-11-26 on its exit criteria: the design
(S1, T-248); failures, merged decisions, and unknowns recorded from each
finished task into `memory.jsonl`, listed with staleness by `koteli-cli
memory list` (S2, T-249); workers given the live items on their files and
their dependents, and a failed `cargo test` naming its test (S3, T-250); a
merged decision superseding earlier items whose files it covers, sub-tasks
recording no decision of their own, and trimming that drops stale items
before the oldest (S4, T-251). Partial: the project memory row (no
dependencies of targets searched, chat turns do not read it). Still
UNVERIFIED: whether a real model avoids a remembered failure.

## Overrides in force

- 2026-11-29, user instruction ([override](../docs/quality/agent-development-flow.md#overrides) 4):
  no agent is chosen by default; a conversation runs in auto mode (T-338), done ahead of I-082 S3,
  which resumes next.
- 2026-12-06, user instruction ([override](../docs/quality/agent-development-flow.md#overrides) 4):
  the alpha line is postponed to about 3,000 commits, and again if koteli is not then comparable
  to opencode, Claude Code, pi, and Codex
  ([release milestones](../docs/operations/release.md#release-milestones)). Work follows the
  [agentic core reset](../.agents/plans/2026-12-06-agentic-core-reset.md) (orchestration, Semantic
  World, tasks, conversation first, memory, then `/btw`, `/fork`, skills, extensions, real models by
  default, and resilience) ahead of gap-class ranking, each Initiative approved in turn.
