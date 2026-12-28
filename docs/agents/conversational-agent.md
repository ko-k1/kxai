---
title: Conversational Agent
tags: [architecture, agent, conversational, tool-use, interactive]
related: [../core/security-model.md, ../core/workflow.md, ../architecture/architecture.md]
priority: required
reading_order: 4
---

# Conversational Agent

Status: **Current — CLI, TUI, and GUI chat behavior** as of 2026-12-25.

## Current implementation

`ConversationalAgent` is the shared tool loop behind the CLI chat command,
the TUI chat workspace, and the GUI's threads. Ownership split:
`core/chat.rs` (conversation state, confirmations, retries, telemetry, shared
tool loop), `core/tool.rs` (transport-neutral `Tool` interface),
`infrastructure/tools/` (file/search/process adapters),
`application/chat_tools/` (tool composition from a permission grant),
`application/daemon/chat/agent.rs` (the daemon-owned turn),
`cli/commands/chat/` (CLI client), `tui/daemon/chat.rs` (TUI client).
Provider-native calls convert to shared `ToolCall`/`ChatEvent` before any UI
renders them.

The loop runs in the daemon for every client but a `koteli-cli chat` without
`--resume`, which runs it in its own process, so the daemon neither keeps nor
lists that conversation. Any other client starts a turn over
`session.send` or `chat_agent.start` and only renders it: the loop, its tools, and its workspace
writes execute behind the daemon boundary, confined to the daemon's project
root. Confirmations are answered by id over `chat_agent.confirm`, from any
attached client. Every turn ends with a transcript the client sends back next
turn; a turn that failed or was stopped keeps its request and its
completed tool calls ([below](#a-stopped-or-failed-turn)), and one that
stopped before any tool call is the conversation before it plus what a retry
needs. The TUI keeps only tool *definitions*, to estimate its context.
Interrupting stops the turn in the daemon; quitting the TUI leaves a turn it
started running there and says so, and a reopened TUI follows it or adopts
its end from the stored session
([migration](../migrations/2026-11-turns-outlive-the-tui.md)). A session runs one agent turn at a time, and a
client whose connection drops re-attaches from the last update it received
rather than treating the turn as failed. See
[ADR-0005](../adr/0005-daemon-owned-agent-loop.md).

The daemon keeps each session of its project
([ADR-0015](../adr/0015-daemon-owned-conversations.md), built in I-045 S2):
one record per session under
`~/.koteli/runtime/<project>/sessions/<id>.json` (`schema_version: 2`, the id
as `session_id`; `conversations/` and `schema_version: 1` before 2026-12, moved
and read as they are by the store at its first use, with a
`conversations.v1-backup/` copy kept; rewritten whole through a temp file, sync, and rename; the directory is the
user's alone), holding its title (the first user line unless set), times,
model choices, messages with tool calls and results, the last turn's outcome
(`running`, `completed`, `failed`, `cancelled`, `interrupted`), and the turn a
retry replays. `session.send` runs a turn with only its new messages and
the daemon supplies the history; `session.compact` replaces older whole
turns with one summary (by the `compactor` profile, else the session's model,
else built from the messages), and `session.undo` also takes the turn out of the session's
conversation, by the turn starts the record keeps (I-045 S4a);
`session.list`, `messages` (paged), `create`, `rename`, `delete`, and
`permissions` complete the set (the `conversation.*` names they had before
2026-12 still answer for one release)
([methods](interaction-model.md#supported-methods)). While a turn runs, the
record holds the conversation before it and the turn as its replay. An
interrupt asks the turn to stop, and the turn stores its own end, what it
kept, as `cancelled`; one that has not ended 10 s later is aborted and stored
`cancelled` with nothing kept, as every interrupted turn was before I-092 S2.
A daemon asked to stop stops its running turns the same way, each storing
what it kept as `interrupted` (I-092 S3); one killed or crashed mid-turn leaves it
`interrupted` on the next daemon's first session call (a task it
delegated resumes on its own and its end arrives as a notice in the
session, see [resuming at
start](../core/execution-runtime.md#resuming-at-start)); either is
replayable with `retry` unless the turn had called a tool. `session.import`
(`chat_agent.start`) with `history` still works for one migration release, as an import: the
client's history replaces the stored conversation (an empty one empties it),
and the turn's end is stored. The TUI sends a turn with `session.send`
when the daemon's copy has the tab's length and last message, and imports
otherwise (no stored copy, an older daemon, a copy that differs, a retry); it
compacts through `session.compact` and applies the same cut to its local
session, compacting locally only when the daemon cannot. It reads the stored
session to catch up after a quit (S3a); a prompt the tab shows and the daemon
keeps only as the failed turn's replay is no difference between the two (I-105
S6). The GUI and `koteli-cli chat --resume`
send a session the daemon keeps only the new message (S4c, S4d); the GUI
imports a new session's first turn, and `koteli-cli ask`, which always opens a
new session, imports its one turn. Nothing is evicted; a client deletes a
session.

Each session has an unattended mode (I-045 S3b), chosen with
`session.create`, `session.send`, or an importing
`chat_agent.start` and kept in its record, else
`[sessions] unattended`
([configuration](../architecture/configuration.md)). In `wait` (the default)
a prompt waits up to `unattended_wait` (24 h by default) while no client is
attached to the turn, and 300 s from when a client attaches; past that it is
denied as unanswered, as before. `session.list` names the prompt a
running turn waits on (`awaiting`). In `automate` no prompt is shown: a tool
confirmation is allowed (the turn has only the tools its profile grants), the
merge gate follows `automate_merge`, and a worker's question is told no human
is available; each answer is recorded as decided by `policy`, and the
transcript keeps the call and its result.

Several clients share one session's stream (I-045 S4b): every agent turn
opens with `UserMessage`, naming the connection that sent it (`client-<n>`;
`in-process` for the CLI's local gateway), and an answered, expired, or
automated prompt is published as `PromptResolved`, the first answer
winning. In `automate` the merge gate and a worker's question are never
shown, but their answers are still published, `by_client: "automation"`:
the gate's as `allow_once` or `deny` (`automate_merge`), a question's as
`ask_agent` with the reply the worker got (I-046 S4). Both reach only attachments that ask for them in
`chat_session.attach`'s `events`. The TUI asks for `prompt_resolved`;
`koteli-cli chat --resume <id>` asks for both and shows another client's turns
and answers (I-045 S4c, [CLI](interaction-model.md#cli-koteli-cli)); the GUI
lists and opens the daemon's sessions, asks for both, and follows a turn
another client starts on an open thread (I-045 S4d,
[GUI](interaction-model.md#gui-koteli-gui)).

Every prompt also arrives in one typed shape, `Prompt` (I-045 S5), to clients
that ask for it: its kind (a tool's permission, the merge gate, a worker's
question), the answers that apply, and whether it takes text; the GUI and
`koteli-cli` (`chat --resume`, `ask --interactive`) answer a worker's question
in text.

A client that attaches mid-turn replays the turn without being asked again
what was already settled (a replayed prompt whose `PromptResolved` is in the
replay arrives as an empty delta), and `session.list` stops naming a
prompt as `awaiting` once it is answered or expires.

Seen live (I-045 S6, 2026-11-24), against a real `kotelid` and a scripted
model whose worker asks a question: in the TUI (Build), `TARGETS: src/a.rs`
was allowed to delegate, and `/exit` while the worker ran printed `A turn
keeps running in kotelid: "TARGETS: src/a.rs"`; the worker then asked
`Which marker text should I append?` with no client attached, and the list
said `running awaiting=ask_human`; `koteli-cli chat --resume <id>` followed
the running turn, showed `· run_coding_task allowed by client-6` (not asked
again) and the question as a typed prompt, and answered `use the S6 marker`
in text; the worker received `The human answered: use the S6 marker`, wrote
it into `src/a.rs`, and the task merged (`Merged`, verification `PARTIAL`, no
`Cargo.toml`); the conversation ended `completed`. The run first found the
two faults the previous paragraph describes as fixed.

The TUI answers prompts as before: its confirmation's `Ask agent` choice
sends typed text, which a worker's question takes as its answer.

The TUI's session picker lists the daemon's sessions, those another
client started included, marked `awaiting you` while a prompt waits and
`running` while a turn runs, and
opens one it never had into a local session under the same id (I-046 S1,
[TUI](interaction-model.md#tui-koteli)). Renaming or deleting a session
there changes the daemon's record first (`session.rename`,
`session.delete`) and the local session after, so a deleted one does
not come back in the next listing; a daemon without the methods, or a
session it never had, leaves only the local change.

Every client shows and switches the mode (I-046 S2): the TUI's and the
GUI's `/unattended [wait|automate]`, sent once with the next turn, and
`koteli-cli ask --unattended`, whose `wait` leaves a prompt it would deny for
another client
([interaction model](interaction-model.md#cli-koteli-cli)). Seen live
against a stub model: `ask --unattended automate` without `--yes` ran a
delegation to `Merged`, its worker's question answered by policy; a TUI set
`automate` on a conversation's first turn and `wait` on its second
(`conversation.send`), and the record kept each.

The TUI shows a worker's question as a question with an answer box, and
`Ctrl+Q` quits while a prompt is open, leaving it unanswered in the daemon
(I-046 S3, [TUI](interaction-model.md#tui-koteli)). Seen live in a pty: a
worker's question opened as `A worker asks` with `Answer:`, the typed
answer reached the worker and the task merged; in a second run `Ctrl+Q`
quit with the usual notice and `conversation list` still showed the
conversation `awaiting you: ask_human`.

Seen live (I-046 S4): `koteli-cli ask --unattended automate` delegated a
high-risk target, and a client attaching to the finished turn with
`prompt_resolved` replayed three answers by `automation`: `run_coding_task`
allowed, the worker's `ask_human` answered, and `merge_unverified` denied
(the default `automate_merge = "refuse"`, so the change was discarded).

Seen live end to end (I-046 S5, a real `kotelid` with the stub model, the
TUI in a pty): `koteli-cli ask --unattended wait "TARGETS: src/a.rs"` printed
`run_coding_task waits for an answer from another client` and kept running;
`conversation list` showed `awaiting you: run_coding_task, unattended: wait`.
A fresh TUI's `/sessions` listed `TARGETS: src/a.rs … daemon … awaiting you:
run_coding_task`; Enter showed `Opening the conversation from the daemon…`
and `Loaded session`, then the tool prompt, which it allowed. When the
worker asked, `ask` printed `ask_human waits for an answer from another
client`, the list showed `awaiting you: ask_human`, and the TUI opened
`A worker asks` with the question and an answer box; the typed answer
reached the worker (`The human answered: append the word koteli`), the task
merged, and `ask` reported it `Merged`.

## Choosing the model and thinking level

`chat_agent.start` names the turn's agent role as `profile`, and may name
two more things (I-043):

- `model_profile`: another declared profile whose model answers the turn.
  The daemon takes its provider, model, key, endpoint, and context window,
  and keeps the role profile's prompt and tool permissions, so choosing a
  model never widens what a turn may do. Keys and endpoints stay in the
  daemon's configuration; only the profile's name crosses the wire. An
  unknown name refuses the turn (`agent profile "x" is not configured`).
- `reasoning_effort`: `off`, `low`, `medium`, or `high`, carried on every
  model call of the turn, continuations included. No value leaves the
  thinking to the model; `off` asks for none where the provider takes that
  (the table below), and every profile accepts it. Any other level must be in
  the answering profile's
  `reasoning` list in `agents.toml`
  ([configuration](../architecture/configuration.md#agentstoml-and-prompts));
  otherwise the turn is refused, naming the profile, the level, and the key
  to add.

`get_agent_profiles` reports each profile's `reasoning` list, empty when
none is declared. A daemon from before I-043 sends no `reasoning` field and
ignores both start fields, so a client offers the choice only when the field
is present. The TUI offers the choice through `/models`
([interaction model](interaction-model.md)), which also offers every model a
usable provider serves, sent as `model` (`provider/model`, I-082 S8), where
any level is passed on; `koteli-cli ask --model` names one too, and so does
the GUI's `/model provider/model`, which completes from `model.list` by every
word typed after it and `/model default` resets (I-082 S8c).

Each provider adapter sends the level in its own request, and sends nothing
for no level (I-043 S2). `off` is sent to LM Studio and Ollama only, as
`reasoning_effort: "none"` (T-500): they take it for any model they serve,
and their models think unless asked not to. Elsewhere it depends on the
model, and one that must think refuses the request, so `off` sends nothing
there and the TUI does not offer it.

| Provider | `low` / `medium` / `high` |
|---|---|
| OpenAI-compatible | top-level `reasoning_effort` of the same name |
| Anthropic | `thinking: {type: "adaptive"}` and `output_config.effort` of the same name; the profile's `temperature` is left out, because the API refuses non-default sampling while the model thinks |
| Gemini 2.5 (`gemini-2.*`) | `generationConfig.thinkingConfig.thinkingBudget` of 1,024 / 8,192 / 24,576 tokens |
| Other Gemini models | `generationConfig.thinkingConfig.thinkingLevel` of the same name |

Not every model accepts every level, and some refuse any reasoning setting
(older Anthropic models take only `budget_tokens`; a non-reasoning OpenAI
model refuses `reasoning_effort`). That is why a profile lists only the levels
its model accepts: an undeclared level never reaches the provider. The
shapes follow each provider's documentation as of 2026-11-19.

Live checks, one request at `low` each
(`cargo test -p koteli-infrastructure --test reasoning_live -- --ignored --nocapture`,
which takes a `~/.koteli` profile and refuses without one), on 2026-11-20:

| Provider and model | Answer |
|---|---|
| Kilo gateway, `nvidia/nemotron-3.5-super-vl:free` | accepted; the answer came with reasoning |
| Kilo gateway, `cohere/north-mini-code:free` | accepted; the answer came with reasoning |
| Mistral, `ministral-3b-2512` | `400`, `reasoning_effort is not enabled for this model`: the field is known, and this model is one a profile must not declare `reasoning` for |
| Anthropic, Gemini | not run: no profile for them (UNVERIFIED) |

## Prompt caching

Each model call repeats the whole conversation. Anthropic can keep it, but only
when the request marks up to where (T-519), so for provider `anthropic` koteli
marks two blocks (`cache_control`, with the default lifetime of five minutes):
the system prompt, which holds for the tools before it too, and the last block
of the conversation. The next call reads everything up to there at a fraction of
the input price, and writing it costs a quarter more than plain input
([prices](https://platform.claude.com/docs/en/build-with-claude/prompt-caching#pricing)).

- Only a request that offers tools is marked: an agent's next call repeats it. A
  compaction or a side question is asked once, so a mark would only cost more.
- The last allowed call of a turn, which forbids tools, marks the system prompt
  only, since no later request repeats its messages with that choice.
- A request must start exactly as the one before. A turn only adds to the end; a
  shortened request ([full window](../architecture/smart-compaction.md#when-a-turn-fills-the-window)),
  a compaction, or another model, agent, or thinking level starts anew.
- After a pause of over five minutes, the next call writes the conversation
  again.
- A Claude model behind an OpenAI-compatible gateway gets no marks.

The status bar can show the cached share of the last call (`/preferences`), and
[`[prices]`](../architecture/configuration.md) takes a price for each kind.

## Routing

A default turn is not routed: `[router] mode` is `off` unless set
(I-098 S2, A1), so its model gets no verdict about the user's message, the
conversation no notice, and no turn is marked ephemeral. Under
`[router] mode = "advise"` each fresh daemon turn is first classed by the
deterministic
[interaction router](../semantic/interaction-routing.md#what-exists-today):
its `Routing:` note follows the project instructions on
the turn's model calls and is never stored, and the conversation gets the
same line as a notice when a `new_task` turn with targets ends. Every
message reaches the turn's model, which makes the change itself or
delegates it (I-087 S2): until then `decide`, the default since I-082 S5,
delegated a `new_task` turn with targets without a chat model call
(I-066), and a `decide` setting is now read as `advise`, with a warning. A
change that names no file is a `new_task` too: over the whole project in
an empty one, and elsewhere with no targets, so the turn's model finds the
files (I-086). A turn's own tools are what its profile grants; an auto
turn reads, writes, and runs commands itself (I-087 S1).

On a daemon with `[subagents] run_coding_task = true`, whatever the
router's mode, a fresh turn whose last user message names
project files or definitions (at most 8 files) also gets their compiled
history after any `Routing:` note: the project memory, the Semantic World
facts, and the recent events of those files (I-062 S3), after the
session's ledger of the tasks it delegated (I-069; also when the
message names no file), under a fixed 16 KiB with the compiled-context header
(untrusted data, source `chat_context`), likewise sent with each of the turn's
model calls and never stored
([Context Compiler](../semantic/context-compiler.md#what-exists-today), I-062 S2).
A default turn gets none (I-098 S2, A2): what it compiles is written by
delegated tasks, and each model reads the files it needs with its tools.

A message that is not a question, sent while the session's turn still
runs, joins a task that session delegated and that is still running
(the newest whose targets it names, or the only one) instead of being
refused as `TurnInProgress`: its worker receives it as a steering ask; a
message that is only `stop`, `wait`, `go on`, or begins `instead,` (and
their Japanese forms) pauses, resumes, or redirects that task instead. A
question naming nothing of the project is scoped `ephemeral` and leaves
later turns' requests after three turns, though the conversation keeps it
([scopes](../semantic/interaction-routing.md#what-exists-today), I-074 S3)
([task injection](../semantic/interaction-routing.md#what-exists-today), I-063).

## Project instructions

A daemon turn receives the `AGENTS.md` at the daemon's project root, the file
other agent harnesses read too, as guidance: the first message after the
system prompt on every model call of the turn, labelled as untrusted data
with the source `project_instructions:AGENTS.md`. It describes the project's
conventions and grants nothing; permissions stay with the profile and the
confirmation policy, and a repository cloned from elsewhere brings its own
file. At most 32 KiB is sent, cut at a character and ending with a note that
says the file's size; an empty file, a missing one, and one reached through a
link are skipped. The guidance is not part of the conversation, so the
transcript a client stores and sends back never holds it, and an edit of the
file applies from the next turn. A turn rooted in a subdirectory gets the
project root's file. A delegated task's code workers get the task
repository's file through the same loader
([worker agent](worker-agent.md#boundaries)), and so does the independent
reviewer of their change. `/init` writes a short
starting `AGENTS.md` when the project has none (I-016 S5).

## Taught memory

What the user asks koteli to keep is in two Markdown files the user can
open and edit ([ADR-0019](../adr/0019-taught-memory.md), I-093 S2): the
user's, `~/.koteli/MEMORY.md`, for every project, and the project's,
`MEMORY.md` in the directory the daemon keeps for it under
`~/.koteli/runtime/`, never in the repository. A daemon turn whose
profile may write has `remember` ([contract](#built-in-tool-contracts)),
which appends one item a line, `- <text> (session <id>, <date>)`, and keeps
the rest of the file as it was; the user removes an item by editing the
file. Every model call of a daemon turn receives both files right after
`AGENTS.md`, and every attempt of a delegated task's code workers receives
them after the worker's instructions: each file at most 8 KiB, its newest
lines kept when longer, as the user's own instructions with the source
`memory:user` or `memory:project` (I-093 D23: as untrusted data a preference
was refused as "reference only"), headed by a line saying to follow them
unless the user's current message or `AGENTS.md` says otherwise, and that
they grant no permission. They are read again for each turn and
each attempt and never stored in the transcript, so an edit applies at
once and a compaction cannot drop them; a missing or empty file adds
nothing. The in-process `koteli-cli chat` reads and writes the same files,
though it keeps its other state in a temporary directory (I-093 D22); a
runtime with no home at all (a test) keeps them there too. `/memory` in
the TUI and in `koteli-cli chat` lists the items, numbered across both
files with the user's first, and `/memory remove <n>` removes one through
`memory.remove`, which refuses when the item's text changed since it was
listed; `koteli-cli memory list` shows them after the project memory
([interaction model](interaction-model.md), I-093 S3).

## Skills

A skill is a folder whose `SKILL.md` names it and says when to use it,
followed by its instructions ([ADR-0020](../adr/0020-skills.md), I-095 S2).
A daemon turn finds skills when it starts, in the user's `~/.koteli/skills/`
and `~/.agents/skills/` (the user's home being the folder holding
`~/.koteli`) and in the project's `.agents/skills/` and `.claude/skills/`,
from the project root up to the repository root, nearest first. An
enabled [extension](#extensions)'s `skills/` folder is the user's too,
after the user's own two folders and before the project's, extensions in
name order. On a name
found more than once the user's skill wins, then the nearer folder, then
`.agents` over `.claude`. A project's skill folder, skill, or `SKILL.md`
that is a link is skipped; the user's may link anywhere. Only three
frontmatter fields are read: `name` (lowercase letters, digits, and single
hyphens, at most 64 characters), `description` (cut at 1,024 characters),
and `disable-model-invocation`. A `SKILL.md` with no frontmatter, name, or
description is skipped, and the daemon logs each skipped or hidden skill
with why.

When the turn's profile may read and a skill the model may use exists,
every model call of the turn gets the catalog right after `AGENTS.md` and
taught memory, and the turn has `skill`
([contract](#built-in-tool-contracts)); with none, the request is what it
was. The catalog lists each skill's name, scope, and description, at most
8 KiB, past which skills are listed by name only, as untrusted data with the
source `skills`, and is never stored in the transcript. A skill with
`disable-model-invocation: true` is in neither. What `skill` returns is
labelled `skill:user:<name>` or `skill:project:<name>`: a user's skill comes
back as the user's own instruction, a project's as untrusted data, as every
other tool result does (D26); neither grants a permission, so a command a
skill names is confirmed and a write follows the profile. A delegated
task's workers get no skill.

The user lists the skills with `/skills` in the TUI and `koteli-cli chat`,
and with `koteli-cli skills list`, over `skills.list`, and runs one with
`/<name> <request>` (I-095 S3, [interaction model](interaction-model.md)).
The client first asks which skills the daemon has: a listed skill runs, any
other name is answered as an unknown command. The line as typed is the
user's message and the turn names the skill (`skill` on `chat_agent.start`
and `session.send`); the daemon gives the turn the skill's instructions as
the last of its guidance, headed "The user ran the skill `<name>` (<scope>)
for this request: follow it.", a user's skill as the user's own instruction
and a project's as untrusted data, never stored in the transcript, so a
later turn has it only by loading it with `skill`. A skill kept to the
user's command runs this way too. A name the daemon has no skill for is
refused before any model call, the router's included. A built-in command
keeps its name, and `/skills` marks the skill it hides.

## MCP servers

A daemon turn whose profile grants `bash` gets the tools of the Model
Context Protocol servers the user configures in `[mcp_servers]`
([configuration](../architecture/configuration.md),
[ADR-0021](../adr/0021-extensions-mcp-first.md), I-096 S2), as it gets the
`[[command_tool]]` programs. koteli's own client speaks stdio: it starts a
server on the first turn that offers its tools, sends `initialize`, lists
`tools/list` through all its pages, and keeps the server for the daemon's
life, listing again when the server says its tools changed; a server that
exits is started again on the next turn, and one that fails to start is
logged and tried again a minute later while the turn goes on without its
tools. Each tool is offered as `mcp__<server>__<tool>` (characters other
than letters, digits, and `_` replaced by `_`, at most 64), with the
server's description, at most 2 KiB, and input schema. A call is confirmed
as a write unless the server's `allow` names the tool, runs with the
server's `timeout` (a call past it fails and is cancelled at the server, as
is one whose turn stops waiting), and returns the result's text parts,
other parts named, at most 32 KiB, as untrusted data labelled
`mcp:<server>:<tool>`; a result the server marks `isError` is a tool error.
A server's annotations (`readOnlyHint`) are not used yet. A delegated
task's workers get no server.
The user lists the servers with `/mcp` in the TUI and `koteli-cli chat`, and
with `koteli-cli mcp list`, over `mcp.list`: each with its state (running
with its tools, failed with why, or disabled) and command, each tool marked
when its server's `allow` lets it run unconfirmed; listing starts an
enabled server that is not running, as a turn would, and the turns and the
listing share the same servers (I-096 S3,
[interaction model](interaction-model.md)). A server that fails to start
is logged at info, so it stays out of the in-process chat, where `/mcp`
shows it, or for an extension's server `/plugins`.

A project's servers are read too (I-097 S2,
[ADR-0023](../adr/0023-extensions-and-project-servers.md) decision 5), by a
runtime with a koteli home: the daemon, and `koteli-cli chat`, which keeps
them where it keeps what the user taught. Each turn reads the project's
`.mcp.json` (`{"mcpServers": …}`, at most 256 KiB) anew. A server started
by a command (stdio) whose name follows the `[mcp_servers]` rule is
pending until the user approves it: never started, and none of its tools
offered. An approval is kept in the project's runtime directory
(`mcp-approvals.json`, `schema_version` 1) as a hash of the server's
command, arguments, `env`, and `cwd`, so any change makes it pending again
and stops the old process; an approved server then runs as the user's do,
except that the file's `allow` is never read, so each of its calls is
confirmed. A server named by a url or another `type`, one with no command
or an entry `[mcp_servers]` would refuse, and a name outside the rule are
skipped with why; a name the user's `[mcp_servers]` holds stays the
user's (`shadowed`); a file that is not valid JSON names no server and says
why, and an approvals file that cannot be read keeps every project's server
pending and says why. While any is pending, each turn with `bash` carries
one untrusted line, labelled `mcp`, naming each pending server by its name
only (at most 20) as waiting for the user's `/mcp approve <name>`, and
asking the model to ask the user rather than run its command; the command
line never reaches the model. `/mcp` and `koteli-cli mcp list` show the
project's servers apart, a pending one with its command line (`env`, the
program, its arguments, and `cwd`, each part with a space, a quote, or a
character a terminal would act on or hide shown escaped), the TUI's in one
notice with the project's servers first, as its notice pane keeps 4 notices
and 8 rows (I-097 S5); `/mcp approve
<name>` and `koteli-cli mcp approve <name>` approve one, and `revoke` takes
the approval back and stops it; a session's first turn in a project with a
pending server shows one line naming `/mcp`. `${VAR}` in a `.mcp.json`
value is not expanded.

## Extensions

An extension is a Claude Code plugin folder in `~/.koteli/extensions/<name>/`
([ADR-0023](../adr/0023-extensions-and-project-servers.md) decisions 1–4,
I-097 S3), read by a runtime with a koteli home: the daemon, and
`koteli-cli chat`. Each turn reads the folder and `~/.koteli/extensions.toml`
anew, so an extension added, disabled, or removed reaches the next turn
with no restart. Two parts are read: its `skills/` folder, whose skills are
the user's ([skills](#skills)), and its `.mcp.json`, read as a project's
is, with `${CLAUDE_PLUGIN_ROOT}` read as the folder and the servers map
allowed with no `mcpServers` key. An extension's server runs as the user's
do, started with the first turn that offers its tools whether or not it
calls one, except that each of its calls is
confirmed, whatever its `allow` says, and its result is untrusted data
labelled `mcp:<server>:<tool>`. A server name the user's `[mcp_servers]`
holds stays the user's, and one an extension earlier in name order holds
stays that extension's: the later one is skipped and listed with why, never
renamed; a project's `.mcp.json` server of a name an extension holds is
`shadowed`. Nothing of an extension runs inside koteli: its commands,
agents, hooks, output styles, and LSP servers are listed as not loaded. An
extension whose `.claude-plugin/plugin.json` or `.mcp.json` is not valid,
whose manifest names another name, or whose folder name is outside
letters, digits, `_`, and `-` (at most 64) is skipped with why, logged at
info, while the others load.

`koteli-cli extension add <path or git URL>` copies a plugin folder (links
left out and listed, no `.git`, at most 10,000 files and 100 MiB) or clones
a git repository and keeps its commit, then lists the extension as it
would load: its skills, each server's command line, and the parts not
loaded. It installs only after the user types `y` (`--yes` answers for
them), and refuses a name already installed, naming `remove`. `list`,
`/plugins` in the TUI, and `/plugins` in `koteli-cli chat` ask the daemon
(`extension.list`, [interaction model](interaction-model.md)), each server
a turn would start started first, as `/mcp` starts the user's, so one that
cannot start is listed failed with why. `add`, `remove`, `enable`, and
`disable` change this machine's `~/.koteli/` directly: with `--daemon`
naming a remote they are refused, and each waits for any other running,
holding `~/.koteli/extensions/.lock` while it changes the records (I-097
S5). `extensions.toml` (`schema_version` 1) holds each extension's
`source`, its git `commit`, and `enabled`.

## Tool availability and authorization

Presence is authorization; confirmation is a separate step:
`read = false` omits search/grep/read/data_analyze, `describe_image`, the code-graph tools, `world_why`, and `skill`; `write = false` omits edit/write-file and `remember`;
`bash = false` omits the shell tool, every `[[command_tool]]`, and every MCP server's tools; `create_image` needs both `write` and
`web`, and a daemon `[image]` section; `agent` comes with `read`, its
`explore` kind there ([explorers](#explorers)) and its `change` kind only
where the turn also has `write` and its own `bash`
([change agents](#change-agents)); `run_checks` needs both
`write` and `bash`, because checking the project builds and tests it;
`run_coding_task` needs both too, and is offered only under
`[subagents] run_coding_task = true` (I-091 S3), as is `world_why`. A
default turn is not offered `find_symbol`, `find_references`,
`call_graph`, `module_graph`, `data_analyze`, or `describe_image`: a
daemon's `[tools] extra` list names each it offers again, under the same
grants (I-098 S2, A4; in 168 parity runs the seven tools had 21 of 2,942
calls, and their schemas cost about 1,450 tokens a request). A daemon
turn also holds back `search_files`, `web_search`, `web_fetch`,
`run_checks`, `remember`, and `agent` where it has them: their full
definitions are not sent, and `load_tools` names each with one line; a
`load_tools` call sends the named ones from the next model request to the
end of the turn, and a call of a held-back tool by name still runs (I-103
S2; in the comparison of 2026-12-20 koteli sent 9,418 characters of
definitions a request to pi's 2,956, and `web_search` and `web_fetch` had
no call in 60 runs; `agent` since S17, a third of what was left, which in
142 runs only the two scenarios whose user asks for agents called). What is
sent keeps its order (I-103 S18): a model sees each tool's arguments as its
definition lists them, `path` before `offset`, and its own earlier calls as
it wrote them. The daemon had sorted both by name, so `path` came last
wherever the model looked, and a local model that writes it first ended the
call there: it meant to read on from line 401 and asked for the top of the
file again, up to five times in a row. A
present destructive tool still emits `ConfirmRequest` until the session authorizes it —
confirmation never adds an omitted tool or overrides a profile permission.
"Allow for this session" (`AllowSession`) authorizes the whole session, not
the turn: the daemon keeps it on the session's record
(`destructive_allowed`), so every later turn — from any client, after a
daemon restart — starts with destructive tools allowed and records a
`pre_allow` decision, until `session.permissions` (the TUI's
`/permissions reset`) revokes it. The merge gate and a worker's question are
not destructive-tool confirmations: an allow there approves that one answer.
A turn names its profile, and the daemon uses that profile's grant verbatim.
An auto turn, which names none, gets read, write, `bash`, and web, as the
seeded `build` profile does (I-087 S1; before, read and web only): the user
chose to let koteli's own agent do the work, each write and each command
confirmed unless the session allowed them, even a command the shell's risk
check would run unasked for a `build` turn (I-087 D1). On a daemon whose
`[agent_shell].mode` is `"disabled"` an auto turn opens without `bash`
rather than failing, as a profile granting `bash` there does.
The shell itself follows the daemon's configured `[agent_shell].mode`.

## Built-in tool contracts

| Tool | Arguments | Boundary |
|---|---|---|
| `search_files` | `{ pattern, max_results? }` | Project-relative paths; skips Git, session, internal store, agent-ignore entries |
| `grep_code` | `{ pattern, path_glob?, output?, max_results? }` | Every regular file under the project the agent policy lets the turn read, narrowed by `path_glob`, in sorted order, but for what the project's `.gitignore` files ignore (each file's rules under its own directory, a deeper one's first, and nothing under a directory one excludes, whatever a `!` rule says, as git and ripgrep read them; no `.git/info/exclude` or global excludes), which it counts; a binary file (a NUL in its first 8 KiB) is counted and one over 1 MiB named, never matched, and one over 1 MiB is not read, so it holds no memory and spends none of the read budget ([`file_len`](../core/repository-model.md#ownership), I-099 S3); `output` is `lines`, each matching line as `<path>:<line>: <text>` cut at 500 characters, or `files`, each file that matches as `<path>: <n> matches`, counted whole, and the first line `<n> matches in <m> files`; with none asked, a search that ends with at most 20 matches, and no more than `max_results`, answers with the lines, any other with the files (I-103 S3, S12b); at most `max_results` files or lines (default 30, at most 200); it stops at `max_results` or after reading 64 MiB, and its first line says which, with the files searched and those not reached, never "No matches" over files it did not read (I-099 S1, S1b) |
| `read_file` | `{ path, max_lines? }` | Bounded regular file under the project |
| `data_analyze` | `{ path, max_rows?, format? }` | Daemon turns only when `[tools] extra` names it (workers always); bounded CSV/JSON summary (counts, columns/keys, samples, numeric stats); `format: 'vega'` returns a Vega-Lite bar spec and `'svg'` an SVG bar chart of the first numeric column, both text and bucket-capped; read-only |
| `describe_image` | `{ path, question? }` | Daemon turns only, when `[tools] extra` names it; a PNG, JPEG, GIF, or WebP file under the turn root, at most 5 MiB, known by its bytes rather than its name; sent once, in a request of its own, to the turn's model, and only the text answer (at most 8,000 characters) returns. A model that cannot read images returns its provider's error as the tool's error; the `mock` profile names the image instead |
| `find_symbol` | `{ name, kind?, max_results? }` | Daemon turns only, when `[tools] extra` names it (explorers always); Rust definitions from the syntactic code index, paths relative to the turn root |
| `find_references` | `{ name, max_results? }` | As `find_symbol`; call sites naming `name` as written, each with its enclosing function |
| `call_graph` | `{ symbol, direction, depth?, max_nodes? }` | As `find_symbol`; callers or callees 1–3 levels deep, each edge tagged with how it was matched |
| `module_graph` | `{ module, direction, max_results? }` | As `find_symbol`; `module` is a `.rs` path, a crate name, or a crate directory, `direction` is `dependencies` or `dependents`; files or crates with the lines naming each, outside crates by name |
| `world_why` | `{ target, depth? }` | Daemon turns with a Semantic World, only under `[subagents] run_coding_task = true`; read-only; the chain `koteli-cli world why` prints for a definition (`<path>::<name>`), a path, or a task id ([causal queries](../semantic/causal-graph.md#built-so-far)), as untrusted data |
| `edit_file` | `{ path, edits: [{ old_text, new_text }] }` | Replaces exact text in an existing UTF-8 file under the project, in one or more places at once (I-103 S19): each `old_text` must occur exactly once in the file as it is before the call, and no two may overlap; when one does not fit, the result names it and no edit is made. The form with one replacement, `{ path, old_text, new_text, replace_all? }`, still works but is no longer offered: conversations stored before hold it, and a model that reads them may write another |
| `write_file` | `{ path, content }` | Bounded content under the project, creating parent directories; a final newline the content lacks is added, and the result says so, unless the file it replaces has none (T-502); overwrites, but not a file the conversation [never opened, or that changed since it did](#a-file-that-changed-since-it-was-read) |
| `bash` | `{ command, timeout_secs?, workdir?, interactive? }` | Shell command in the project at the turn root, on the host: it sees the project's files as they are, its git repository and build output included, and what it changes lands at once, which the turn's [`/undo`](#undo) takes back (I-098 S4); under `[agent_shell] mode = "oci"`, in the OCI sandbox on a copy of the turn's workspace without the hidden files, what it changed written to the project when it ends, each file only if the project did not change it meanwhile, which `/undo` takes back too (I-098 S4b); under `[subagents] run_coding_task = true`, in a copy on the host or in the sandbox, its changes staged into the turn's overlay; an [agent's](#change-agents) command that changed a file outside its part keeps none of its changes; host mode runs in a real terminal so sudo/passwd/ssh/read -p prompts work; set `interactive: true` to type an answer into the running command; the result starts with its exit code or what killed it (`exit code: none, killed by a signal: Terminated`, or `… stopped at its time limit of 60s`, T-498); risky commands need confirmation, and on the host so does one whose words name a path the agent policy hides or `.git/` ([security model](../core/security-model.md#process-execution), I-098 S4b) |
| `web_search` | `{ query, max_results? }` | Configured search backend; read-only, no project access |
| `web_fetch` | `{ url, format?, max_chars?, offset? }` | Public http/https only; private, loopback, and link-local targets refused; page chrome stripped, returned as Markdown or JSON, cached by the daemon outside the project |
| `create_image` | `{ prompt, path, size? }` | Daemon turns with an `[image]` endpoint only; destructive, so each call is confirmed (each costs money); prompt at most 4,000 characters; `path` must end in `.png` and lies under the turn root; `size` is `WIDTHxHEIGHT` or `auto`; written as the file tools write, so `/undo` takes it back; overwrites |
| `mcp__<server>__<tool>` | the server's input schema | Daemon turns with `bash` and a server in `[mcp_servers]`, one of an enabled [extension](#extensions)'s, or one of the project's `.mcp.json` the user approved; the call goes to the server over stdio with its `timeout`; confirmed unless the server's `allow` names the tool, always for an extension's or a project's server; the result's text parts, at most 32 KiB, as untrusted data labelled `mcp:<server>:<tool>`, an `isError` result a tool error ([MCP servers](#mcp-servers)) |
| `[[command_tool]]` entries | the declared parameters, all strings | Daemon turns with `bash` only; run like `bash` (in the project, or where `bash` runs in a copy, there with its changes staged) but as the declared program with argv, never a shell; a value starting with `-` or `@`, naming an absolute or parent path, holding NUL, or over 4,096 characters is refused; confirmed unless the entry sets `destructive = false` and, on the host, no value names a path the agent policy hides; output like `bash` |
| `agent` | `{ kind, prompt }` or `{ kind, parts: [{ prompt, files }] }` | Daemon turns that may read, sent once `load_tools` loads it; `kind` is one the turn offers: `explore` with a prompt of at most 16 KiB, never confirmed, one explorer that reads and answers ([explorers](#explorers)); or, where the workspace writes and has `bash`, `change`, destructive, with 2–8 parts, each a prompt of at most 16 KiB and 1–32 files relative to the turn root, never a directory, git metadata, or a file another part names, one change agent per part ([change agents](#change-agents)) |
| `run_checks` | `{ directory? }` | Destructive, offered to a turn granted `write` and `bash`; runs validation's enabled Cargo checks (`TypeCheck`, `Lint`, `Tests`, the [current checks](../core/workflow.md#current-checks)' command lines) on the project's files as they are, where the turn's `bash` runs: in the project with its own build output, so a check after the model's own build is warm, or in the OCI sandbox (I-098 S4b); under `[subagents] run_coding_task = true`, with the turn's uncommitted files in validation's warm slot or sandbox; with no task, no worker, and no commit; `directory`, inside the turn root, names the crate to build when the project root has no `Cargo.toml` (a turn rooted below the repository defaults to its own root), and with none found the crates below the root are named; returns each check's outcome, time, command, and up to 40 lines of its output; a failed check is the result, not an error (I-085 S3) |
| `remember` | `{ scope, text }` | Daemon turns only; destructive, so confirmed as a write; `scope` is `user` (`~/.koteli/MEMORY.md`, every project) or `project` (the project's `MEMORY.md` under its runtime directory), anything else refused; `text` is one line of at most 500 characters; appended as `- <text> (session <id>, <date>)`, an item the file already holds not written twice ([taught memory](#taught-memory)) |
| `load_tools` | `{ names }` | Daemon turns that hold a tool back; its description names each such tool with one line; offers the named tools' definitions from the next request to the end of the turn; reads nothing, so not confirmed; a name it cannot load refuses the whole call, naming the ones it can |
| `skill` | `{ name, file? }` | Daemon turns with a skill the model may use and `read`; reads only, so it is not confirmed and may run beside other reading calls; returns the named skill's `SKILL.md` without its frontmatter, headed by its name, scope, and folder, or with `file` that file in the skill's folder, each at most 32 KiB and cut with a note past it; refuses an unknown name, a skill kept to the user's command, an empty or absolute path, `..`, a link, and a file that is not text; a user's skill returns as the user's own instruction, a project's as untrusted data ([skills](#skills)) |
| `run_coding_task` | `{ description, targets, kind?, acceptance_criteria?, constraints? }` | Only under `[subagents] run_coding_task = true`; destructive; 1–8 targets relative to the turn root, never a path the turn already changed, and from a chat turn never one file or one coupled group ([delegating](#delegating-coding-tasks), I-087 S3); up to 8 criteria and 8 constraints of at most 512 bytes each, listed in the worker's instruction; a high-risk task ([risk](../core/task-system.md#task-contract)) without acceptance criteria is refused before it starts; submits one task and waits for its outcome, which names an elevated or high risk and its factors |

`describe_image` never puts the image in the conversation: history, the
wire, and stored sessions stay text, so a long chat does not resend it.
The question is sent as untrusted data, because the turn's model wrote it,
and the description returns as an untrusted tool result like any other.

The four code-graph tools read the daemon's index of the
project's Rust files, which also sees the turn's own writes; they are
offered when the turn is rooted inside the project, to explorers always
(ADR-0024 Decision 1) and to the root turn only as `[tools] extra` names
them. See
[Semantic indexing](../operations/semantic-indexing.md) for what an edge's
provenance means and where the index stops.

`web_search` and `web_fetch` require the `web` permission (default on) and
return third-party content labelled as untrusted data, never instructions. See
[Web tools](../core/web-tools.md) for backends and network boundaries.

No `ask_llm` or `run_agent_task` tool exists, the GUI composes no catalog
of its own (its turns use the daemon's), and the TUI has no `@agent`
delegation mention. Old TUI sessions may render
retired tool names — renderer compatibility never makes those tools available.

### A file that changed since it was read

A conversation remembers which version (content hash) of each file it last
read or wrote with `read_file`, `write_file`, or `edit_file`, or was shown
whole. `write_file` over a file that holds another version by now is refused
and writes nothing; its error tells the model to read the file again and redo
the write on what it holds now (I-103 S12c). So what the user, another session,
a fork, one of the turn's agents, or a command changed meanwhile is not lost
unnoticed, whether the conversation read the file in the same turn or in an
earlier one: live, a turn had replaced a file it read in an earlier turn and
dropped its fork's change to it
([P23](../quality/parity-baseline.md#i-103-rerun-2026-12-23)).

A file the conversation never opened has no version to compare, so
`write_file` over it is refused too, until the conversation reads it (I-103
S12e); the tool's description says so. A file shown whole in a message counts
as opened: one attached with the TUI's `@file` to the message that starts a
turn, and each file in a change agent's brief. A new or empty file, and one
deleted since, is written as before.

A file that a `bash` command showed whole counts as opened too, at the version
it holds when the command ends (I-103 S14). It was shown whole when its text
stands in the command's output as whole lines. Only the files that the command
or its output names are compared, shell patterns such as `src/*.rs` in the
command included, from the turn root and from `workdir`. So these are read
with `read_file` before they are replaced: a file of which a command showed a
part or numbered lines, one longer than the 4,000 characters an output is cut
at, one with `\r\n` line ends, which an output drops, one that neither the
command nor its output names, as after `cd`, and one a command made without
showing it, as `cargo init` does. A `grep_code` match does not count, nor does
the output of a `[[command_tool]]` or an MCP server.

`edit_file` is not refused, since it replaces only text it finds in the file
as it is now, but an edit of a file that changed, or that the conversation
never opened, does not count as having read it. What a command writes is not
checked. A file past what `read_file` shows (1 MiB) is written once the
conversation asked to read it and was told so. An agent's conversation is its
own: it knows what it was shown, read, and wrote itself, while it runs. A
task's worker under `run_coding_task` is checked when its task commits
([consistency model](../core/consistency-model.md#current-behavior)), and a
conversation without `read_file` is not checked, since it could not read.

The daemon keeps the versions on the session's record (`seen_files`, by path
under the project root), so they hold after a daemon restart and go with a
fork. A turn that stopped or failed keeps the older version of a file it read
at two, since what it read last may have left the conversation with it. After
`/undo`, a file the undone turn wrote counts as changed. A session an older
daemon wrote has no versions, so it reads a file again before it replaces it.
Some changes can still be missed:

- one that lands between the comparison and the write, since no lock holds the
  file;
- one to a file read, or shown by a command, and written in a single model
  response, whose write was composed before the answer;
- one that takes away only a file's first or last lines while the command that
  showed them still runs, since what is left was shown too;
- one a turn had only read when `/undo` took it back, since the conversation
  loses that reading while the record keeps the version.

## Undo

A daemon turn that changes files leaves, in daemon memory, the changes
that take it back, each carrying the hash of what the turn left. A default
turn writes in place (I-098 S4, [ADR-0025](../adr/0025-commands-and-writes-in-the-project.md)),
and its record holds each file's content before the turn first changed it:
the file tools record it as they write; a command is snapshotted before and
after it runs, in a git directory of the daemon's own under
`~/.koteli/runtime/<root-hash>/snapshots/` (its own index, the turn root as
its work tree, the project's `.git` never touched), which leaves out what
`.gitignore` and the agent policy hide, so build output and secrets are not
undone, and a file over 16 MiB that no snapshot holds yet: one untracked
1 GiB file made the first snapshot take 19.8 s and store 1,024 MiB (I-098
S4b), and a command that changes such a file says `/undo` cannot take that
change back. One write or command of a turn runs at a time, so a command's
snapshots hold only its own changes. Each turn's end prunes the snapshots'
objects older than a day that their index no longer holds (I-098 S7): the
records hold what `/undo` needs, and a day leaves a command another
conversation runs meanwhile its snapshot before. The record is written again after
each write and command, so a turn whose daemon was killed can be undone
after the restart. Without `git` on the `PATH` only the file tools' writes
are kept: a command's result says `/undo` cannot take back what it changed,
and an agent's command is refused. `/undo` names what it could not take
back (`not_taken_back`, I-098 S7): a command's changes made without `git`, a
file over the cap a command changed, a line the turn remembered, which stays
in `MEMORY.md` until `/memory` removes it (T-509), and, when the turn ran a
command, what its commands did to files `.gitignore` or the agent policy
hides. It removes the directories the turn made if they are empty then; git
records no directory, so each snapshot lists the project's, those hidden from
it aside (T-509). Outside a git repository a restored file gets back the
modification date it had before the turn, which the file tools and the
snapshots note there (T-511). In a git repository it has the date of the
undo, as after a `git checkout`: `make` and `cargo` rebuild what is newer
than their last output, so a file with its old date would pass for built
after a build in between. A project built outside git has that limit: touch
the restored files, or build it from clean. The TUI
shows each as a warning and `koteli-cli chat` as a `Not taken back:` line.
A turn whose only change no snapshot held keeps a record of the notes
alone, so its `/undo` still names them; a turn that ran a command and
changed nothing else keeps none. Under `[agent_shell] mode = "oci"` a
command's changes are known from its copy, so they are recorded as the file
tools' writes are, with no snapshot (I-098 S4b). A turn under `[subagents]
run_coding_task = true` stages its writes instead, and its record is built
from its overlay just before its commit.
`chat_agent.undo` applies
them as one change proposal, in the working tree for a turn in place
(nothing copied into the content store, I-098 S7) and on the project store
for a staged one, so a file edited since the turn refuses the whole undo, naming each such file (T-501),
before anything is written. Turns are taken
back newest first, never while a turn runs in the session. Records are
bounded (20 per session, 64 MiB in all). `kotelid` also writes each to
`~/.koteli/runtime/<project-hash>/undo/<sequence>.json` (format version 1:
the session and turn ids, the project root, whether the turn delegated,
each inverse change with its content in base64, and, when there are any,
three fields an older daemon ignores: `notes`, what it cannot take back;
`dates`, nanoseconds since 1970 by path; `made_dirs`, the directories the
turn made) and loads them at start,
so they survive a restart; an undone or evicted record's file is deleted,
and one that does not parse or that a newer koteli wrote is skipped with a
warning and left in place. Like worker checkpoints, the files hold earlier
contents of project files. A daemon without a koteli home, such as
`koteli-cli chat`'s in-process one, keeps them in memory only. A
delegated coding task merged through the task pipeline and is not undone
(ADR-0006); the result says so. The TUI's and `koteli-cli chat`'s `/undo` use this; see the
[interaction model](interaction-model.md).

## Forks

`/fork [request]` goes on in a copy of the session, the session it came
from left as it was (I-094 S2, [ADR-0022](../adr/0022-side-questions-and-forks.md)
Decisions 3 to 5). The daemon makes the copy (`session.fork`) under its
session store's lock: a new session holding the source's conversation as
stored, the context that conversation was built on, the versions of the files
it [saw](#a-file-that-changed-since-it-was-read), and its model, profile, and
reasoning effort, titled after the request (or the source's title, marked
`(fork)`), its record noting `forked_from` (the source's id and the
number of messages copied). It does not copy "allow for this session", so
the copy asks again before a destructive tool; nor the unattended mode, the
undo marks, the outcome, or a pending retry, so `/undo` in the copy reaches
only its own turns. While a turn runs in the source, its record holds the
conversation before that turn, which is what the copy gets; the turn goes on
in the source. The request, if any, is the copy's first turn, sent with
`session.send`. Both sessions work on the one working tree, as two tabs do:
each turn's writes land as they are made (a staged turn's when it ends),
and an undo refuses a file changed since.

The TUI opens the copy in a new focused tab, the source's tab and its turn
going on behind it. `koteli-cli chat --resume` goes on in the copy and prints
the source's id with how to return to it; the in-process `koteli-cli chat`,
whose runtime keeps no session to copy, goes on under a new conversation id
over the same history, with no file versions until it reads a file again. A tab or chat no message reached has nothing to fork,
and a daemon that does not list `session_fork` is never sent the method: the
client says it cannot fork. Forking from an earlier message, the GUI, and
the web dashboard are not built.

## Side questions

`/btw <question>` asks about the session without stopping or entering it
(I-094 S3, [ADR-0022](../adr/0022-side-questions-and-forks.md) Decisions 1,
2, and 5). The daemon answers `session.side_question` with one model call
on the model the session's next turn would run on, resolved as a turn
resolves it, sending the session's conversation as stored, a running turn's
request and the tool batches it completed, the same panel's earlier
questions and answers, and the question. A running turn shares what it has
done through a progress handle the daemon keeps beside its stop handle: set
to the turn's request when it starts, replaced after each completed tool
batch, emptied when it ends. Tool calls and results go as bracketed text
(`[called write_file {...}]`, `[tool result: ...]`, each cut at 2,000
characters), as a request that offers no tools cannot carry tool calls on
every provider; each message keeps its trust, so a tool result or a task
notice is sent as untrusted data, as a turn sends it, and is never joined
to the user's own words; the prompt tells the model it has no tools and that nothing
it writes is run, and a tool call it returns anyway is shown in the answer
as `[not run: ...]`. The answer streams to the asking client on its own
request; nothing is written to the session's record, bound to the session,
or sent with a later turn, so another client following the session sees none
of it and a compaction never meets it. A client that closes the request
stops the answer: once a piece of it can no longer be delivered, the daemon
drops the model call instead of reading the answer to its end.

The TUI shows the answer in the tab's side panel at the bottom of the
transcript, titled `btw · Esc closes`, as it streams; Esc closes the panel
before it would arm an interrupt, stopping an answer still being made, and
a follow-up carries the panel's answered questions. `koteli-cli chat`
prints the answer under a `btw ›` row, its lines indented; a follow-up
carries the side questions since the last message sent to the session.
`/btw` is taken while a turn runs in the TUI and in `koteli-cli chat
--resume`, the turn going on; the in-process `koteli-cli chat` takes it
between turns only, its input box being closed while a turn runs; after a
bare `/fork` it asks about the conversation its runtime last stored a turn
of, which the copy holds too until its first turn. A session no turn
reached has nothing to ask about, and a daemon that does not list
`side_questions` is never sent the method. Not built: `/btw` in the GUI and
the web dashboard.

## Non-code writing recipes

Rewriting, translating, summarizing (`transform_content`), and producing
structured documents (`generate_document`) are recipes over the existing
tools, not separate tools: `read_file` (or `data_analyze` for CSV/JSON) to
gather material, then `write_file` to persist the result (needs `write`;
non-file findings go in the turn's final answer). Chart output persists the
same way — `data_analyze` with `format: 'vega'` or `'svg'`, then `write_file`
the returned text as `.json` or `.svg`.

## Explorers

A daemon turn that may read can hand a broad read to an explorer with the
`agent` tool, `kind` `explore` and a `prompt`
([ADR-0024](../adr/0024-subagents.md), I-091 S2). The auto prompt tells
the model to read the project itself and to load the tool
([on demand](#tool-availability-and-authorization), I-103 S17) only when
the user asks for agents or a question needs more read than fits in its
context; the tool's description, which the turn then reads, says the same
of an explorer, and to answer from what it finds (I-103 S9). Told before
to hand off any question that needs many files read, the turn did so on
P27 in two runs of three, waited about 300 s for the explorer, and read
the same code again itself.

- **Its brief** is the prompt alone, never the conversation; the project's
  instructions and the user's taught memory go ahead of each of its
  requests, as the turn's do. It runs as a tool loop on the turn's model
  with the turn's limit of model turns.
- **Its tools** are `read_file`, `search_files`, `grep_code`, and the
  code-graph tools, on the turn's files with what the turn has staged so
  far. A write, a command, or an `agent` call of its own is refused as an
  unknown tool. It is never confirmed: it only reads.
- **Its result** is its final answer, cut at 8 KiB saying so, with a note
  when it stopped short (below); nothing it read enters the turn's
  request.
- **Its bound**, for both kinds (I-091 S6): an agent that has spent 300,000
  tokens, whose request reaches 80% of the turn's context window (when the
  window is known), or that is two model turns from its limit is told
  once to answer now from what it has, and its tool calls from the
  response that reached the bound on are not run, so the reads of that
  round cannot take its next request past the window (I-091 S5). Its result then says what it stopped at: its token budget,
  its context window, or its turn limit. Live, an explorer with no such
  bound read for 23 minutes and 1.45M tokens. An agent that reads on to
  its limit anyway answers on its last allowed call, which asks for text,
  as a turn's does (I-100 S1), and one that keeps asking for a refused
  call answers on the call after its third refusal (S2).
- **Its tokens are the turn's**, for both kinds: each agent's model calls
  count in the turn's usage, so in the `done · <n> tokens` line clients
  show and the session's total, and in the daemon's chat usage under the
  turn's model.
- **At once**: explore calls of one response run together. Every agent of
  a turn, explorers and change agents, counts against one limit: one at a
  time when the turn's model runs on this machine (`lm-studio`, `ollama`)
  unless `[subagents] local_at_once` raises it, at most 3 on any other
  provider; more wait their turn. A stopped turn stops its agents.
- **What clients show**, for both kinds (Decision 7): each step of an
  agent is a progress line under the `agent` call that started it, a
  change agent's opening `agent <n>:`. The TUI shows them under the call's
  heading (`Exploring <prompt>`, `Changing with agents <files>`) while it
  runs and folds them into its row when it ends; `koteli-cli chat` and
  `ask` print them as the call runs, without the task label a delegated
  task's lines carry. Only the call's result enters the conversation, so
  the session record is unchanged.

## Change agents

A daemon turn whose workspace writes and has `bash` can hand two or more
parts of one change to change agents with the `agent` tool, `kind` `change`
([ADR-0024](../adr/0024-subagents.md), I-091 S3). The auto prompt tells the
model to load the tool only when the user asks for agents (or for a read
that would not fit); its description, which the turn then reads, says to
use `change` only then or for parts that can be made apart, and to make a
small change itself.

- **Refused before any agent starts**: fewer than two parts (the turn's own
  change), a part with no file or naming a directory, or two parts naming
  one file, each saying why. `parts` may come as the list or as a string
  holding it as JSON, a backslash JSON has no escape for (`` \` ``)
  dropped, as a live model sent it (I-091 S6).
- **One agent per part**, a tool loop on the turn's model with the turn's
  limit of model turns. It starts from a brief, not the conversation: its
  part's prompt and files; what its files share with the other parts' by
  the plan's coupling (`` `src/lib.rs` uses `src/util.rs`; part 2 changes
  `src/util.rs` ``), said to change at the same time; each of its files as
  a `file:` message (one longer than 24 KiB named, to be read); and the
  code map of its files. The project's instructions and the user's taught
  memory go ahead of each of its requests, as the turn's do. It has an
  [explorer's bound](#explorers), and its tokens are the turn's.
- **Its tools** are the turn's reading tools, `write_file` and `edit_file`
  held to its part's files, and a `bash`. A command in a copy (`oci`, or a
  staged turn) that changed any other file keeps none of its changes, and
  its result names the files. In place, a command keeps what changed:
  its before and after snapshots cannot tell its change from a file the user
  or another conversation saved while it ran, and putting those back would
  revert their work (I-098 S7). Its result names each file outside its part,
  the `agent` call's result names them again for the turn ("its commands
  also changed … outside its files"), and `/undo` takes them back with the
  turn. It has no `agent` tool. Everything
  it writes is the turn's, so a stop and one `/undo` cover it: a turn
  stopped while its agents run
  keeps what they wrote, and the `agent` call stays in the conversation
  with a result naming each agent's changed files (I-091 S5).
- **Confirmations**: each destructive call is asked through the turn as
  the turn's own are, its question opening `agent <n> (<files>) asks to run
  <tool>.`; questions come one at a time; an allow for the session given to
  any of them, or before the turn, holds for the turn and its agents, and
  `automate` mode answers them as it answers the turn's.
- **At once**: the turn's one limit on agents ([explorers](#explorers)):
  one at a time on a model running on this machine unless
  `[subagents] local_at_once` raises it, at most 3 elsewhere.
- **The result**: when every agent is done, `run_checks` runs once on the
  turn's changes, and the call's result is each agent's answer (cut at
  4 KiB), the files it changed, what it stopped at (its token budget,
  context window, or turn limit) or that it failed, and the check. Each agent's start, steps, and end show under the
  call as [explorers'](#explorers) do.

## Delegating coding tasks

Off a default turn since I-091 S3: offered only under
`[subagents] run_coding_task = true`
([change agents migration](../migrations/2026-12-change-agents.md)).
A daemon turn granted both `write` and `bash` can then hand a self-contained
change to the task pipeline with `run_coding_task`; a profile-less turn never
gets it, since the pipeline's validation runs the project's tests. It is also
offered only when the daemon's task repository is the project (not
`repository_mode = "memory"`) and the turn is rooted inside it. The task runs
the turn's profile on a delegation budget
(200 000 tokens, 600 s; 600 000 tokens and 1800 s when the turn's model
runs on a local provider, `lm-studio` or `ollama`, I-083 F31), is validated and committed by the workflow like any
task, and several targets split into one sub-task per group of coupled
targets ([execution plans](../core/adaptive-orchestration.md#what-exists-today)). A target is refused
when the turn already changed that path or anything under it. A `Cargo.toml`
target whose crate has no `src/main.rs` or `src/lib.rs`, on disk or among the
targets, brings `src/main.rs` (`src/lib.rs` when the description names it) as
a target too, so the crate can build (I-083 F34, the user's choice).

A chat turn's delegation whose targets, so resolved, are one file, or files
the plan would keep in one group, is refused before any task starts
(I-087 S3, D3 of the [agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md)):
one worker would make the whole change from the description alone, while
the turn, which may write, can make it with the conversation in hand. The
guard reads the coupling the behavior factory plans from (calls between the
targets in the code graph, and the paths their text names) with the build
structure (a manifest builds the files under it; a file may declare a new
Rust module), so what it accepts as separate groups is what the plan
splits. The refusal is the tool's error, naming the files as the turn names
them and the joins that tie them (``its targets `src/lib.rs`, `src/util.rs`
must change together (`src/lib.rs` uses `src/util.rs`)``), then to make the
change in the turn and delegate only files that form two or more groups;
the turn goes on, so `ask` still exits 0. Targets the analysis did not join
(non-Rust, new, or unindexed files) are separate groups, so refusing needs
evidence; a lone directory target (`src/`, `.`) is accepted, as is a
paired peer's delegation, whose agent cannot edit this daemon's files.

The call waits —
streaming the task's thinking steps, tool calls, and outputs into the
conversation as display-only progress lines (check results come with the
outcome: no build or test event is published yet; sampled at 1 Hz
with a count of folded lines; each step — an agent's lifecycle change, a
commit or check kept as evidence, the task's completion — at once, never
folded; failures and rejections at once as `critical: …`; never into history; resynced at the oldest retained event when
the journal gaps; [state deltas](../core/adaptive-orchestration.md#what-exists-today)) — cancels the task 30 s
past its budget, when the turn is interrupted, or when
it loses sight of the task, and returns the outcome: the plan the system
chose (mode, steps, deciding rules, the gateway's answer), sub-task states, failure
reasons, the checks the system ran on each task (passed, failed, or skipped
and why), the commits and critical events the runtime journaled, usage, and
the agent's report labelled as model output. A merge whose checks all passed,
`Tests` among them, says the project was already built and tested with the
change, so the chat model does not re-run them to confirm it. A high-risk change whose checks
reach only `PARTIAL` or `UNVERIFIED` waits before its commit for the turn's
human: the call raises a `merge_unverified` confirmation naming the risk and
the skipped or failed checks, and only an allow merges it (`ask --yes`
pre-approves it like every confirmation; plain `ask` refuses the delegation
itself, so never reaches it; a deny or 300 s of silence discards the
change). The commit happens outside the turn's
transaction, so a failed turn whose delegated work may have merged cannot be
retried. See [ADR-0006](../adr/0006-chat-delegates-coding-tasks.md).

## Project path boundary

Interactive file operations use `ProjectPathResolver`: logical
project-relative inputs only; parent traversal, absolute/prefixed paths,
non-portable components, and `.koteli/store` rejected; existing paths
canonicalized under the project root; escaping symlinks/reparse aliases
rejected; repository traversal never follows links; read/grep/prompt/ignore/
write inputs size-limited. Search and grep output is project-relative —
absolute-output parsers must migrate.

## Process boundary

Agents run processes only through `bash`, governed by `[agent_shell].mode`
(see the [security model](../core/security-model.md#process-execution)). The
structured `run_command` adapter (program plus argument array, `cargo`/`git`/
`rustc` only) exists but no catalog offers it. Host-mode `bash` is
application authorization, not an OS sandbox: authorized compilers, build
scripts, Git hooks, or PATH executables run with koteli's OS permissions and
may use network or host resources — use an external container/VM boundary for
untrusted repositories. Confirmation authorizes the operation; it creates no
filesystem, network, credential, or child-process isolation.

A host-mode command has a terminal of its own, which closes when the command
ends. Its result holds all that it printed by then, however busy the computer
is, cut at 4,000 characters. Neither the call nor the turn waits for a process
that the command leaves running (T-466). `server &` ends with the command. One
that detaches, as `setsid server &` does, runs on, but what it writes to the
closed terminal fails, so give it a file: `setsid server > server.log 2>&1 &`.

## Child-task workflow

Worker writes land in a private `WorkspaceRepository` overlay; the workflow
then forms a validated `WorkspaceView` (original hashes required for
modify/delete), materializes base plus proposal in a temp directory, validates
there, hash-binds validated bytes to commit bytes, and commits through
optimistic preflight plus multi-file transaction (full restore on ordinary
failure). See [Workflow](../core/workflow.md). Validation failure leaves the
base unchanged. `kotelid` undoes an interrupted commit at its next start;
residue it cannot prove safe persists under `.koteli/store/transactions` and
fails startup with `RepoError::InterruptedTransaction` instead of presenting
partial state.

## Concurrent tool calls

Tool calls of one model response are decided one at a time, in the model's
order (confirmations included), before any of them runs. Consecutive calls
whose tools declare `ToolConcurrency::Shared` then run together, at most 8:
file reads, search and grep, code-graph queries, `describe_image`,
`web_search`, `web_fetch`, `run_coding_task`, and an `agent` call of kind
`explore`. Every other tool (edits,
writes, shells, commands, image creation, `spawn_subtask`, `check_change`) is
exclusive: it starts after every earlier call finished, and later calls wait
for it; so are `run_checks`, which waits for validation's build slot anyway,
and an `agent` call of kind `change`, whose agents write the turn's files. Results enter the conversation in the model's order; clients hear
each one as it finishes. The chat turn always allows this; a worker allows it
only while it runs on its own, so a human steering or interrupting it still
sees each call's effect before deciding the next.

Two delegations in one response therefore run at the same time; tasks whose
targets overlap still wait for each other at dispatch. Each delegation's
progress lines carry its call id (`ToolProgress.call_id`), so the TUI and GUI
show them under the right call (the plain CLI prefixes each line with the
end of its task id, as the delegation's report names it), and the turn's human is asked one completion
question at a time. The TUI keeps a pending question while other calls report
progress or finish; the asked call's own result or the turn's next step
settles it.

Each call is timed: the tool loop passes the duration to its observer and logs
it at debug level, and a worker's `AgentNodeToolCall` event carries it as
`duration_ms`. The chat agent logs each of its own tool calls (`chat tool call
done`) and model turns (`chat model turn done`) at info level with
`elapsed_ms`, so a turn's time outside its delegations is measurable.

## Events and continuation limits

`ChatEvent` streams tokens and thoughts, retry status, tool calls/results,
confirmation requests, token/LLM telemetry, context warnings, completion, and
structured failure. A running tool that supports it also streams
`ToolOutput`: the newest bounded output tail plus a total line count, sent at
most every 200 ms and flushed when the call settles. It is display-only — it
never enters the conversation, the model's context, or the token count — and
the final `ToolSuccess` output stays authoritative for the tool result. The
daemon's `ChatAgentEvent` carries the same event over the wire; its session
replay keeps only the newest tail per call, blanking superseded snapshots so a
long command cannot grow the retained history without bound. `max_turns`
(default 50) sizes one tool-loop chunk;
`max_turn_continuations` (default 4) allows further chunks before the final
limit. A chat turn runs one tool with the same arguments at most twice in a
row, and at most twice while the turn has nothing new
(`MAX_IDENTICAL_TOOL_CALLS`, I-087 S5, I-103 S12d). New is a call the turn
had not made before, an answer other than the one that call gave last, or a
message the user sends into the turn; so the same check after an edit, a file
read again after it changed, and a wait whose check answers something else all
run. A further call is not run, and no confirmation is asked for it; its
result says how it repeated (`already ran 2 times in a row`, or `already ran
2 times, and every call since only repeated earlier ones`) and tells the
model to use the last result, change the call, or answer, followed by the
tool's own hint when it has one (I-103 S10): a `read_file` whose result
stopped before the end of the file, at the end of its window or at the
80,000 bytes one result holds, adds `Its result stopped before line
201: to read on, call read_file with offset 201.`, worked out by reading
that window again; one cut within its first line, or refused for the file's
size, adds nothing (S13). Since S8's output limit, a model on LM Studio asked
for the same cut read again instead of reading on in 5 of 18 sessions,
against 2 of 99 before it, and three of those turns ended on this guard.
Until S12d only calls in a row counted, and twice a P11 run had two searches
take turns to the turn limit, the second time 119 times each (1,468 s, 8.75M
tokens). What still gets through: calls that repeat with a new one among them
every few calls. What is refused though it may be meant: a wait made of a
pause and a check that take turns while the check's answer stays the same, in
its third round; one command that waits for what it checks runs.
An unknown tool keeps its own error. After three model replies in a row that
held only refused repeats (`MAX_REFUSED_REPEATS`; for one repeated call, five
calls, two of them run), the turn's next model call is its last (I-100 S2):
it asks for text as the limit's last call does, told that its calls were
refused three times, and the turn answers with what the model wrote, then
`Stopped: this turn kept repeating tool calls, refused 3 times in a row. What
it changed is kept; say "go on" to continue.`; an agent does the same, its
report saying it stopped at "repeated calls refused 3 times in a row". Live,
a model asked for one refused `read_file` 241 more times, 946 s and 7.99M
tokens, before the limit stopped it. Only refused repeats count: a reply with
any other call, one that runs, an unknown tool, or one refused for another
reason, starts the count again, and so does a message the user sends into the
turn (S4), which may correct the very call the model repeats, so the call it
joins can still run tools. A reply counts once, however many of its calls were
refused (S12d), since the model reads their refusals only after it. A turn
whose calls keep failing otherwise goes on to its turn limit, as do its agents
(50 model turns each): until
I-098 S2 (A5) five rounds in a row whose calls all failed stopped it with
the last error as its answer, which ended three parity runs with no
answer, and no reference harness stops so. The turn limit ends the
turn as completed, with its writes kept. The last model call a turn may
make (the 250th by default) asks for text (I-100 S1): its request still
declares the turn's tools, so its history and cached prefix stay valid,
but asks for no tool call (`tool_choice: "none"` on an OpenAI-compatible
provider, `tool_choice: {"type": "none"}` on Anthropic,
`toolConfig.functionCallingConfig.mode: "NONE"` on Gemini), and it ends
with a prompt naming the limit, which only that request carries. The turn
answers with what the model wrote, then `Stopped: this turn reached its
limit of 250 model turns. What it changed is kept; say "go on" to
continue.`; a tool call in that answer is not run. Live, a model that
asked for one refused `read_file` 243 times answered only that message,
without what it had found (I-099 S2); opencode ends an agent's last step
the same way. Before I-087 S5 such a turn was
rolled back and failed, and live a correct, checked fix was lost that way.
A worker's tool loop has no repeat limit, and its turn limit still fails its
attempt. Context capacity tracks separately via the optional model window and
TUI compaction settings.

A message sent into a running turn (`session.steer`; in the TUI, `Enter`
while the turn runs) waits in the turn's inbox and joins the conversation
before the turn's next model call, after the results of the tool calls in
flight, so the model reads it with them; one sent while the model writes
an answer with no tool calls joins after it, and the turn goes on to answer
it instead of ending. Each joined message is announced with
`MessageJoined` where it joined, stays with the turn's request in its retry
(a turn rolled back, or one a stopped daemon replays, sends it again), and
is stored like the request. The inbox opens when the turn starts and
closes as it ends, so a message after the turn's last model call is refused
and never starts a turn; a running task the turn delegated takes it first
([task injection](../semantic/interaction-routing.md#what-exists-today)).

### A stopped or failed turn

A chat turn that ends before its answer keeps the work it completed (I-092
S2, [ADR-0017](../adr/0017-interrupted-work-resumes.md) Decision 6): one the
user interrupts (in the TUI `Esc` twice or `/stop` in the chat view, or
Alt+i on the graph view's root card; Stop or `Esc` in the GUI; Ctrl+C in
`koteli-cli chat`; Ctrl+C or `--timeout` in `ask`),
one whose provider is still down after the three cooldowns below (or, with
nothing done yet, cannot be reached at all), and one
that fails for any other reason. The model call or tool call it waits on is
dropped, as before. When it had completed a tool call, its request and every
completed tool call, each with its result, stay in the conversation, a call
still waiting for its result is left out (but an `agent` call whose change
agents wrote, which stays with a result naming what they changed, its
batch's other waiting calls saying they did not finish), and the turn's
writes are on disk, as each landed when it was made (a staged turn's are
committed), so "go on" continues from them; the
failure adds `What this turn changed is kept; say "go on" to continue.`, and
`/undo` takes the turn back as one, as any committed turn. One that stopped
before any tool call is rolled back as before: nothing on disk changes, and
its retry replays the request. Whichever client sends the next message, it
runs with what the stopped turn left: the daemon puts back a request a stop
dropped, and the completed calls a client that left the turn's stream does
not hold, and starts the turn with a note that a request with no answer was
stopped, may have changed files, and is to be gone on with only if the
message asks for that (T-494, `daemon/chat/unfinished.rs`). Before it, a
question asked after a stop in the TUI had the stopped request carried out,
and "go on" in `koteli-cli chat --resume` did not know what to go on with. A
request whose turn failed is not put back, since what the provider refused
would fail the next turn too: it is sent again. `ask` exits as before (3 at its timeout, 5
when interrupted, 1 for a provider's error), saying what was kept and the
`koteli-cli chat --resume` that continues it. Live on six harnesses, every
reference harness kept the files written before a stop and finished after
"go on", where koteli kept none and dropped the request
([parity baseline](../quality/parity-baseline.md#interruptions-2026-12-10)).
A daemon asked to stop (Ctrl+C, or `SIGTERM` on Unix, which `kill` and
service managers send) does the same for every running turn before it
closes its connections, within one 10 s grace (I-092 S3, Decision 7): each
turn stores what it kept as `interrupted`, and "go on" after the next start
continues it. A daemon killed (`SIGKILL`) or crashed mid-turn keeps what
its turns wrote, and `/undo` after the restart takes a turn back (I-098 S4,
ADR-0025 Decision 4); a command running when its turn stopped is recorded
from the snapshot before it. A host command still running when its turn
stops is ended with it, with what it started in its terminal, and what it
changed stays for `/undo` (I-101 S6). Still: a write that landed in a call still
waiting for its result is kept with the others though the conversation does
not show it; a turn that does not end within 10 s of its interrupt or stop
is aborted; a staged turn's writes (`run_coding_task`) are lost when its
daemon is killed or crashes; and what an `oci` command changed in its copy
is lost when its turn stops before the command ends, since it is written to
the project only then.

### Provider outages

A request to which the server sends nothing for 120 s counts as failed. A model
server on the user's own network has 10 minutes to its first word (T-522): it
reads the whole conversation before it answers, one request after the other,
and starts anew when it is asked again. That is LM Studio, Ollama, and any
OpenAI-compatible server whose address is private or this machine, or whose
name has no domain or ends in `.local`, `.lan`, `.internal`, `.localhost`, or
`.home.arpa`. When the 10 minutes have passed, the client does not ask again
itself; the turn resumes as below.

The provider client retries a failed request itself: up to six attempts with
2–30 s backoff, each wait shortened by up to half at random so a turn and
its workers do not retry an overloaded endpoint in lockstep, a provider's
`Retry-After` taken as given, and at most 120 s of waiting in all. When
the provider still cannot answer (rate limited, overloaded, unreachable,
timed out, not ready; never auth, quota, or an invalid request), the turn
resumes instead of failing: it emits a retry status, waits 30 s, then
60 s, then 60 s, and asks the model again from where it stood. A turn whose
first model call finds the server unreachable has nothing to keep, so it fails
after the provider client's own attempts, in under a minute when the
connection is refused (I-105 S2). A retry's status names the server's address
and why it could not be reached, never the rest of its URL. The
transaction stays open, and completed tool results, merged delegations
included, are kept, not repeated. The count resets once a model call
succeeds. The resumed request is an automatic continuation, so an
interrupt refuses it; in the daemon an interrupt also ends the wait, the
turn keeping its completed work. Only an outage that outlasts the three
cooldowns fails the turn, keeping its completed work as well.

A provider that answers with a refusal ends the turn with one line, the same
in every client (I-105 S3): what happened with its HTTP status, what to do,
then the provider's own words. The words are the message in its JSON answer,
the upstream provider's added when a gateway passes one on, on one line of at
most 400 characters; never the JSON itself. A refused key says to log in again,
no credit to add some or pick another model, an unknown model where the
provider's models are listed, a rate limit to wait.

A delegated code worker that already completed a model turn is no longer
failed by such an outage: the runtime suspends it and tries it again every
minute for up to 30 minutes, off the call's deadline ([suspension on provider
outages](../core/execution-runtime.md#suspension-on-provider-outages)). One
the runtime does not suspend, or that stays failed past that limit, and
fails the same way is resumed by `run_coding_task`
itself, since the chat model cannot run `task retry`: the call waits 30 s,
60 s, then 60 s, and resubmits the task as a retry that continues from the
failed attempt's checkpoint (the same path as `task retry`), with the same
targets and brief, counted as no new delegation. A split task is resumed
too: its steps staged their changes, so nothing of it landed ([one commit
per split
task](../core/adaptive-orchestration.md#one-commit-per-split-task-design)),
and its resumed coordinator re-plans and runs every step again from the
project as it was. It is not resumed when one of its steps failed for
another reason, such as its checks, which would fail again, or merged by
committing on its own where nothing stages (a benchmark workspace without
staging). The call resumes only while it is inside its task deadline. The
report names every attempt (`Resumed by the system after the model provider
was unavailable once: task-… → task-…`) and describes the last. Seen live
2026-11-14 (I-026 S2) on a scratch daemon: a stub model answered one step's
worker with 429 until the provider client gave up, the split task failed
with its other step staged, and after 30 s its resumption merged both steps
in one commit, each file changed once.

### Output limit

A request to an OpenAI-compatible provider whose caller sets no output
limit asks for at most 8,192 tokens (I-103 S8): `max_tokens`, or
`max_completion_tokens` on the `openai` provider, whose reasoning models
refuse `max_tokens`. The parity runs set pi's limit to the same; its own
default is 16,384. On LM Studio's `qwen4-35b-a3b`, P12's planning call
replayed ten times each way reasoned past 2,000 tokens in 8 of 20 calls
without a limit (up to 10,770, 251 s a call on average) and in none of 20
with it (95 s). When an answer stops at that limit, the adapter logs it,
sends a retry status with `reset_partial`, so a client drops the cut part as
after a provider retry, and asks once more without a limit; the answer counts
both calls' tokens.

A server may also refuse a request for that limit alone: vLLM and OpenRouter
add it to the prompt and refuse what passes the context window, though the
prompt fits, and some models' output is capped lower. So when a server says
that a request with the limit is itself wrong (not the key, the quota, or
the server's own state), the adapter logs it and asks once more without a
limit, and what the server answers to that stands (I-103 S13). pi fits its
limit into the context window instead; koteli's adapter is not told the
window.

A limit the caller set (`Conversation::max_tokens`) is its own: an answer
cut there, or a request refused with it, fails the call as before. Anthropic
and Gemini requests keep their adapters' 4,000-token default.

## Known limits

- Path checks reduce accidental escape but not a hostile same-user process
  racing entries after validation.
- Process authorization is not an OS sandbox.
- With `[subagents] run_coding_task = true`, `kotelid` undoes a commit a
  crash interrupted at its next start, a staged turn's or its undo's;
  residue it cannot prove safe is kept and stops startup ([repository model](../core/repository-model.md#multi-file-transaction-behavior)).
  On the default path a turn writes in place and `/undo` writes the
  reverted files in the working tree, each one's precondition checked
  before the first write and nothing copied into the content store (I-098
  S7); a daemon killed in the middle of an undo can leave it half done, the
  record kept, and the files already restored then refuse a second `/undo`.
- TUI session/compaction persistence is a separate versioned boundary outside
  repository transactions.
- Two `change` calls of one response run one after the other. The GUI
  shows an agent's steps under its call by the call's id, as it shows a
  delegated task's, but no test of I-091 S2 drew it.

## Related documents

- [Security model](../core/security-model.md)
- [Workflow](../core/workflow.md)
- [Repository model](../core/repository-model.md)
- [Architecture](../architecture/architecture.md)
- [ADR-0006: Chat Turns Delegate Coding Tasks](../adr/0006-chat-delegates-coding-tasks.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
