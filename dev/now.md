---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-12-20
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-103
- **Status**: approved (2026-12-20, the user: "yes")
- **Outcome**: **koteli's time and tokens meet pi's**: on the parity scenarios koteli takes no more time and no more tokens than pi, with no outcome lower than in the [comparison of 2026-12-20](../docs/quality/parity-baseline.md#comparison-of-2026-12-20). [Plan](../.agents/plans/2026-12-20-i103-cost-against-pi.md).
- **Why now**: the user's verdict on I-102 (2026-12-20): "comprare pi, still not enough". koteli had the best outcomes (29 PASS, 1 PARTIAL, no FAIL), but pi was faster on 25 of 30 and used 994k tokens to koteli's 2,140k. The release waits on the next comparison. Override: the user.
- **Source gaps**: [code search in a turn](gaps.md#daemon-kotelid) (P11 and P27 trailing pi); the losses in the [comparison of 2026-12-20](../docs/quality/parity-baseline.md#comparison-of-2026-12-20).
- **Scope**: S1, where koteli's and pi's tokens go per call (system prompt, tool definitions, tool results, history) on P1, P6, P11, P13, P27, and P12, with each proposed fix set against pi and opencode; then the user's picks, one Slice each; a rerun of koteli and pi on P1–P30; the review.
- **Non-goals**: a cut that lowers any outcome; P28's one agent at a time on a local model (ADR-0024 Decision 5), unless the user decides it; new or changed scenarios.
- **First Vertical Slice**: S1, the breakdown and the user's picks.
- **Dependencies**: LM Studio serving `qwen4-35b-a3b`; the runs of 2026-12-19 kept under `~/.cache/koteli-runs/`.
- **Verification**: before-and-after measurements per fix on its scenario; tests seen failing first for behavior changes; the rerun judged by hidden checks, P12 by the rubric; review-change over the whole diff.
- **Feedback checkpoint**: after S1, the user picks the fixes; after the rerun, the user judges again. **Picks** (2026-12-20, the user: "A: smaller tool set, B: batch searches, C: grep_code files-only, D: find the P12 reasoning"): all four, A's tools leaving the default turn and C's argument change approved with them. **Second round** (2026-12-22, after S6 missed the bar and S7's review, the user: "approve a new round of fixes for P12 and P27"; picks: "F: output limit, G: narrower explorer, H: fewer P12 checks"): S8–S13, S10 added after S9 found P27 failing on the repeat guard since S8 (the user: "Guard names the offset"). **After S12** (2026-12-23, the bar still missed), two of its candidates, the user: "yes, add both fixes before the review": S12b and S12c. S12b revises S7's "Keep as built" for searches that find little. **Before the review** (2026-12-24), the user: "yes, build both before the review": S12d and S12e. **After the review** (2026-12-24), asked about S12e's cost, the user: "yes, build the write_file change": S14. **Third round** (2026-12-24), asked for the verdict on S12 to S14, the user: "start another round on I-103": S15 breaks down the gap that is left and proposes fixes I–L ([plan](../.agents/plans/2026-12-20-i103-cost-against-pi.md#s15-what-is-left-and-the-third-rounds-fixes)); picks: all four, "Smaller requests, Cheaper edits, Short answers, Reads that continue", as S16–S22.
- **Exit criteria**: S1 and the picked Slices done (every round); the rerun at or under pi's P1–P30 time and tokens with no lower outcome, or the user accepts what it shows; the review done.
- **Deferred**: the [session task list](gaps.md#session-task-list) build; the Partial rows that block the pre-release.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | koteli's and pi's requests on P1, P6, P11, P13, P27, and P12 broken down per call from their kept sessions; the parts that make up the gap named; each proposed fix set against pi and opencode; written to the plan, with the user's picks recorded. | T-447 | done |
| S2 | Fix A: the default turn's tool definitions at about pi's size, with `run_checks`, `search_files`, `web_search`, `web_fetch`, and `remember` off the default turn and offered when the conversation needs them; the first request's size shown before and after on P1, and no tool a scenario needs refused (P9, P15, P16, P19, P30 still pass); tests seen failing first. | T-448 | done |
| S3 | Fix C: `grep_code` returns files with match counts by default, and lines when asked; P27 and P11 measured before and after; tests seen failing first. | T-449 | done |
| S4 | Fix B: the prompt asks for independent searches in one reply, or `rg` chained in one `bash` call, and `offset` and `limit` for large files; P27 and P11 measured before and after, three runs each. Tried and dropped by the user (2026-12-21: "Drop it"): P27 passed 2 of 6 with it. | T-450 | done |
| S5 | Fix D: koteli's P12 planning call replayed against LM Studio with one change at a time (pi's system prompt, pi's tool set, an 8,192-token output limit), three times each; a fix built if the cause is koteli's request, with a test seen failing first. | T-451 | done |
| S6 | koteli and pi rerun on P1–P30 on LM Studio, three runs each (the user, 2026-12-21: "yes, three runs each"); time, tokens, and verdicts set against the comparison of 2026-12-20; P12 judged by the rubric. | T-452 | done |
| S7 | review-change over the Initiative's whole diff; each verified finding fixed with a test seen failing first, or deferred by the user. | T-453 | done |
| S8 | Fix F: P12's planning call replayed on LM Studio ten times with and without an 8,192-token output limit (and `store: false` alone); if the limit cuts its reasoning, the daemon turn's requests carry it, and a reply cut off at the limit is retried rather than failing the turn; P12 and P1 measured before and after; tests seen failing first. | T-454 | done |
| S9 | Fix G: the root prompt hands reading to an explorer only in ADR-0024's case (reading that would not fit beside the root), not for any question that needs many files read; P27 and P11 measured three times each before and after, no outcome lower. | T-455 | done |
| S10 | The repeat guard's refusal of a repeated `read_file`, when that call's last result was cut, names the offset to read on from (the user's pick, 2026-12-22: "Guard names the offset"); a test seen failing first; P27 run six times on LM Studio, its verdicts set against S6's 3 of 3 and S8–S9's 3 of 6. | T-456 | done |
| S11 | Fix H, a measurement: P12 three times with and without the prompt's "call run_checks or run the command, and answer with what it found"; calls, `bash` checks, time, tokens, and the rubric's verdict compared; any fix brought back to the user. | T-457 | done |
| S11b | The user's pick after S11 (2026-12-23: "Drop it"): the auto prompt no longer has "To check, build, or test the project, call run_checks or run the command, and answer with what it found."; a test that the prompt does not carry it, seen failing first; the gate. S12's rerun is its evidence, P5's test fix running its checks included. | T-458 | done |
| S12 | koteli rerun on P1–P30 on LM Studio, three runs each, against S6's koteli and pi. | T-459 | done |
| S12b | The user's pick after S12 (2026-12-23: "yes, add both fixes before the review"): `grep_code`, when no `output` is asked, answers with the matching lines if at most 20 match and with files and counts above that; `output: "files"` and `"lines"` as before; tests seen failing first; P11 and P27 measured on LM Studio against S12's runs, no outcome lower. | T-460 | done |
| S12c | The same pick: a chat turn no longer overwrites, unnoticed, a file that changed since its conversation last read it (P23 lost a fork's change so in S12). The plan is agreed with the user before any code, since it may change what a session stores; tests seen failing first; P23 run on LM Studio. | T-461 | done |
| S12d | The user's pick after S12c (2026-12-24: "yes, build both before the review"): the repeat guard refuses a call that keeps coming back while the turn learns nothing new, not only one repeated in a row, so two calls that take turns no longer run to the limit; the same call after an edit or a changed answer still runs; tests seen failing first; the loop made on purpose on LM Studio, before and after. | T-462 | done |
| S12e | The same pick: `write_file` refuses to replace an existing file the conversation never opened with `read_file`; a new file is written as before; tests seen failing first; seen on LM Studio, with what it costs. | T-463 | done |
| S13 | review-change over the second round's diff, S8–S12e; each verified finding fixed with a test seen failing first, or deferred by the user. | T-464 | done |
| S14 | The user's pick after the review (2026-12-24: "yes, build the write_file change"): a file a command of the conversation showed whole counts as read, so `write_file` replaces it without another read and still refuses once it changed; tests seen failing first; seen on LM Studio, P14's needless refusals gone. | T-465 | done |
| S15 | What is left of the gap to pi, broken down by cause from every koteli run kept since S12; ideas the kept runs do not bear out dropped; each proposed fix set against the references, with what it is expected to save; written to the plan, with the user's picks recorded. | T-467 | done |
| S16 | The parity runner counts the tokens of agents pi's model starts itself with `pi --print`, as it counts koteli's agents; a test seen failing first; the baseline's pi totals corrected where they were too low. | T-468 | done |
| S17 | Fix I: `agent` is off the default turn and named in `load_tools`, and the prompt's rules about agents are one sentence; P1's first request at or under pi's 1,439 tokens; P28 and P29 still pass on LM Studio; tests seen failing first. S21's rerun shows whether a turn elsewhere needs the tool and lacks it. | T-469 | done |
| S18 | Fix L's cause, found while measuring it: the daemon showed a model each tool's arguments, and its own calls, sorted by name, so a call that meant to read on lost its `offset`. They keep their order now; tests seen failing first, one of them on a daemon built without the GUI; P11 run six times on LM Studio against S12b–S12d's nine, no outcome lower. | T-470 | done |
| S18b | Fix L as picked: a cut `read_file` asked for again, while the file has not changed, returns the lines that follow, then is refused. Built and gated on its own branch (`2d5d5898`); since S18 the model has not asked for the same lines again, so whether to add it is the user's decision. | T-471 | blocked |
| S19 | Fix J: the forms of the edit call measured on LM Studio, each followed to the end of its change: today's, today's with words that ask for several calls, a list of replacements as pi's in more and in fewer words, and by line number; the list in fewer words wrote least, with no failed edit, and is built; tests seen failing first. The outcomes are S21's. | T-472 | done |
| S20 | Fix K: the auto prompt asks for a short final answer that leaves out nothing asked for. pi's words were measured first and lost P11 and P27 answers; these passed 16 of 16, the bar set before the runs; a test seen failing first. | T-473 | done |
| S21 | koteli rerun on P1–P30 on LM Studio, three runs each; P12, P18, and P23 ten runs each, on koteli and pi. | to create | pending |
| S22 | review-change over the third round's diff; each verified finding fixed with a test seen failing first, or deferred by the user. | to create | pending |

## Last closed

I-102 (one comparison batch for the user's verdict) closed 2026-12-20 on
its exit criteria, after its review Slice. S1 (T-442) checked the parity
runner at HEAD: the self-test passed, and P1 passed on every harness. S2
(T-443) ran P1–P30 on koteli, opencode, Claude Code, Codex, pi, and Kilo
at `33b5a8a9` on LM Studio `qwen4-35b-a3b`, over 22 h. koteli read 29
PASS and 1 PARTIAL, the only harness with no FAIL and the only P12 PASS by
the rubric. pi was faster on 25 of 30 and used 994k tokens to koteli's
2,140k. S3 (T-444) ran koteli on Kilo: 27 PASS, 2 PARTIAL, 1 FAIL, with
P28–P30 rerun after the gateway's free quota ran out. S4 (T-445) wrote the
[comparison of 2026-12-20](../docs/quality/parity-baseline.md#comparison-of-2026-12-20)
and gave it to the user as a page. S5 (T-446) reviewed the whole change
and fixed three claims the data did not hold: the quota refusals were
three, not four; P12's FAILs at the hour are the harnesses' own; and
koteli's time is 51% of Kilo's, not under half. The user's verdict
(2026-12-20): "comprare pi, still not enough". koteli is not comparable
yet, the pre-release is postponed again, and its losses to pi (time and
tokens over P1–P30, P27, P28) are the next Initiative to propose.

I-101 (the clients and the docs agree after the reset) closed 2026-12-19
on its exit criteria, after its review Slice and the user's "yes" to fix
what the review found live: S1 (T-436) audited names and options, messages,
exit codes and `--output json`, and the docs against the code, and the user
picked each item; S2 (T-437) gave `koteli-cli chat` Ctrl+C to stop a turn
and stay open, `chat --yes`, a warning on `--api-key`, `/details`, `Ctrl+J`
and `Alt+Enter` for a new line, and one description per shared slash
command in all three clients; S3 (T-438) made messages and output agree
(the GUI takes `/models`, the help of the systems off the default path says
they need `run_coding_task`, one set of `/undo` sentences, one sentence for
a system a daemon does not run, a refused token named as refused, JSON from
`--output json peer list`); S4 (T-439) made the docs state what ships (five Status
lines, the `ask` exit status, the interrupt keys, each client's command list
held to its own section by `check_docs.py`); S5 (T-440) reviewed the whole
change and fixed `/undo` after a stop that dropped the turn (it takes back
what a stopped command left, then the turn before it), `/details` and
`/plugins` keeping their names over a skill's, and the CLI chat's missing
commands written as on purpose with the user's reason; S6 (T-441) fixed
what S5 found live: a stop ends the host command it interrupts, so the
stop line shows at once (it waited the daemon's 10 s grace), the command no
longer runs on, and the chat and `kotelid` quit at once (45 s, and no stop
on `SIGTERM`, before). Left: a program that ignores `SIGHUP` or runs under
`nohup` outlives a stop as it outlives a timeout; a failed, not stopped,
in-process turn still ends the chat; a TUI `/undo` after a stop mid-command
is unverified.

I-100 (a turn at its limit answers with what it found) closed 2026-12-17
under the user's "continue" on its exit criteria, after its review Slice:
S1 (T-432) made a turn's last allowed model call, and an agent's, ask for
text (its tools still declared, `tool_choice` none on the OpenAI-compatible,
Anthropic, and Gemini adapters) with a prompt naming the limit, the answer
then followed by the stop notice; S2 (T-433), chosen by the user, brought
that last call forward after three calls in a row refused as repeats, with
its own stop line (`Stopped: this turn kept repeating one tool call,
refused 3 times in a row.`) and an agent's report naming it; S3 (T-434),
live, saw P11 pass 3 of 3 on LM Studio `qwen4-35b-a3b` (I-099: 2 of 3) and
3 of 3 on Kilo nemotron, none reaching a stop, P1–P10 pass in 859 s
(I-099: 898 s), and a turn told to repeat one read answer after three
refusals on both providers, its last call running no tool; S4 (T-435)
reviewed the whole change and fixed what it found: a message the user
sends into the turn starts the refused count again, so a correction is
acted on rather than meeting a call that runs no tool, and the repeat
prompt no longer says the model asked again after three refusals. Left: a
guard for two calls taken in turns, and configurable limits, until a run
asks for them; a natural loop reaching the 250-call limit live was not
seen; P11 on LM Studio still trails opencode and pi in time and tokens.

I-099 (a search reads the whole project) closed 2026-12-17 under the
user's "continue" on its exit criteria, after its review Slice: S1
(T-428) made `grep_code` read every file the turn may read, not the first
100 of the sorted listing, and name where it stopped (`max_results`, at
most 200, or 64 MiB read), and the client summary count only match lines;
S1b (T-429) skipped what the project's `.gitignore` files ignore, with the
`ignore` crate, and deleted the unused infrastructure `GrepCode`; S2
(T-430), live, saw P11 pass in 2 of 3 runs on LM Studio `qwen4-35b-a3b`
(the third, its searches done, repeated one refused `read_file` to the
250-call limit) and 3 of 3 on Kilo nemotron, no search answering "No
matches" over files it had not read, and P1–P10 pass in 898 s against the
baseline's 2,040 s; S3 (T-431) reviewed the whole change and fixed what it
found: a `!` rule no longer re-includes a file under a directory a
`.gitignore` excludes, as git and rg; no "0 not reached"; and, with the
user's "Fix in S3", `Repository::file_len` lets `grep_code` name a file
over 1 MiB unread (a 2 GiB file had raised peak memory to 2,068 MiB and
stopped the search; now 20 MiB). Left: output modes, context lines, and a
ranked order until a run asks for them; P11 on LM Studio still trails
opencode and pi in time and tokens; a turn repeating one refused call runs
to its limit with no answer, the Interaction routing row's.

I-098 (every process koteli runs is explained or gone) closed 2026-12-14
by the user ("next") on its exit criteria, after its review Slice: S1
(T-420) audited what a default turn, its commits, and the daemon run
unasked, and the user took every recommendation; S2 (T-421) took the route
line, the compiled context, the evidence note, and seven unused tools off a
default turn's request (P1's first request 15,885 bytes and 18 tools, then
10,168 and 11) and dropped the failed-rounds stop; S3 (T-422) added P30 (a
change and its tests under git) on six harnesses, where koteli alone read
PARTIAL, its `bash` in a copy without `.git`, and designed
[ADR-0025](../docs/adr/0025-commands-and-writes-in-the-project.md); S4 and
S4b (T-423, T-424) built it: commands and writes in the project, `/undo`
from git snapshots kept outside it, a stop or a killed daemon keeping what
is on disk, `run_checks` in the project, a command naming a hidden path
asked first, `[agent_shell] mode = "host"`; S5 (T-425) left the old
pipeline, the world, the project memory, and the node key off a default
daemon; S6 (T-426), live, saw P1–P10 and P30 pass on LM Studio
`qwen4-35b-a3b` and Kilo nemotron, LM Studio in half the baseline's time
and 59% of its tokens, Kilo in half its tokens and 2.6 times its time, the
gateway's (13 of 61 model calls over 30 s, most writing under 300 tokens),
which the close reads as no worse on outcome; P30 named the user's edit
from `git status` on both, P12 read PARTIAL then FAIL at the hour on LM
Studio and PARTIAL then PASS on Kilo, and the re-attach followed the turn
on both; S7 (T-427), the review, fixed an agent's command putting back a
file the user saved while it ran, `/undo` copying the whole project into
the content store, `/undo` not naming what it could not take back, and
snapshots never pruned; none deferred. UNVERIFIED: a real-model run after
S7; Windows. Not done: removing what left the default path (the router,
the compiled context, the old pipeline), asked separately.

I-091 (subagents) closed 2026-12-13 by the user ("next") on its exit
criteria, after its review Slice, the last Initiative of the agentic core
reset: S1 (T-414) measured P27 (a broad question), P28 (independent parts,
agents asked for), and P29 (coupled work, a split asked for) on six
harnesses, where every reference started the agents asked for and koteli's
one-file delegations were refused, its model making the parts itself; the
design in ADR-0024 (D48–D52), changed at S1's checkpoint to change agents
first, coupled parts run with what they share in each brief, and one agent
at a time on a local model; S3 (T-415) built the `agent` tool's `change`
kind, each part's agent writing only its files through the root turn's
staged writes, one check at the end, and `run_coding_task` off the default
turn; S2 (T-416) built its `explore` kind, an agent with reading tools
only whose answer is the call's result, every agent's steps folded under
its call; S4 (T-417), live, saw every P27–P29 run pass on LM Studio
`qwen4-35b-a3b` and Kilo nemotron, the root handing the parts to change
agents in all eight P28 and P29 runs, P1–P10 pass in 2,013 s against the
baseline's 2,040 s, P12 FAIL at the hour on LM Studio and PARTIAL on Kilo,
and a client killed while an agent ran re-attach; the
user dropped P27's criterion on the root's largest request; S6 (T-418)
told an agent at 300,000 tokens, its context warning, or two turns from its
limit to answer, counted its calls in the turn's tokens, and took `parts`
sent as a string; S5 (T-419), the review, fixed a stop while change agents
ran rolling back what they wrote, an agent told of its context warning one
request late, clients drawing string `parts` as raw JSON, and two doc
contradictions; none deferred. UNVERIFIED on a real model: a stop while
change agents run, an agent told to answer at its budget or context. Not
built: the session task list, telling a running agent of a sibling's
change, the Semantic World as a shared record, custom agent definitions,
background agents, nesting, the GUI.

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
