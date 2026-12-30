# Changelog

## [Unreleased]

## [0.2.0-rc.4] — 2026-12-30

The fourth pre-release of 0.2.0: what long sessions on a real model with 0.2.0-rc.3 ran into is fixed. A session
that fills the model's context window goes on, and model servers on your own network are given the time they need.
To upgrade, replace the three programs and start `kotelid` again: sessions, logins, and settings stay as they are.
Its programs are for the same systems. Not checked for it: anything on Windows.

### Changed

- **Turns on Claude models cost less with an Anthropic key.** koteli now asks Anthropic to keep the conversation
  for five minutes, so each further call of a turn reads it at a fraction of the input price; writing it costs a
  quarter more. In `[prices]`, set `cached_input` and `cache_write` for these models, or costs are shown as if
  all input were new (T-519).
- **`Ctrl+Q` leaves the TUI from anywhere in the chat.** It did so only while an approval prompt was open, and
  typed a `q` otherwise. `Ctrl+C` with nothing selected did nothing; it now says that a second press leaves, and
  what becomes of a running turn. The start screen and `F1` name both (T-507).

### Removed

- **"Allow on this dir" at an approval prompt.** In the TUI it kept asking in the same chat, and from the next
  start ran every command in that folder without asking, with nothing on the screen to say so; in the desktop
  app it allowed the one call. "This session" stays. **A folder where you chose it still does not ask:** delete
  `allow_destructive = true` from its `.koteli/koteli.local.toml`. Who wants that can write the line by hand
  (T-510).

### Fixed

- `koteli-cli login` no longer shows the API key as you type or paste it; it stayed readable on the screen and in
  the terminal's history. `Ctrl+C` there ends the login with nothing saved (T-518).
- A forked session's tab says so: its title was cut to the same words as its source's. `/sessions` keeps the
  `(fork)` mark, too (T-514).
- **A turn that fills the model's context window goes on.** It failed, with raw JSON on LM Studio, and "go on"
  failed the same way each time until `/compact`. The daemon now leaves old tool output out of what it sends,
  and only when that is not enough older tool calls and turns; the session keeps everything (T-506).
- **koteli knows how large the context window is** when LM Studio, OpenRouter, Kilo, vLLM, Anthropic, or Gemini
  says so, so a session is compacted by itself and the TUI shows how full it is. It knew only what
  `context_window` in `koteli.toml` said, which is not set by default. A larger one set there no longer hides
  the model's own (T-506).
- **The TUI's context meter shows what is really used.** It counted a shorter prompt and fewer tools than the
  daemon sends, 1,725 tokens for a request of 2,803, so automatic compaction started late too; and it stood still
  while a turn ran. It now follows each request's real size (T-513).
- **The TUI shows that it is compacting.** The message that set a compaction off vanished until it ended, and
  nothing on screen ran: 12 minutes on a slow server. Now the message shows at once as queued, under
  "Compacting the conversation…" and a clock (T-521).
- **`/compact` asks the session's model for the summary.** Without a `compactor` profile, which is commented out
  by default, it kept the first 160 characters of each older message. When the model gives no summary, the TUI
  says so (T-506).
- **A slow model server can finish the summary of a compaction.** All of it had to be written within two minutes:
  on a local server compacting a long session failed after almost 13 minutes, and only the start of each older
  message was kept (T-520).
- The banner of a `koteli-cli chat` whose output is piped stays in one piece: a log line could land between
  its rows. When the output takes no text, as on a full disk, the chat ends with an error instead of a panic
  at the banner (T-504).
- Input tokens that an Anthropic-style API reports as cached count as input, as they do for the other providers.
  The status bar's cache share read 100%, and `[prices]` costed such a call as if only its uncached part had been
  sent. Attempts recorded before keep their lower counts (T-517).
- **`/undo` no longer leaves empty folders behind.** Those the turn made are removed when nothing is in them; a
  turn that sorted 40 files left 11. It also says when a line the turn remembered stays, and that `/memory`
  removes it (T-509).
- **`/undo` gives restored files their old dates back** in a folder that is not a git repository; they had the
  date of the undo. In a git repository they still do, so a build after it does not miss them. Folders the turn
  made are removed after a restart of the daemon, too (T-511).
- A turn found again by reopening the TUI shows how long it took, counted from its start. Its time began when the
  TUI joined it, so one that had ended said "0s" (T-515).
- A client that follows a turn no longer waits without end when its link goes silent just as it starts to:
  after 5 s it takes the link as dropped and reconnects. `koteli-cli ask` waited until its `--timeout`, or
  forever without one (T-505).
- **A slow model server on your own network is given time to read.** A request without an answer for two minutes
  was dropped and sent again, and the server began anew: with two sessions on one LM Studio that happened 14
  times. Such a server now has 10 minutes to its first word; a provider on the internet keeps the two (T-522).
- An idle TUI no longer opens a new connection to the daemon every second; its look for a turn another client
  started keeps one (T-512).
- While a repeated request waits for its answer, the TUI says so and which attempt it is. It said "retrying 5/6
  in 0s" for as long as that took, up to two minutes on a slow server (T-523).
- **A turn left running is found again.** On leaving, the TUI said to reopen koteli to follow it, and the
  reopened TUI showed nothing of it. Its start screen now names the turns still running or waiting for an
  answer, `/sessions` marks them `running`, and the line said on leaving names `/sessions` (T-508).
- A login without a key to a server that asks for one no longer says both "Logged in" and "log in again": it says
  that it was saved without a key, and how to add it. `koteli-cli login … --key -` asks for the key on a terminal,
  where it waited without a word (T-516).

## [0.2.0-rc.3] — 2026-12-27

The third pre-release of 0.2.0: what long sessions on a real model with 0.2.0-rc.2 ran into is fixed. To upgrade,
replace the three programs and start `kotelid` again: sessions, logins, and settings stay as they are. Its
programs are for the same systems. Not checked for it: anything on Windows.

### Fixed

- **A stopped request is neither lost nor carried out unasked.** After `Esc` in the TUI, a question such as
  "just tell me …" could have the stopped request carried out; in `koteli-cli chat`, and after a daemon died,
  the request was gone, so "go on" made the model guess. Every client now keeps it, with a note that it was
  stopped: "go on" continues it, and anything else leaves it. `chat --resume` shows a request that was not
  finished and how to continue it (T-494).
- **`/undo` in the TUI takes back a turn that was stopped or failed.** It was refused with "The last turn
  failed. /retry it, or start a new prompt, before /undo", though the turn's edits stayed. After the TUI is
  opened again, `/undo` takes back the files of the session's last turns too, not only their messages (T-495).
- **A text of several lines pasted into `koteli-cli chat --resume` is one message.** Each line was sent as a
  message of its own, and all but the first were refused. A resumed chat now has the input box of a new chat;
  what is typed there stays while another client's turn is shown. On Windows it still reads line by line
  (T-496).
- `/undo` in `koteli-cli chat --resume` takes back the session's last turn. After the chat was opened again it
  said there was nothing to undo (T-496).
- `Esc` twice stops the turn in the TUI while a command runs too, as the screen says. It did nothing until
  `Ctrl+X` was pressed; a line typed for the command is cleared first. After such
  a stop the next message goes to the model again, not to the ended command (T-497).
- A new `koteli-cli chat` no longer replaces the stored conversation of an earlier one that had the same
  process number (T-494).
- **A command that was killed says what killed it.** Its result read "exit code: 1", or "-1" at its time limit,
  so a model looked for a fault in what it had run. It reads "killed by a signal: Terminated" or "stopped at
  its time limit of 60s" now, for the model and in every client (T-498).
- **A permission prompt shows what the call does.** It opened with the tool's own description, which filled the
  TUI's box, so the command to allow was not in it, and it called every command destructive, `ls` too. It asks
  "Allow bash?" and shows the command or path first, then the other arguments a line each, with characters a
  terminal would act on written out, and the tool's description and warnings last; the TUI's box grows with the
  call up to half the room (T-499).
- **Thinking "off" stops a local model from thinking.** `/models` showed `off` to anyone who had chosen no
  level, and nothing was sent, so a model on LM Studio went on thinking. The pane now starts at `default`, the
  model's own, and offers `off` where the server can be asked for it: LM Studio and Ollama (T-500).
- **A refused `/undo` says which files stand in the way and what to do.** It named the first file by two hashes
  of 64 digits. It says "a.txt was changed, b.txt was removed after the turn; take that back to undo the turn"
  now (T-501).
- **A file an agent writes ends with a newline.** A model's server can leave the last one out of the call, as LM
  Studio does, so every new file ended in the middle of a line. `write_file` adds it, and says so, unless the
  file it replaces has none (T-502).

## [0.2.0-rc.2] — 2026-12-26

The second pre-release of 0.2.0: what a newcomer's first hour with 0.2.0-rc.1 ran into is fixed. To upgrade,
replace the three programs and start `kotelid` again: sessions, logins, and settings stay as they are. Its
programs are for the same systems. Not checked for it: anything on Windows.

### Fixed

- **A second project works beside the first.** `kotelid` in another project stopped with "Address already in
  use (os error 98)": it now takes free ports when the default ones are taken, and clients started in each
  project find its own daemon. A port you chose that is taken is named with its option, a second `kotelid`
  for the same project names the first one's pid, and a turn from a folder the daemon does not serve says to
  start `kotelid` there too, instead of "turn root … is outside the project" (I-105 S1).
- **A model server that is not running is named at once.** Each retry says "cannot reach http://127.0.0.1:1234
  (Connection refused …)" instead of "network error", and a turn that has done nothing yet fails after those
  retries, in under a minute, instead of 5½. A turn with work to keep still waits as before (I-105 S2).
- **A provider's refusal is one sentence with the next step.** A wrong key, a key that may not use a model, no
  credit, an unknown model, and a rate limit each say what happened and what to do, then the provider's own
  words, where every client showed `Provider error: acme - Some(402) - quota - {"error": …}` (I-105 S3).
- **`login` asks the server whether it takes the key.** `koteli-cli login` and the TUI's `/login` said "Logged
  in" with a wrong key: one the server refuses is now not kept, and a server that did not answer is noted
  (I-105 S3).
- The TUI without a daemon says to start `kotelid` in this folder, where a message sent there said only
  "reconnect to send" (I-105 S4). The GUI's composer says so too, and what to click then; with a daemon that
  refused it, it points to the reason instead (T-492).
- A notice in the TUI is drawn where nothing is written, so the Shift+Enter one no longer covers a first
  turn's error. On a full screen it covers the oldest rows, never the newest (I-105 S5).
- `kotelid`'s log has no colour codes when it is written to a file, `~/.koteli/kotelid.log` included.
- The TUI no longer says "The daemon's copy of this conversation differs from this TUI's" after a first turn
  that failed: both had the same conversation (I-105 S6).

## [0.2.0-rc.1] — 2026-12-26

A pre-release of 0.2.0. Its programs are for macOS and for x86-64 Linux with glibc 2.39 or newer (Ubuntu
24.04, Debian 13); each was started once built. Not checked for it: anything on Windows.

Highlights since 0.1.0:

- **koteli does the work itself, in your project**: with no agent named, a turn reads, edits, and runs
  commands in the project's own folder, and asks before each write and command. `/undo` takes a turn
  back, its commands' changes included, and names what it could not. A stopped or failed turn keeps its
  work, and "go on" continues it.
- **Any model you log in to**: `koteli-cli login` or `/login` keeps a provider's key, `/models` lists what
  your providers serve, and `ask --model provider/model` picks one, which later turns keep.
- **Fewer tokens a request**: a turn sends six tools, a few more with skills or MCP servers, and names the
  rest in one line each, to be loaded when needed; a search with many matches lists files, and a cut read
  asked for again says where to read on.
- **Your changes are not overwritten unseen**: a turn's `write_file` refuses to replace a file that the
  conversation has not read, or that changed since it did.
- **Skills, MCP servers, and extensions**: koteli reads `SKILL.md` skills, your MCP servers and a project's
  `.mcp.json` once you approve it, and installs Claude Code plugin folders.
- **Agents when you ask for them**: explorers read a large part of a project outside the turn's context, and
  change agents each write their own part of a change.
- **Sessions the daemon keeps**: a turn started in the TUI or the GUI goes on when you close it, and the TUI,
  the GUI, and `koteli-cli chat --resume` can each open any session, those of `koteli-cli ask` included. A
  message typed in the TUI joins the running turn, `/fork` goes on in a copy, and `/btw` asks on the side.
  A plain `koteli-cli chat` runs in its own process, and the daemon does not keep it.
- **It remembers what you tell it to**: "remember …" keeps a line in a Markdown file you can edit, which
  every later session reads.
- **A tighter boundary**: the daemon answers only clients that hold its token, and the files the project's
  `.agentignore` hides stay hidden from the file tools of a turn in any folder of it.
- **Off until you turn it on**: `[remote] listen` serves other machines over TLS, with a token for each
  client. `[subagents] run_coding_task = true` brings delegated coding tasks, with their scheduler, checks and
  review, project memory, and Semantic World, and lets paired daemons run each other's tasks.
- **Before you upgrade**: `koteli.toml` no longer names a model, `mock` answers only when named, and turns
  write in the project instead of a copy: see the [model](docs/migrations/2026-12-models-leave-koteli-toml.md),
  [mock](docs/migrations/2026-12-no-mock-by-default.md), and
  [writes](docs/migrations/2026-12-commands-and-writes-in-the-project.md) guides.

### Added

- **A release has Linux binaries**: the release workflow builds `koteli-x86_64-unknown-linux-gnu.tar.gz`
  with `koteli-cli`, `kotelid`, and `koteli` beside the two macOS tarballs, and starts each program it
  packed before it uploads them. They need glibc 2.39 or newer, as Ubuntu 24.04 and Debian 13 have
  (I-104 S4, T-483).
- **An auto turn is no longer told to check its work** (I-103 S11): the auto prompt drops "To
  check, build, or test the project, call run_checks or run the command, and answer with what it
  found."; the turn still has `run_checks` and `bash`. On P12 the sentence came with 7–24 `bash`
  checks a run, against 3–8 without it.
- **A refused repeat of a cut read says where to read on** (I-103 S10): when a turn or an agent
  repeats a `read_file` call whose result stopped before the end of the file, the refusal names
  the offset to read on from. A tool gains `repeat_hint` for this, `None` by default.
- **A turn reads for itself unless the reading would not fit** (I-103 S9): the auto prompt and the
  `agent` tool's `explore` description no longer send any question that needs many files read to
  an explorer; the turn reads the files itself, even several, and hands the reading off only when
  it needs more read than fits in its context.
- **Model requests ask for at most 8,192 output tokens** (I-103 S8): an OpenAI-compatible request
  whose caller sets no limit carries one, as `max_tokens` (`max_completion_tokens` on the `openai`
  provider, whose reasoning models refuse the other). On LM Studio's `qwen4-35b-a3b` this cut the
  replies that reasoned for minutes. An answer cut at that limit is asked for again once without
  it, the cut part dropped from the client as after a provider retry, and both answers' tokens
  counted. So is a request the server refuses with that limit, as one does that counts it against
  the context window or caps the model's output lower. A limit the caller set still fails the call.
- **`grep_code` lists files when many lines match** (I-103 S3, S12b): a search that finds at most
  20 matching lines answers with them as before; one that finds more answers with the files that
  match, each with its count (`src/a.rs: 2 matches`), and `max_results` then counts files.
  `output: "lines"` or `"files"` gives that whatever the count. This applies to chat turns, agents,
  and code workers alike.
- **A turn sends rarely used tools only when asked** (I-103 S2, S17): a daemon chat turn no longer
  sends the full definitions of `search_files`, `web_search`, `web_fetch`, `run_checks`,
  `remember`, and `agent` with every model request. A new `load_tools` tool names each in one line,
  and a call to it sends the named ones from the next request to the end of the turn; a held-back
  tool called by name still runs. The other tools are sent as before. The auto prompt says in one
  sentence when to load `agent`: when the user asks for agents, or for a read that would not fit.
  A `[[command_tool]]` named `load_tools` now stops `kotelid` at start, as other built-in tool
  names do.
- **A daemon says whether it runs coding tasks**: `daemon_status` gains an optional
  `coding_tasks`, `false` without `[subagents] run_coding_task = true`. On such a daemon
  `koteli-cli task list`, `task stats`, `agent list`, and `world status` say why they show nothing,
  ``This daemon runs no coding tasks, so it keeps no tasks, agents, or world: start it with
  `[subagents] run_coding_task = true` in koteli.toml to run them.``, and exit 0 with their JSON
  unchanged, where before they printed `No tasks.`, `No agents.`, or `World v0: 0 entities
  tracked`; the daemon refuses `world entity` and `world why` in the same words. A client says
  nothing of a daemon that does not report it (I-101 S3, M2;
  [CLI](docs/agents/interaction-model.md)).
- **`koteli-cli --output json peer list`** prints one object per peer (name, address, node id,
  public key, and fingerprint), never its token; before, it printed the text table (I-101 S3, J1).
- **Ctrl+C stops a turn in `koteli-cli chat`**: while a turn runs, Ctrl+C asks the daemon to stop
  it, as `ask`'s Ctrl+C and the TUI's `Esc` twice do, and the chat says what was kept: a turn
  stopped after a tool call completed keeps its prompt and those calls (`Stopped. What this turn
  changed is kept; say "go on" to continue.`), one stopped before is dropped from the
  conversation (`Stopped. This turn is dropped from the conversation; send the message again to
  retry.`), though what a command the stop ended had changed stays on disk, and `/undo` then
  takes that back, or the turn before it when the dropped one left nothing. A prompt the turn
  waited on is left unanswered; Ctrl+C during a side question stops the question; at an empty box or the `> ` prompt
  Ctrl+C still leaves. Before, it ended the chat, and with `--resume` the daemon's turn ran on
  (I-101 S2, N1; [CLI](docs/agents/interaction-model.md)).
- **`Ctrl+J` and `Alt+Enter` add a line in `koteli-cli chat`**, and `Alt+Enter` in the GUI, so a
  new line has one key in every client: before, the CLI's input box had none and only a paste kept
  its lines. The box's hint names `ctrl+j`, and a narrow terminal drops whole hint items rather
  than cutting one mid-word (I-101 S2, N8).
- **The TUI jumps back to the latest output**: a transcript scrolled back from its end shows
  `↓ latest` at the right of its bottom row; clicking it, or `Ctrl+End`, goes back to the end and
  follows new output again, on the chat or on an agent shown from its tab.
- **A message can join a running turn**: a new typed RPC, `session.steer`, listed as
  `turn_steering` in `daemon_status.features`, hands a message to a session's running turn, which
  reads it at its next model call (after the current tool batch), or right after its answer and then
  goes on to answer it; a running task the turn delegated still takes the message first. No turn
  running is a `Conflict`, and none starts. An attachment that names `message_joined` gets
  `MessageJoined` (`id`, `messages`, `by_client`) where the message joined. A joined message is kept
  with the running turn's replay, so a retry or a daemon stopped mid-turn replays it.
- **The TUI sends a message typed while a turn runs into that turn**: on a daemon that lists
  `turn_steering`, `Enter` on a running turn sends the message with `session.steer`; it waits above
  the composer as `↳ steering` until the turn reads it, then shows in the transcript where it
  joined, as a reopened session shows it, and the turn's answer follows. A running task the turn
  delegated takes it first, with a notice. A message the turn cannot take (refused, an older
  daemon, a compaction) or one the turn took but never read waits as `↳ queued` for the next turn,
  and `↑` takes back only a waiting one. Another client's message joins with a notice naming it.
- **The TUI queues messages typed while a turn runs**: `Enter` on a running turn queues the message
  instead of refusing it, and each completed turn sends the oldest queued one as the next turn.
  Queued messages wait in muted rows between the busy row and the composer; `↑` on an empty composer
  takes the newest back to edit, and `Enter` queues it again. A turn that fails or is interrupted
  returns every queued message to the composer, ahead of the draft, so nothing runs unasked. A tab
  out of sight sends its queue too, but one due an automatic compaction waits until it is shown.
- **The TUI fades its standard surfaces**: help, about, the pickers, sessions, preferences, the
  slash, `@`, and `Ctrl+R` lists, toasts, the `/btw` panel, and the busy row fade in as they open
  and out as they close, and a tool prompt and the Find and Transcript bars fade out. Switching
  screens or tabs, opening a session, sending the first prompt, and showing the sidebar or
  terminal pane cross-fade the old view into the new one, and each new row of a live turn fades
  in. Fades last at most 140 ms; typing in an open list never fades, and an unfocused terminal
  shows each surface settled. On a theme that leaves the background to the terminal, fades blend
  with the colour the terminal reports (OSC 11) and never paint a transparent cell
  ([TUI](docs/agents/interaction-model.md#tui-koteli)).
- **TUI lists fade their rows around the choice**, as btop's process list does: in the
  suggestion lists, the pickers, the Tasks table, and a focused sidebar, each other row recedes
  toward its background with its distance from the chosen one
  ([TUI](docs/agents/interaction-model.md#tui-koteli)).
- **The TUI shows a turn's moments with short motions**: a tool call that ends lights its heading
  green, or red when it failed, as its `✓` or `✗` settles into its colour; the footer closing a
  turn fades in; and a thought that folds shrinks so the rows below rise instead of jumping. A
  tab whose turn ended out of sight shows a green or red `●` until it is shown, and a tab waiting
  for an answer breathes its `?` instead of blinking. A tool prompt fades in with one shimmer over
  its title, and its chosen answer sits on a soft accent tint that slides between answers instead
  of a solid accent fill. Only live turns move, and each motion plays once within half a second
  ([TUI](docs/agents/interaction-model.md#tui-koteli)).
- **The TUI's Find and Transcript bars show what changed with short motions**: a bar fades in
  as `Ctrl+F`, `Ctrl+O`, or `/` opens it while one shimmer sweeps its name; the match a jump
  lands on is lit and settles; a query that stops matching turns the warning colour and its
  count flashes; a search still reading a long session shimmers its count; and `y` in
  transcript mode flashes the copied text green as it fades. Each plays once after a key, ends
  within half a second, and draws fast frames only while it plays; an unfocused terminal or a
  theme of named colours shows its end. The bars' keys now stand in the text colour beside
  muted actions, and an empty Find bar says `type to find` with its keys
  ([composer](docs/agents/interaction-model.md)).
- **Explorers (I-091 S2)**: every chat turn that may read has the `agent` tool's `explore` kind: the model hands a broad read to an explorer, which starts from the model's prompt alone, reads with `read_file`, `search_files`, `grep_code`, and the code-graph tools, and returns its answer as the call's result, so what it read stays out of the turn's context. It is never confirmed, explore calls of one response run together, and every agent of a turn shares `[subagents] local_at_once`'s limit on a local model (three elsewhere). Each agent's steps, an explorer's or a change agent's, now show under its `agent` call: folded into the call's row in the TUI once it ends, and without a task label in `koteli-cli chat` and `ask`.
- **Change agents (I-091 S3)**: a chat turn that may write and run commands has a new `agent`
  tool. Its `change` kind hands two or more parts of a change to one agent each, on the turn's
  model; each starts from a brief of its part's prompt and files, what they share with the other
  parts' files, and their code map. Each agent writes only its part's files: a write past them is
  refused, and a command that changed another file keeps none of its changes. Its writes go into
  the turn's own changes, so a stop keeps them and one `/undo` takes them back. Each destructive
  call is asked as the turn's are, naming the agent (`agent 1 (src/util.rs) asks to run
  write_file.`), and an allow for the session holds for the turn and its agents. One agent runs at
  a time on `lm-studio` or `ollama`, unless the new `[subagents] local_at_once` raises it, and at
  most 3 run at once elsewhere. When all are done the project's checks run once, and the result
  holds each agent's answer, the files it changed, and the check. Fewer than two parts, or two
  parts naming one file, is refused before any agent starts
  ([ADR-0024](docs/adr/0024-subagents.md)).
- **Extensions (I-097 S3)**: `koteli-cli extension add <path or git URL>` installs a Claude
  Code plugin folder in `~/.koteli/extensions/`, after listing its skills, each server's command
  line, and the parts koteli does not load, and only once you type `y` (`--yes` answers for you);
  a git source is pinned to its commit. The next turn, with no restart, has the extension's skills
  as yours and its `.mcp.json` servers' tools (`${CLAUDE_PLUGIN_ROOT}` read as its folder), each
  call confirmed and its result untrusted data. `koteli-cli extension list`, `/plugins` in the TUI
  and in `koteli-cli chat` (no longer a hint) list each extension with its state, skills, and
  servers, each server started as a turn would and shown running with its tools or failed with
  why; `remove`, `enable`, and `disable` take effect on the next turn. `add`, `remove`, `enable`,
  and `disable` change this machine's extensions, wait for one another
  (`~/.koteli/extensions/.lock`), and are refused with `--daemon` naming a remote. A broken
  `plugin.json` or `.mcp.json` is skipped and listed with why while the others load, and a server
  name your `[mcp_servers]` holds stays yours. New typed RPC `extension.list`, listed as
  `extensions` in `daemon_status.features`; a project's `.mcp.json` that is not a JSON object is
  now reported as an error ([ADR-0023](docs/adr/0023-extensions-and-project-servers.md)).
- **A project's MCP servers (I-097 S2)**: koteli reads the project's `.mcp.json`, the
  `{"mcpServers": …}` file Claude Code reads, and keeps each stdio server pending, never started
  and offering no tool, until you approve it with `/mcp approve <name>` in the TUI or
  `koteli-cli chat`, or `koteli-cli mcp approve <name>`; `revoke` takes the approval back. An
  approval holds for the server's command line, `env`, and `cwd` as they were: a change makes it
  pending again. Each call of a project's server is confirmed, whatever the file's `allow` says,
  and a name in your `[mcp_servers]` stays yours. `/mcp` and `koteli-cli mcp list` show the
  project's servers apart, a pending one with its command line, in the TUI in one notice with the
  project's servers first; a session's first turn names the
  pending ones, and each turn tells the model their names so it asks you rather than running
  them. New typed RPCs `mcp.approve` and `mcp.revoke`, listed as `project_mcp_servers` in
  `daemon_status.features`; `mcp.list` gains optional `source`, `args`, `env`, `cwd`, and
  `project_error` ([ADR-0023](docs/adr/0023-extensions-and-project-servers.md)).
- **`/btw` (I-094 S3)**: `/btw <question>` in the TUI and `koteli-cli chat` asks about the session
  without stopping or entering it: the session's model answers from the conversation and a running
  turn's work so far, with no tools, and the answer streams into the TUI's side panel (Esc closes
  it) or under a `btw ›` row, never added to the session or shown to its other clients. The TUI's
  `/btw` hint is gone. A new typed RPC, `session.side_question`, listed as `side_questions` in
  `daemon_status.features` ([ADR-0022](docs/adr/0022-side-questions-and-forks.md)).
- **`/fork` (I-094 S2)**: `/fork [request]` in the TUI and `koteli-cli chat` goes on in a copy of
  the session, the session it came from left as it was; the TUI opens the copy in a new focused tab,
  and the request, if any, is its first turn. The copy carries the conversation, model, profile, and
  reasoning effort, never "allow for this session", so it asks again before a destructive tool; while
  a turn runs in the source, the copy gets the conversation before that turn and the turn goes on. A
  new typed RPC, `session.fork`, listed as `session_fork` in `daemon_status.features`; a session's
  record may hold `forked_from`, an optional field an older daemon drops
  ([ADR-0022](docs/adr/0022-side-questions-and-forks.md)).
- **Heartbeats on the attach stream (I-092 S3b)**: a link that went silent without closing, as a
  dropped network leaves one, left `ask` and `chat --resume` waiting for ever. A daemon now lists
  `heartbeats` in `daemon_status.features` and sends `{"request_id": …, "heartbeat": 15}` every 15 s
  on an attach whose `events` asks for `heartbeat`; a client that hears nothing for 45 s takes the
  link as dropped and reconnects. Additive: an older client never asks, an older daemon never lists
  it ([ADR-0017](docs/adr/0017-interrupted-work-resumes.md) Decision 9).
- **Parity scenarios that interrupt a run (I-092 S1)**: no scenario stopped a harness mid-turn. The
  runner now stops a turn after the run's second write, by the harness's interrupt (SIGINT, as
  Ctrl+C) or a stop from outside (SIGTERM, koteli's daemon included), records the files on disk at
  the stop, and judges them with a `changed` check; a proxy in front of the model server cuts one
  streamed response mid-answer. P20 (interrupted, then go on), P21 (stopped from outside, then go
  on), and P22 (a cut stream) are recorded in `docs/quality/parity-baseline.md`: koteli kept nothing
  at a stop where the five other harnesses kept their files, and passed a cut stream.
- **Parity results say how a run worked (P78)**: each result records its tool calls by name, read from the harness's own session record, and the instruction or memory files it left in its scratch home, where I-090 S1 and I-093 S1 each needed a script of their own.
- **Taught memory (I-093 S2)**: nothing the user said reached a later session. A turn that may
  write now has `remember`, which keeps one line the user wants remembered, confirmed as a write,
  in `~/.koteli/MEMORY.md` for every project or in the project's `MEMORY.md` under its runtime
  directory, both plain Markdown the user can edit. Every daemon turn and a task's code workers get
  both files after `AGENTS.md`, at most 8 KiB each, as your own standing instructions read again
  each time, so an edit applies at once and a compaction cannot drop them; they rank below your
  current message and `AGENTS.md` and grant no permission ([ADR-0019](docs/adr/0019-taught-memory.md)).
  Sent as untrusted data at first, a preference was refused as "reference only" (I-093 S4, D23).
- **Skills (I-095 S2)**: koteli read no skill, though the other harnesses share one package. A daemon
  turn now finds `SKILL.md` skills in your `~/.koteli/skills/` and `~/.agents/skills/` and the
  project's `.agents/skills/` and `.claude/skills/`, lists each one's name and description to the
  model, and loads one with the new `skill` tool when the task matches; your skill wins a name over
  a project's, comes back as your own instruction where a project's is untrusted data, and neither
  grants a permission. With no skill a turn is unchanged ([ADR-0020](docs/adr/0020-skills.md)).
- **`/mcp` (I-096 S3)**: `/mcp` in the TUI and `koteli-cli chat`, and `koteli-cli mcp list`, show each
  MCP server in `[mcp_servers]` with its state (running with its tools, failed with why, or
  disabled), each tool marked when it runs unconfirmed; the TUI's `/mcp` hint is gone. The daemon
  gains `mcp.list` (additive).
- **MCP servers (I-096 S2)**: koteli had no Model Context Protocol client. Servers you configure in
  `[mcp_servers.<name>]` in `~/.koteli/koteli.toml` now start on the first turn that needs them and
  their tools reach turns whose profile grants `bash`, as `mcp__<server>__<tool>`: each call is
  confirmed unless the entry's `allow` names the tool, each result comes back as untrusted data,
  and a server gets `PATH`, `HOME`, the locale, and its own `env`, never the daemon's credentials.
  A server that exits starts again on the next turn; one that fails to start is logged and the
  turn goes on ([ADR-0021](docs/adr/0021-extensions-mcp-first.md)).
- **`/skills` and `/<name>` (I-095 S3)**: `/skills` in the TUI and `koteli-cli chat`, and
  `koteli-cli skills list`, list the skills a turn finds with their scope and folder, and the
  skipped and hidden ones with why; `/<name> <request>` runs a skill, your line sent as your
  message with the skill's instructions given to the turn. A name with no skill is answered as
  an unknown command, and in `koteli-cli chat` an unknown `/word` now is too, where it used to
  be sent as a message. The daemon gains `skills.list`, and `chat_agent.start` and
  `session.send` an optional `skill` (additive; an older daemon ignores it).
- **`/memory` (I-093 S3)**: `/memory` in the TUI and `koteli-cli chat` lists what you taught koteli,
  numbered, and `/memory remove <n>` removes an item, refused when its text changed since you
  listed it; `koteli-cli memory list` shows the items too. The daemon gains `memory.remove`, and
  `memory.list` its `taught` field. The in-process `koteli-cli chat` now reads and writes your
  real memory files instead of a temporary copy.
- **A parity runner (I-089 S1)**: nothing compared koteli with the harnesses it is measured
  against. `python scripts/parity/run.py --harness koteli,opencode` runs each scenario on each
  harness in a scratch home on one model (LM Studio by default) with the harness's own
  auto-approval and a time limit, then judges the run by what it produced: the answer's facts, the
  files changed, and the built program's output against hidden checks. It writes `results.json`
  and a table of verdict, time, and the harness's own token count. `--self-test` proves offline
  that each scenario's checks fail on its fixture and pass on a reference solution. Scenarios P1 (a
  question), P2 (a one-file fix), and P3 (a coupled change) come first.
- **Twelve parity scenarios and four more harnesses (I-089 S2)**: the runner had three
  scenarios and two harnesses. P4–P12 add a feature behind a flag, a failing test, a rename across
  files, two changes in one message, a follow-up turn, a check that must change nothing, a Python
  package, this repository as a large codebase, and a greenfield tool (judged on whether it builds;
  its rubric is applied by hand). `--harness` also takes `claude-code`, `codex`, `pi`, and `kilo`,
  each pointed at the model from its scratch home with its update checks and telemetry off. A
  second turn continues the first's session; koteli's goes through `chat --resume`, as `ask`
  always opens a new one.
- **The parity baseline (I-089 S3)**: nothing recorded how koteli compares.
  `docs/quality/parity-baseline.md` holds P1–P12 on koteli, opencode, Claude Code, Codex, pi, and
  Kilo on LM Studio `qwen4-35b-a3b`, koteli's twelve on Kilo, and each koteli loss with its cause.
  The runner gains `--harness koteli-kilo`, which pipes the user's Kilo key to `login` on stdin and
  removes the scratch copy afterwards; it counts koteli's tokens from its daemon's log, removes a
  run's cargo build output once judged, and reads a greenfield script with no suffix by its
  shebang. Runs are not sandboxed: a run's PATH now starts with its scratch `~/.local/bin`, what a
  run leaves running is stopped, and what it writes into the PATH under the user's home is
  recorded, each in the run's result and table.
- **Parity scenarios for several tasks in one session (I-090 S1)**: no scenario asked for more
  than two changes or steered a plan. P13 asks for six changes in one message; P14 plans four
  changes without making them, drops one and adds another by talking, then makes them, with
  koteli's daemon restarted before the last turn (`restart_before_turn`), and an `unchanged` check
  can now read the project as an earlier turn left it (`after_turn`). A batch checks that the model
  server answers before and after each run, and stops with exit status 3 and the runs it did not
  make when it does not, instead of judging a harness on a lost network. The results, in
  `docs/quality/parity-baseline.md`, and the design of the session's task list,
  `docs/adr/0018-session-task-list.md`, are for the I-090 checkpoint.
- **Parity scenarios across sessions (I-093 S1)**: no scenario checked what reaches a new session.
  A turn may now start one (`new_session_before_turn`), in another project
  (`new_session_project`), which the run is then judged in; koteli's daemon is started again
  there. P15 states a preference for the project, P16 one for every project, each checked in a
  new session. The results, in `docs/quality/parity-baseline.md`, and the design of taught memory,
  `docs/adr/0019-taught-memory.md`, are for the I-093 checkpoint.
- **Agent tabs in the TUI chat**: an agent's work could be seen only in the node graph. Once a
  chat's session has agents, tabs sit right-aligned on the composer's top row as plain text: `main`
  (the chat's own agent, as other harnesses name it), then one per agent, named by its task. An
  agent at work, and `main` while its turn runs, has the chat's thinking shimmer sweeping across
  it: a white band over the accent on the tab shown, the chat's own thinking colours on the
  others. One waiting for you says `!`, a finished one `✓`, a failed one `✗`. The tab shown is all
  accent, its title and its underline; a hovered tab brightens like a tool call's fold row, and
  tabs that do not fit are counted as `+N`. Clicking an agent's tab shows the agent as the chat
  shows itself: its task as a prompt, its replies in markdown, its reasoning as folded thought
  rows, and its tool calls as tool rows with their output, which open, scroll, and copy as the
  chat's do, under a head with its state and metrics. `main`, or sending a message, shows the
  chat's transcript again. Steering stays in the graph (`Ctrl+G`).
- **Asking to check the project runs its checks (I-085 S3)**: "verify the workspace builds" was
  delegated as a coding task that changed nothing, so it failed and the turn exited 5. A chat turn
  that may delegate, auto mode included, now gets `run_checks`: it runs the project's own build,
  lint, and test checks (the commands validation runs, over the whole workspace) on its files as
  they are, with no task and no commit, confirmed like a delegation, and answers with each check's
  outcome, time, command, and output; a failed check is the answer, so `ask` exits 0. A turn's
  uncommitted files are checked with the rest, and with no `Cargo.toml` at the root it names the
  crates below. A `[[command_tool]]` named `run_checks` now stops `kotelid` at start, as other
  built-in tool names do.
- **The TUI says when Shift+Enter will send**: in a terminal without the kitty keyboard protocol
  (WezTerm by default), Shift+Enter and Ctrl+Enter arrive as Enter and send the draft. The TUI now
  asks the terminal at startup and, when it lacks the protocol, shows one notice naming Alt+Enter
  for a new line and how to turn the protocol on (WezTerm: `enable_kitty_keyboard = true`).
- **`koteli-cli task cost <id>` (I-082 S4)**: one task's attempts and cost, from the record `task
  status` reads; it says so when no prices apply. `task cost` alone reports over the usage log as
  before.
- **`/model` in the GUI (I-082 S8c)**: `/model provider/model` chooses the session's model, completing
  from every model your providers serve by any words typed after it; `/model` alone shows the current
  one and refreshes the list, `/model default` goes back to the daemon's.
- **`/login` and `/logout` in the TUI (I-082 S8b)**: pick a provider by typing, give its key (shown
  only as dots) or base URL, and `/models` lists its models at once; the same file and rules as
  `koteli-cli login`, which now shares them.
- **`/models` lists every model your providers serve (I-082 S8)**: the TUI pane lists, under headings,
  the agent's model, recent choices, declared profiles, and each logged-in provider's models; typing
  filters it, and `/model provider/model` chooses one directly. The choice is sent as `provider/model`
  and saved with the session.
- **Any model for a turn (I-082 S9)**: `koteli-cli ask --model provider/model` (and the `model` field of
  `chat_agent.start` and `conversation.send`) runs a turn on any model a usable provider serves, using
  your login's key without a daemon restart; the conversation keeps it, and the last model chosen
  becomes the default for later auto-mode turns (`~/.koteli/runtime/model.json`).
- **`koteli-cli models` (I-082 S7)**: lists every model your providers serve as `provider/model`, read
  from each provider's own model list (the offline `mock`, the daemon's provider, your logins, and
  presets keyed in the environment), cached for 10 minutes, with the reason when a provider cannot be
  asked; served by the new `model.list` request.
- **`koteli-cli login` and `logout` (I-082 S6)**: log in to a model provider once and koteli keeps its
  key or base URL in `~/.koteli/credentials.json` (owner-only), used by the daemon and by agent
  profiles after any key a flag, `koteli.toml`, or the provider's environment variables give;
  `koteli-cli login` alone lists the logins without their keys.
- **A chat turn's checks are evidence (I-081 S3)**: when a chat turn runs one of the project's own
  validation commands (`cargo test --quiet`, `cargo check --quiet`, or the clippy check) on what it then
  commits, the run is kept as a passed or failed check about the definitions it changed, shown by
  `koteli-cli world entity`, `world why`, and a worker's Semantic World section; a run the turn's later
  edits made out of date is not kept.
- **Chat turns and outside edits leave evidence (I-081 S2)**: a chat turn's commit and an edit observed
  outside koteli are kept as evidence about the definitions they changed, so a worker's Semantic World
  section no longer reads `UNKNOWN` for them, `koteli-cli world entity` shows the chat session or `outside`
  as their source, and `world why` lists them under the chat turn or outside edit that made the change.
- **Assumptions and memory follow a rename (I-080 S3)**: an open assumption about a definition that was
  renamed or moved with its body unchanged now names the new definition and stays open, and the worker is
  told once; project memory about the old name reaches tasks on the new one.
- **Renamed and moved definitions are followed (I-080 S2)**: when a commit or an outside edit renames or
  moves a Rust definition without changing its body (or moves a file unchanged), the world records it as
  `renamed_to`; `koteli-cli world entity` names the former id, and `world why` walks back across it.
- **Interruptions as causes, and `world_why` for the chat agent (I-079 S3)**: a human's pause, take-control,
  steering message or chat redirect, or denial is kept with the attempt it changed (`steered: …` in `task
  status`, `steers` in its JSON) and recorded as `interrupted_by`, so `world why` shows when a human changed a
  task's course. The chat agent gets a read-only `world_why` tool, so "why did this change" is answered from
  the world.
- **`koteli-cli world why` (I-079 S2)**: asks why a definition, file, or task is the way it is and prints
  the chain the world keeps: the versions that changed it, the task, chat turn, or outside edit that made
  each, their evidence and retries, the assumptions they invalidated, and the task's parent; bounded to
  depth 3 (`--depth` up to 5) and 60 nodes, with what was cut named. New `world.why` RPC.
- **A split task checks its steps' assumptions before it lands them (I-078 S3)**: a staged step's
  assumptions roll up to the task that commits its change; one about a definition another step's staged
  change rewrote, or that another commit changed, refuses that commit through the `assumptions` check,
  naming the step, and is recorded as `invalidated_by` the sibling (`task:<id>`) or the world version.
  `task status` shows them as `(…, from step T-…)`, and its JSON `from_step`.
- **A split task hands its steps what the world does not hold (I-078 S2)**: a coordinated task's steps
  get the policy gateway's `missing_information` as unknowns, and a `spawn_subtask` child gets the parent
  task's words and the parent worker's open assumptions, held as its own (`inherited from T-…`, invalidated
  and checked as its own are). Each handed worker sees one `handoff from task T-…` block; `task status`
  shows a `Handoff` row, and its JSON `handoff` and an assumption's `from_task`.
- **Assumptions are revalidated against the world (I-077 S3)**: when another task's or a chat turn's
  commit, or an edit outside koteli, changes a definition a running worker assumed, the worker is told before
  its next turn, `TaskAssumptionInvalidated` is published, and `causal.jsonl` gains `assumption:<id>`
  `invalidated_by` `world:<v>`; the new soft `assumptions` check refuses the attempt's commit until it assumes
  it again or withdraws it, and the retry continues from its checkpoint. `task status` shows
  `(invalidated by world v2, task …)`, and its JSON `invalidated_by`.
- **Workers record their assumptions (I-077 S2)**: under `kotelid`, a code worker can state what its change relies
  on about a definition or file it does not change with `assume {"about": "src/config.rs::parse_config",
  "statement": "…"}`, and take it back with `withdraw`; each is bound to the world version and the definition's
  version then, kept with the attempt (and by an attempt that continues it), and listed by `task status` as
  `assumed … at world v12: "…" (open)` and in its JSON as `assumptions`.
- **Public API and coverage gap for non-Rust targets (I-076 S2)**: a delegated task's Python,
  JavaScript/TypeScript, Go, Java/Kotlin, or Ruby target now scores the files of other packages
  that import it (the nearest `package.json`, `pyproject.toml`, `go.mod`, `pom.xml`, `Gemfile`, …
  as a package's root) as public API, and counts as a coverage gap when no test file imports it,
  both added to its Rust targets' counts and shown in `task status` as before.
- **A stalled attempt moves to a stronger tier (I-075 S2)**: a worker whose tool calls fail four turns in a row, that
  repeats one call three times, or that writes nothing for twelve turns continues from its checkpoint on the next
  declared tier (`fast` → `balanced` → `powerful`), once per task, and `task status` says why; without a stronger
  tier it runs on as before.
- **Ephemeral questions stay out of later context (I-074 S3)**: each routed turn's `Routing:` note names its scope;
  a question that names nothing of the project is `ephemeral`, its messages are marked (`scope`, an optional field on
  stored and wire chat messages), and later turns' requests and compaction leave it out after three turns, while the
  conversation still shows it.
- **Pause, resume, or redirect a running task from chat (I-074 S2)**: while a delegated task runs, a message that is
  only `stop`, `wait`, `pause`, or `hold on` pauses its worker (kept across a restart), `go on` or `continue` resumes
  it, and `instead, …` hands it a new instruction; Japanese forms work too. Nothing is cancelled, and the conversation
  says what was done.
- **Named domains (I-073 S3)**: `[scheduler.named_domains."<name>"] paths = [...]` groups any path prefixes into
  one domain (the longest prefix wins), and the concurrency limit, the spend limit, and the usage log use the name.
- **Spend limits per domain (I-073 S2)**: `[scheduler.spend] max_tokens`, `max_usd`, and `window_hours`, for every
  domain or one, cap what a domain's tasks spend over a rolling window; a spent domain refuses new delegations,
  saying what it spent and when it frees, while other domains' work still runs. Usage records now name their
  task's domain.
- **A paused worker stays paused across a restart (I-072 S3)**: `agent steer <id> interrupt` or `take-control`
  is kept with the task's checkpoint, so a worker resumed after the daemon restarts (or `task retry`) starts
  paused or under the human's control until `release`; a question it asked without waiting and lost to the
  restart is noted to it.
- **A worker can ask its human without waiting (I-072 S2)**: `ask_human {"wait": false}` returns at once, the
  worker keeps working, and the human's answer joins its next turn; a worker that finishes first waits for
  the answer off the deadline and gets one more turn with it.
- **A falsifier challenges what only a model found met (I-070 S3)**: after a review, one more request to the
  review's model tries to refute each acceptance criterion no passing check proves, quoting a line of the
  change; a grounded refutation fails the review softly so the attempt retries with the quote, and the claim
  reads `refuted (falsifier quotes …)`. Its tokens count with the review's.
- **A claim per acceptance criterion in each delegation report (I-070 S2)**: every criterion is listed as
  `proven` (only by a passing check that covers it: its `test:`/`file:`/`pub:` form, or a Tester's
  `criterion_<n>_…` test with `Tests` passing), `refuted` (with the quoted line), `reviewed` (a model's
  opinion), or `unchecked`; claims are kept as evidence and never change the verification state. The Tester
  step is told to name its tests so.
- **A conversation's ledger survives compaction (I-069 S2)**: every chat turn of a conversation that
  delegated tasks starts with their ledger — each task's state and verification, the definitions its
  commit changed (and whether they changed since), and what is still open — rebuilt from koteli's task
  records and Semantic World each turn, so compacting the conversation cannot lose it.
- **The reviewer sees the changed files' recent events too (I-068)**: other tasks' writes and outcomes,
  refused writes, and conflicts follow the project memory and Semantic World facts in its compiled history.
- **The policy gateway is told its targets' history (I-065)**: when the rules cannot decide which of a
  task's targets must change together and a model is asked, the question is followed by the targets'
  compiled project memory, Semantic World facts, and recent events, so an earlier failure from changing
  them apart informs the answer.
- **`koteli-cli peer events --follow` (I-064 S2)**: keeps printing a peer's new records about this daemon's
  tasks as they come, reading from the last cursor every 2 seconds until interrupted or `--timeout`.
- **Peers across machines over TLS (I-064 S1)**: `koteli-cli pair --peer` on a daemon with `[remote] listen`
  prints a `peer add … --fingerprint sha256:…` line, and the asking daemon then reaches that peer over its
  TLS listener, accepting only that certificate; a peer not on this machine without a fingerprint is
  refused, so its token never crosses the network in clear. `peers.json` entries gain an optional
  `fingerprint`.
- **A message about a running task joins it (I-063 S2)**: while a chat turn waits on a task it
  delegated, a message naming that task's files (or any non-question, when it is the only one running)
  goes to the task's worker as a steering ask instead of being refused; the send returns `joined_task`,
  starts no turn, and the conversation keeps a notice quoting the message. `koteli-cli chat --resume`
  prints `Sent to task-…`.
- **The chat agent also sees recent events about the files a message names (I-062 S3)**: other tasks'
  writes and outcomes, refused writes, and conflicts join the compiled history a chat turn is given.
- **The chat agent knows the history of what a message names (I-062 S2)**: a chat turn whose message
  names project files or definitions — a question as much as a change — gets their project memory and
  Semantic World facts (who changed each definition, its latest evidence, `STALE`/`UNKNOWN`), compiled under
  16 KiB with a header, with each of its model calls; it is never stored in the conversation.
- **A task record keeps the commit that merged it (I-061 S4)**: the record's optional `commit` field
  lets the Semantic World link each world version to the task whose commit made it exactly, even when two
  tasks committed the same files back to back; older records still match by files.
- **Chat turns cannot overwrite a definition changed since they read it; the world names who changed
  each block (I-061 S3)**: a chat turn's write of a `.rs` file is refused as a tool error naming the
  definition when that definition also changed since the turn read the file, so the model reads it again;
  `koteli-cli world entity` and workers' Semantic World section name who last changed each block (`by
  task-…`, `by chat <session>`, or `outside koteli`). `world.entity` gains an optional `changed_by`.
- **The Semantic World sees edits made outside koteli (I-061 S2)**: at daemon start, and before each
  attempt for its target files, a tracked file whose definitions changed by hand (an editor, a `git
  pull`) advances the world by one version marked `(outside koteli)` in `koteli-cli world status`, so
  evidence about the old code reads `STALE` to workers and reviewers.
- **The reviewer sees the changed files' history (I-060 S4)**: after its question, the independent
  reviewer's request carries a compiled-context header, the project instructions, the project memory of
  the changed files, and the Semantic World facts about their definitions, under a budget from the
  reviewer model's window.
- **Workers see the Semantic World's facts about their definitions (I-060 S3)**: a worker's compiled context
  lists each Rust definition in its target files with the world version its code last changed at and its
  latest check, review, or commit evidence, marked `STALE` when that evidence predates the code and
  `UNKNOWN` when there is none or the file is not tracked yet; the header names the sections it holds.
- **`check_change` without waiting (I-059 S4c)**: a worker may call `check_change {"wait": false}`
  to keep working while its edits build; the result joins its next turn, and a worker that finishes
  while the check still builds waits for it and gets one more turn when it failed.
- **Steering asks survive a restart (I-059 S4b)**: `koteli-cli agent steer <id> ask "…"` is kept next
  to the task's checkpoint before it is sent, and a worker resumed after a daemon restart or crash gets
  every ask its checkpoint did not hold yet, before its next turn; asks it already took are not
  repeated. Checkpoints gain an optional `asks_taken` field.
- **Idempotency keys: a resent request runs once (I-059 S4a)**: a request envelope may carry an
  `idempotency_key`; a repeat of `chat.agent.start`, `conversation.send`, or `peer.run_task` with the
  same key and credential gets the first answer without running again, also after a daemon restart
  (kept 24 hours in `runtime/<project>/idempotency.jsonl`). `koteli-cli peer run --idempotency-key`
  sets one; `peer run` resends once with its key when the peer's connection drops.
- **Reading a peer's work, and recent events in worker context (I-059 S3)**: `koteli-cli peer task
  <peer> <task-id>` and `koteli-cli peer events <peer> [--cursor N]` read a task a paired peer ran for
  this daemon and its journal records, by signed requests limited to the asker's tasks. Each worker now
  starts with a `Recent events` block about its files: what other tasks wrote to them and how they
  ended, refused writes, and conflicts (at most 10 lines). A refusal from a peer now keeps its
  category on the asking side instead of an internal error.
- **Peer daemons: one koteli asks another to run a coding task (I-059 S2)**: `koteli-cli pair
  --name a --peer` on daemon B prints the line to run on daemon A, `koteli-cli peer add`, and `koteli-cli
  peer run b --target <path> -- <description>` on A has B run the task through its own pipeline (plan,
  checks, review, approvals) and prints B's report. Each request is signed with the asking node's new
  Ed25519 key (`~/.koteli/node.ed25519`, via `ed25519-dalek`), bound to its token on first use, and
  refused when it comes on a non-peer token, is addressed to another node, is signed by another key or
  wrongly, is stale, or is replayed.
- **`koteli-cli task waits` says why the queue is stuck (I-057 S4)**: it lists who each queued
  task waits on and why (`write`, `domain`, `dependency`; new `task.waits` RPC), and the scheduler
  breaks any wait cycle by failing its youngest task with the cycle named (a guard: none can form
  today).
- **Domain limits keep one part of the project from taking every slot (I-057 S2)**: a task's
  domain is the area of its first target (a crate's directory, or `root`); `[scheduler]
  domain_limit` and `[scheduler.domains] "<area>" = N` cap how many tasks of a domain run at once,
  and a task of a full domain waits.
- **A deterministic router classes each chat turn (I-056 S5)**: from the project files and
  definitions a message names and whether it asks for a change or a question, a turn is routed
  `new_task` (with targets), `answer`, or `control`; the turn's model is told the route and why, and
  the conversation shows it. `[router] mode = "decide"` also withholds writing and shell tools from a
  `new_task` turn, so it delegates instead of editing; `"off"` routes nothing.
- **Consistency levels choose how a moved file is committed (I-056 S4)**: `[consistency] level`
  in `koteli.toml` is `causal` (the default and the behavior so far), `strong` (a written file that
  moved on is never merged; the attempt runs again on the current file), or `eventual` (merged as
  text, without the definition check); an agent profile's `consistency` overrides it for its tasks.
- **An attempt says which world it read and what a rebase crossed (I-056 S3)**: each attempt
  records the world version current when it started (shown at the end of its `koteli-cli task
  status` line as `read at world v1`), and a merge of a file that moved on names both versions
  (`rebased: … (read at world v1, merged onto v2)`).
- **Tasks on different functions of one file run together (I-056 S2)**: a task locks the
  definitions its description names in its target `.rs` files (the whole file when it names none),
  and the scheduler holds a task back only when a running task locks one of the same definitions;
  before, any two tasks on one file ran one after the other.
- **Project memory follows definitions, not only files (I-055 S5)**: memory items name the
  definitions they are about (a merged change, those its commit changed; a failure, the definition
  its error points to), and a worker on `app.rs` that calls `add` is told what earlier tasks learned
  about `add` in `math.rs`. `koteli-cli memory list` shows them (`· about add`); statements drop a
  compiler's gutter lines.
- **A change is not merged over a definition that changed under it (I-055 S4)**: when a file a task
  wrote changed meanwhile, the workflow still merges edits to other definitions, but if a
  definition the task touched changed too, the attempt fails the soft `entities` check (naming the
  definition and the world version of its change) and runs again on the current file.
- **The Semantic World keeps evidence and causes (I-055 S3)**: each finished task's check outcomes,
  review verdicts, and commit are kept as evidence linked to entities (`evidence.jsonl`), and the
  runtime records why things happened (`causal.jsonl`): which task caused a world version, which
  checks verified a task, which failure triggered a retry, and which decision superseded a memory
  item. `koteli-cli world entity` shows both for a file.
- **koteli keeps a versioned Semantic World of the project (I-055 S2)**: every commit, a task's or
  a chat turn's, advances a world version recorded in `~/.koteli/runtime/<project-hash>/world.jsonl`
  with the entities it changed; every committed file and non-test Rust definition is an entity with
  a stable id, a block (line span and content hash), and the version of its last change, kept in
  `entities.json`. `koteli-cli world status` and `koteli-cli world entity <id|path>` (new
  `world.status` and `world.entity` RPCs) read them.
- **The project memory supersedes and trims like it should (I-054 S4)**: a merged change now
  supersedes earlier items on any subset of its files (a change over `a.rs` and `b.rs` replaces a
  failure on `a.rs`), a coordinated task's steps no longer each record a decision of their own, and
  past 500 items stale ones are dropped before the oldest.
- **Workers are told what earlier tasks on their files taught (I-054 S3)**: each fresh worker
  attempt that may read gets a `Project memory` block after the code map, holding the remembered
  failures, unknowns, and merged decisions on its targets and their code-graph dependents (live, not
  superseded; at most 8 items and 2 KiB) as untrusted data. Repeated failures across attempts are
  remembered once.
- **koteli remembers what finished tasks taught (I-054 S2)**: when a task ends, the daemon
  records its failed checks, its merged change (`verified` only when `VERIFIED`), and what its plan
  left unresolved into `~/.koteli/runtime/<project-hash>/memory.jsonl` (version 1, newest 500 kept);
  a later merged change on the same files marks earlier items `superseded`. `koteli-cli memory list
  [--file <path>]` (new `memory.list` RPC) shows them newest first, each marked `stale` once a file it
  rests on changed. Workers do not read it yet.
- **Non-Rust dependents in the complexity score**: files that import a delegated task's Python,
  JavaScript/TypeScript, Go, C/C++, Java/Kotlin, or Ruby target now count as its dependents in
  the task's complexity score, as a Rust target's do (I-053 S5).
- **Spend drives escalation**: with a `budget-usd` and prices, a retry after an attempt that cost
  at least half of what the budget had left moves one more link up the profile's `escalate`
  chain, and a retry the rest of the budget cannot pay for is refused before any model call as
  `failed (budget)`, saying what was left and what it would cost (I-053 S4).
- **Profiles declare what their model can do**: `capabilities = ["vision", "long-context",
  "python", …]` in `agents.toml`; a delegated task that needs one (an image file, a target in a
  declared language, targets too large for half the routed window) runs on the cheapest profile
  that has them all, shown under `Routed` in `task status` (I-053 S3).
- **A full context window moves the attempt to a larger one**: a delegated attempt that fills its
  model's context window (koteli's own guard, or a provider's `context_length_exceeded`)
  continues from its last checkpoint on the declared profile with the next larger
  `context-window`, once per task, instead of failing; `task status` shows the move under
  `Routed` (I-053 S2).
- **Domain Leads for large tasks**: a delegated task whose plan has at least four steps across two
  or more crates (or top-level directories) runs one Domain Lead per area, a coordinator that
  plans and runs that area's steps, keeping the order between areas; everything still lands in
  one commit. The plan says `N domain leads`, and each lead's own plan shows in its sub-task's
  `task status` (I-052 S4).
- **A Planner can order the steps the code analysis could not**: the policy's grouping question runs
  on the `planner` profile in `agents.toml` when declared, and its answer may now name pairs of files
  where one must change before the other; the plan then runs those steps in that order (`after`),
  unless the pairs loop (I-052 S3).
- **A Tester writes tests for risky changes**: an elevated or high-risk delegated task in a Rust
  library crate gets a last step, the Tester, that writes integration tests of the change into
  `tests/koteli_<id>.rs` after the implementation; they run in the combined `Tests` check and land
  in the same commit. It runs on the `tester` profile in `agents.toml` when declared, and
  `[tester] enabled = false` turns it off (new config key, default on) (I-052 S2).
- **Ordered plan steps**: targets that call one another no longer always run in one worker; when
  their calls go one way, the file that is called changes first and its callers wait for it, each
  later step reading the earlier steps' change, and the split task still lands in one commit.
  `task status` shows the order (`[src/lib.rs] after 1`, the new optional `after` in a task's
  plan); a step that later steps wait for runs its compile and test checks as information, since
  the combined change is checked before it lands. Targets that call each other in a cycle still
  change together (I-051 S4b).
- **`koteli-cli task approve <id> [--deny]`**: answers the merge approval a task waits on with no
  chat turn to ask it (a task resumed after a restart), from any terminal; a task with no
  conversation can now be approved this way instead of being refused at once. New RPC method
  `approve_task`; an older daemon answers it as an unsupported method.
- **A resumed task asks for its merge approval in its conversation**: a task that reaches the
  merge gate with no chat turn waiting on it (resumed after a restart) no longer has its change
  refused at once; the conversation gets a notice, and the next message sent there, from any
  client, first asks the approval prompt. It waits up to 30 minutes; an `automate` conversation
  decides by policy. `koteli-cli chat --resume` shows notices as `·` lines (ADR-0017, I-051 S3b).
- **A provider outage suspends a task instead of failing it**: when the model provider stays
  unavailable and a delegated worker already completed a model turn, the task shows `Suspended`
  and tries again every minute from where it stopped, for up to 30 minutes, then fails as before;
  the time is off its budget and off the delegating turn's wait (ADR-0017, I-051 S3).
- **Delegated work resumes after a daemon restart**: a task a stopped or crashed `kotelid` left
  running resumes on its own at the next start, from its last completed model turn, when the files
  it edited are unchanged; when it ends, the conversation that delegated it gets a notice (shown
  as a muted line in the TUI and the GUI), and clients reload it on the new
  `ConversationNoticeAdded` event. A task that cannot resume stays interrupted with the reason in
  the daemon log, and `task retry` still works; a task is resumed on its own at most once
  (ADR-0017, I-051 S2).
- **One default agent for every client**: `default_agent` in `~/.koteli/koteli.toml` (default
  `build`) names the agent profile a new conversation starts with in the TUI, the GUI, and
  `koteli-cli ask` without `--agent`; the daemon reports it in `daemon_status`. Before, the TUI
  started on `ask`, `ask` on `build`, and the GUI on the daemon's own provider.
- **The GUI works without a mouse**: `Alt+Up`/`Alt+Down` open the previous or next conversation,
  `Ctrl+G` opens the agent graph, `Ctrl+R` refreshes, and `Alt+1` to `Alt+4` answer a waiting
  prompt (each button shows its key).
- **`/stop` in the TUI** stops the running turn at once, as `Esc` twice and the GUI's `/stop` do.
- **Bare `koteli-cli conversation` and `koteli-cli remote` list**, as `koteli-cli clients` does.
- **The TUI says which client sent a message or answered a prompt**: when another client sends into
  the conversation a TUI has open, the TUI says ``Message from `<client>` ``, and a prompt answered
  elsewhere now names who answered (`` `laptop` allowed write_file. `` instead of "Another client
  …"). With client tokens the name is the token's, as `koteli-cli chat --resume` (`[laptop] > …`)
  and the GUI already showed.
- **A TLS listener for remote clients**: `[remote] listen = "0.0.0.0:42139"` in `~/.koteli/koteli.toml`
  (never a project's file) makes `kotelid` serve its TCP API over TLS 1.3 on that address too, with a
  self-signed certificate created once in `~/.koteli/auth/remote-key.pem`. It takes client tokens
  only, at most `max_clients` (default 8) distinct tokens at once. `koteli-cli pair` then prints the
  certificate fingerprint and the `koteli-cli remote add … --fingerprint sha256:…` line to run on the
  other machine; a remote stored with a fingerprint may be any address, and a client refuses any
  other certificate before sending its token. Without `[remote]` nothing listens beyond loopback.
  `GET /metrics` gains `listener="remote"` samples.
- **Connect to a daemon on another machine**: `koteli-cli remote add <name> <host:port> --token -`
  stores a daemon with the client token `koteli-cli pair` printed on its machine (in
  `~/.koteli/remotes.json`, mode 0600), and `--daemon <name>` (or `KOTELI_DAEMON=<name>`) on
  `koteli-cli`, `koteli`, and `koteli-gui` connects to it instead of a local daemon. Until the daemon
  serves TLS, reach it through a local forward such as `ssh -N -L 43137:127.0.0.1:42137 <host>`
  and add `127.0.0.1:43137`; other addresses are refused. Against a remote, `ask` and
  `chat --resume` take `--root` relative to its project, and plain `chat` (which runs in-process)
  is refused. `koteli-cli remote list` and `remote remove` manage the stored daemons.
- **Client tokens**: `koteli-cli pair --name <name> [--expires 30d]` issues a named token another
  machine can authenticate to your daemon with, printed once (at most 365 days; 30 by default).
  `koteli-cli clients` lists them and when each was last used, and `koteli-cli clients revoke
  <name>` refuses it and closes its open connections. They are kept as hashes in
  `~/.koteli/auth/clients.json`, survive daemon restarts, and open each of your daemons; a client
  token cannot issue or revoke tokens. New RPCs `client_token.issue`, `client_token.list`, and
  `client_token.revoke`; the per-start token works as before. Clients connect with a client token
  once they can name a remote daemon (next, I-047 S3).
- **Automated gate and question answers are announced**: in `automate` mode, the merge gate's
  decision and the reply a worker's question got are now published as `PromptResolved` by
  `automation`, as automated tool answers already were, so a client attaching later sees what was
  decided for it.
- **The TUI asks a worker's question as a question**: a delegated worker's question now opens as
  `A worker asks` with an answer box instead of the tool-approval buttons; Enter sends what you
  typed, and Enter alone or Esc declines. `Ctrl+Q` quits while any prompt is open, leaving the turn
  running and the prompt waiting in the daemon for another client.
- **Unattended mode in every client**: `/unattended [wait|automate]` in the TUI and the GUI shows
  a conversation's unattended mode or sets it from its next turn (`/status` and the GUI composer's
  hint show it too), and `koteli-cli ask --unattended wait|automate` sets it for the turn it starts.
  With `wait`, `ask` leaves a prompt it would deny waiting for another client instead; with
  `automate`, the daemon answers every prompt by policy. `koteli-cli conversation list` shows a
  chosen mode, and `chat_agent.start` takes an optional `unattended` (older daemons ignore it).
- **The TUI lists the daemon's conversations**: `/sessions` now shows the conversations the daemon
  keeps beside local sessions, including ones started in `koteli-cli` or the GUI (their agent
  column reads `daemon`), and marks one `awaiting you: <prompt>` while its turn waits on you.
  Opening one the TUI never had loads it from the daemon into a local session and follows its
  running turn.
- **One typed prompt, answered in text**: a client that asks for it (`events: ["prompt"]` on
  `chat_session.attach`) now gets every prompt as a typed `Prompt` event (a tool's permission, the
  merge gate, or a worker's question, with the answers that apply and whether it takes text);
  others keep getting `ConfirmRequest`. `koteli-cli ask --interactive` asks each prompt on the
  terminal (a tool with y/N or a message for the agent, a worker's question with a text answer),
  as `koteli-cli chat --resume` does, and in the GUI a prompt card offers its own answers while the
  composer answers an open question.
- **The GUI opens the daemon's conversations**: on connecting, `koteli-gui` lists the conversations
  the daemon keeps (the TUI's and `koteli-cli`'s included) beside its own threads, marked when a
  prompt awaits; opening one shows its history, tool calls included, and follows a turn that is
  running. A conversation the daemon keeps sends each turn with only its new message. A turn another
  client starts on an open thread is followed and shown with who sent it, and an approval card
  another client settles closes saying who answered.
- **`koteli-cli chat --resume <id>` and `koteli-cli conversation list`**: resume a conversation the
  running daemon keeps (the TUI's included) from the terminal. It shows the conversation's last
  messages, sends each turn with only its new message, and shows what other clients do on it while
  you wait: their turns (`[client-3] > …`) and the prompts they settle (`· write_file allowed by
  client-3`). `conversation list` shows each conversation's id, title, size, and whether a prompt
  awaits you (`--output json` prints one per line). `chat` without `--resume` is unchanged.
- **Several clients on one conversation see the same stream**: a daemon agent turn now opens with a
  `UserMessage` event (the turn's messages and the sending connection's label, `client-<n>`), and a
  tool prompt that is answered, expires, or is answered by unattended automation is published as
  `PromptResolved`; the first answer wins. Clients ask for them with the new optional `events` list
  on `chat_session.attach`; others get an empty delta in their place. In the TUI, a prompt another
  client settles closes at once and says how ("Another client allowed write_file."), and a turn
  another client sends on the same conversation is followed and kept, so the TUI's next turn still
  sends only its new message.
- **Unattended mode for conversations**: a new `[conversations]` section in `koteli.toml`. In
  `wait` mode (the default) a prompt raised while no client is attached waits up to
  `unattended_wait` seconds (default 86400, 24 h) instead of being denied after 300 s; a client that
  attaches then has 300 s to answer. In `automate` mode prompts are answered at once by policy: a
  tool confirmation is allowed (the turn only has its profile's tools), the merge gate follows
  `automate_merge` (`refuse` by default, or `merge`), and a worker's question is told no human is
  available; each answer is recorded as decided by `policy`. `conversation.list` reports the
  prompt a running turn waits on as `awaiting`.
- **The daemon keeps every conversation, and a turn sends only what is new**: `kotelid` stores
  each conversation of its project in `~/.koteli/runtime/<project>/conversations/<id>.json`
  (`schema_version: 1`, readable by the user alone) and keeps it across restarts. New methods
  `conversation.create`, `list`, `get` (paged), `send`, `rename`, and `delete`; `send` carries
  only the turn's messages (or `retry: true`) and the daemon supplies the history. A turn
  interrupted with `chat_session.cancel` is stored `cancelled`, and one running when the daemon
  stops is `interrupted` after the restart; both can be retried unless the turn had called a
  tool. `chat_agent.start` with `history` keeps working for one migration release as an import
  that replaces the stored conversation; clients still use it until they move to `send`
  ([conversational agent](docs/agents/conversational-agent.md#current-implementation),
  [ADR-0015](docs/adr/0015-daemon-owned-conversations.md)).
- **A running task is told about a change two files away**: when a commit changes `a.rs`, a
  worker that read `c.rs`, which uses `b.rs`, which uses `a.rs`, is told `c.rs` may also be
  affected, unless it read `b.rs` itself; at most 5 such files per notice. Task status shows
  `affected: c.rs:7 uses b.rs → a.rs`, and stale-read records and events gain an optional `via`
  that older readers ignore. The code graph now answers in two index scans per commit instead of
  one per changed file ([consistency model](docs/core/consistency-model.md#current-behavior)).
- **`Ctrl+R` in the TUI lists its matches, as Claude Code's history search does**: a list above
  the composer shows the matching sent messages, the newest nearest it, with the query marked and
  the chosen one highlighted; `↑`/`↓` move through them. With nothing typed it lists every sent
  message, where before it matched nothing
  ([slash commands and composer keys](docs/agents/interaction-model.md)).
- **The TUI composer edits like a terminal, and the slash list like Claude Code's**:
  `Ctrl+A`/`Ctrl+E`, `Alt+B`/`Alt+F` (and `Ctrl+←`/`→`), `Ctrl+U`, `Alt+Backspace`/`Alt+D`,
  `Ctrl+D`/`Delete`, `Ctrl+Y`, `Ctrl+T`, `Home`/`End`, and `Ctrl+R` search through sent messages;
  `Ctrl+W/B/F/H/J/K/L` keep their workspace meaning. Before, these keys typed their letter. The
  slash list matches fuzzily (`/ctx` finds `/context`, prefixes first), shows argument hints
  (`/rename <title>`) and keeps them while arguments are typed, completes such commands with a
  trailing space, and moves with `Ctrl+N`/`Ctrl+P`
  ([slash commands and composer keys](docs/agents/interaction-model.md)).
- **A chat turn can answer on another profile's model at a chosen thinking level**:
  `chat_agent.start` takes optional `model_profile` (a declared profile whose provider, model,
  key, and context window answer, while tools and prompt stay the role profile's) and
  `reasoning_effort` (`off`, `low`, `medium`, `high`). A profile declares the levels its model
  accepts as `reasoning = [...]` in `~/.koteli/agents.toml`, and `get_agent_profiles` reports
  them; an unknown profile or an undeclared level refuses the turn. The OpenAI-compatible adapter
  sends the level as `reasoning_effort`, the Anthropic one as adaptive thinking with
  `output_config.effort` (without `temperature`), and the Gemini one as `thinkingLevel`, or as a
  `thinkingBudget` on Gemini 2.5 models; `off` sends nothing. In the TUI, `/models` (also typed as
  `/effort` or `/variants`) opens a pane: `↑`/`↓` pick the model, `←`/`→` its thinking level,
  Enter applies it to the chat's next turns and saves it with the session; the input title and turn
  footer show `model · level` (I-043;
  [choosing the model and thinking level](docs/agents/conversational-agent.md#choosing-the-model-and-thinking-level)).
- **The TUI takes other harnesses' slash commands**: typed in full, `/q`, `/resume`, `/continue`,
  `/history`, `/project`, `/model`, `/settings`, `/config`, `/usage`, `/themes`, `/mode`, `/agents`,
  `/compress`, `/thinking`, `/effort`, and `/variants` run the koteli command they mean, and
  `/btw`, `/plugins`, `/mcp`, `/permissions`, `/approvals`, `/memory`, `/login`, and
  `/logout` say how koteli covers that need instead of reporting an unknown command. New
  `/status` shows the chat's agent, model, project, session, daemon connection, and token spend.
  `Enter` on a partly typed command (`/det`) now runs the
  highlighted command instead of reporting it unknown
  ([slash commands](docs/agents/interaction-model.md)).
- **Delegated tasks export as OpenTelemetry traces**: with `[telemetry] otlp_endpoint` in
  `~/.koteli/koteli.toml` (or `OTEL_EXPORTER_OTLP_ENDPOINT` in the daemon's environment) set to
  an OTLP/HTTP endpoint such as `http://127.0.0.1:4318`, `kotelid` posts each chat turn's work
  to `<endpoint>/v1/traces` as one trace: the turn, each task and sub-task, every attempt, the
  agent, its model and tool calls, and the workflow's checks, as nested spans with durations,
  tokens, outcome, and cost. Only ids, names, states, counts, durations, and costs are sent, never
  prompts, tool text, file contents, errors, descriptions, or paths. Export is bounded and never
  slows or fails a task; `GET /metrics` counts `koteli_trace_spans_exported_total` and
  `koteli_trace_spans_dropped_total`. Without an endpoint nothing runs
  ([trace export](docs/operations/observability.md#trace-export)).
- **A delegated worker can ask the human who delegated it**: a worker whose task a chat delegated
  gets an `ask_human` tool while that delegation runs. Its question appears in the chat as a
  prompt named `ask_human`; a typed reply (the TUI's ask mode) reaches the worker as the answer,
  and a deny, an allow, no client, or 5 minutes without a reply tell it to decide alone and say
  what it assumed, failing nothing. A task asks at most 2 questions across its attempts, and the
  wait is not charged to its deadline. `task status`, `get_task` (`questions` on each attempt),
  and the TUI and GUI task details show each question, its reply, and the wait; the daemon logs
  `worker asked the delegating human` and `the delegating human's reply`
  ([asking mid-task](docs/core/adaptive-orchestration.md#what-exists-today)).
- **A budgeted task runs on a cheaper model instead of a starved one**: when a profile's
  `budget-usd` would cap a worker attempt's routed model below the attempt's token limit, the
  attempt now runs on a cheaper declared `fast`, `balanced`, or `powerful` profile, or the task's
  own, whose model `[prices]` prices below the routed one: the dearest that gets the full limit,
  else the one that gets the most. Before, the attempt ran on the dear model with a small cap, e.g.
  25,000 tokens instead of 200,000, and often stopped `failed (budget)`. `task status`, `get_task`
  (`plan.routed`), and the TUI and GUI task details show the route and both caps; the daemon logs
  `task model routed` with `routed_down_from`. A risk-routed task, a resumed attempt, an unpriced
  model, and a profile the task escalated away from are left as before
  ([routing by cost](docs/operations/model-router.md#what-exists-today)).
- **A failed event-journal write shows on `GET /metrics`**: `koteli_journal_failed_appends_total`
  counts the events `kotelid`'s durable journal could not append since the daemon started, each
  one neither stored nor broadcast. Before, such a failure was only a warning in the daemon's log.
  The counter is absent when events are kept in memory only
  ([metrics](docs/operations/observability.md#metrics-endpoint)).
- **An interrupted repository rollback is recovered at the next `kotelid` start**:
  `FilesystemRepository::rollback` now writes the transaction manifest commits already write, and a
  `done` marker once every file is installed. When a crash, kill, or power loss stops one, the next
  `kotelid` start puts the project back as it was before the rollback and logs the snapshot and
  each restored path; a finished one keeps its result. Before, its leftover transaction directory
  would have stopped startup until someone recovered it by hand. No daemon path calls `rollback`
  today (a chat undo commits, and is recovered as a commit), so this guards future callers. A
  rollback that finds a directory where its snapshot has a file writes no manifest and is still
  refused ([recovery](docs/core/repository-model.md#snapshot-and-rollback)).
- **A task's change is merged onto a file that moved on meanwhile**: when a chat turn's commit or
  undo, or an edit outside the daemon, changed a file a running task had also changed, in other
  lines, the workflow now merges the two by line, validates the merged files again, and commits
  them with no retry; `task status` lists a passed `rebased` check first. Edits to the same or
  adjacent lines, files over 32 KiB, non-UTF-8 files, or a read file that also moved on still fail
  `writes_unchanged` and retry. The merge is written in `koteli-core` (`koteli_core::merge`), with
  no new dependency ([design](docs/core/consistency-model.md#commit-conflict-resolution-design)).
- **Benchmark counts I-034's decisions**: the orchestration benchmark's signals (offline table, live
  table, and JSON scorecard) also count budget warnings sent, warned tasks that finished within their
  budget, retries stopped for no progress, and retries refused for budget (`p/e/o/r/l/a/s/w/f/n/u`).
- **Retries the budget cannot cover are refused**: before a delegated task retries, the system refuses
  the retry when the time left is less than its cheapest attempt took, or the tokens left are fewer than
  its cheapest attempt spent; the task fails for its budget at once, saying both numbers, instead of
  starting an attempt that would run out
  ([design](docs/core/adaptive-orchestration.md#re-evaluation-from-progress-and-budget-design)).
- **Budget warning for workers**: a delegated task's worker that has spent 80 % of its attempt's token
  budget is told once, with its next model turn, what it spent and to write its change now; the daemon
  logs `budget warning sent`
  ([design](docs/core/adaptive-orchestration.md#re-evaluation-from-progress-and-budget-design)).
- **Retries stop when nothing changes**: when a delegated task's last two attempts fail the same checks
  with the same messages on the same model, the system stops retrying instead of spending the rest of
  its retries; the task ends `RetryExhausted`, the daemon logs `retries stopped: no progress`,
  `task status` shows `FAILED (retries stopped early: …)`, and the delegation report says so. An
  `escalate` profile chain is used up first, since it changes the model
  ([design](docs/core/adaptive-orchestration.md#re-evaluation-from-progress-and-budget-design)).
- **`STALE` verification state**: a merged task whose committed file was changed or deleted since its
  commit, by a later task, a chat turn, or an outside edit, reads as `STALE` in `task status`,
  `task list`, the TUI, and the GUI, with what it earned and what changed (`STALE (was VERIFIED;
  changed since: src/a.rs)`). The task record keeps a new optional `committed` field (each file and
  its hash after the commit); a daemon older than this refuses a record that has it. The task summary
  gains an optional `verification_detail`; `TaskSummary::verification_line` formats both
  ([design](docs/semantic/verification-model.md#deriving-stale-conflict-and-unknown-design)).
- **`CONFLICT` verification state**: a change whose review finding the implementer disputed, both
  sides quoting the change (a `ReviewDispute` check), is now `CONFLICT` instead of `PARTIAL`, just
  above `FAILED`: `FAILED` < `CONFLICT` < `UNVERIFIED` < `UNKNOWN` < `PARTIAL` < `VERIFIED`. A
  human's approval at the completion gate merges it but keeps the state
  ([design](docs/semantic/verification-model.md#deriving-stale-conflict-and-unknown-design)).
- **`UNKNOWN` verification state**: a task whose checks failed nothing but one ran out of its time
  limit ("not a verdict on the change") is now `UNKNOWN` instead of `PARTIAL`, in `task status`,
  `task list`, the clients, and the delegation report. The order is `FAILED` < `UNVERIFIED` <
  `UNKNOWN` < `PARTIAL` < `VERIFIED`; the completion gate still asks below `VERIFIED`
  ([design](docs/semantic/verification-model.md#deriving-stale-conflict-and-unknown-design)).
- **The independent review leaves system-checked criteria out**: a criterion the `Criteria` check
  decides is no longer sent to the reviewer model, and an elevated-risk change whose criteria are all
  system-checked is not reviewed (no model call). A high-risk change is still reviewed on its
  specialist checks.
- **The system checks `file:`, `no file:`, and `pub:` acceptance criteria**: `file: <path>` and
  `no file: <path>` hold when the path exists, or not, after the change; `pub: <file>::<item>` when
  that Rust file declares the public item. They are decided in the validated checkout, without
  waiting for `Tests`, into the same `Criteria` check; a path outside the project or through a link
  is left unchecked. `koteli_infrastructure::validation::CommandValidationPipeline` gains
  `with_public_items`, and `koteli_application::agent::RustPublicItems` reads the items.
- **The system checks `test:` acceptance criteria**: a delegated task's criterion written as
  `test: <name>` is checked by koteli itself at every risk level. After `Tests` passed, the named
  test must be listed by `cargo test` and not ignored. A new soft `Criteria` check records the
  outcome: an unmet criterion rejects the change and its retry gets the reason, one that could not
  be checked keeps the task at `PARTIAL`. The delegation report says which criteria the system
  checked, and the `run_coding_task` description teaches the form
  ([design](docs/core/adaptive-orchestration.md#system-checked-acceptance-criteria-design)).
- **Complexity in the TUI and GUI task details**: a `Complexity:` line under `Plan:` shows the task's
  score, the tier it selects, and the factors behind it (`0.08 fast: files 1 (+0.03), new work 1
  (+0.05)`), as `koteli-cli task status` does, or `-` for a task with no score.
- **TUI sidebar**: `Ctrl+B` opens a sidebar right of the chat with a **Files** tab (an expandable
  tree of the directory the status bar shows, with a muted rail under each open folder like an
  expanded thought's; `Enter` on a file mentions it in the composer) and a
  **Changes** tab (`git status` there, and a file's coloured diff on `Enter`). It resizes by
  dragging its line separator or with `Alt+Shift+←/→`, and is hidden while the window is too narrow
  for it ([interaction model](docs/agents/interaction-model.md#tui-koteli)).
  `koteli_application::project_context` gains `working_tree_changes` and `file_diff` for it.
- **A task's plan survives a daemon restart**: each task record now keeps the plan the system
  compiled for the task (mode, steps, reasons, and the complexity score), so after a `kotelid`
  restart `koteli-cli task status` still shows the plan and complexity and `task stats` counts the
  task's mode and steps instead of `plan not kept`. The field is optional in version 1 records:
  older records load as before, with no plan. A daemon older than this one refuses a record that
  has a plan (logged and left in place), so after a downgrade those tasks drop out of the list until
  the upgrade.
- **Validation can build in the OCI container** (I-019 S2;
  [security model](docs/core/security-model.md#workspace-validation-and-commit-binding)): with
  `[validation] sandbox = "oci"`, a delegated change's `cargo check`, `clippy`, and `test` run in
  the `[agent_sandbox]` container with no network, after the host fetches dependencies into the
  warm slot from outside the checkout. The daemon refuses to start without `[agent_sandbox]`, a
  warm slot, a usable runtime and image, or cargo and clippy in it; a runtime failure fails the
  check instead of falling back to the host. A worker's `check_change` builds in the container
  too (I-019 S3), and answers "no verdict" when the runtime fails. The default, `"host"`, is
  unchanged.
- **The independent reviewer receives the project's `AGENTS.md`** (I-018 S2;
  [AO7a](docs/core/adaptive-orchestration.md#what-exists-today)): under `kotelid` with an on-disk
  task repository, a review's request carries that directory's `AGENTS.md` after the change, as
  untrusted data through the same loader, read anew for each review. Verdicts still rate only the
  acceptance criteria and specialist checks.
- **Task workers receive the project's `AGENTS.md`** (I-018 S1;
  [worker agent](docs/agents/worker-agent.md#boundaries)): under `kotelid` with an on-disk task
  repository, every code worker of a delegated task gets that directory's `AGENTS.md` through the
  chat turn's loader (untrusted data, at most 32 KiB, no links), after the task on every model
  call. It is never saved in a worker checkpoint, so a resumed or retried attempt reads the file
  again; when the task's files already fill the worker's context limit, a note replaces it.
- **Turns receive the project's `AGENTS.md`** (I-016 S5;
  [project instructions](docs/agents/conversational-agent.md#project-instructions)): a daemon turn
  sends the `AGENTS.md` at the project root, the file other agent harnesses read, ahead of the
  conversation on every model call, labelled as untrusted data, at most 32 KiB, and never through
  a link. It grants nothing and is never stored in the transcript. `/init` writes a short starting
  file when the project has none.
- **`koteli-cli task stats`**: statistics over the tasks the daemon keeps for a project: tasks by
  state and mode, attempts and their failure classes and failed checks, split tasks (steps, coupled
  steps, re-plans counted from sub-tasks), parents that failed after a sub-task passed and what
  those sub-tasks cost, where time went, and cost; text or `--output json`. Tasks from before a
  daemon restart count as `plan not kept`. The computation is `koteli_protocol::TaskStats`.
- **The audit trail records a file tool's path refused through a link**: a daemon chat turn's
  `read_file`, `write_file`, `edit_file`, or `data_analyze` given a path with a symbolic-link or
  reparse-point component is now listed by `koteli-cli audit` as a `project_path` denial with the
  path as given and the policy's reason. `koteli_shared::error::RepoError` gains `PathRefused` for
  the project path policy's refusals while resolving a path; filesystem-state failures stay
  `InvalidPath`. A `CommitRejected` event carrying it is skipped by an older client.
- **A crash mid-commit no longer leaves the project half-written or stops `kotelid` from starting**:
  a commit writes a manifest into its transaction directory before it changes any file, and the
  next `kotelid` start undoes an unfinished commit from it (or keeps one already recorded in
  `commits.jsonl`), logging each at `warn`. Recovery refuses, changing nothing, when a file was
  edited after the crash; residue without a manifest (an interrupted rollback, or one an older
  daemon left) still stops startup as before.
- **A chat undo no longer changes files under a running task worker mid-turn**: under `kotelid`
  (project mode), `chat_agent.undo` (the TUI's `/undo`) commits through the same snapshot pins as a
  chat turn, so a running worker keeps reading the versions the undo replaced until its next model
  turn and is told which files it had read went stale, by the existing `TaskStaleByChat` notice
  naming the conversation. No wire or persisted change. Edits outside the daemon are still read live
  ([stable snapshot reads](docs/core/consistency-model.md#current-behavior)).
- **The audit trail records agent paths it refuses**: `read_file`, `data_analyze`, `write_file`,
  and `edit_file` given an absolute, traversing, repository-internal, or non-portable path, and a
  daemon turn's `bash` given a `workdir` outside the workspace, journal a `SecurityDecision` with
  the new point `project_path`, naming the path as given and the policy's reason. Chat turns under
  `kotelid` now record these too. A write to such a path is checked before the write scope, so it
  records `project_path` instead of `capability` and answers with the repository's path error
  instead of "not in the writable scope". Additive
  ([audit trail](docs/core/security-model.md#audit-trail)).
- **The audit trail records command tool values it refuses**: under `kotelid`, a value the model
  gives an operator command tool's parameter that the tool refuses before running (a NUL, a leading
  `-` or `@`, an absolute or parent path, more than 4096 characters) is journaled as a
  `SecurityDecision` with the new point `command_value`, naming `<tool>.<parameter>` and the check
  that failed, never the value. The refusal the model sees is unchanged; a malformed call (a missing
  or non-string parameter) is not recorded. Additive, like `shell_policy`
  ([audit trail](docs/core/security-model.md#audit-trail)).
- **The audit trail records commands the shell policy refuses**: under `kotelid`, a chat turn's
  `bash` or operator command tool that the shell or command policy refuses before its process starts
  (a blocked pattern, a command tool's program or argument outside the project, an OCI workdir
  outside the workspace) is journaled as a `SecurityDecision` with the new point `shell_policy`,
  naming the conversation, so `koteli-cli audit --denied` lists it. The record names `bash` or the
  program and the policy's reason, never the command line or an argument. The refusal the model sees
  is unchanged. Additive: a client older than the daemon skips a decision whose point it does not
  know ([audit trail](docs/core/security-model.md#audit-trail)).
- **A chat turn's commit no longer changes files under a running task worker mid-turn**: under
  `kotelid` (project mode), a chat turn commits through the same snapshot pins as a task, so a
  running worker keeps reading the versions the chat commit replaced until its next model turn, and
  is told at once which files it had read went stale, naming the chat session. Additive: a new
  `TaskStaleByChat` event (older clients skip it), an optional `chat_stale` list in an attempt's
  persisted record and in `task.get`/`task.list` timing, and `stale: … (changed by chat <session>)`
  in `koteli-cli task status`. Chat undo and edits outside the daemon are still read live
  ([stable snapshot reads](docs/core/consistency-model.md#current-behavior)).
- **A task worker reads one version of the project per model turn**: under `kotelid`, another
  task's commit no longer changes what a running worker reads mid-turn. Before writing, the commit
  pins the versions it replaces (a created file stays absent, a deleted one present) into each
  running task worker's overlay; the worker drops its pins before its next model turn, together with
  the stale-read notice it already gets, and is told which files it read at the pinned version. `reads_unchanged` still guards the worker's commit. Chat-turn
  commits and edits outside the daemon are still read live. No wire or persisted change
  ([stable snapshot reads](docs/core/consistency-model.md#current-behavior)).
- **A flood of local connections can no longer exhaust the daemon**: `kotelid` keeps at most 64 TCP
  connections waiting to authenticate and closes the oldest when a new one arrives; authenticated
  connections are never closed. Before, 300 idle connections under a 256-file limit made the daemon
  unreachable and left its agents without file descriptors. The HTTP listener keeps its own 64
  connections that have not made an authenticated request (a valid token, session cookie, or
  dashboard login link): hyper never closed an idle HTTP connection, and the same flood against the
  HTTP port took down both listeners. `GET /metrics` adds `koteli_connections_waiting` and
  `koteli_connections_evicted_total`, labelled `listener="tcp"` and `listener="http"`. No wire
  change.
- **An audit trail of security decisions**: denials and the allows a human gives are journaled as a
  new `SecurityDecision` event (outcome, point, who decided, task, agent or chat session, subject,
  action, reason; never file content or tool arguments): out-of-scope and out-of-grant writes,
  handed-off writes, child tasks outside their parent's authority, chat confirmations (answered or
  unanswered), turns that allow destructive tools unasked, worker tool approvals (a release is no
  longer indistinguishable from an approval), and the merge gate. New `koteli-cli audit [--task <id>]
  [--denied]` lists them, after a restart too; `trace` shows a task's. Older clients skip the event.
  Recording never changes a decision.
- **Events survive a daemon restart**: `kotelid` journals events as JSON Lines segments under
  `~/.koteli/runtime/<project-hash>/events/` (memory caches the newest 4096), so `koteli-cli trace`
  and `log` show tasks from before a restart and a reconnecting client's cursor still replays. Known
  secret shapes and the configured API keys are masked as `[masked: <kind>]` before an event is
  stored or sent to any client; files are owner-only. New `[events] max_age_days` (7) and
  `max_bytes` (256 MiB) in `koteli.toml`. A journal another daemon holds, or that cannot be opened,
  stops `kotelid` from starting; a failed write now fails the publish.
- **A task runs on the model of its complexity tier**: optional `fast`, `balanced`, and `powerful`
  profiles in `agents.toml` run delegated tasks whose complexity score selects that tier, with the
  task profile's prompt and tools. A declared `low-risk`/`elevated-risk`/`high-risk` profile wins
  over the tier, and `escalate` chains start from the routed profile. Without tier profiles routing
  is unchanged; an existing profile already named `fast`, `balanced`, or `powerful` now also routes
  tasks of that tier.
- **Each delegated task gets a complexity score** (model router): when its plan is compiled, a
  rule-based score from 0.00 to 1.00 over its targets, code-graph dependents and coupling, risk
  factors, areas, and kind selects a tier (`fast`, `balanced`, `powerful`). `koteli-cli task status`
  shows it as a `Complexity` row with each factor's share, and task summaries carry it as an optional
  `plan.complexity` (additive wire field).
- **A running `bash` call shows a live output tail in the TUI**: the block starts as one heading
  line and grows into at most four rows of the newest output, with a hidden-row hint and
  expand/collapse to the full log; a finished call keeps a four-row preview instead of dumping a
  long result into the transcript. The live tail is display-only (an additive `ToolOutput` wire
  event, capped at 64 KiB and coalesced to one update per 200 ms) and never enters the model's
  context, the persisted transcript, or token counts; other tools are unchanged.
- **Slash commands in `koteli-gui`**: the composer runs `/help`, `/agent [name]`, `/new`, `/tasks`,
  `/graph`, `/retry`, and `/stop`. `/agent` lists the daemon's profiles and switches the current
  thread, or the next thread when none is open, sending the choice as the turn's `profile`;
  `/agent default` resets to the daemon default. A busy thread or unknown name is refused visibly.
  Matching command and profile names appear above the composer as you type; Up/Down move the
  highlight, Tab completes it, and Esc trims a slash command before stopping a turn.
- **A commit tells running tasks that read its dependents** (impact analysis, one hop of the code
  graph): a running task whose worker read, unchanged, a file that names a committed `.rs` file
  (`module_graph` dependents), and had not read that file's new version, is told it may be
  affected, with the edge (`y.rs uses x.rs at line 3`). `TaskStale` gains optional `affected` and
  may come with empty `paths`; task records' and the `task status` wire's stale entries gain
  optional `affected`; `task status` shows `affected: y.rs:3 uses x.rs (changed by task <id>)`.
  `BehaviorFactory::file_dependents` (default none) supplies the edges. Advice only: the commit
  check is unchanged.
- **A commit tells running tasks their reads went stale** (impact analysis, file level): when a
  task commits, each other running task whose worker read a changed file, at a version the commit
  replaced, gets those files in its mailbox before its next model turn (or as it finishes) and is
  told to read them again. The new `TaskStale` event carries the task, the committing task, and
  the files; the attempt records them (optional `stale` on task records and on the `task status`
  wire attempt), and `task status` shows `stale: <files> (changed by task <id>)`. A behavior
  exposes its overlay through `AgentBehavior::read_log` (default `None`).
- **`module_graph` follows re-exports**: a path through a module's `pub use` (named, renamed, or
  glob) leads to the module that defines the item, at most four re-exports deep, so a file using
  a facade's names depends on the files that define them
  ([module graph](docs/operations/semantic-indexing.md#module-graph)).
- **Cost with sub-tasks**: `task status` (CLI, TUI, and GUI) of a task with sub-tasks shows a
  `Cost with sub-tasks` row: its own cost and every task's under it. The wire `TaskTiming` gains
  an optional `tree_cost`, absent for a task without sub-tasks or from an older daemon
  ([task system](docs/core/task-system.md)).
- **Benchmark cost**: the orchestration benchmark's scripted models report the tokens a provider
  would bill for what the system sent them, and its scorecard prices each scenario's task tree at
  fixed test prices. The benchmark fails when that recorded cost differs from what the models
  billed, so a model call left out of the task records shows
  ([adaptive orchestration](docs/core/adaptive-orchestration.md)).
- **Per-task spend budget**: an `agents.toml` profile's `budget-usd` caps what one task of that
  profile and the sub-tasks under it cost across their attempts at the daemon's `[prices]`.
  Before each attempt the daemon prices what was spent under each budget that covers the task
  (its own and every budgeted task's above it, running attempts included); once one is spent the
  attempt is refused before any model call, naming whose budget it was (`failed (budget)` in
  `task status` and the usage log), and otherwise its token
  limit is lowered to what the least rest buys at its model's dearest token price. A task can end
  over budget by the one call that crossed the limit, a tree by one call per agent running at
  once; a model with no price gets no cap ([configuration](docs/architecture/configuration.md)).
- **`module_graph` code-graph tool**: chat turns and task workers granted `read` can ask which
  files or crates a Rust file or crate depends on, or which depend on it, with the lines naming
  each and outside crates by name. Each `use` and qualified path is walked from `crate`, `self`,
  `super`, a workspace crate (renamed ones too), a child module, or a name another `use` brought
  in, to the one file it names; `pub use` re-exports and `#[path]` modules are not followed
  ([semantic indexing](docs/operations/semantic-indexing.md#module-graph)).
- **The code graph follows renamed dependencies**: a workspace crate a crate renames in its
  `Cargo.toml` (`kc = { package = "koteli-core" }`, or inherited from `[workspace.dependencies]`)
  is reached through the new name in that crate's files only (`use kc::fetch`, `kc::fetch()`,
  `kc::repo::fetch`), ahead of any crate of that name. Renames are read from the manifests on every
  refresh and are not stored.
- **Qualified calls keep their whole path in the code graph**: extraction records every segment of a
  qualified call's qualifier, so `super::f()` and `super::super::f()` reach the module each names,
  and a path that starts with a crate name or `crate`/`self`/`super` (`koteli_core::repo::fetch`,
  `crate::repo::fetch`, in imports, re-exports, and calls) matches modules only inside that crate.
  `EXTRACTION_VERSION` is 4, so a stored `code-graph.json` is rebuilt once.
- **The code graph reads `crate`, `self`, and `super` in imports**: each keyword resolves from where its
  `use` is declared (the crate root, the declaring module, the module around it, climbing per
  `super`), so `use super::*` in a test module and `use crate::run` reach the module they name
  instead of every function of the name. Qualified `crate::f()` and `self::f()` calls too; not
  `super::f()`, whose qualifier extraction cannot tell from `super::super::f()`.
- **The code graph knows the project's crate names**: each refresh reads the `Cargo.toml` beside every
  `src/lib.rs` for the name code uses for that crate, so `use koteli_core::run`, `koteli_core::run()`,
  and `find_symbol koteli_core::run` reach that crate's root and follow its `pub use` re-exports
  instead of matching every `run` by name. The names are not stored, so the stored index is unchanged.
- **The code graph follows globs and `pub use` re-exports**: a plain call brought in by a glob
  (`use a::*`) reaches the functions of its name in that module, and an import whose module only
  re-exports the name (`pub use`, renamed with `as` or not, or a public glob) follows the
  re-exports, at most four in a chain and cutting cycles, as an `import` edge. A function in the
  calling file's own module shadows every glob. `call_graph` callers include calls through the names
  a function is re-exported under. Imports record their visibility and whether they are globs, so
  `EXTRACTION_VERSION` is 3 and a stored `code-graph.json` is rebuilt once.
- **The code graph follows `use` imports**: extraction records each imported name with its path
  and scope, and a plain call to an imported name reaches the functions of the original name in the
  module the import names, as an `import` edge; an aliased qualifier (`N::new()` for
  `use a::Node as N`) is read as its original name. `call_graph` callers and callees, worker
  code maps, and the policy's coupling groups get fewer by-name guesses. `EXTRACTION_VERSION` is 2,
  so a stored `code-graph.json` is rebuilt once.
- **Every client sees a chat turn waiting for an approval**: the daemon publishes
  `ChatTurnAwaiting { session, turn_id, tool? }` when a chat turn parks a tool call for a human
  and again, without `tool`, when the call ran, was denied, or expired. The TUI, GUI, and web root
  cards say `waiting for approval`, and `graph.snapshot` sessions carry `awaiting_approval` (the
  tool's name). Only the client running the chat answers it.
- **Steering from the CLI**: `koteli-cli agent steer <agent-id>` with `ask "<text>"`, `interrupt`,
  `take-control`, `release`, `approve <call-id>`, or `deny <call-id> [--reason "<text>"]` sends the
  action through `agent.steer`, prints what it sent (JSON: the `agent.steer` result), and exits
  non-zero when the agent is not running.
- **Model escalation on retry**: a profile in `agents.toml` may name `escalate = "<profile>"`. After
  an attempt on its model is rejected (failed checks or review), the retry runs on that
  profile's provider, model, and context window with the task's own prompt and tools; each rejected
  attempt follows one more link, starting from the task's risk profile when one is declared. Unknown
  names and self-references are dropped with a warning; a looping chain stops.
- **A retry keeps the risk its rejected change raised**: when a change's written files raised its
  task's risk (a `src/` task that wrote `src/auth/session.rs`) and the change was rejected, the
  task keeps the raised risk, so the retry is reviewed, gated, and routed to a model at it and
  `task status` shows it. A stored risk never drops. A review on a routed model now reads
  `reviewed by profile high-risk (<model>)` instead of naming the implementer's model.
- **Model routing by task risk**: optional `low-risk`, `elevated-risk`, and `high-risk` profiles in
  `agents.toml` run delegated tasks of that assessed risk (worker, coupling question, and a review
  without a `reviewer` profile) on their provider, model, and context window; the prompt and tools
  stay the task's profile's. A risk profile that cannot be built fails the attempt instead of using
  another model. Without these profiles nothing changes.
- **Fallback calls in task status and metrics**: `task.list` / `task.get` usage carries
  `fallback_calls` (model, calls, tokens per fallback model); `task status`, the TUI, and the GUI
  show e.g. `3 by backup-model`, and `koteli_task_model_calls_by_model` and
  `koteli_task_tokens_by_model` count those calls under the model that answered them.
- **Provider fallback per agent profile**: a profile in `agents.toml` may name
  `fallback = ["other-profile", ...]`. A call its provider could not serve (rate limit, quota,
  network, timeout, server error, not ready) goes to those profiles' models in order, unless part
  of a streamed answer was already sent; an unavailable profile is passed over for a minute. Calls
  a fallback answered are priced and counted under its model: task usage records gain
  `fallback_calls`, and call usage in the event journal gains `fallback_model`.
- **The agent graph survives a daemon restart**: `kotelid` stores its graph at shutdown in
  `~/.koteli/runtime/<project-hash>/agent-graph.json` and starts the next run from it, so every
  client still sees the earlier agents' cards, timelines, and metrics. Agents still running at the
  stop come back failed; a stale or damaged file is ignored.
- **Interrupted tasks keep their evidence**: a daemon stop saves each unfinished task's checks and
  timing so far, so after a restart an interrupted task shows its earlier attempts and their checks,
  and its usage log entry counts the attempts that ended.
- **Stored code graph index**: `kotelid` keeps each code graph's index in
  `~/.koteli/runtime/<project-hash>/code-graph.json` and starts from it, so a restart parses only
  the files that changed (this repository: about 50 ms instead of 1.2 s). The file carries a layout
  and an extraction version; a stale or damaged one is ignored and rebuilt.
- **Chat turn latency in `GET /metrics`**: `koteli_chat_turn_seconds{outcome}` times each chat agent turn by how it
  ended (`completed`, `failed`, `interrupted`), since the daemon started.
- **Review disputes survive a daemon restart**: a worker checkpoint keeps the task's dispute state (criteria found
  unmet, pending disputes, criteria already disputed) in a new optional `disputes` field, and a resumed worker gets it
  back. Checkpoints stay at version 1; an older koteli refuses a checkpoint carrying the field and starts the task over.
- **Task latency histograms in `GET /metrics`**: `koteli_task_queue_seconds`, `koteli_task_agent_seconds`,
  `koteli_task_workflow_seconds`, and `koteli_task_check_seconds{check}`, from the timing each task records.
- **Per-model usage in `GET /metrics`**: `koteli_task_model_calls_by_model{model}` and
  `koteli_task_tokens_by_model{model,kind}`; the chat counters carry the turn's model too.
- **Chat usage in `GET /metrics`**: `koteli_chat_model_calls_total{model}`, `koteli_chat_estimated_model_calls_total{model}`, and
  `koteli_chat_tokens_total{model,kind}` count what chat agent turns spent themselves since the daemon started, apart
  from the delegated tasks' totals.
- **`GET /metrics`** on `kotelid`'s loopback HTTP port: uptime, events, tasks by state, the tasks'
  model calls, tool calls, tokens and cost, and agents by state in the Prometheus text format,
  behind the daemon's token like the rest of the API.
- **Chat `/undo` survives a daemon restart**: `kotelid` writes each undo record to
  `~/.koteli/runtime/<project-hash>/undo/` (a new file format, version 1) and loads it at start, within the same
  bounds (20 per conversation, 64 MiB), so a reopened TUI session can still take back a turn's files. The files
  hold earlier contents of project files, as worker checkpoints do.
- **`/undo` in `koteli-cli chat`**: takes back the last turn as the TUI's does: `chat_agent.undo` restores its
  files first, then the turn leaves the history the next request sends; a refusal changes nothing, and repeating
  it walks further back.
- **Graph cards say when a parent waits for its sub-agents**: `GraphCard` gains an optional `lifecycle` field
  (the agent's `AgentLifecycleChanged` state, absent from older daemons); the TUI, GUI, and web graph cards say
  `waiting for sub-agents` for a waiting parent, and `koteli-cli agent inspect` prints a `Lifecycle` row.
- **The TUI and GUI task details show where the task's time went**: the `Queued`, per-attempt, and `Cost` rows
  `koteli-cli task status` prints (now shared as `TaskTiming::rows`); the TUI lists the latest four attempts and
  counts earlier ones.
- **Java/Kotlin and Ruby imports keep their files in one plan step**: a `.java`/`.kt`/`.kts` target couples to
  the targets its `import a.b.C` (static and Kotlin `as` imports too) ends at, to those of a package it imports
  with `.*`, and to the other targets of its own `package` (or, undeclared, its directory); a `.rb` target
  couples to its `require_relative` file and to any target ending a `require`/`load` path. C# is not covered:
  its namespaces do not name files.
- **Rust paths through another workspace crate keep its files in one plan step**: `use koteli_core::a::B` in
  one crate couples to `a.rs` and `lib.rs` of the target crate, named from the `Cargo.toml` beside each `.rs`
  target's `src` (`[lib] name`, else the package name with `_`), so a change across crates is no longer planned
  as workers that cannot compile without each other. A crate renamed in a target crate's `Cargo.toml`
  (`geo = { package = "demo-model" }` in any dependency table, or inherited through the root manifest's
  `[workspace.dependencies]`) resolves as `geo::` in that crate's sources only. A name the crate root re-exports
  (`pub use status::Health as State`, or a glob `pub use task::*` whose target module declares it) resolves to
  that module, so `use koteli_protocol::TaskUsage` couples to `task.rs` rather than only `lib.rs`.
- **Go, C/C++, and aliased JS/TS imports keep their files in one plan step**: a `.go` target couples to the
  other `.go` targets of its package directory and to those of a directory its imports end with; a C/C++
  `#include "…"` couples to the header at that path from the file or ending the include (`<…>` ignored);
  JS/TS specifiers starting `@/`, `~/`, or `#/` match targets ending in the rest. A false match only costs
  parallelism.
- **The policy gateway's and the review's calls are priced**: each attempt records the model and the
  provider-reported tokens of its gateway question and its review (`gateway_call`, `review_call`; the review's
  also on its `CheckRun` as `model_call`), and `[prices]` costs them at that model's price. A call whose
  provider reported no usage stays unpriced. `CheckRun` is no longer `Copy`.
- **`koteli-cli task cost` measures cost per task**: `kotelid` appends each finished task's usage to
  `~/.koteli/runtime/<project-hash>/usage.jsonl` (tokens and outcomes, never money), and `task cost` reports
  over it at the current `[prices]`: tasks and solved tasks (sub-tasks roll up into their root), total, mean,
  and median cost per task with failures included, cost and tokens per solved task, unpriced tokens, cache
  hit rate, and the first call's share of all input. Text or `--output json`; unreadable lines are counted and
  skipped. It reads files only, so it works while the daemon is down.
- **Tasks show what they cost**: a `[prices]` table in `koteli.toml` (USD per million tokens per model, with
  an `as_of` date) costs each attempt's usage when a task is read; `task.get` carries `cost` per attempt and a
  total with `prices_as_of`, and `koteli-cli task status` shows a `Cost` row. Tokens no price covers (an
  unpriced model, the gateway's and review's) are shown as unpriced, never as free. No prices ship with koteli.
- **Each task attempt records what it spent on models**: the model, model and tool calls, input
  (cached and cache-write included), output and reasoning tokens, the first call's input (the
  harness's fixed payload), and the policy gateway's and the independent review's tokens. A failed
  attempt keeps its usage too. Task records, `task.list`/`task.get` (an optional `usage` per attempt),
  and `koteli-cli task status` carry it; older records and daemons simply have none. A check that asks
  a model records its tokens on its `CheckRun` (`model_tokens`).
- **A delegation resumes a task a provider outage failed**: `run_coding_task` waits 30 s, 60 s, then 60 s
  and resubmits the task as a retry from its checkpoint, instead of handing the failure to the chat model,
  which cannot run `task retry` and delegated the work again from nothing. Only a task that did not split,
  only within the call's task deadline; the report names every attempt.
  `CodingTaskPipeline::with_resumes` supplies the checkpoints.
- **A chat turn survives a provider outage**: when its model call still fails after the client's own
  retries with the provider unavailable (rate limited, overloaded, unreachable, timed out, not ready),
  the turn waits 30 s, 60 s, then 60 s and resumes where it stood instead of rolling back. Completed
  tool results and merged delegations are kept, not repeated. The count resets after a successful
  model call, and the resumed request is an automatic continuation, so an interrupt still stops it.
  `ConversationalAgent::with_provider_cooldowns` sets the waits; `ToolLoopConfig::resumed` marks such a
  run.
- **`koteli-cli ask` shows provider waits** on stderr (`retrying 2/4 in 30s · …`), as `chat` already did;
  a turn waiting out an outage no longer sits silent.
- **A delegation that merged after its tests passed tells the chat model not to re-run them**: the
  report says the system already built and tested the change, so the chat turn skips a redundant
  model turn and build. A change merged without a `Tests` run gets no such line.
- **Chat turns log their timing**: each chat tool call (`chat tool call done`) and model turn
  (`chat model turn done`) at info level with `elapsed_ms`.
- **A provider outage no longer costs the attempt's progress**: a worker whose model provider stays
  unavailable after the HTTP client's retries (rate limited, overloaded, unreachable, timed out, not
  ready; `LLMError::is_provider_unavailable`) fails with the typed `SystemError::LLM` and the new
  `provider` failure kind instead of `agent`. Its checkpoint is kept, so `task retry` resumes it from
  the last completed turn, and the delegation report tells the chat model so. Auth, quota, and
  invalid-request errors still fail as the agent's.
- **Retrying an interrupted task resumes it** (S7b): under `kotelid` each code worker saves a checkpoint
  after every completed model turn under `~/.koteli/runtime/<project-hash>/checkpoints/` (new
  persisted format, worker checkpoint version 1: conversation, staged text files with their original
  hashes, turns, tokens, handed-off files). `task retry` of an interrupted task resumes the worker from
  it when the files it edited are unchanged, charging the tokens already spent; otherwise it starts
  over and says why. `koteli-cli task retry --fresh` (`RetryTaskParams.fresh`) always starts over;
  `TaskRetriedResult.resume` (optional) carries the note. New `WorkerCheckpoint`, `CheckpointStore`,
  `FileCheckpointStore`, `ToolLoopObserver::after_tool_results`, `Runtime::with_checkpoint_store`,
  `Resumes`, `TaskService::retry_task_with`, `DaemonClient::retry_task_resuming`.
- **Tasks survive a daemon restart** (S7a): `kotelid` keeps a record of each task under
  `~/.koteli/runtime/<project-hash>/tasks/` (new persisted format, task record version 1). At the next
  start each unfinished task comes back `Failed` with `TaskError::Interrupted`, a dispatched one with a
  `failed (interrupted)` attempt, and `task retry` runs it again; nothing re-runs on its own. The
  newest 200 finished tasks come back with their checks and timing; older records are deleted. New
  `TaskRecord`, `TaskRecordStore`, `FileTaskRecordStore`, `Runtime::with_task_store`,
  `Runtime::with_previous_tasks`, and the `interrupted` failure kind.
- **`check_change` use per attempt**: `AgentOutput::change_checks` and `AttemptTiming::change_checks`
  record how many checks an attempt's agent ran and how many passed or found compile errors;
  `TaskAttempt.change_checks` (optional) carries it and `koteli-cli task status` shows it.
- **CLI delegation progress names its task**: `koteli-cli chat` and `ask --stream` prefix each progress
  line with the end of its task id (`[task …269ee51d]`), so concurrent delegations can be told apart.
- **Safe tool calls run concurrently** (S5): consecutive calls whose tools declare
  `ToolConcurrency::Shared` (`Tool::concurrency`, default `Exclusive`) run together, at most 8, after
  every call was decided in order; results enter the conversation in the model's order. Reads,
  searches, code-graph queries, web tools, `describe_image`, and `run_coding_task` are shared, so
  several delegations in one chat turn run at once. `ToolLoopObserver::allows_concurrent_tools`
  (default `false`) gates it: chat turns allow it, workers only while no human steers them.
- **`ToolProgress.call_id`** on the chat wire (optional): a delegation's progress names its tool call,
  and the TUI and GUI attach it there. `Tool::invoke` gives a tool its call. Older daemons omit it and
  clients fall back to the latest running call.
- **Tool-call durations**: `AgentNodeToolCall.duration_ms` (optional) on worker tool calls, and a
  debug log line per call.
- **Workers can check their change before finishing** (S4): under `kotelid`, a worker that may
  write gets `check_change`, which runs the validation's `cargo check` on its edits so far in the
  warm slot and returns up to 40 diagnostic lines, at most five times per attempt. Changes that
  `SourcePolicy` or `Semantic` refuse are not built. New port `koteli_core::validation::ChangeCheck`,
  `ApplicationBehaviorFactory::with_change_check`, `CommandValidationPipeline::checks_changes`.
- **Idle validation slots are deleted** (S3b): at start the daemon deletes every project's warm slot
  unused for `[validation] idle_slot_days` (default 14; `0` keeps them).
- **Warm validation** (ADR-0014 practical order, S3a): `kotelid` validates every delegated change in
  one persistent checkout and build directory per project
  (`~/.koteli/runtime/<project-hash>/validation/slot-0/`) instead of a fresh cold build. The proposal
  is mirrored in (changed files written, deleted files removed, the rest untouched), so cargo
  rebuilds only what changed: a `cargo check` after a one-crate change took 3.0 s here against about
  63 s cold. Validations take turns in the slot, and the wait is kept off the task's deadline; until
  the slot has finished one build each check gets a cold limit. New `[validation]` keys: `cache`
  (default true) and `cold_timeout_secs` (default 900). The validation corpus now also runs every
  scenario through one warm slot and requires the same verdicts.
- **Agent lifecycle events and snapshots** (ADR-0014 practical order, S2b): the runtime moves each
  agent through `created`, `ready`, `running`, `waiting` (while its child tasks run), and
  `completed`, `failed`, or `cancelled`, and publishes `Event::AgentLifecycleChanged { id, task_id,
  from, to }` for every move. `Runtime::with_execution_store` saves a snapshot per move and removes
  it when the agent ends; `kotelid` stores them under `~/.koteli/runtime/<project-hash>/` and logs
  any a crashed run left. `LifecycleState` moves to `koteli_shared::lifecycle` (still re-exported from
  `koteli_core::execution`) and gains `waiting -> running`. `koteli-cli trace` prints the moves.
- **Clients survive event variants they do not know**: the typed client skips an event frame whose
  envelope decodes but whose event does not, advances its cursor, and counts it
  (`EventStream::skipped_events`); a frame for another subscription or that is no event record is
  still a protocol violation.
- **Overlapping writes wait instead of colliding** (ADR-0014 practical order, S2a): a queued task
  whose writable targets overlap a running task's (equal paths, a directory and a path under it, or
  `.`) stays queued until that task ends, and the runtime publishes `TaskBlocked(task, [running
  task])` once. Before, both ran and the repository refused the later commit after a full attempt and
  validation. A task never waits on its own ancestors or descendants.
- **Where a task's time goes** (ADR-0014 practical order, slice S1): the runtime records each task's
  queue wait and, for every attempt, how long its agent ran, the part spent waiting for a human, how
  long the workflow took, each check's duration and whether it timed out, and how the attempt ended
  (`committed`, `retried`, `failed` with its kind, or `cancelled`). `task.list` and `task.get` carry
  it as an optional `timing` field; `koteli-cli task status` shows a `Queued` row and one row per
  attempt. `ValidationResult` gains `run` (`CheckRun { duration_ms, timed_out }`), filled for Cargo
  checks and the completion gate. Nothing decides on it yet: verdicts, retries, and scheduling are
  unchanged.
- **Validation corpus**: `crates/infrastructure/tests/validation_corpus.rs` runs real cargo on a
  fixture crate and pins seven verdicts, including deleted, renamed, and still-declared files and a
  build script change.
- **Durable execution model** (ADR-0014, slice R1): `koteli_core::execution` adds a ten-state
  `LifecycleState` with validated transitions (leaving `failed` takes an explicit recovery), a
  versioned `ExecutionSnapshot` that refuses other schema versions and unknown fields, and the
  `ExecutionStore` port with optimistic revisions. `koteli_infrastructure::execution_store::FileExecutionStore`
  keeps one atomically replaced JSON file per agent under `~/.koteli/runtime/<project-hash>/`. The
  runtime does not use them yet.
- **The TUI chat answer rail takes its agent's colour**: the `│` rail beside an answer uses the
  colour of the agent that produced it, so a finished answer keeps its colour after switching
  agents; the answer still streaming follows the current agent. Thought rails stay dimmed.
- **A finished sub-task gives its unused tokens back** (Roadmap 4.1 follow-up): when a sub-task
  started with `spawn_subtask` ends, the parent gets back what the sub-task's attempts left of its
  share, for its own model calls and later sub-tasks, and the tool's result says how much the
  sub-task used. A sub-task whose spend was not recorded (one that ran as a coordinator) or that
  used more than its share gives nothing back.
- **A parent and its sub-agents share one token budget** (Roadmap 4.1 follow-up): a sub-task
  started with `spawn_subtask` now gets half of what the parent has neither spent itself nor
  given to earlier sub-tasks, and the parent's own model calls stop once its spend and its
  sub-tasks' shares reach the task's budget. Before, a parent could spend its whole budget
  while its sub-tasks spent nearly as much again.
- **An implementer can dispute a review finding** (Roadmap 4.2): after the independent review of a
  high-risk change finds an acceptance criterion unmet, the implementer's retry may answer it
  once with the line of its change that meets it (`dispute_review`). The next review sees the
  dispute and may concede. When the reviewer still points at a line that shows the criterion
  unmet, the change is no longer sent back until its retries run out: a `ReviewDispute` check
  quotes both sides, and the delegating human decides at the completion gate, whose question
  now quotes the dispute.
- **A parent ends its sub-agents and answers for their output** (Roadmap 4.1 R3): when a task's
  attempt fails, times out, or is retried, the sub-tasks it left running are cancelled instead of
  committing on their own. The delegation report counts a spawning task's own checks beside its
  sub-tasks' (and its sub-tasks' sub-tasks'), so its verification is no longer read from its
  children alone, and a task that did not merge names the files its sub-tasks committed.
- **Limits for sub-agents** (Roadmap 4.1 R2): an optional `[orchestration]` section in
  `koteli.toml` sets `max_depth` (default 3, 2–5) and `max_children_per_task` (default 4, 1–16);
  without it the daemon behaves as before. A `spawn_subtask` child now takes half of the tokens
  earlier children left rather than half of the parent's whole budget, a spawn below 16 000
  tokens is refused, and a child's deadline never falls after its parent's.
- **A directory implementer hands files to sub-agents** (Roadmap 4.1 inside ADR-0013's AO4): a
  worker whose step writes a directory holds `spawn:implementer` and gets the `spawn_subtask`
  tool, which hands named files of its scope to a child task, waits, and returns the child's state
  and checks. The parent can no longer write a handed-off file, and cannot hand off a file it
  already wrote. The runtime refuses a child that would make a chain deeper than three tasks.
  File-targeted tasks run as before.
- **Clients show the plan the system chose for a task** (ADR-0013 slice AO2h): the `task.list` /
  `task.get` summary gains an optional `plan` (mode, shape, steps, and the rules that decided;
  omitted when absent, so older clients and daemons keep working), and `koteli-cli task status`,
  the TUI task detail, and the GUI task detail show it on one line. Plans live in the daemon's
  memory, like checks.
- **The independent review's tokens count against the task's budget** (ADR-0013 slice AO2g):
  the tokens a high-risk change's review spent come out of the budget of the task's next attempt,
  as the policy gateway's do, and the delegation report's `Usage:` names them
  (`N by the reviewer`). Reviews and the gateway that used up the budget fail the attempt with
  "the policy gateway and earlier reviews spent the task's token budget".
- **The TUI and GUI task views show a task's risk, verification state, and checks** (ADR-0013
  slice AO5f): both task lists gain the verification state, and both task details show the risk,
  the state, and one line per check, worded as `koteli-cli task status` words them.
- **`koteli-cli task status` shows a task's risk, verification state, and checks** (ADR-0013 slice
  AO5e): the `task.list` / `task.get` summary gains optional `risk`, `verification`, and `checks`
  fields (omitted when empty, so older clients and daemons keep working), `task status` prints a
  Risk, a Verification, and one `Check <name>` row each, and `task list` adds a Verification
  column. Checks live in the daemon's memory, so a restarted daemon shows `-`.
- **The policy gateway's tokens count against the task's budget** (ADR-0013 slice AO2f): when
  the system asks a model which targets change together, the tokens that question spent come out
  of the task's `max_tokens` before its worker or coordinator starts, and the delegation report's
  plan line and `Usage:` name them. A tiny explicit budget the question used up fails (worded
  since AO2g as "the policy gateway and earlier reviews spent the task's token budget").
- **A change is judged by the files it wrote, not only by its targets** (ADR-0013 slice AO6d):
  before a delegated change commits, its risk is re-assessed with the paths it wrote, so a change
  under a directory target (`src/`, only a broad scope) that writes an authentication, secret,
  key, migration, or schema file is reviewed on the specialist checks and, below `VERIFIED`, needs
  the delegating human's approval like any high-risk change. The delegation report says the
  written files raised the risk.
- **The review of a high-risk change adds specialist checks** (ADR-0013 slice AO7c): besides the
  delegator's acceptance criteria, a security-sensitive target is reviewed for secrets written into
  source, logs, or errors and for weakened authentication or authorization checks, and a
  persisted-format target for data that stops being readable. They are graded like criteria — an
  unmet one must quote a changed line and is then sent back to the implementer — and a high-risk
  task with no criteria is now reviewed on them.
- **Python and JS/TS targets that import each other stay together** (ADR-0013 slice AO2e): a
  `.py` target's `import a.b` / `from a.b import c` / `from .x import y`, or a `.js`/`.ts`
  target's relative `import … from './x'`, `require('./x')`, or `import('./x')`, couples it to the
  target that module resolves to, so a module and its importer run in one sub-task. Python absolute
  imports match by path suffix (`src/` layouts work); package names and path aliases are ignored.
- **Targets that link to or name each other stay together** (ADR-0013 slice AO2d;
  `crates/core/src/reference_coupling.rs`): before the policy splits a task, the factory reads its
  file targets, and a Markdown link that resolves to another target, or another target's whole
  path written out, couples the two — so linked docs or a config naming its script run in one
  sub-task whatever the gateway answers or whether it fails. The edges appear in the daemon log
  and the report's plan line (`references: docs/a.md → docs/b.md`).
- **A delegation report states the plan the system chose** (ADR-0013 slice AO2c):
  `run_coding_task`'s result adds `Plan (by the system): small-multi-agent (coordinator), 2 steps:
  [src/x.rs] [src/y.rs]; because: …; gateway (its rationale is model output): …`, so the chat sees
  the mode, steps, deciding rules, and the gateway's answer that were only in the daemon log. Kept
  in process (bounded to 1 024 tasks); nothing on the wire changes.
- **The independent review can run on its own model** (ADR-0013 slice AO7b): an optional
  `[agent.reviewer]` profile in `~/.koteli/agents.toml` gives the review of high-risk changes its
  provider and model (never its prompt or tools), so it no longer shares the implementer's
  assumptions. Without it the review runs on the implementer's model as before; a `reviewer`
  profile that fails to resolve skips the review rather than fall back. The report names the
  model: `` `Review` passed (…: 1 of 1 criteria met; reviewed by profile reviewer (<model>)) ``.
  Newly seeded `agents.toml` files carry a commented example.
- **An offline benchmark of the orchestration** (ADR-0013 slice AO8a;
  `crates/application/src/daemon/chat/coding_task/benchmark.rs`): ten scripted scenarios run end
  to end through delegation, policy, coordinator, runtime, workflow, review, gate, and re-plan,
  and `cargo test -p koteli-application orchestration_benchmark -- --nocapture` prints a scorecard
  of outcome, mode, verification, retries, re-plans, model calls, human questions, quality met,
  and missed critical errors. The test fails on any row that differs from its expectation.
- **High-risk changes get an independent review against their acceptance criteria** (ADR-0013
  slice AO7a; `crates/core/src/review.rs`, `crates/application/src/agent/reviewer.rs`): once
  every validation check accepts a high-risk change, the task's model reviews it in a context of
  its own — the task's words, criteria, constraints, and the changed files, never the
  implementer's reasoning. An unmet criterion that quotes a line of a changed file rejects the
  change and sends the finding back to the implementer as retry feedback; anything else is
  recorded as `` `Review` passed (independent model review, not verification: …) `` or skipped
  with its reason, and never raises the verification state. One more model call (up to 30 s) per
  validated high-risk attempt.
- **A split task re-plans once when its plan missed a coupling** (ADR-0013 slice AO6c;
  `crates/core/src/re_evaluation.rs`): when a sub-task fails and its recorded failed checks name a
  file another sub-task owns (for example `TypeCheck` reporting `--> src/a.rs:3:5` for the
  `src/b.rs` sub-task), the coordinator runs those targets as one joined sub-task instead of failing
  the task, stopping only the named siblings; unrelated sub-tasks keep running. At most once per
  task. The daemon logs `plan re-evaluated`; `run_coding_task`'s result marks the replaced
  sub-tasks `superseded` and adds `Plan re-evaluated by the system: …`.
- **A high-risk change the system cannot verify merges only with a human's yes** (ADR-0013
  slices AO4b and AO6b; `crates/core/src/completion_gate.rs`): before committing a high-risk
  task whose checks reach only `PARTIAL` or `UNVERIFIED`, the workflow asks the human whose chat
  delegated it with a `merge_unverified` confirmation naming the risk and the unchecked checks.
  Allowing (or `ask --yes`) merges and the report says a human approved it
  (`approve:unverified-merge`, a grant no agent holds); denying, 300 s without an answer, or a
  `task retry` with no chat to ask discards the change as a fatal validation failure with a
  `CompletionGate` result. Other changes merge as before.
- **Each delegated task gets a verification state from its checks** (ADR-0013 slice AO6a;
  `crates/core/src/verification.rs`): `VERIFIED` when every check ran and passed, `PARTIAL` when
  some were skipped, `FAILED` when one failed, `UNVERIFIED` when none ran; a split task takes its
  weakest sub-task's. `run_coding_task`'s merged headline reads `(verification PARTIAL)` and a
  `Verification (by the system):` line names failed and skipped checks; a high-risk change that
  merged below `VERIFIED` is flagged, and acceptance criteria are marked as not checked by the
  system. The daemon logs `task verification`. Nothing is refused for its state.
- **A delegation report says which checks ran on the change** (ADR-0013 slice AO5b): the runtime
  keeps each task's validation results from its latest validated attempt, and `run_coding_task`'s
  result adds `Checks (run by the system):` — for example `` `UTF-8` passed, `TypeCheck` skipped
  (no Cargo.toml: not a Rust workspace) `` — per sub-task when the task split, so a merge on
  content checks alone no longer reads like a built and tested one.
  `WorkflowResult::Committed` now carries `{ commit, checks }` (workspace-internal).
- **A delegating chat hears critical events at once and sees what an outcome rests on**
  (ADR-0013 slice AO5; `crates/core/src/state_delta.rs`): `run_coding_task` progress now sends
  task and agent failures, rejected commits, rollbacks, conflicts, and denied approvals
  immediately as `critical: …` lines instead of sampling them away, says how many routine lines
  it folded (`(+N folded)`), and resumes at the oldest retained event after a journal gap instead
  of going silent. The tool result adds `Evidence (recorded by the runtime):` with the commits the
  task's agents made, `Critical events:`, and a note when the journal lost events. Text only:
  `ToolProgress` is unchanged on the wire.
- **Agents hold typed authority, and children stay inside their parent's** (ADR-0013 slice AO4;
  `crates/core/src/authority.rs`): each agent gets a role and grants compiled from its task and
  plan — `read:**`, `write:<target>`, `execute`, `network`, and `spawn:implementer` for a
  coordinator only — expiring at the task's deadline. The worker's repository enforces the file
  grants, and the runtime refuses a child task its parent's authority does not cover with
  `ChildOutsideAuthority`, or any child from an agent without a spawn grant. The daemon logs
  `authority granted` per agent. Routing and file access are unchanged.
- **An LLM gateway answers what the routing rules cannot** (ADR-0013 slice AO2b;
  `crates/application/src/agent/policy_gateway.rs`): when the code graph cannot tell whether a
  task's targets are coupled (non-Rust or unindexed files), the task's model is asked once, with a
  20 s limit, which targets must change together. The policy uses the answer only to put the
  task's own targets in one step, and ignores an answer with high uncertainty. With the offline
  `mock` provider the answer does not parse and routing is unchanged. A coordinator's child now
  always runs its step on one worker. The `execution plan compiled` log line gains `gateway`.
- **Execution plans group coupled targets** (ADR-0013 slice AO3; `crates/core/src/execution_plan.rs`):
  a multi-target task compiles to steps, each a group of targets the code graph shows calling one
  another, and the coordinator runs one child per step. A task where only some targets are coupled
  now splits into those groups instead of running everything on one worker, and the delegation
  report names every target of a child ("src/lib.rs, src/parser.rs merged"). The daemon logs
  `execution plan compiled` in place of `execution mode decided`.
- **A rule-based policy picks how each task runs** (ADR-0013 slice AO2;
  `crates/core/src/task_policy.rs`): instead of "more than one writable path means a coordinator",
  the policy chooses Single, Small Multi-Agent, or Full Orchestrated from the task's targets, how
  they are coupled, and its risk, and the daemon logs the decision with its reasons. Behavior
  change: when the code graph shows one Rust target calling code another target defines, one
  worker changes them together instead of a coordinator splitting them per file, and a code
  worker now accepts several writable targets (`CodeWorkerBuildError::MultipleWritableTargets` is
  gone). Other multi-target tasks still run on the coordinator; Full Orchestrated runs there until
  it is built.
- **Tasks carry a brief and a risk assessment** (ADR-0013 slice AO1; `crates/core/src/task_risk.rs`):
  `run_coding_task` takes optional `acceptance_criteria` and `constraints` (up to 8 each), which
  the worker's instruction lists. Each task's risk is derived by rules from its writable targets —
  high for security, secret, key, migration, schema, or SQL paths, elevated for build, dependency,
  or CI configuration and directory scopes — and the delegation report names an elevated or high
  risk. A high-risk delegation without acceptance criteria is refused before it starts.
  Coordinator children and retries keep the brief.
- **`koteli-cli agent inspect <agent-id>` works** (`apps/cli/src/commands/agent.rs`): it prints the
  agent's card (task, session, parent, state, control, model, calls and tokens, run time, pending
  approval) and its timeline from the daemon's graph (`graph.node`), or with `--output json` the
  detail as the daemon sent it. It used to exit 4 (unsupported); an agent the graph does not hold
  exits 2.
- **Operators declare their own tools** (`crates/infrastructure/src/tools/command_tool.rs`):
  each `[[command_tool]]` entry in `koteli.toml` (name, description, a bare `program`, an `args`
  template with `{parameter}` placeholders, string `parameters`, `timeout_secs`, `destructive`)
  becomes a tool for daemon turns whose profile grants `bash`. It runs on the `bash` runner (host
  or OCI) in the turn's materialized workspace with changes staged into the overlay, but as argv
  with no shell; values that could become a flag, a response file, or an outside path are refused.
  A broken entry stops the daemon at startup, naming it. `bash` now runs through the same
  `WorkspaceExecutor`, unchanged in behavior.
- **Chat turns can generate images** (`crates/application/src/chat_tools/image.rs`,
  `crates/infrastructure/src/model/image.rs`): an optional `[image]` section in `koteli.toml`
  (`provider = "openai_compat" | "mock"`, `base_url`, `model`, and `api_key` as a `$env:NAME`
  reference) offers daemon turns that may write and use the web
  `create_image { prompt, path, size? }`, which writes one PNG from an OpenAI-compatible
  `/images/generations` endpoint through the turn's overlay. It is destructive, so each call is
  confirmed. A literal key, an unset variable, or a missing model stops the daemon at startup.
- **Chat turns can ask what an image shows** (`crates/application/src/chat_tools/image.rs`):
  daemon turns that may read get `describe_image { path, question? }`, which sends one PNG, JPEG,
  GIF, or WebP file (at most 5 MiB, typed by its bytes) to the turn's own model in a request of its
  own and returns the text answer. Model messages can carry images (`Message::with_images`), and
  the Anthropic, OpenAI-compatible, and Gemini adapters send them as image parts; messages without
  images are sent as before, and history stays text. The `mock` provider names the image it was
  given.
- **The TUI's new-session page shows the version** (`apps/tui/src/view/chat/new_session.rs`,
  `apps/tui/src/view/chat/overlays.rs`): a muted `v<version>` sits one cell in from the
  bottom-right corner when it fits beside the page's content, brightens under the pointer, and
  opens a centred About pane with the version, license, and support links on click; Esc, Enter,
  `q`, or any click closes it, and F1 switches to Help.
- **The dashboard's agent canvas works by keyboard and screen reader**
  (`apps/kotelid/web/index.html`, `apps/kotelid/web/graph.js`): Tab walks the cards in tree order
  and pans a card it reaches out of sight into view; a visually hidden status region announces
  `<title> needs you` once when a worker starts to wait for a human; `prefers-reduced-motion`
  turns the transitions off.
- **The dashboard starts from the daemon's graph** (`apps/kotelid/web/graph.js`,
  `apps/kotelid/web/index.html`): the page loads `GET /api/graph` and connects SSE at its
  `next_cursor`; opening an agent's pane loads its history from `GET /api/graph/nodes/{id}`, and
  the events that arrive meanwhile are applied to it afterwards. A history gap starts over from a
  fresh snapshot instead of skipping ahead. The page's graph now also bounds a node's timeline to
  256 KiB of text, keeping the task prompt.
- **The TUI and GUI start from the daemon's graph** (`apps/tui/src/daemon/`,
  `apps/gui/src/gateway.rs`, `crates/graph/src/snapshot.rs`): on connect they take
  `graph.snapshot` and subscribe from its `next_cursor`, so every agent the daemon kept is shown,
  even one whose events the journal dropped. Opening an agent's pane loads its history through
  `graph.node`, which gains `min_cursor` (the daemon waits up to 2 s for its graph to reach it)
  and returns `next_cursor`; cards gain `steps` and `tool_calls`. Against a daemon without the
  graph API both rebuild from the retained journal as before.
- **The daemon keeps the agent graph** (`crates/application/src/daemon/graph.rs`,
  `crates/graph/src/snapshot.rs`, `crates/protocol/src/graph.rs`): the daemon folds every event
  into one agent graph for its whole life, so an agent stays in it after the event journal
  (4096 events) has dropped its spawn. `graph.snapshot` and `GET /api/graph` return every card
  and session with `next_cursor`, the cursor to subscribe from to keep it current, and
  `complete`; `graph.node { id }` and `GET /api/graph/nodes/{id}` return one agent's timeline.
  `DaemonClient::graph_snapshot` and `graph_node` call them. Additive: clients do not read it
  yet. Every Rust graph now bounds a node's timeline to 256 KiB of text as well as 300 entries,
  dropping the oldest first but keeping the task prompt that names a worker.
- **Chat turns on the event bus** (`crates/shared/src/event.rs`,
  `crates/application/src/daemon/chat.rs`, `chat/session.rs`): the daemon publishes
  `ChatTurnStarted { session, turn_id }` when a chat agent turn starts and one
  `ChatTurnEnded { session, turn_id, outcome }` (`completed`, `failed`, `interrupted`) when it
  ends. They carry ids only. Every graph (TUI, GUI, web) now shows a session's root card as
  `turn running`, `working`, `turn failed`, `interrupted`, or `idle` by one rule, also for chats
  another client runs, and lists a chat from its first turn rather than its first delegated
  task. Upgrade the TUI and GUI with the daemon: an older client subscribed to all events cannot
  decode the new variants.
- **Agent cards show what each agent's model calls cost** (`crates/graph/src/lib.rs`,
  `apps/kotelid/web/graph.js`, the TUI, GUI, and web graph views): a worker's card shows its
  tokens and, once it finishes, its run time (`1.2k tok · 4.1s`); its pane adds the model call
  count and the model. Tokens add up per `LLMCallCompleted`, so a running agent's count grows;
  `~` marks a count a provider estimated.
- **The TUI graph shows work from before it started** (`apps/tui/src/daemon/`): on connect the
  TUI replays the daemon's retained events from cursor 0 into its agent graph, as the web and GUI
  do, resuming once at the oldest kept event when older ones are gone. Replayed events only build
  the graph: they do not refresh the task list, count tokens, or fill the event log.
- **Agent graph in the GUI** (`apps/gui/src/graph.rs`, `graph_view.rs`, `model.rs`): an
  `Agent graph` overview in the sidebar, a `Graph` button on each thread (its session) and on a
  task's detail (the task and its descendants). Cards follow the shared `koteli-graph` layout with
  curved wires; drag a card, drag the canvas or use the wheel to pan, `Re-layout` to reset; a click
  opens a read-only agent pane, and a thread's root card offers `Open thread` and `Stop`. The GUI
  now subscribes from the oldest retained event, so the graph shows work started before the window
  opened, and new thread ids are UUIDs.
- **Steering and keys in the GUI agent graph** (`apps/gui/src/graph_view.rs`, `model.rs`,
  `gateway.rs`): the agent pane steers a running worker through `agent.steer` (`Interrupt`,
  `Take control`, `Release`, `Approve`, `Deny`, and a composer that asks it), also with
  `Alt+I/C/R/A/D`. On the canvas, `Tab`/`Shift+Tab` select cards, `Enter` opens one, arrow keys
  move it, `Escape` closes the pane, and `Z` or a card's corner toggle collapses it to its title.
- **`koteli-cli ask`** (`apps/cli/src/commands/ask.rs`, `apps/cli/src/gateway/daemon.rs`): scripts
  ask the running daemon's chat for work in one turn. The turn runs in a new chat session, so the
  tasks it delegates appear under that session in every client; the command exits when the turn
  ends (after any delegated work). The reply goes to stdout and steps to stderr, or one JSON object
  with `--output json`; `--yes` allows delegation and destructive tools, otherwise each is denied
  and listed; `--profile` (default `build`), `--root`, and `--timeout`. The command lists the tasks
  the turn delegated (`tasks` in JSON) and exits 5 when one of them failed; `--timeout` and Ctrl+C
  cancel the turn, and the daemon cancels the task it was waiting on. The removed-path guidance now
  names it for scripts.
- **A graph per session** (`apps/kotelid/web/graph.js`, `apps/kotelid/web/index.html`,
  `apps/tui/src/model/graph.rs`, `apps/tui/src/view/tasks/graph.rs`, `apps/tui/src/update/graph.rs`,
  `apps/tui/src/app/chat/live.rs`): a session's graph has its chat agent as the root card, the
  agents of its delegated tasks under it, and their workers below. In the TUI, `/graph` and
  Ctrl+G open the chat's session graph and `g` there switches to the overview; the root's pane
  lists the delegated tasks, Tab goes to the chat to ask it, and Alt+i interrupts its turn. The
  dashboard sidebar lists sessions and opens their graphs (the root card is view-only there), and
  the `Agents` button becomes `Overview`, which groups agents under one root per session. Second
  part of ADR-0012.
- **Tasks belong to their session** (`crates/shared/src/task.rs`, `crates/core/src/runtime/submit.rs`,
  `crates/application/src/daemon/chat/coding_task.rs`, `crates/protocol/src/task.rs`, task lists in
  the web dashboard, TUI, GUI, and CLI): a task delegated from a chat turn records that
  conversation as its session; the runtime links a child task to its parent and gives it the
  parent's session, and a retry keeps its task's session. `TaskSummary` gains optional `session`
  and `parent_id`. Every task list orders child tasks under their parent and shows a short
  session id; `koteli-cli task status` shows both. First part of ADR-0012.
- **Agent canvas in the TUI** (`apps/tui/src/model/graph.rs`, `apps/tui/src/model/graph/canvas.rs`,
  `apps/tui/src/view/tasks/graph.rs`, `apps/tui/src/update/graph.rs`): the graph view (`g`) becomes
  a canvas of box-drawn agent cards with ports and elbow wires. Drag cards with the mouse, drag
  empty space or scroll to pan, move the selected card with `H`/`J`/`K`/`L`, collapse it with `z`,
  and return to the tree with `0`. Enter or a click opens the agent pane: its conversation,
  steps, tool calls, and approvals, and for a running worker a composer (Enter asks) and Alt+i /
  Alt+c / Alt+r / Alt+a / Alt+d to interrupt, take control, release, approve, or deny. A card whose
  worker waits says `needs you`, and a task's end settles its cards as done or failed. This
  replaces the expand/collapse node list.
- **Steer a running worker** (`crates/agents/src/worker/steering.rs`, `crates/core/src/tool_loop.rs`,
  `crates/core/src/message.rs`, `crates/application/src/daemon/agents.rs`, `apps/kotelid/web/`): the
  new `agent.steer` RPC and `POST /api/agents/{id}/steer` let a human ask a code worker something,
  interrupt it, or take control so every tool call waits for approve or deny and every answer
  waits for the next instruction. The worker acts at its next model turn, tool call, or answer,
  and publishes its conversation (`AgentNodeMessage`), steering mode (`AgentNodeControl`), and
  tool approvals (`AgentNodeApproval`). Time spent waiting for a human no longer counts against
  the task deadline; one wait gives up after 30 minutes. The dashboard's agent pane gains a
  composer, Interrupt / Take control / Release buttons, and Approve / Deny on waiting calls, and
  a card whose worker waits says `needs you`.
- **Agent canvas in the web dashboard** (`apps/kotelid/web/graph.js`,
  `apps/kotelid/web/index.html`): the agent graph becomes a canvas of cards with `parent` and
  `spawn` ports and state-coloured wires, laid out left to right. Drag a card to move it,
  drag empty space to pan, scroll to zoom, and use `Fit` and `Re-layout`; arrow keys move a
  focused card. Cards collapse, the selected one gets a toolbar (center, collapse, cancel,
  retry, open agent), and opening a card shows the agent pane with everything the agent did
  in order. Placed cards, collapsed cards, and the view are kept per task for the browser
  tab.
- **Agent graph in the web dashboard** (`apps/kotelid/web/graph.js`,
  `apps/kotelid/web/index.html`, `apps/kotelid/src/http.rs`): a task's detail panel gets
  `Events | Graph` tabs and the sidebar an `Agents` button. Agent nodes are drawn as an SVG
  tree from `parent_id`, with a task's view including the child workers its coordinator
  spawned; clicking a node or pressing Enter on it shows its thinking steps, tool calls, and
  output. Nodes update live, and a task's end settles them as done or failed. The page now
  subscribes from cursor 0, so a reload rebuilds the graph from the daemon's retained
  history, and it reconnects after the last delivered event. The model is served at
  `/graph.js` and tested with `bun test apps/kotelid/web/`.
- **`/undo` in the TUI** (`crates/application/src/chat_undo.rs`,
  `crates/application/src/chat_tools/mod.rs`, `crates/protocol/src/agent_loop.rs`,
  `apps/tui/src/app/chat/turn.rs`): takes back the last turn. The daemon restores the files
  the turn changed through the new `chat_agent.undo` RPC, then the turn leaves the history
  and transcript and its prompt returns to the composer; repeating it walks further back.
  An undo is refused, changing nothing, while a turn runs, while a failed turn waits for
  `/retry`, or when a file was edited since the turn. Undo records live in daemon memory
  (20 turns per conversation, 64 MiB in all); a delegated coding task's change stays.
- **Terminal Width Profile detection in the TUI** (`apps/tui/src/render/width.rs`,
  `apps/tui/src/runtime.rs`, `apps/tui/src/view/chat.rs`): at startup the TUI prints `▶️`
  and reads the cursor position back to learn whether the terminal sizes graphemes per
  cluster or per code point, and lays the transcript out (and maps mouse selections) with
  that profile ([ADR-0011](docs/adr/0011-tui-render-blocks.md) decision 9, P1d). On a
  per-code-point terminal, or one that does not answer, emoji drop U+FE0F and U+200D when
  drawn, so `▶️` shows as one-cell `▶` and rows stop shifting; copies and search keep the
  original text. Before, every terminal was laid out per cluster.
- **Keyboard transcript mode in the TUI** (`apps/tui/src/update/chat/transcript_mode.rs`,
  `apps/tui/src/view/chat.rs`, `apps/tui/src/view/chat/overlays.rs`,
  `apps/tui/src/update/chat/search.rs`): `Ctrl+O` swaps the composer for a Transcript bar,
  keeping the draft, and gives the keys to a highlighted row cursor the transcript scrolls
  to follow ([ADR-0011](docs/adr/0011-tui-render-blocks.md) P4). `j`/`k`, `Ctrl+D`/`Ctrl+U`,
  `PageDown`/`PageUp`, and `g`/`G` move it; `v` selects whole rows and `y` copies them (or
  the cursor row) and closes the mode; `/` opens the Find bar, whose `Esc` returns to the
  mode with the matches kept for `n`/`N`, which move the cursor onto each match. `Esc`
  clears a selection, then closes the mode. The help overlay lists `Ctrl+F`, `Ctrl+O`, and
  the mode's keys.
- **`/export` in the TUI** (`apps/tui/src/export.rs`, `apps/tui/src/update/chat/slash.rs`,
  `apps/tui/src/runtime.rs`): `/export` opens the whole transcript in `$PAGER` (`less`
  when unset, `more` on Windows), releasing the terminal while the pager runs and taking
  it back after, and `/export <file>` writes it to a new file without overwriting one
  ([ADR-0011](docs/adr/0011-tui-render-blocks.md) decision 8). The text is Markdown built
  from the entries, independent of pane width, with collapsed thoughts and tool output in
  full; a pager that fails to start or exits non-zero leaves a warning pointing at
  `/export <file>`.
- **Transcript search in the TUI** (`apps/tui/src/update/chat/search.rs`,
  `apps/tui/src/view/chat/search.rs`, `apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/overlays.rs`): `Ctrl+F` swaps the composer for a Find bar, keeping
  the draft, and searches every entry's plain text, including entries not yet laid out and
  the bodies of collapsed thoughts and tool calls
  ([ADR-0011](docs/adr/0011-tui-render-blocks.md) decision 7). Matching is literal and
  smart-case; the bar shows `current/total`, `Enter`/`↓` and `Shift+Enter`/`↑` step through
  matches with wrap-around, the current match is scrolled into view with its block
  expanded, and visible matches are highlighted with the current one distinct. A long
  session's first search reads entries 8 ms a frame: the 887 KB probe session finishes in
  16 frames (longest 10.4 ms), and later keystrokes take about 2.4 ms.
- **The TUI status line shows the directory and git branch** (`apps/tui/src/view/status_bar.rs`,
  `apps/tui/src/app/git_head.rs`): its right side shows the directory the TUI started in,
  with the home directory as `~`, followed by the checked-out branch (a short commit id
  when detached) in the theme's link colour inside a git repository. The branch is read
  from `HEAD`, linked worktrees included, without running git, and is re-read every two
  seconds. The directory moved there from the info line above, and a narrow pane shows
  only the directory's name.
- **Spacing between TUI transcript blocks** (`apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/tool_calls.rs`): one blank row sets apart a prompt, a thought,
  a run of adjacent tool calls (such as one response's parallel calls), and an answer,
  while calls in a run sit flush, indented a column further than a lone call; and a call
  that took under a second no longer shows `· 0s`.
- **A copy button on TUI code block headers** (`apps/tui/src/render/`,
  `apps/tui/src/view/chat.rs`, `apps/tui/src/view/chat/tool_calls.rs`,
  `apps/tui/src/update/chat/selection.rs`): every code header (an answer's code block, a
  tool's code pane, `read_file` output) ends with a dimmed `copy` that lifts on hover; a
  click copies exactly that block's code, without padding, header, line numbers, or a
  trailing newline, through the same clipboard path as a selection. A header too narrow
  for its label and the button keeps the label.
- **Transcript selection and copy in the TUI** (`apps/tui/src/update/chat/selection.rs`,
  `apps/tui/src/clipboard.rs`, `apps/tui/src/render/overlay.rs`, `apps/tui/src/view/chat.rs`):
  dragging the mouse selects transcript text by content
  ([ADR-0011](docs/adr/0011-tui-render-blocks.md) decisions 5 and 6). The selection
  survives scrolling, streaming, and resizing; dragging past an edge scrolls;
  double-click selects a word, triple-click a line, and `Shift`+click extends. Release,
  `Ctrl+C`, or `Ctrl+Shift+C` copies the shown text without padding or chrome; `Esc`
  clears the selection. `/copy` copies the last answer's markdown source. Copies go to
  `wl-copy`, `xclip`/`xsel`, `pbcopy`, or the Win32 clipboard (new `windows-sys`
  features `Win32_System_DataExchange` and `Win32_System_Memory`), inside tmux also to
  its buffer, and over SSH or when no tool works through OSC 52; the notice names the
  path.
- **Mouse and copy settings in `tui.toml`** (`apps/tui/src/app/config.rs`,
  `apps/tui/src/runtime.rs`, `apps/tui/src/view/status_bar.rs`): optional `[mouse] mode`
  (`full`, `scroll`, or `off`, which hands selection back to the terminal),
  `[copy] on_select`, and `[copy] clipboard` (`auto`, `native`, or `osc52`), also in
  `/preferences`. See [Configuration](docs/architecture/configuration.md#tuitoml).
- **Agent chat in `koteli-gui`** (`apps/gui/src/{model,gateway,app,views,input,theme,main}.rs`,
  `apps/gui/Cargo.toml`): the GUI is now a desktop coding-agent client in the style
  of Codex and OpenCode desktop: a thread sidebar, a streamed transcript, and a
  composer. Each thread runs daemon agent turns (`chat_agent.start` plus
  `chat_session.attach`, re-attaching after a lost connection), renders tool calls,
  reasoning, and fenced code, and answers approvals in place (allow once, allow for
  the session, deny). Turns can be stopped with `Esc` and safe failed turns retried;
  turns keep running while another thread is open. A new IME-aware, multi-line GPUI
  text input (`input.rs`) replaces key-down handlers that never received focus, so
  typing now works in the composer, the task form, and the manual-connect dialog.
  The task list, detail, and submit views are restyled and kept. Threads are held
  in memory only. `serde_json` moves from a dev-dependency to a dependency of
  `koteli-gui` to read tool-call arguments. See
  [Interaction Model](docs/agents/interaction-model.md#gui-koteli-gui).
- **`koteli-gui` on Linux** (`apps/gui/Cargo.toml`, `apps/gui/src/main.rs`, `flake.nix`,
  `.envrc`): on Linux and FreeBSD the GPUI client enables the `wayland` and `x11`
  backends, so it opens a window instead of falling back to GPUI's headless client.
  The backend follows the session (`WAYLAND_DISPLAY`, then `DISPLAY`). A new Nix flake
  dev shell (`nix develop`, or direnv via `.envrc`) provides the Rust toolchain and the
  GUI's system libraries (`libxcb`, `libxkbcommon`, Wayland, Vulkan loader). The default
  GUI log filter quiets `blade_graphics` and `naga` to `warn`. Linux CI still excludes
  the GUI; see [GUI on Linux](docs/operations/self-contained.md#gui-on-linux).
- **Self-improving agent instructions** (`AGENTS.md`, `.agents/skills/improve-agents/`,
  `.agents/journal.md`, `.agents/pending.md`, `scripts/check_agent_files.py`,
  `scripts/tests/`): a learning cycle modeled on Hermes Agent and ACE in which agents
  propose and the user approves. Every task that changes files ends with a journal line
  saying which lessons, skills, and rules were used, helped, or misled (`loop.py log`;
  the journal merges with the union driver). After a user correction, a costly mistake,
  a new workflow, or a misleading instruction, agents queue a one-line `L<n>` lesson, a
  `P<n>` change, or a skill draft in `.agents/pending.md` / `.agents/pending/skills/`,
  where no tool loads them; only `loop.py approve` moves an item into place, and every
  approval or rejection is journaled. A hard rule forbids agents from editing
  `AGENTS.md`, `.agents/rules/`, or `.agents/skills/` on their own. Every 7 days or 10
  tasks the gate announces curation: `loop.py status` turns the journal into evidence
  and suggests promoting lessons that helped twice, revising what misled, and retiring
  lessons and agent-made skills unused for 30 days and 20 tasks; skills written by
  people stay pinned. `scripts/check_agent_files.py` runs in the gate and CI and
  enforces the lesson caps, IDs, near-duplicates, and lessons-not-logs format, the
  journal and pending formats, the Agent Skills spec, rule frontmatter, routing
  entries, `#anchor` links, and gate/command/CI parity. It also flags hidden Unicode
  in agent files and its own tests, a short list of known injection phrasings, secret
  formats, and piping into an interpreter — tripwires for review, not a boundary. 70
  standard-library tests in `scripts/tests/` cover the checks and the loop.
- **`data_analyze` text charts** (`crates/agents/src/repository_tools.rs`): `format: 'vega'` returns a Vega-Lite bar spec and `'svg'` an SVG bar chart of the first numeric column (labels from the first non-numeric column, JSON arrays/objects supported). Buckets are capped before rendering so the output stays well-formed within the 8 KiB tool budget instead of being cut mid-tag; CSV parsing now honours double-quoted fields. Read-gated, non-destructive, text-only; persist via `write_file`. Roadmap 3.1 ticked.
- **Non-code writing recipes** (`docs/agents/conversational-agent.md`): `transform_content` and `generate_document` documented as recipes over `read_file`/`write_file` rather than new tools. The conversational-agent tool table is synced with the code (`bash` grant/shell tool, `write_file { path, content }`, `data_analyze { path, max_rows?, format? }`). Roadmap 3.2 ticked as recipes.
- **Delegation progress streams into the turn** (`crates/core/src/chat.rs`, `crates/protocol/src/agent_loop.rs`, `crates/application/src/protocol_conversion.rs`, `crates/application/src/daemon/chat/coding_task.rs`, `agent.rs`, `apps/cli/src/commands/chat/render.rs`, `apps/tui/src/model/chat/events.rs`): a `run_coding_task` call no longer waits in silence — the delegation subscribes to its task's events from the submission cursor and forwards thinking steps, tool calls, outputs, and build/test results as display-only `ToolProgress` lines (`task_id`-correlated, 200-char truncated, sampled at 1 Hz, dropped — never blocking — on a full channel). Per-token/telemetry noise, unrelated tasks, and lifecycle opens are skipped; a retention gap only silences progress, never the snapshot-driven outcome. Progress renders dim under the CLI's tool block and appends to the TUI's running tool entry (heading + newest 20 lines), and never enters conversation history. Roadmap 1.3 ticked.
- **Phase-1 generalization: neutral prompts, catalog, non-Rust validation, `data_analyze`** (`crates/agents/src/worker/prompt.rs`, `context.rs`, `repository_tools.rs`, `crates/application/src/chat_tools/mod.rs`, `crates/infrastructure/src/validation.rs`, `crates/core/src/chat.rs`): workers use a language-neutral prompt with an opt-in Rust/binary hint (`is_code_target`); `Cargo.toml` auto-inject and `fn main` text only for code targets. `planned_turn_tools` is the data-driven tool table with a permission-matrix parity test. Non-Rust workspaces skip cargo checks instead of failing `Workspace`; UTF-8 covers all text. New read-gated `data_analyze { path, max_rows? }` summarizes CSV/JSON with bounded output. Roadmap 1.1/1.4 ticked.
- **Chat turns delegate coding tasks** (`crates/application/src/daemon/chat/coding_task.rs`,
  `crates/application/src/chat_tools/coding_task.rs`): a daemon chat turn —
  CLI or TUI — granted both `write` and `bash` can call `run_coding_task {
  description, targets, kind? }` to hand a scoped change to the task pipeline
  and wait for its outcome. Validation builds and tests the change, so
  delegating counts as execution; a profile-less turn is never offered it. The
  task runs the turn's profile on a delegation budget (200 000 tokens, 600 s),
  is validated and committed like any task, and splits into one sub-task per
  target. The tool is offered only when the daemon's task repository is the
  project and the turn is rooted inside it; it refuses a target when the turn
  already changed that path or anything under it, starts at most eight tasks
  per turn, cancels its task when the turn is interrupted, when it loses sight
  of the task, or 30 s past its budget, and reports sub-task states, failure
  reasons, usage, and the agent's summary. A
  failed turn whose delegated work may have merged is no longer retryable.
  `WorkspaceRepository::staged_paths` and `EventService::task_history` support
  it. See `docs/adr/0006-chat-delegates-coding-tasks.md`.
- **Code-graph tools for chat turns** (`crates/semantic/`,
  `crates/application/src/code_graph/`): a daemon chat turn granted `read`
  gets `find_symbol`, `find_references`, and `call_graph`, answered from an
  in-memory tree-sitter index of the project's Rust files. The daemon builds
  it on the first query and re-parses only changed files before each one.
  Every call edge says how it was matched — `qualified`, `self method`, `by
  name`, or `macro` — with its candidate count when several definitions share
  the name. Method calls on other values match by name only and are summed up
  per function instead of listed. Items are named as `name`, `Owner::name`,
  or `module::name`. Test code is marked, and a turn sees its own staged
  files; a turn rooted in a subdirectory sees nothing named outside it. Parsing is bounded per file (1 MiB, 2 s) and in total
  (20 000 files), and the listing honours the agent-ignore policy and skips
  `CACHEDIR.TAG` directories such as `target/`. The TUI names the three tools
  in its tool-call headings. See `docs/adr/0007-syntactic-code-graph.md`.
- **Task workers get a code map of their files** (`crates/application/src/code_graph/projection.rs`,
  `crates/agents/src/worker/context.rs`): when the daemon's task repository
  is on disk, each code worker's context gains, after its files, a map of
  every definition in its Rust targets — callers one level up, callees two
  levels down, how each call was matched, and the header of each definition
  in another file. Test callers are counted, not listed. The map is at most
  16 KiB, keeps whole entries, and states what it could not cover: targets
  outside the index, skipped files, the size limit, or a refresh still
  running. Worker creation, which the runtime runs inline in its dispatch
  loop, waits at most 1 s for the index; a longer refresh finishes in the
  background for the next task. The daemon builds each project's index in the
  background as soon as it has started, so the first task and the first chat
  query usually find it ready; shutdown stops a running build between files
  and writes nothing, so it never delays the daemon's exit.
  It never fails a task; when the files already fill the worker's 4 MiB
  context it is replaced by a note. Chat turns and workers
  share one index per project. `CodeWorkerInput::with_code_map`,
  `ApplicationBehaviorFactory::with_code_graph`, and
  `IndexView::definitions_in` support it. See
  `docs/adr/0008-graph-projected-worker-context.md`.
- **Task workers query the code graph** (`crates/application/src/agent/`):
  a worker granted `read` in a daemon whose task repository is on disk gets
  `find_symbol`, `find_references`, and `call_graph`, answered over the
  worker's private overlay, so a query sees what the worker has written but
  not yet merged. See the 2026-09-24 amendment to ADR-0008.
- **`kotelid --daemonize`** (`apps/kotelid/src/daemonize.rs`): starts the
  daemon in the background with the same options, logging to
  `~/.koteli/kotelid.log`, and returns once it answers `/healthz`, printing
  its pid, ports, log, and stop command. On Windows the launcher keeps its
  own standard handles out of the child, so `$(kotelid --daemonize)` does not
  hang on an inherited pipe. On Unix the daemon now also stops gracefully on
  `SIGTERM`. `daemon.json`'s `pid` is its PID record.
- **`GET /healthz` and `GET /api/openapi.json`** (`apps/kotelid/src/http.rs`,
  `apps/kotelid/web/openapi.json`): a token-free liveness probe, and the HTTP
  API's OpenAPI 3.1 document, which a test keeps equal to the served routes.
- **The CLI survives a dropped event stream** (`apps/cli/src/commands/task/create.rs`):
  `task create --connect` reopens a lost stream from the next undelivered
  event, up to three times; when the daemon stays unreachable it exits `3`
  naming the task and `koteli task status <id>`, instead of a bare
  "connection closed".
- **`koteli dashboard`** (`apps/cli/src/commands/dashboard.rs`): prints a
  login link for the daemon's web dashboard, text or JSON. `daemon.json`
  gains the daemon's `http_port` for it.

### Changed
- **A turn is asked for a short final answer that leaves nothing out** (I-103 S20): the auto prompt
  ends with "Keep your final answer short, but leave out nothing that was asked for." Over four
  questions on a local model, turns took 12% less time and tokens with it, and all 22 answers were
  complete. A named agent's own prompt is unchanged.
- **`edit_file` changes several places in one call** (I-103 S19): a model is offered `path` and
  `edits`, a list of replacements, in place of one `old_text` and `new_text` a call. Each old text
  must occur exactly once in the file as it is before the call; when one does not fit, the result
  names it and nothing is changed. The TUI draws each place as a hunk of its own, at its own line.
  A call in the old form still works, `replace_all` included.
- **A turn reads a file before it replaces it**: a chat turn's `write_file` over an existing file
  that the conversation has not opened is refused, writes nothing, and asks for `read_file` first.
  A file attached with the TUI's `@file` and one in a change agent's brief count as opened, and so
  does one that a `bash` command such as `cat` showed whole, at the version it held when the command
  ended: a change made to it since is refused as after a read. New and empty files, and a delegated
  task's writes, are as before (I-103 S12e, S14, T-463, T-465).
- **One set of `/undo` words**: `koteli-cli chat` and the TUI say what an undo took back, left, or
  refused in the same sentences, from `koteli_protocol::wording::undo` (`Took back the last turn and
  restored <files>.`, `Undo refused (<reason>); nothing was undone.`, `This daemon cannot undo file
  changes; nothing was undone.`) (I-101 S3, M1).
- **One empty-list style**: `session list`, `audit`, `clients`, `remote list`, and `memory list`
  print `No <things>.`, with a hint where one exists (``No client tokens. Issue one with
  `koteli-cli pair --name <name>`.``), as `task list` and `peer list` already did, instead of a
  header over `(none)`; the empty `/memory` of `koteli-cli chat` and the TUI reads the same
  (I-101 S3, M4).
- **The help of the commands that need coding tasks says so**: `task`, `agent`, `trace`, `peer`,
  `grant`, `world`, and `memory` name `[subagents] run_coding_task = true` (I-101 S3, N10).
- **`koteli-cli chat` takes `--yes` (`-y`), as `ask` does**: `--allow-destructive` stays as its
  older name; `--api-key` warns on stderr that any process can read a command line and names
  `koteli-cli login <provider> --key -`; `--workers` and `--repo-path`, which only coding tasks use
  (`[subagents] run_coding_task = true`), leave the chat's help but still parse (I-101 S2, N3).
- **One description per slash command in every client**: a command `koteli-cli chat`, the TUI, or
  the GUI share is listed with the same words, from `koteli_protocol::wording::slash` (`/exit` is
  "Leave koteli" everywhere); `koteli-cli chat`'s `/help` and its input box read one table, which
  shows a command's argument (`/btw <question>`, `/fork [request]`); `/details`, the TUI's name,
  runs `/thinking` in the CLI, and it and `/plugins` keep their names over a skill's, as every
  chat command does, which `/skills` marks; and the CLI's `/fork`, both `/btw` usage lines, and
  `ask --unattended`'s help follow the vocabulary of 2026-11-30: a session is the unit of work, a
  conversation its messages (I-101 S2, S5, N4, N6, N7).
- **The TUI's Find and Transcript bars sit on the composer's panel, not in boxes**: `Ctrl+F` and
  `Ctrl+O` swap the composer for a bar drawn like it, in the colour of a sent prompt with no
  frame: the query or the keys start where the draft does, the count or state stands at the
  right, and `Find` or `Transcript` sits on the last row where the composer names the agent, in
  the accent while the bar has focus
  ([composer](docs/agents/interaction-model.md)).
- **A default daemon builds no task runtime, keeps no world, and makes no node key (I-098 S5)**:
  without `[subagents] run_coding_task = true` the daemon builds none of the pipeline delegated
  tasks run on (the task runtime and scheduler, validation and review, checkpoints and the resume
  at start, the usage log, the project memory) and no Semantic World, so it starts with less and
  writes nothing of theirs. `task list` lists no task, the `world` commands answer that no world is
  kept, `memory list` shows only what you taught, and records an earlier daemon kept under
  `~/.koteli/runtime/` are left as they are, unread; set `run_coding_task = true` to have them
  again. The node key (`~/.koteli/node.json`, `node.key`, `node.ed25519`) is made when
  `koteli-cli pair --peer` issues a peer's token or the daemon first signs a peer request, not at
  start, and `status` shows no node until then; one made earlier is loaded as before.
- **A turn's commands and writes happen in the project (I-098 S4)**: a default chat turn's
  `bash` runs in the project, so `git` works and a second `cargo` build reuses the first, and every
  write lands as it is made, where they went to a copy and an overlay committed at the turn's end.
  `/undo` takes a turn back from what its file tools wrote and from git snapshots around each
  command, kept under `~/.koteli/runtime/` outside the project; the undo record is written after
  each write, so a turn whose daemon was killed keeps its writes and is undone after the restart.
  An agent's command that changed a file outside its part keeps it, named in its result and in
  the `agent` call's, and `/undo` takes it back (I-098 S7: putting it back also reverted a file
  the user saved while the command ran, with no record). `/undo` writes the reverted files in
  the working tree, reading only them; it no longer copies the whole project, build output
  included, into the content store; each turn's end prunes snapshot objects older than a day that
  the snapshots' index no longer holds; and `/undo` names what it could not take back: a
  command's changes made without `git`, a file over the snapshots' cap, and what commands did to
  files `.gitignore` or the agent policy hides (`not_taken_back` in `chat_agent.undo`'s result,
  I-098 S7). Under
  `[subagents] run_coding_task = true`, turns stage as before
  ([ADR-0025](docs/adr/0025-commands-and-writes-in-the-project.md),
  [migration](docs/migrations/2026-12-commands-and-writes-in-the-project.md)).
- **`[agent_shell] mode = "host"` names the default shell, and `oci` writes in place (I-098 S4b)**:
  `"transactional_host"` and `"untrusted_host"` are read as `"host"`, and the daemon and
  `koteli-cli config validate` warn. Under `mode = "oci"` a command's changes are written to the
  project when it ends, each file only if the project did not change it meanwhile, and `/undo`
  takes them back, where they were staged for the turn.
- **`run_checks` builds where `bash` runs (I-098 S4b)**: in the project with its own `target/`, so a
  check after the model's own identical build rebuilds nothing, or in the container under `oci`,
  where it built a copy in validation's warm slot; the slot now serves only `[subagents]
  run_coding_task = true`. Slots chat turns made are the user's to delete
  ([migration](docs/migrations/2026-12-commands-and-writes-in-the-project.md)).
- **A snapshot leaves out a new file over 16 MiB (I-098 S4b)**: one untracked 1 GiB file made a
  turn's first command snapshot for 19.8 s and store 1,024 MiB; a file that size no snapshot holds is
  left out, and a command that changes one says `/undo` cannot take that change back.
- **A default turn sends its model only what it needs (I-098 S2)**: `[router] mode` defaults to
  `off`, so a turn's model gets no `Routing:` note, the conversation no route notice, and no turn is
  marked ephemeral (`mode = "advise"` keeps them); the compiled context of the files a message names
  and `world_why` come only with `[subagents] run_coding_task = true`; `find_symbol`,
  `find_references`, `call_graph`, `module_graph`, `data_analyze`, and `describe_image` are offered
  only when a new `[tools] extra` list names them (explorers keep the code-graph tools). On the
  parity project, P1's first request went from 15,885 bytes and 18 tools to 10,168 bytes and 11
  ([migration](docs/migrations/2026-12-a-plain-default-turn.md)).
- **A turn whose calls keep failing runs to its turn limit (I-098 S2)**: five rounds in a row whose
  calls all failed no longer end a turn or an agent with the last error as its answer; it answers at
  its turn limit with its writes kept, and a third identical call in a row is still refused unrun.
- **A narrowed check run in `bash` gets only its own output (I-098 S2)**: the note telling the model
  to run the project's exact check command, so its result would be kept, is gone.
- **An agent answers within a budget (I-091 S6)**: an explorer or change agent that has spent 300,000 tokens, whose request reaches 80% of the context window, or that is two turns from its limit is told once to answer from what it has; a tool call after that is not run, and the call's result says what it stopped at. Live, an explorer with no such bound read for 23 minutes and 1.45M tokens.
- **`run_coding_task` is off the default turn (I-091 S3)**: chat turns are offered `agent` instead,
  and `run_coding_task` only under `[subagents] run_coding_task = true` in `koteli.toml`. The auto
  prompt names `agent`; a denied `agent` call fails `koteli-cli ask` (exit 5) as a denied write does;
  clients count `agent`, not `run_coding_task`, in a turn's tool definitions
  ([migration](docs/migrations/2026-12-change-agents.md)).
- **A stopping daemon keeps its running turns' work, and the CLI reconnects (I-092 S3)**: a daemon
  stopped with Ctrl+C or `SIGTERM` closed its connections with turns still running, losing every file
  they had written; it now stops each turn first, within 10 s, keeping its work as an interrupted
  turn keeps it, so "go on" after the next start continues it. `koteli-cli ask` and `chat --resume`
  gave up, or hung, when the link to the daemon dropped mid-turn; they now reconnect for up to 60 s
  and follow the turn to its end, saying so in one line, then exit 3 as before
  ([ADR-0017](docs/adr/0017-interrupted-work-resumes.md) Decisions 7 and 9).
- **A stopped or failed chat turn keeps its work (I-092 S2)**: interrupting a turn (Alt+i in the TUI,
  the GUI's Stop, Ctrl+C, `ask --timeout`) aborted it and threw away every file it had written, and dropped it and
  its request from the conversation, so "go on" found nothing; a turn whose provider stayed down or
  that failed for another reason was rolled back the same way. Such a turn now keeps its request
  and its completed tool calls in the conversation and commits their writes, so the files are on
  disk, "go on" continues, and `/undo` takes the turn back as one; one stopped before any tool call
  changes nothing, as before. An interrupt waits up to 10 s for the turn to keep its work. `ask`'s
  exit statuses are unchanged; its stop messages say what was kept and how to continue
  ([ADR-0017](docs/adr/0017-interrupted-work-resumes.md) Decision 6).
- **With no model set up, `chat`, the TUI, and the GUI say so (I-088 S2)**: `koteli-cli chat`'s
  banner says `no model set up` where it named `mock`, and `chat` then exits 3 with the setup
  line before its first prompt. The TUI's new-session page shows the line in place of its tips
  until a model is picked, and its input title names no model; the GUI names the model under its
  connection status, or shows the line. `koteli-cli status` says `none set up` for the provider.
  The daemon's status reports the line as it stands at each read, so a login made since the
  daemon started is named, and the model picked since, as `configured`.
- **No `mock` by default: a turn with no model says how to set one up (I-088 S1)**: a daemon
  started with no `--llm-provider` and no model picked has no model, where it ran on `mock` and
  answered every message `[mock response to: …]`. A turn that names no model reaches no model and
  fails with one line: `koteli-cli login <provider>` (TUI `/login`), then `/models` or
  `koteli-cli ask --model <provider>/<model>`; when providers are logged in to, it names them and
  says to pick one of their models, as nothing is picked for you. `koteli-cli ask` exits 3
  (unavailable) with that line. `mock` runs only when named: `kotelid --llm-provider mock` or
  `ask --model mock/mock`. Migration:
  [no mock by default](docs/migrations/2026-12-no-mock-by-default.md).
- **A repeated tool call is stopped, and a turn at its turn limit keeps its work (I-087 S5)**: a
  chat turn runs at most two calls in a row of one tool with the same arguments; a third is not
  run, its result tells the model it repeated itself, and a model that keeps repeating is stopped
  after seven by the failed-rounds guard. A turn that reaches its turn limit (250 model turns) now
  completes with its writes kept and answers `Stopped: this turn reached its limit of 250 model
  turns. What it changed is kept; say "go on" to continue.`; it used to be rolled back and failed,
  and `koteli-cli ask` exited 1, where it now exits 0. Live, a model made and checked a fix, then
  ran one `bash` call about 240 times until the limit discarded the fix. A worker's tool loop is
  unchanged.
- **A delegation of one file or one coupled group is refused (I-087 S3)**: a chat turn's
  `run_coding_task` of one file, or of files that use each other, ran on one worker that saw only
  the description, and coupled work split across workers broke builds. Now such a call is refused
  before any task starts, and the turn's model hears the files and what joins them (``its targets
  `src/lib.rs`, `src/util.rs` must change together (`src/lib.rs` uses `src/util.rs`)``) and makes
  the change itself; the tool's description says so. The guard reads the coupling the plan is
  compiled from, with a build manifest joining the files under it and a file joining the new
  module it declares, so a delegation it accepts is one the plan splits into two or more groups.
  Targets the analysis did not join, a lone directory, and a paired peer's delegation are not
  refused.
- **Every message reaches the model (I-087 S2)**: the daemon delegated a change naming project
  files to a coding task itself, without a chat model call, in auto mode and under `[router] mode
  = "decide"`, the default, so "now fix that in src/util.rs" after a question reached a worker that
  saw none of the conversation, and a one-file change became a task. Now every message reaches the
  turn's model, with the turns before it, and the model makes the change itself or delegates it.
  `[router] mode` defaults to `"advise"`, and an auto turn follows it as a named agent's turn does;
  a `"decide"` setting is read as `"advise"`, and the daemon's log and `koteli-cli config validate`
  warn of it until the next release ([migration](docs/migrations/2026-12-the-root-edits.md)).
- **The chat agent makes changes itself in auto mode (I-087 S1)**: an auto turn, the default when
  no agent is named, could only read and hand every change to `run_coding_task`, so a one-line fix
  started a task with its own worker, checks, and budget. It now reads, writes, edits, and runs
  commands itself, each write and each command confirmed unless the session allowed them; unlike a
  `build` turn's, even a command the shell's risk check runs unasked (`ls`, `cargo test`) asks. On a
  daemon whose `[agent_shell].mode` is `"disabled"` it has no shell. Its prompt says to make a
  small change, or one whose files depend on each other, itself, and to delegate only a change whose
  parts can be made independently; the `run_coding_task` description says the same, and a change
  naming no file is routed `new_task (asks to fix but names no project file or definition; scope
  project)` without telling the model to delegate it. `[router] mode = "decide"` no longer takes a
  turn's writing and shell tools away.
- **`koteli-cli ask` fails when the turn's own file write is denied (I-087 S1)**: without `--yes`
  a denied `write_file` or `edit_file` now exits 5 naming `--yes`, as a denied delegation does,
  since the change asked for was not made; before, it exited 0.
- **Asking to build something in an empty directory builds it (I-086 S1)**: a change that names no
  file ("create some useful cli for linux terminal qol") was routed as a question, and the routing
  note told the turn's model so; on LM Studio it answered with a menu of ideas and built nothing. In
  a project whose root holds nothing but dot-entries (`.git`, `.koteli`), such a request is now a
  task over the whole project, delegated with the message as its description and no chat model call
  in auto mode and under `[router] mode = "decide"`, and confirmed like any delegation (`ask` needs
  `--yes`). A question and a message with no change word route as before.
- **A change that names no file is a task in any project (I-086 S2)**: in a project with files,
  "add a --verbose flag that prints each step" was routed as an ephemeral answer. It is now a new
  task whose files the turn's model chooses: the routing note reads `new_task (asks to add but names
  no project file or definition: choose its targets and delegate it; scope project)`, the request
  stays in later turns instead of leaving them after three, and under `[router] mode = "decide"`
  (the default, and auto mode) the turn has no writing tools of its own, so a named agent such as
  `build` delegates it rather than editing. No notice is added for it, since the line is advice to
  the model.
- **The daemon log no longer records every client connection at the default level**: each TCP
  connection logged `new connection from` and `client disconnected` at info, and one `koteli-cli`
  command opens several connections, so they buried what the daemon did. Both lines are now debug;
  `RUST_LOG=kotelid=debug` shows them.
- **`koteli-cli chat` opens with a banner and takes input in a gray box**: on a terminal, the chat
  opens with the koteli mark beside three status rows (`koteli cli` and its version; provider and
  model; agent and project directory; `chat --resume` shows its session instead of the agent). Input
  goes into a gray box at least three rows tall, with a placeholder and a hint line under it. Typing
  `/` lists the commands, Tab completes one, Up and Down step through earlier messages, Ctrl+C
  clears the box or, when it is empty, ends the chat, and a sent message stays in the transcript as
  a gray block. Piped input or output still reads `> ` lines and prints the status rows without
  styling; `chat --resume` keeps its `> ` prompt.
- **`koteli-cli chat` shows a turn one row per step**: a thought folds to `◆ thinking` and its
  first line, each tool call is one `✓` or `✗` row with what it works on and a few words of result
  (`✓ grep_code "fn send" src/**/*.rs   3 matches`) instead of its arguments as JSON and its whole
  output, a confirmation sits on its call's row (`? bash cargo test   allow? [y/N]`), and the turn
  ends with `● done` and the files it changed, its tokens, and its time. On a terminal the running
  call's row has a turning spinner and is replaced by its result; piped, rows print once and
  uncoloured. The new `/thinking` command shows the model's thinking in full or folds it again;
  `chat --resume` draws the same rows. The result wording is the TUI's, now shared through
  `koteli_protocol::tool_summary`.
- **`koteli-cli chat` on a terminal logs only warnings and errors by default**: its in-process
  runtime no longer prints its startup and per-turn `info` lines above the banner and through the
  input box. `RUST_LOG=info` brings them back; piped runs and every other command keep `info`.
- **The release TUI is built for speed rather than size**: the `koteli` crate now compiles at
  `opt-level = 3` while its dependencies stay at `"z"`. A tool-heavy session draws its first frame
  in 12 ms instead of 32 ms and a long transcript resizes in 2.3 ms instead of 6.7 ms; the binary
  grows from 7.3 MB to 12.4 MB (Linux x86-64).
- **The TUI scroll bar's thumb moves in half-row steps**: where it starts or ends halfway through
  a row it is drawn with a half block, so it moves twice as finely while you scroll or output
  streams. A drag still keeps the grabbed spot under the pointer.
- **Inline code in the TUI drops its background**: inline code in answers, and commands in tool-call
  headings, keep their colour but no longer sit on a background of their own, so a striped table row
  shows through them. A theme file's `inline_code_bg` is still accepted but no longer drawn.
- **The TUI composer and its suggestion lists are quiet filled panels, not boxes**: the composer is
  drawn in the colour of a sent prompt, with no side bar, and the agent and model on its last row;
  the slash, `@` mention, and `Ctrl+R` lists open right above it on the same colour, the chosen row
  on a soft accent tint with its name, or history entry, in the accent, other names in plain text,
  and only a thin muted scroll thumb. Neither copies the draft into the list any more.
- **A new project gets a fair first try** (I-083 S6): a compile error now sends the task back with
  the compiler's error instead of ending it (a step of a split task still leaves it to its
  parent's re-plan); a change that creates the root `Cargo.toml` is linted without `-D
  warnings`; and a delegation whose every target is new keeps `test:` criteria as prose, since
  tests named before the code exists rarely match the ones written.
- **A worker re-sends less of what it already did** (I-083 S5): a file the worker wrote was sent
  to the model again on every later call, as were reads an edit had made stale; a four-file new
  crate spent over 200 000 tokens in one attempt. From the call after the next, a written file's
  content and a stale read are sent as one-line stubs naming the file; the file is one
  `read_file` away.
- **Each attempt of a task gets its whole token budget** (I-083 S3): a retry used to run on what
  earlier attempts and reviews left of the task's tokens, and was refused when that could not cover
  its cheapest attempt; one attempt on a real model often spent most of the 200 000 tokens of a
  delegated task, so a task that failed a check never got a second try. A task may now spend up
  to its budget per attempt. A profile's `budget-usd` still counts every attempt, and the time
  budget still refuses a retry that cannot finish in time.
- **A change naming project files goes to the task pipeline by default** (I-082 S5): `[router]
  mode` now defaults to `decide`, so such a turn is delegated to a validated coding task with no
  chat model call, whatever agent the client names; before, under `advise`, a real model often
  edited the file itself and skipped validation, claims, and memory. Set `[router] mode = "advise"`
  in `koteli.toml` for the old behavior. A chat turn that runs a narrower form of a validation
  command (`cargo test --lib x` for `cargo test`) is now told in its output that the run is not
  kept as evidence.
- **`koteli-cli ask` names the session too**: after its first stderr line, `conversation <id>`
  (kept for one release, as scripts read it), `ask` prints `session <id>`; its wait notice reads
  `(session <id>)`, and the daemon's errors about a session say session (`no session "<id>" is
  stored`, `a turn is running in session "<id>"`, …).
- **The Rust names say session**: `koteli-protocol`'s session types are `SessionSummary`,
  `SessionListResult`, `SessionMessagesParams`/`Result` (was `ConversationGet*`), `SessionSendParams`,
  `SessionCompactParams`/`Result`, `SessionOutcome`, and the rest of `Conversation*`, with
  `session_id` fields and a list's `sessions`; `koteli-client`'s `conversation_*` methods are
  `session_*`. The old names are deprecated aliases and wrappers for one release. A run's types
  (`ChatSession*`, `ChatAgent*`) keep their names this release. The wire is unchanged: the
  `session.*` methods and the old names answer as before.
- **The daemon keeps sessions in `sessions/`**: a project's sessions move from
  `~/.koteli/runtime/<project-hash>/conversations/` to `sessions/`, and a record names its id
  `session_id` (`schema_version` 2). The move is automatic at the first start: the old directory is
  copied once to `conversations.v1-backup/` and renamed; a version-1 record is read as it is and
  written as version 2 at its next change. If the move fails, the daemon uses `conversations/` for
  that run and tries again next start. An older daemon no longer finds the sessions; the
  [migration guide](docs/migrations/2026-12-session-namespace.md) says how to restore from the
  backup.
- **`koteli-cli session` and `[sessions]`**: `koteli-cli session [list]` lists the daemon's sessions
  (`--output json` names each `session_id`); `koteli-cli conversation` still runs it for one
  release, with a notice on stderr and its old `conversation_id` JSON. In `koteli.toml`,
  `[sessions]` replaces `[conversations]` (`unattended`, `unattended_wait`, `automate_merge`); the
  old table is read for one release with a warning in the daemon's log and from `config validate`,
  and `[sessions]` wins when both are set.
- **The clients say "session" for the unit of work**: the TUI's picker is `/sessions` (`Select
  Session`), with `/conversations` kept as one of its other names; `/new`, `/rename`, `/agent`,
  `/graph`, `/split`, and `/status` describe the session, and the notices name it ("Deleted
  session: …", "Session no longer exists.", "Started a new session."). The GUI's commands, sidebar,
  and graph, and `koteli-cli`'s list, task column, audit, and `chat --resume` text say session too.
  "Conversation" stays where the messages are meant ("Compacting conversation…").
- **The wire names a session `session`**: the methods that address the unit of work are
  `session.*` (`session.create`, `.list`, `.messages`, `.send`, `.compact`, `.rename`, `.delete`,
  `.permissions`, `.attach`, `.cancel`, `.run`, `.confirm`, `.input`, `.undo`, `.import`), naming
  the session `session_id` and a turn's run `run_id`; "conversation" stays the word for the chat
  inside a session. The daemon lists `session_methods` in `daemon_status.features` and answers the
  old names (`conversation.*`, `chat_session.attach|get|resolve|cancel`,
  `chat_agent.start|confirm|input|undo`) in their old shapes for one migration release, logging
  each once; `koteli-client` uses the new names only with a daemon that lists the feature. See the
  [session namespace migration](docs/migrations/2026-12-session-namespace.md).
- **"Allow for this session" lasts for the session**: answering a destructive tool's confirmation
  with it used to allow only the rest of that turn, so the next turn asked again. The daemon now
  keeps the allow on the session's record (`destructive_allowed`, an optional field; records
  without it ask), so every later turn of the session — from any client, after a restart — runs
  destructive tools unasked and records a `pre_allow` decision. `/permissions` (alias
  `/approvals`, until now a hint) shows it and `/permissions reset` revokes it through the new
  `conversation.permissions` method; `ConversationSummary` gains `destructive_allowed`, and
  `koteli-client` gains `conversation_permissions`. The choice reads `This session` in the TUI
  and `Allow for this session` in the GUI. The merge gate and worker questions are unchanged: an
  allow there approves that one answer.
- **No agent is chosen by default: conversations run in auto mode**: with no agent named, the daemon
  decides each turn, delegating a change that names project files to the worker pipeline without a chat
  model call, and answering anything else with read and web tools only. `default_agent` now defaults to
  `auto` (`koteli-cli ask` without `--agent`, a blank TUI tab, which shows **Auto**, and a new GUI
  conversation), and `--agent auto`, the TUI picker, and GUI `/agent auto` choose it. A named agent runs
  as before. Set `default_agent = "build"` to keep the old default; a profile named `auto` now stops
  `kotelid` from starting ([migration](docs/migrations/2026-11-auto-mode-default.md)).
- **The compactor leaves task outcomes to the conversation's ledger (I-069 S3)**: its instructions say
  delegated tasks' results are kept outside the summary, so a compacted conversation's summary keeps goals,
  decisions with their reasons, and outstanding requests.
- **`[router] mode = "decide"` delegates a change request without a chat model call (I-066)**: a turn
  the router classes `new_task` now runs as a coding task with the message as its description and the
  routed files as targets, as the router design described, instead of a model turn without writing tools;
  the turn spends no chat tokens, and a refused delegation (a high-risk file without acceptance criteria)
  is the reply. `advise` (the default) and `off` are unchanged.
- **A worker's hints are compiled under one budget (I-060 S2)**: project instructions, the code map, the
  project memory, and recent events now share one byte budget taken from the model's `context_window`
  (25 %, else 64 KiB, at least 16 KiB), filled in that order, and the worker's context starts them with a
  header naming the world version and what was left out (`Omitted: …`) or could not be read (`UNKNOWN:
  …`). They no longer count toward the 4 MiB bound of the target files, and a hint that does not fit is
  named in the header instead of replaced by a note.
- **The queue runs by a score, not arrival (I-057 S3)**: queued tasks are ordered by their
  priority plus how long they waited, how deep they sit in their family, how many tasks depend on
  them, their risk, and a near deadline, so a high-risk or blocking task no longer waits behind
  earlier plain ones; a queued task's `koteli-cli task status` shows its `Score` and its parts.

- **Route lines read `routed from`**: `task status` and the TUI and GUI task details show a routed
  attempt as `<profile>, routed from <profile>: <reason>`, since a route may now go up (a larger
  context window) as well as down (a spend budget) (I-053 S2).
- **GUI rows and tasks read at a glance**: a waiting conversation now says `awaiting you`
  beside its dot, other rows show when the daemon last changed them, the background tasks table
  keeps the description readable and shows times as `11-24 07:59 UTC` instead of a raw timestamp,
  and `Ctrl+L` from the tasks or graph returns to the conversation open last instead of a new one.
- **The GUI's conversation list stays current**: it reloads when a turn starts, waits, or ends on
  a conversation the window is not following, so one another client starts appears at the top
  (newest first) and a waiting mark clears when its prompt is answered elsewhere. A lost or failed
  connection now shows its reason under `Not connected · click to retry` in the shared wording
  (with the remote's advice for `--daemon`) instead of a red `Daemon event stream closed` error, a
  remote connection reads `Connected · home (<host>:<port>)`, and the last "thread" messages say
  "conversation".
- **The same event reads the same in every client**: a prompt settled elsewhere now reads
  `write_file allowed by laptop` (or `denied`, `answered`, `by automation`, or `the write_file prompt
  expired unanswered; the call was denied`) in `koteli-cli`, the TUI, and the GUI alike. A daemon that
  cannot be reached reads ``daemon not reachable: <why>; start `kotelid` and retry`` (``remote daemon
  `<name>` not reachable: …; check that remote daemon `<name>` runs and that its tunnel, if any, is
  open`` with `--daemon`), and the TUI and GUI say `Not connected to the daemon` while disconnected.
  The TUI's disconnected screen names a remote daemon and stops advising `kotelid` for it. The
  interaction model now says which `--output json` lists print one array and which one object per
  line.
- **One name for a conversation in every client**: the TUI and GUI now say "conversation" where
  they said "session" or "thread" (the picker, `/new`, `/rename`, `/status`, the graph, the
  per-conversation allow button), as `koteli-cli` already did. The TUI's picker is
  `/conversations`; `/session` and `/sessions` still open it. `koteli-cli ask` prints
  `conversation <id>` first on stderr, and `task list` heads its column `Conversation`; JSON fields
  are unchanged.
- **Shared slash commands read the same** in the TUI and GUI (`/help`, `/agent`, `/new`, `/tasks`,
  `/graph`, `/retry`, `/stop`, `/unattended`).
- **`koteli-cli ask --agent <name>`** names the agent profile, as `/agent` does in the TUI and GUI;
  `--profile` still works.
- **The daemon compacts and undoes the conversation it keeps**: `/compact` in the TUI now asks the
  daemon (new `conversation.compact`), which replaces older whole turns with one summary in its
  stored copy, and `/undo` also takes the turn out of that copy (`chat_agent.undo` reports
  `conversation_trimmed_to`). The TUI then sends each turn with only its new message
  (`conversation.send`) while the daemon's copy matches its own, and imports its history only when
  it does not. Against an older daemon the TUI compacts and sends as before. The compaction helpers
  moved from the TUI crate to `koteli-application`.
- **Quitting the TUI no longer stops its turns**: a turn the TUI started keeps running in `kotelid`
  and finishes on its own; after the terminal is restored the TUI prints which turns keep running
  and that `Esc` twice in a reopened TUI stops them. Reopening the session follows the turn live,
  or, once the daemon no longer streams it (15 minutes on, or after a restart), reads the stored
  conversation and shows the turn that finished meanwhile; a turn the daemon could not finish is
  offered as `/retry`. Turns run without a daemon still stop on quit
  ([migration guide](docs/migrations/2026-11-turns-outlive-the-tui.md)).
- **A delegated task's report no longer waits on a read of the whole event journal**: when a
  task's first records have left `kotelid`'s 4096-record event cache, the journal now reads only
  the segments written since the task was created, on a blocking thread, instead of parsing every
  segment on an async worker. On a 250 MiB journal (the default cap), a task created three
  segments before the newest is read in 148 ms instead of 1.24 s. A task created before the
  daemon started is still found by reading every segment. No change to the journal's files or
  settings ([durable journal](docs/core/event-system.md#durable-journal)).
- **TUI agent graph restyle**: the graph canvas has no frame; a bold title row names the scope
  (`Session <id> · <chat title>`) and turns muted while the side pane has focus. Agent cards keep
  rounded corners when selected or waiting, matching the wires' rounded elbows, and mark those
  states by border colour and weight instead of heavy square glyphs. The `Chat agent` pane has
  square corners.
- **A retry's complexity score counts what its rejected attempt changed**: after validation rejects
  a change, the retry's plan gains a `lines changed` factor (lines added plus removed, 0.05, full
  at 400) and, when the attempt removed or re-signed a `pub` item, a `public API break` factor that
  fills the public API weight to its full 0.125, so a large or API-breaking failed attempt can move
  its retry to a stronger tier. The measure is kept in memory with the plan, not in the task's
  record ([design](docs/operations/model-router.md#recommendation)).
- **A change scoring 0.80 or more asks a human before it merges unverified**: the completion gate
  now also asks when the task's complexity score is at least 0.80 and its checks assess below
  `VERIFIED`, not only for a high-risk task. The `merge_unverified` question names the score and
  its factors (`scores 0.85 (powerful: …)`), and the `CompletionGate` result names the score
  (`change scoring 0.85 (powerful) at PARTIAL not approved: …`). A high-risk change's wording is
  unchanged ([design](docs/operations/model-router.md#above-080)).
- **The complexity score counts the targets no test covers**: a new `coverage gap` factor (0.075,
  full at 4 files) counts the Rust target files that define a function, hold no test code of their
  own, and none of whose functions test code calls by name (a directory target stands for its
  indexed files), so untested work scores higher
  ([design](docs/operations/model-router.md#measuring-the-missing-factors-design)).
- **The complexity score counts the public API at stake**: a new `public API` factor counts the
  files of other packages that name one of a task's targets (a directory target stands for its
  indexed files), so a small change other crates use scores higher. To make room, the weights
  change: files 0.175, dependents 0.15, coupling 0.10, security 0.125, persisted or build 0.075,
  areas 0.075, new work 0.05, public API 0.125. A task no new factor applies to scores slightly
  lower (`0.07 fast: files 1 (+0.02), new work 1 (+0.05)` for one file), so a task just above 0.30
  or 0.60 can move down a tier
  ([design](docs/operations/model-router.md#measuring-the-missing-factors-design)).
- **A worker that reads the same lines again no longer pays for them twice**: every `read_file`
  result stayed in a worker's conversation and was re-sent on each later turn, 62–82% of an
  attempt's tokens when a large target is read in ranges. A result whose lines a later read of the
  same file returns again is now re-sent as one line naming the file and range. A scripted worker
  that reads a 165 KB target's window 13 times merges at 134,565 tokens, where it overflowed a
  32,000-token window after 8 reads. Reading new lines each time costs what it did. The
  orchestration benchmark's signals also count the lines outlined reads asked for and asked for
  again, and its scorecard lists each read's range.
- **TUI sidebar files show an icon**: in the **Files** tab each row draws an icon in the two cells
  left of its name, where files were blank and folders drew a `▸`/`▾` arrow. By default these are
  per-filetype Nerd Font glyphs in Neovim devicon colours, with open and closed folder glyphs in
  place of the arrows, so a terminal without a Nerd Font shows boxes there. `[ui] file_icons` in
  `tui.toml` (also a `/preferences` row) switches the style: `"nerd"` (default), `"plain"` (the
  arrows and a muted `▫` on files), or `"text"` (the arrows and a muted `≡` page); both work in any
  font.
- **Debug builds run the TUI about 4x faster**: the dev profile builds dependencies at
  `opt-level = 2` and the `koteli` crate at `opt-level = 1`, so `cargo run -p koteli` redraws a long
  transcript in about 1.6 ms instead of 7.0 ms (`render_probe` warm frame). An edit to the TUI still
  rebuilds in about 5 s; the first build after this change, and every cold build such as CI's,
  compiles the dependencies optimized and takes longer. Release builds keep `opt-level = "z"`.
- **The Rust toolchain is pinned to 1.100.0**: `rust-toolchain.toml` selects
  1.100.0 with rustfmt and Clippy, every crate inherits `rust-version = "1.100"`
  and the workspace MIT license, and Cargo 1.100's unused-dependency lint no
  longer warns about `anyhow` in `koteli-agents`. `CONTRIBUTING.md`, the release
  limits, the workspace reference, and the testing strategy name the pinned
  toolchain and the bump procedure.
- **The TUI shell is a bottom terminal pane**: `!` no longer replaces the composer and a band above
  the transcript; the shell opens in a pane below the chat behind a line separator, resized by
  dragging it or with `Alt+Shift+↑/↓`, and focused with `Ctrl+J`/`Ctrl+K` or a click while the
  composer stays usable. `Ctrl+X` still hides it. Split chat panes are divided by one-cell line
  separators instead of sitting edge to edge, so each split pane is one column or row smaller.
- **A project's shared `.koteli/koteli.toml` may tighten but not relax, and can be committed**
  (I-016 S7; [migration guide](docs/migrations/2026-11-state-outside-repository.md)): the TUI
  ignores `allow_destructive = true` from that file and says so when a chat starts, because a
  cloned repository brings it; the value counts only from `~/.koteli/koteli.toml` or the new
  personal `.koteli/koteli.local.toml`, which "allow for this directory" now writes instead of the
  shared file. `/init` writes a `.koteli/.gitignore` that keeps the personal file and commit
  staging out of git.
- **koteli keeps no state in the repository it works in** (I-016 S2;
  [migration guide](docs/migrations/2026-11-state-outside-repository.md)): the first chat turn or
  task in a directory used to create `.koteli/store/` there, holding a copy of every file the
  agent could see, and the daemon's web cache sat inside it. Under `kotelid` the store is now
  `~/.koteli/runtime/<hash of the root>/store/` and the web cache
  `~/.koteli/runtime/<project-hash>/web-cache/`; a runtime without a home, such as
  `koteli-cli chat`, uses a temporary directory that is removed at exit. A commit still stages its
  files in `.koteli/store/transactions/<id>`, because they are installed by rename, and now
  removes the `.koteli` directories it leaves empty. An existing `.koteli/store/` is left as it is
  and no longer written; a commit a crash interrupted before the upgrade is still recovered.
- **`/init` writes only what a project can set** (I-016 S4): it wrote the daemon's whole
  `koteli.toml` template and an `agents.toml` into the project, though the daemon reads both from
  `~/.koteli` alone and the TUI applies one key of the first. It now writes a `koteli.toml` holding
  that key, `allow_destructive`, commented out, and the root `.agentignore`; an existing project
  file is left as it is.
- **A daemon's endpoint record lives under `~/.koteli/runtime/`, not in the project** (I-016 S3;
  [migration guide](docs/migrations/2026-11-state-outside-repository.md)): `kotelid` wrote
  `.koteli/daemon.json` into a project that had a `.koteli`, and otherwise only the single
  user-wide record, which the newest daemon overwrote, so a client in one project could reach
  another project's daemon. Each daemon now writes `~/.koteli/runtime/<project-hash>/daemon.json`,
  and clients take the records whose project root holds their directory, nearest first, before the
  older project file, the user-wide record, and the default port.
- **The docs check holds the code's lists against their pages** (`scripts/check_docs.py`;
  [code surfaces](docs/document-manifest.md#code-surfaces)): the gate now fails when the code
  declares an RPC method, HTTP route, `koteli-cli` command, `Event` variant, daemon config key or
  option, error variant, metric, task or lifecycle state, or package that the page documenting
  that list does not name. The method table and the config key list are held both ways, so a name
  the code no longer has fails too. A change that adds one of these names must name it in its
  page. The check also rejects a `(Future)`-style status tag in a glossary entry: an entry defines
  a term and links the page whose `Status` line says how much is built. On the tree before this
  change the new rules report 77 problems.
- **Documents have one owner per fact, and the gate checks it** (`scripts/check_docs.py`, a new gate
  and CI step; [document manifest](docs/document-manifest.md#one-owner-per-fact)): every page's
  `Status` line now reads `**<label> — <detail>** as of <date>` with the label first and one of
  `Current`, `Partial`, `Experimental`, `Future`, whose meanings the manifest defines; an ADR's label
  describes the behavior it decides. Pages whose label contradicted the code were relabelled
  (ADR-0013 and the roadmap's Phase 4 said Future while slices were built; "Future … with a Current
  subset" pages are Partial). `docs/INDEX.md` lists every page with its label and date in tables
  generated from the pages (`python scripts/check_docs.py --write-index`). Each `dev/gaps.md`
  section names the pages that own its design, and the check fails when a page labelled Future owns
  a Done row or any other label owns no Partial or Done row; rows that contradicted another row
  (human task creation listed as working) are removed with a note. The check also fails on a
  missing skeleton part, a `related` path that is not a file, a `docs/` directory the manifest does
  not place, and an index that differs from the pages.
- **`scripts/check_markdown_links.py` checks `#heading` fragments**: a link to a heading that was
  renamed or removed now fails, in the linking file or another one; before, only the target file's
  existence was checked, though the manifest said header renames were enforced.
- **A coordinator's steps land as one commit, or not at all** (ADR-0013 AO4, I-012 S3;
  `crates/agents/src/coordinator.rs`): each step stages its accepted change as an implementer's
  sub-task does; once every current step merged, the coordinator proposes their changes as its own,
  so one validation, review, completion gate, and commit cover the whole task. A failed step, or a
  combined change that fails validation (a cross-step break the step checks missed), lands nothing,
  where before the passing steps stayed committed. A step a re-plan superseded is left out. The
  report counts the coordinator's own checks, which now cover every step's files. Costs one more
  validation per split task, and for an elevated or high-risk task with criteria one more review call.
- **An implementer's sub-tasks land with its commit, or not at all** (ADR-0013 AO4, I-012;
  `crates/core/src/staging.rs`): a sub-task started with `spawn_subtask` still runs every check,
  the review, and the completion gate, but its accepted change is staged in the implementer's work
  instead of committed. The implementer's one commit lands both, validated and reviewed together; an
  implementer that fails lands nothing, where before the sub-task's files stayed changed. A staged
  sub-task ends `Merged` with a passed `Staged` check, publishes no `CommitAccepted`, and tells no
  running task its files changed. The report of a failed task says its sub-tasks' changes were
  discarded instead of "Committed by sub-tasks". A retry re-runs the sub-tasks.
- **Elevated-risk tasks with acceptance criteria get the independent review too** (ADR-0013 AO7a,
  I-011; `crates/application/src/agent/reviewer.rs`): a delegated change to a build file, CI
  workflow, manifest, or a directory, whose brief states acceptance criteria, is reviewed against
  them once its checks pass, as high-risk changes already were; an unmet criterion that quotes a
  line of the change sends it back to the implementer. One more model call (up to 30 s) per such
  validated attempt, from the task's budget. The report says "The acceptance criteria were reviewed
  by an independent model" instead of "not checked by the system", and no longer claims the written
  files raised the risk for such a review. A finding the implementer still disputes leaves the
  change `PARTIAL`; for an elevated-risk change no human is asked, and the `ReviewDispute` check
  says so instead of "a human decides". Low-risk tasks and tasks without criteria are not reviewed.
- **Host-mode `bash` runs every command in a real terminal**: commands that need one (`sudo`,
  `passwd`, `ssh`, `read -p`, y/n prompts) now prompt instead of hanging on a closed stdin, the TUI
  routes typed input to any running `bash` call, and terminal escapes and `\r` progress are stripped
  from the text the model sees.
- **A bash call's output uses the code background**: the command block now shares a fenced code
  block's background and keeps its success or error accent bar; other tool output is unchanged.
- **A retry after stale reads continues the attempt**: when a task's change failed only
  `reads_unchanged`, the runtime keeps the worker's checkpoint and builds the next attempt with
  `BehaviorFactory::continue_behavior` (by default a fresh one). The daemon's factory resumes the
  worker's conversation and edits, shows it the latest retry feedback, and asks it to read the
  changed files again, instead of redoing the attempt; it starts over when a file the attempt
  edited changed too.
- **A task's change commits only while the files it read still hold what it read**: a worker's
  overlay reports the files it read and left unchanged with their hashes, and the workflow checks
  them before validation and again right before the commit. A file that moved on or is gone fails a
  hard, non-fatal `reads_unchanged` check, so the task is retried within its retries and the next
  attempt is told which files to read again; before, the change committed from the older versions.
  `WorkflowDriver::complete_task` takes a `Proposed` (changes and reads) in place of the changes.
- **A provider with a fallback gives up quickly**: in a fallback chain, every profile but the last
  retries a failed call once, within 5 s and without waiting out a longer `Retry-After`, so a dead
  provider costs about 2 s before the fallback answers instead of up to 2 minutes (seen live: 41 s
  down to 2 s). The chain's last profile and profiles without a fallback keep the full retries.
- **A fallback profile also takes over a partly streamed answer**: the stream announces each fallback
  as a retry notice, with `reset_partial` when part of the failed answer already streamed, so chat
  clients discard that part before the fallback's answer arrives. Before, a call that had streamed
  any of its answer failed instead of falling back.
- **A task's token budget bounds all its attempts**: each retry is charged what the task's earlier worker
  attempts and their gateway questions spent, as earlier reviews already were, so a task with three retries no
  longer spends up to four times its budget, nor a child more than its share. A resumed attempt is charged only
  the checkpoint tokens not already recorded. When nothing is left the attempt is refused (`SpentBudget` now
  names `earlier`); `task retry` starts a new task with the whole budget. A split task's earlier attempt counts
  its gateway question and everything its children spent; a worker's own sub-tasks count once, in its meter.
- **A split task's retry runs on one worker**: when the merged steps of a coordinator's task fail validation
  softly, the runtime's retry no longer re-runs every step as a new worker. The policy runs it on one worker
  with every target and the failure as feedback (`a retry after its change failed validation`), and asks no
  gateway: one worker instead of one per step, and the fix sees every file the failure spans.
- **Provider retry backoff is jittered**: each wait is shortened by up to half at random, so agents
  sharing one endpoint stop retrying it in lockstep. A provider's `Retry-After` is still taken as given.
- **Leftover agent snapshots are removed at start** instead of kept: nothing can resume those agents,
  and their tasks return through the task records.
- **`ToolLoopObserver::on_tool_result` takes the call's duration** as a third argument; implementations
  add it. Calls that ran together report in the order they finished.
- **A delegation's completion questions wait their turn**: concurrent delegations of one chat turn ask
  the human one question at a time. The TUI keeps a pending question while other calls report
  progress or finish.
- **Validation's cargo commands run without credential variables**: names carrying `SECRET`,
  `PASSWORD`, `TOKEN`, `API_KEY`, or `CREDENTIAL`, or ending in `_KEY`, are removed from their
  environment (cargo registry tokens stay), so a build script cannot print them to an agent.
- **A check that times out is no longer a verdict on the change** (S3b): in a warm slot it runs again,
  at most twice more, resuming the build. A soft check that still does not finish is `Skipped` with
  the timeout as its reason, so the task is not retried with a new model run for it (verification
  reads `PARTIAL`; a high-risk change goes to the human gate). A hard one stays `Failed`, saying
  validation could not finish.
- **`ValidationPipeline::validate` takes the workflow's `WaitClock`**, so a pipeline can keep time
  spent waiting for a shared resource off the task's deadline; implementations add the parameter.
- **A human answering the completion gate is no longer charged to the task's deadline**: the
  workflow runs on a `HumanWaitClock`, and `WorkflowDriver::complete_task` takes it as a new
  parameter (implementations mark their human waits with `HumanWaitClock::waiting()`).
- **TUI thought bodies are dimmed but keep their colours**: a thought block's body uses
  `Modifier::DIM` so it recedes behind the answer while keeping its markdown and syntax colours;
  the already-muted thought rail keeps its default colour instead of being dimmed away.
- **A full agent graph keeps its live agents** (`crates/graph/src/lib.rs`,
  `apps/kotelid/web/graph.js`): at 256 nodes the daemon's graph and every client's drop the oldest
  done or failed agent instead of the oldest one, so a long-lived daemon keeps running agents and
  those waiting for a human. Only a graph of live agents still drops its oldest.
- **One agent graph model for the Rust clients** (`crates/graph`, `apps/tui/src/model/graph.rs`):
  the TUI's agent nodes, session roots, event handling, and tree placement move into the pure
  `koteli-graph` crate, for the GUI's graph to share. The TUI behaves as before.
- **The TUI status bar is one row unless developer mode is on** (`apps/tui/src/view/status_bar.rs`,
  `apps/tui/src/app/config.rs`, `apps/tui/src/update/chat.rs`): the directory and git branch
  moved to the left end of the context-meter row, and the row below with the daemon
  connection, task counts, and key hints now shows only with the new optional
  `[ui] developer_mode = true` in `tui.toml` (also a `/preferences` checkbox), off by
  default on every screen. The transcript gets the freed row; files without `[ui]` keep
  loading.
- **TUI chat messages are appended to the session log** (`apps/tui/src/session/messages.rs`,
  `apps/tui/src/session/persistence.rs`): each message is one synced append to
  `messages.jsonl` followed by the `sessions.json` update, instead of re-reading,
  re-validating, and rewriting the whole log in a transaction. One append to an 884 KB
  session drops from 10.1 ms to 2.8 ms on an NVMe disk. A torn final line left by a crash
  no longer blocks every later write: loading skips it, and the next write moves it to
  `messages.jsonl.torn-<id>` before cutting it off. The file format is unchanged.
- **A running TUI tool call spins a one-cell braille circle** (`apps/tui/src/model/chat/entry.rs`,
  `apps/tui/src/model/thinking.rs`): the `⠉⠛⠿⠶⠤` fill that bounced up and down is replaced
  by the `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏` circle the task view already uses, at the same 100 ms cadence.
- **The TUI busy text shimmers instead of waving** (`apps/tui/src/view/chat/overlays.rs`,
  `apps/tui/src/update/mod.rs`): the input row's spinner and `Thinking...` status, and a
  live thought's `Thinking` heading, are dim with one soft bright band sweeping left to
  right every two seconds, replacing the repeating colour wave.
- **The TUI chat pane drops its ` Chat ` title row** (`apps/tui/src/view/chat.rs`): the
  transcript starts at the pane's top row and gains that row. Dragging a selection on
  the transcript's first or last row now scrolls it, since there may be no row beyond.
- **A hovered tool toggle row brightens its text instead of underlining it**
  (`apps/tui/src/view/chat.rs`): on the row that opens or closes a tool's details, each
  colored character moves halfway toward the theme's text color, so the dim duration and
  status brighten most and every color keeps its hue; the background does not change.
  Named terminal colors turn bold instead.
- **The TUI transcript draws code and tool output on background Surfaces instead of
  borders** (`apps/tui/src/render/`, `apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/{messages,tool_calls}.rs`, `apps/tui/src/markdown/`,
  `apps/tui/src/app/state.rs`): every transcript entry now lays out as Render Blocks
  ([ADR-0011](docs/adr/0011-tui-render-blocks.md)). Code blocks sit 2 columns in from
  the prose on a code background as wide as their longest line or label (at least 8
  columns, at most the pane less a column); tool arguments, diffs, and `read_file` output
  sit 2 columns in under their heading, a column short of the edge, with a blank row above
  and below, as Claude Code and Codex indent tool output; each has the language or path
  in a dimmed header and no `▁▏▕▔` frame. A tool heading keeps its title and duration on
  the left and puts its status (`3 matches`, `+1 −2`) at the right. Tool output sits on a
  tool background with a green or red accent bar; prompts keep their user background.
  Tables keep their box, header rule, column separators, and striped rows, and like code
  blocks are indented and set apart by a blank row. Each line now knows
  which text it shows, the groundwork for in-app selection, copy, and search; layout
  is equal or faster than before (a large answer 3.40 → 0.56 ms, restoring 32 answers
  5.10 → 2.82 ms). The old line renderer (`markdown/blocks.rs` and the `Renderer` in
  `markdown/mod.rs`) is removed.
- **The TUI shows a restored session's whole history at once** (`apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/{transcript,messages}.rs`, `apps/tui/src/model/chat/{mod,session,input}.rs`,
  `apps/tui/src/markdown/{code,blocks,mod}.rs`, `apps/tui/src/app/state.rs`,
  `apps/tui/src/update/{chat,mod}.rs`, `apps/tui/src/view/mod.rs`, `apps/tui/src/runtime.rs`):
  the 8-entry window and its "↑ older" title are gone. The transcript renders only the
  entries in view and estimates the rest, so the scrollbar, dragging it, and the sticky
  prompt header span the whole session, and the visible rows stay put while estimates
  turn exact or the pane resizes. Syntax highlighting stops after 8 ms a frame and
  finishes on the following frames, and syntect loads on a background thread at start.
  PageUp and PageDown move a page instead of two rows. Measured on a 450-entry
  session: the first draw takes 20 ms with the whole history (75–130 ms for the last 8
  entries before), scrolling through it stays under 12 ms a frame, and a resize takes
  6 ms (220 ms).
- **TUI code is highlighted while it streams, and long answers stop stalling the frame**
  (`apps/tui/src/markdown/{blocks,code,mod,wrap}.rs`, `apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/messages.rs`, `apps/tui/src/app/state.rs`): highlighted code
  lines are cached by their syntax and preceding lines, so a streaming code block is
  highlighted line by line instead of shown plain, and the stream-end, resize, and
  restore renders reuse those lines. A streaming answer re-renders only the top-level
  blocks that changed. Measured on a 12 KB answer: the stream-end frame drops from
  50–58 ms to under 1 ms; the `tui/markdown_final_large` and
  `tui/markdown_restore_32_answers` benchmarks drop about 81%, and the new
  `tui/markdown_stream_blocks` streams an answer in 5.4 ms against 24.8 ms before.
- **Softer `default` TUI theme** (`apps/tui/src/theme.rs`): the accent, secondary
  accent, success, warning, and error colors change from saturated violet `#5f3efb`,
  cyan `#00ffff`, `#3fb950`, `#d29922`, and `#f85149` to muted `#9c73d9`, `#819dd6`,
  `#66d49d`, `#dea266`, and `#d15e86`. Background, surface, border, and text colors
  are unchanged, and the other built-in themes are untouched.
- **Agent instructions live in `.agents/`** (`AGENTS.md`, `.agents/`):
  `AGENTS.md` is now a short project summary with the hard rules every task
  needs, the main commands, and a task-to-file routing table into `.agents/` —
  `rules/` (architecture, Rust code and tests, compatibility, docs, git; each
  declares the paths it governs, and CI-enforced boundaries are reduced to a
  reminder to run the boundary script), `skills/` (Agent Skills to plan,
  verify with a full-gate runner, debug, refactor, review, update docs, and
  run the ConPTY suite), `reference/` (commands, workspace, runtime facts),
  `plans/`, and agent-learned lessons kept in `AGENTS.md`. Everything the old
  `AGENTS.md` said is kept; added are the code-writing and breaking-change
  rules from the completed package refactoring plan, a debugging procedure
  built on "a green test is not a fixed bug", commit and pull request
  conventions, and the changelog rule from `dev/INDEX.md`. The root `plans/`
  moved to `.agents/plans/`; CI, the release runbook, the testing strategy,
  the docs index, and the README point at the new locations.
- **One mapping per concept across transports and clients**: daemon error codes
  (`DaemonApplicationError::protocol_code`), task-id parsing, provider-health
  outcomes (`record_outcome`), event-line colouring (`event_line_tone`), and
  character truncation (`truncate_chars`) each had hand-synced copies.
- **Model adapters share one SSE stream driver** (`crates/infrastructure/src/model/stream.rs`):
  Anthropic, OpenAI-compatible, and Gemini streaming each copied the idle timeout,
  decoding, error mapping, and early-close retry. Errors now always carry the request
  id, every adapter charges the size budget on received bytes, usage estimates count
  reasoning on every path, and the OpenAI adapter builds both requests with one
  builder that sends `tool_call_id` only on tool messages.
- **Infrastructure helpers deduplicated**: repository `io_error`/lock-poisoning/backup
  helpers, `ProjectPathError → RepoError`, process-output rendering for `run_command`,
  `bash`, and the workspace shell, web snippet elision (now within its limit), and
  profile `api-key` resolution (now trimmed like `--llm-api-key`).
- **The CLI names itself `koteli-cli`** (`apps/cli/src/lib.rs`, `apps/kotelid/`): help,
  the daemon's dashboard hint, and the reconnect hint said `koteli`, which is the TUI
  binary, so following them opened the TUI. Docs and AGENTS.md now use `koteli-cli`.
- **CI matches the AGENTS.md gate**: tests run with `--all-targets` plus a separate
  `--doc` step, every cargo step is `--locked`, and checkout is v6 in both workflows.
  `.claude/` is gitignored and skipped by the Markdown link check.
- **Semantic World architecture docs** (`docs/semantic/`, ADR-0010): the
  proposed semantic/cognitive architecture — Semantic World, semantic blocks,
  entities, world and cognitive state, Context Compiler, interaction routing,
  cognitive transactions, evidence and causal graphs, semantic agents and
  verification, semantic memory — is documented as a Future design in 16
  pages, each saying what already exists. ADR-0010 accepts it as the
  architectural direction. `architecture/architecture.md` maps its layers onto
  the current runtime; the consistency and agent models absorb its
  versioned-world consistency and its split of execution from cognitive
  state; semantic memory supersedes the memory hierarchy design; the roadmap
  gains a Semantic World track. The glossary defines the new terms and marks
  the superseded memory terms.
- **Trackers and roadmap synced** (`dev/`, `docs/vision/roadmap.md`): status,
  progress, gaps, and tasks record the daemon-owned chat turns, chat
  delegation, the code graph and worker code map, the HTTP origin guard, and
  the current gate (1162 tests). The stale ConPTY acceptance scenarios and
  the unauthenticated daemon are listed as known gaps. `web_search` and
  `web_fetch` are ticked in the roadmap, and Phase 3 is now Partial.
- **Two-level `.koteli` configuration** (`crates/shared/src/config_dir.rs`):
  configuration is read from `~/.koteli` and `<project>/.koteli`, merged by
  top-level `koteli.toml` key with the project winning. The layout is
  identical on every platform; `APPDATA` and the `XDG_*` variables are not
  read. All `kxai` names — crates, executables, environment variables, and the
  dot directory — are now `koteli`, with no legacy detection.
- **The daemon no longer reads a `.koteli` from its working directory**
  (`crates/application/src/daemon/config.rs`): `kotelid` — and the in-process
  runtime behind `koteli start`, `koteli chat`, and `koteli task create` —
  resolves `koteli.toml`, `.env`, and `agents.toml` from `~/.koteli` alone. The
  directory the daemon starts in is the repository it serves, not a statement
  about how it should be configured, so a daemon launched inside a checkout —
  or run from a directory that holds the `kotelid` binary and a `.koteli`
  beside it — no longer inherits that directory's settings. Agent profiles
  follow the same rule as every other daemon setting: the roster comes from the
  user's `agents.toml`, and levels are never merged. Project `.koteli` settings
  stay the client's: the TUI applies them to the project it has open, whether
  that came from `/init` or from the directory it started in.
- **The daemon no longer creates a `.koteli` in its working directory**
  (`crates/application/src/daemon/config.rs`, `apps/kotelid/src/endpoint.rs`,
  `crates/infrastructure/src/repository/`): startup scaffolds only
  `~/.koteli`, the store's directories are created by the first blob, tree, or
  commit, and the project `daemon.json` is written only when the project
  already has a `.koteli`. Project templates are written by the TUI's
  `/init` alone, which now generates the same contents the user level gets
  instead of a three-line `koteli.toml` of its own. Project discovery stops at the home directory, so `~/.koteli`
  is never mistaken for a project root.
- **`koteli-semantic` leaves quarantine** (`crates/semantic/`,
  `scripts/check_dependency_boundaries.py`): the crate is now the pure
  syntactic code graph behind the chat tools, with `koteli-application` as its
  one consumer. The boundary check allows that edge and forbids `std::fs`,
  `std::net`, `std::process`, and `tokio` in the crate's code, outside
  comments. Every source check now ends a file's production part at its first
  line-leading `#[cfg(test)]` attribute, so a doc comment that mentions the
  attribute no longer hides the code after it. Its
  `NotImplemented` parser, `SemanticIndex`, graph collections, and
  `ExperimentalError` stubs are removed.

### Deprecated
- **`[agent_shell] mode = "transactional_host"`**: renamed `"host"` (I-098 S4b); the old name, and
  the older `"untrusted_host"`, are read as `"host"` with a warning until the next release.
- **`koteli_core::message::HumanWaitClock` and `HumanWait`**: renamed `WaitClock` and `WaitGuard`,
  since the clock now also marks waits for a validation slot; the old names are aliases until a later
  release.
- **`koteli_core::agent::AgentState` and `Agent`**: superseded by `LifecycleState`, which the runtime
  drives; `Agent` was never constructed. Both are removed in a later release.

### Removed
- **`koteli-cli log`**: it was `trace` with each event's time, which `trace` now shows. For one
  release it runs `trace` after a notice on stderr ([migration](docs/migrations/2026-12-cli-commands.md)).
- **`koteli-cli metrics`**: it was `status` without the provider rows, and printed the same JSON.
  For one release it runs `status` after a notice on stderr
  ([migration](docs/migrations/2026-12-cli-commands.md)).
- **`koteli-cli start`**: it ran a runtime with no listener, which no client could reach and nothing
  gave work. For one release any old invocation says to run `kotelid` and exits 2
  ([migration](docs/migrations/2026-12-cli-commands.md)).
- **Breaking: the model keys of `koteli.toml` (I-082 S10)**: `llm_provider`, `llm_model`, `llm_api_key`,
  and `llm_base_url` are refused with the way to move them; log in with `koteli-cli login` or `/login`,
  pick a model with `/models` or `ask --model`, and the daemon starts on the model chosen last
  ([migration](docs/migrations/2026-12-models-leave-koteli-toml.md)).
- **The `MemoryLayer` memory trait**: `koteli_core::memory::MemoryLayer` and the old
  `MemoryStore` (`store`/`retrieve`/`contains`), an unimplemented prototype nothing called, are
  gone; `MemoryStore` now names the project memory's store (`record`/`list`).
- **The TUI's `/model` command**: it only printed the project directory, which `/status` already
  shows. Typed in full, `/model` now opens the `/models` pane, and `/project` runs `/status`
  ([slash commands](docs/agents/interaction-model.md)).
- **`dev/status.md` and `dev/progress.md`**: both restated facts other files own (component state,
  product phases, packages, commands, test counts) and had drifted from them, e.g. "No rate
  limiting" beside a ledger row for the built connection bounds. Component state is in
  `dev/gaps.md`, phases in the roadmap, and each page's label in the generated documentation index.
  The hand-written per-page blocks of `docs/INDEX.md` (`concepts`, `depends_on`, `referenced_by`)
  and the README's document table are gone for the same reason.
- **0.1.0 discovery aliases**: `koteli_client::discovery::{default_daemon_info, daemon_port_path,
  read_port_file}`, deprecated in 0.1.0, its migration release. Use `default_daemon_endpoint`,
  `daemon_endpoint_path`, and `read_endpoint_file`
  ([0.1.0 guide](docs/migrations/phase-12-compatibility-release.md)).
- **Human task creation** (ADR-0012; [migration guide](docs/migrations/2026-10-session-owned-tasks.md)):
  only agents create tasks, so the `submit_task` RPC, `POST /api/tasks`, the dashboard's `+ New`,
  `DaemonClient::submit_task`, `koteli-cli task create`, the TUI submit form and its `n` key, the
  GUI's New task form, and `TaskService::submit_task` are gone. For one release old callers get
  guidance: `submit_task` answers `method_not_found` with it, `POST /api/tasks` answers 405, and
  `task create` prints it and exits 2. `SubmitTaskParams` and `TaskCreatedResult` leave the protocol
  crate; delegation validates a `koteli_application::daemon::TaskRequest`. Ask a chat for the
  work instead; humans keep list, status, cancel, and retry. A boundary check keeps task creation
  out of `apps/` and `crates/client`.

### Fixed
- **A file attached with `@` can be read again when the TUI was started below the project's root**: in a
  project with its own `.koteli/koteli.toml`, the TUI named files from the project's root while the turn
  worked in the folder it was started in, so the model's `read_file` of an attached file answered `File not
  found`. In a git worktree kept under `.claude/`, `@` offered the main checkout's files instead of the
  worktree's. `@` and the sidebar now name files from the folder the TUI was started in, as they did in a
  project without that file, so files above that folder are no longer offered. The project's ignore rules
  still decide what is (I-104 S1, T-479).
- **`bash` runs harmless commands it refused**: on the host it refused every command whose text contained
  `rm -rf /`, `mkfs`, or `dd if=/dev/zero`, so also `rm -rf /tmp/x`, a small test file made with `dd`, and
  `grep mkfs`. It now looks at what a command would destroy: a recursive `rm` is refused for `/`, a
  directory directly under it, and one that holds the home or project directory; `dd if=/dev/zero` onto a
  device or without `count=`; `mkfs` where it is run. Any other folder can now be removed by its full path,
  and with `--yes` nothing asks first (T-478).
- **A request no longer waits forever on a link gone silent**: `koteli-cli ask` followed a turn on one
  connection and sent its requests on another, which carried nothing while the turn ran. When a network
  forgot that one, `ask` printed the answer and never ended, and neither `--timeout` nor Ctrl+C could stop
  the turn. `koteli-cli`, the TUI, and the GUI now check a connection that was quiet for more than 1 s
  before they send a request on it, and connect again when it stays silent for 5 s (T-477).
- **A running daemon that is slow to answer is waited for**: `koteli-cli`, the TUI, and the GUI gave a
  daemon 250 ms for a new connection and its first answer. On a busy computer that was too short: the
  daemon was "not found", or the client went on to the next one it knew of, so that a command run in
  one project was answered by another project's daemon with nothing said. A remote daemon with a round
  trip of 60 ms or more could never be reached. A daemon now has 5 s to answer; a port of this machine
  that takes no connection is still passed over after 250 ms (T-476).
- **A model's call keeps the arguments it meant to give** (I-103 S18): the daemon showed a model the
  arguments of every tool sorted by name, `limit, offset, path` for `read_file` and the new text
  before the old one for `edit_file`, and sent the model's own calls back sorted as well. A local
  model that writes `path` first ended the call there. Meaning to read on from line 401, it asked
  for the top of the file again, up to five times in a row. A tool's arguments now keep the order
  of its definition, an MCP server's tools included, and a call the order it was written in. The
  fields of `koteli-cli --output json` are no longer sorted by name either. Builds that include the
  GUI already did all this.
- **A command's output is no longer lost when the command ends**: on Unix, the result of a host-mode
  `bash` command could miss the end of what the command printed, or all of it, with `exit code: 0`
  and no word of it, most often on a busy computer. It now holds all that was printed until the
  command ended. A command that leaves a process running on its terminal, as `setsid server &` does,
  no longer adds an empty line to its result, and no longer holds its turn open: with the terminal's
  echo off, the turn had ended only with that process (T-466).
- **Calls that take turns no longer run to the turn limit**: a turn, and each of its agents, refuses
  a call that keeps coming back while it learns nothing new, not only one repeated in a row. New is
  a call it had not made before, an answer that changed, or a message the user sends, so a check
  run again after an edit still runs. Live, two searches took turns 119 times each, to 250 model
  calls and 8.75M tokens. The stop after refused repeats now counts replies, so a reply that repeats
  several calls at once counts once, and its texts speak of repeated calls: `Stopped: this turn kept
  repeating tool calls, refused 3 times in a row.` (I-103 S12d, T-462).
- **A turn no longer replaces a file that changed since its conversation read it**: `write_file`
  over a file the conversation read, wrote, or edited, and which holds another version by now, is
  refused, writes nothing, and asks for a fresh read, in the same turn or a later one, after a
  daemon restart, and in a fork. A default turn, which writes in place, had no such check: live, a
  session replaced a file from an earlier turn's read, and its fork's change to that file was lost
  with nothing said. A session's record keeps the versions in a new optional field, `seen_files`,
  which an older daemon ignores and drops (I-103 S12c, T-461).
- **A stop ends the command it interrupts**: Ctrl+C during a running `bash` command on Unix
  showed its stop line only after the daemon's 10 s grace aborted the turn (`a stopped turn did
  not end in time; aborting it`), the command ran on to its timeout, and until it ended
  `koteli-cli chat` could not quit and `kotelid` did not stop on `SIGTERM`. The command now ends
  with its turn, with what it started in its terminal: the stop line shows at once, and what the
  command changed stays for `/undo` (I-101 S6, T-441).
- **A daemon that refuses a client is named as refusing it**: a client whose token a daemon does
  not take (none for its port, or a stale or revoked one) was told that no daemon was found
  (`daemon not reachable: daemon not found: no daemon endpoint was reachable; …: daemon error:
  authentication required`), and the TUI told it to start `kotelid`. Every client now says
  ``a daemon answered at <host:port> but refused this client: <reason>; run koteli from the home
  that started it, or pair with it (`koteli-cli pair` there, then `koteli-cli remote add` here)``:
  `koteli-cli` exiting 3, the TUI on its disconnected screen and when a message is sent, and the
  GUI under its status; a remote's refusal names its address too (I-101 S3, M3).
- **`koteli-cli chat --resume` shows its `> ` prompt**: the prompt waited in a buffer the chat
  never flushed, so it showed only once the next line was typed (I-101 S2).
- **A turn that reaches its limit answers with what it found**: the last model call a chat turn
  may make (the 250th by default), and an agent's, asks the model for text, its tools still
  declared but none callable (`tool_choice` none), so the turn answers with what the model wrote,
  then the limit's message; before, it answered with the limit's message alone, and live a model
  that repeated one refused call 243 times answered nothing it had found (I-100 S1). A model that
  asks for one call again after it was refused three times in a row gets that last call at once,
  so such a turn answers in a few calls instead of running to its limit (I-100 S2); a message the
  user sends into the turn starts that count again, so a correction is still acted on (S4).
- **`grep_code` searches the whole project and says where it stopped**: a turn's, an agent's, or
  a worker's search read only the first 100 files of the project's sorted listing and answered
  "No matches found across 100 files" for files it never read, so in a larger project the model
  searched again with `bash` or answered from the wrong file. It now reads every file the agent
  policy lets it read and the project's `.gitignore` files do not ignore, as ripgrep does, counting
  what they ignore, stops at `max_results` (default 30, now at most 200) or after reading 64 MiB,
  and its first line says which, with the files it searched and those it did not reach; binary
  files are counted and files over 1 MiB named, never matched, and a file over 1 MiB is not read,
  so a large file neither fills memory nor stops the search before the code. The TUI and `koteli-cli chat` count a
  search's matches without its first line, which made "No matches" read "1 match".
- **A turn stopped while its change agents ran kept nothing they wrote**: the stop rolled back every agent's writes, even an agent that had finished, though `ask` said it kept what the turn changed; the `agent` call now stays in the conversation with a result naming each agent's changed files, and those files are committed (I-091 S5).
- **An agent near its context window could fail instead of answering**: it was told to answer one request late, and the reads it asked for in between ran, so on a small window its next request could pass the window and fail the call; its tool calls are now refused from the response that reached the warning (I-091 S5).
- **A `change` call whose `parts` came as a string drew as its raw arguments**: the TUI heading read "Agent" and `koteli-cli chat` printed the JSON; both now name the parts' files, as the daemon reads them (I-091 S5).
- **A turn's tokens leave out its agents' no more**: the `done · <n> tokens` line, the session's total, and the daemon's chat usage held the root model's calls only, where a turn's agents had spent as much again; each agent's model calls now count in them (I-091 S6).
- **`agent` takes `parts` sent as a string**: a model that sent the parts list as a string holding its JSON, backticks escaped as JSON does not allow, had each `change` call refused ("`parts` must be a list of parts"), 6 of 10 calls live; the string is now read as the list, such escapes dropped (I-091 S6).
- **The TUI kept a delegated call's heading only until its first progress line**: a `run_coding_task` or `agent` call drew as its raw tool name and JSON once its steps arrived, and a long run of steps cut its arguments to their first line; the call now keeps its heading, with its steps under it.
- **Closing a side question stops it**: a `/btw` answer whose asker closed the request kept its
  model call running to the end of the answer, spending tokens and holding a local model's slot
  ahead of the running turn's next call; the daemon now stops the call once the answer can no
  longer be delivered ([ADR-0022](docs/adr/0022-side-questions-and-forks.md) Decision 5). In the
  TUI, Esc on a side answer still being made now stops it too, so the tab takes the next `/btw` at
  once instead of answering "Wait for the side answer to finish."
- **A coding task over the whole project (`.`) runs again**: `run_coding_task` offers `.` as the
  whole project, but since 2026-10-13 the daemon refused it before the task started ("path targets
  repository-internal storage"), whether a model or the router chose it. `.`, `./`, and `.//` are
  now accepted as `.`; `..`, `/`, and `.koteli/store` are still refused, and a worker over `.` still
  cannot write `.git` or the store.
- **A test that already fails without a change no longer fails it (I-085 S2)**: a test failing
  outside a task's files sent every change back to its worker, who could not fix it, until the
  retries ran out. When `Tests` fails, validation now runs the same command on the project without
  the change and fails the change only for the tests it broke, named first with what they printed;
  when every failed test failed before too, `Tests` passes and names them, the delegation report
  quotes that (and Lint's note on warnings the project already had), and a `test:` criterion naming
  one of them is unmet. Failed tests are told apart by their crate and target. `Tests` runs
  `cargo test --workspace --quiet --no-fail-fast`, so one failing crate no longer hides the rest.
- **Tests failing before a change are told apart from its own when cargo output is colored**: with
  `CARGO_TERM_COLOR=always` in the daemon's environment or `[term] color = "always"` in a cargo
  configuration, cargo colored the lines that name each failed test's target, so validation never
  compared the run with one without the change, and the model read escape codes in failure
  messages. Every check now runs cargo with `CARGO_TERM_COLOR=never`, on the host, in a container,
  and in a microVM.
- **Validation checks every member of a workspace, not only its root package (I-085 S1)**: at the
  root of a workspace that is itself a package, `cargo check`, `clippy`, and `test` select only that
  package, so a change that broke a member the root does not depend on, or a member's test, passed
  every check. `TypeCheck`, `Lint`, `Tests`, a worker's `check_change`, and the `test:` criteria
  listing now run with `--workspace` (`cargo check --workspace --quiet`, and so on). A chat turn's run
  counts as a check (I-081 S3) only when it is the new line; virtual workspaces check what they did.
- **A new Rust file no module declares fails `TypeCheck` instead of passing as `VERIFIED` (I-084
  S3)**: `cargo check` never reads a file without a `mod` declaration, so a change adding one passed
  every check; live, a task merged `VERIFIED` and its report said not to re-run the build while the
  module it was asked for was not in the crate. The check now fails, naming the file and where to
  write `mod <name>;`. Crate roots, binaries, files the manifest names, and packages using `#[path]`
  or `include!` are exempt.
- **A new Rust module and the file declaring it run as one step (I-084 S2)**: a split task put a new
  `src/csv.rs` and the `src/lib.rs` that must declare it in parallel steps, where neither compiles
  alone; live, one worker removed the `pub mod csv;` it was asked for to make its step pass, and the
  task merged with the module undeclared. A new module now joins `lib.rs`, `main.rs`, `mod.rs`, or
  the `D.rs` that may declare it, whatever the policy gateway answers; an existing module keeps its
  own step and order.
- **A change asked on a picked model has its split question answered by that model (I-084 S1)**:
  the seeded `[agent.planner]` names no provider, so on a daemon started on `mock` it took `mock`,
  and the policy gateway's question of which files must change together went to the offline model,
  which answers in prose. Every unknown coupling stayed unknown; live, a new module was split from
  the `lib.rs` that declares it and merged undeclared. A planner on `mock` now leaves the question
  to the task's own model; a planner on a real model still answers it.
- **A failed `kotelid --daemonize` shows why even when its log holds an undecodable byte**: the
  log's last lines were read by decoding the whole file, so one byte that was not UTF-8, from any
  earlier run, left them empty and hid the reason, such as a port already in use. The launch now
  reads only the log's last 64 KiB, which it decodes lossily.
- **A `kotelid --daemonize` that reports a failure no longer leaves the daemon running**: a
  background daemon that did not publish its endpoint, or did not answer its health check, within
  15 seconds was reported as failed and left running, where it could still start serving or hold
  its port while the user started another. It is now stopped, the message says so, and a failed
  health check shows the log's last lines too.
- **`kotelid --daemonize` no longer hangs on a daemon that never answers its health check**: the
  launch's `GET /healthz` had no timeout, so a background daemon that accepted the connection and
  never answered held the launch forever. Each check now ends with the launch's 15-second wait.
- **Stopping the daemon no longer waits on a client in the middle of a chat stream**: a connection
  noticed the stop only between requests, so a `chat_completion_stream` or `attach` still running
  held the daemon's exit for the two-second drain deadline, after which the connection was aborted
  without shutting its subscriptions down. The connection now closes as soon as the stop arrives.
- **A client token's connection no longer rewrites `clients.json` each time**: every connection
  that authenticated with a client token recorded its last use by rewriting and syncing the file on
  the daemon's async runtime, and one `koteli-cli` command opens several connections. A use within
  a minute of the recorded one is no longer recorded; `koteli-cli clients` shows the minute.
- **A client that drops in the middle of a turn no longer stays attached**: when a client following
  a turn over TCP went away (a TUI quit, a dropped network), the daemon stopped writing its deltas
  but kept their channel open; once 64 were waiting, the turn's attach to that client blocked until
  the turn ended, still counted as an attached client, so a prompt parked later in the turn expired
  on the attached 300 s deadline instead of waiting for whoever came back. The channel now closes
  when writing stops, and the attach ends with it.
- **A daemon request no longer waits about 90 ms on TCP acknowledgements**: every frame was written
  as its 4-byte length and then its body, so on a socket with Nagle's algorithm on each body waited
  for the peer's delayed ACK, once in each direction; a `daemon_status` round trip took 91 ms on
  Linux, 0.22 ms of it work. A frame is now one write, and the daemon turns Nagle's algorithm off for
  its TCP, remote, and HTTP connections so streamed deltas and events go out at once; the same round
  trip takes 0.15 ms. The bytes on the wire are unchanged.
- **`/undo` in `koteli-cli chat --resume` says when a delegated task keeps its change**: a new chat's
  `/undo` added "The coding task it delegated keeps its merged change." and a resumed chat's left it
  out; both now print the same line.
- **The TUI logs what it finds wrong while it starts**: a session list that failed to load, a
  session log left unmigrated, and invalid settings in `tui.toml` were reported before the TUI
  opened its log, so `~/.koteli/session/tui.log` never showed them (the settings warning is given
  once per run, so it was never logged at all). Logging now starts before the TUI loads its
  sessions and settings.
- **The TUI session picker and status bar measure wide text in cells**: a CJK session title was
  padded by character count, pushing its row's message count out of line with the others; the
  search and rename cursor sat inside the text typed before it; and a working directory with wide
  characters in its path was kept whole where it did not fit, so the status bar cut off the branch
  instead of shortening the path to the directory's name.
- **A cut command in the TUI approval dialog still says it was cut when it holds wide characters**:
  the dialog clipped lines by character count, so a CJK command kept twice the room and the `...`
  that marks a cut landed past the pane's edge, out of view. Lines are now clipped by terminal cells.
  Likewise a cut task description in the task list no longer splits an emoji or loses its `…`
  past the column (`⚠️` filled two cells but was counted as one), and titles, tabs, and sidebar rows
  no longer charge a cell for a control character the terminal never draws.
- **Side-by-side diffs with wide characters stay inside the TUI pane**: a changed line holding CJK
  text or emoji was cut by character count, not by the cells it fills, so the row ran past the pane
  and pushed the right column out of line. Cells are now cut and padded by display width.
- **The TUI says when a failed compaction's token count is not saved either**: when a summary could
  not be stored, the tokens it spent were saved with the result thrown away, so a failed save went
  unnoticed. It is now shown beside the compaction error, or logged when the tab was closed.
- **TUI `/compact` stops when the session log cannot be read**: a failed read of the log counted it
  as empty, and the compaction (or `/undo`, or turn recovery) went on anchored at message 0, which
  a log readable again by the time the summary returned would have stored. It now stops with a
  warning.
- **TUI prompts keep their dates after `/undo` and compaction**: redrawing a transcript (after
  `/undo`, a compaction, or picking up a turn that ran in the daemon) stamped every prompt with the
  current time, so the first date divider read today and the rest went blank. Each prompt now keeps
  the time it was sent.
- **One damaged session log no longer hides every TUI session**: a crash mid-save leaves a torn
  final line, which loading skips, but the startup check of each log failed on it and the TUI started
  with no sessions listed. Startup now skips a torn line as loading does (backing it up if the log is
  rewritten), and a log it cannot read is left for that session to report when opened.
- **Ctrl+R no longer crashes the TUI after its history is reset**: deleting a session from another
  pane cleared this pane's sent messages under its open history search, and the next Ctrl+R read
  the old match past the end and panicked. A reset now closes the search, and a match no longer in
  the history shows the draft.
- **Dragging the TUI scroll bar follows the pointer**: a press on the thumb no longer jumps it, and
  the row of the thumb you grab stays under the pointer as you drag, instead of drifting as the thumb
  moved slower than the pointer. A press on the track above or below the thumb centres it there.
- **A TUI thought fades in every terminal**: an expanded thought's body relied on the terminal's
  DIM attribute, which WezTerm and some other terminals draw as a thinner font rather than a fainter
  colour, so reasoning read as loud as the answer. Each colour is now washed halfway toward the
  theme's muted grey, keeping its markdown and syntax hue; a palette (non-RGB) theme still uses DIM.
- **A worker's change is validated when its token budget runs out** (I-083 F39, the user's choice):
  an attempt that ran out of tokens failed and its change was discarded unchecked, even a crate that
  already built. Now a change written before the budget ran out goes to validation; a failed check
  retries as before, and an attempt that wrote nothing still fails on Budget.
- **A project that already warns is linted by its own bar** (I-083 F37, the user's choice): a change
  to an existing project failed `Lint` on any clippy warning, even when the project's own code had
  warnings before it, so a compiling change to a crate an earlier task created was discarded for one
  style lint. When `Lint` fails, validation now lints the project without the change; if that fails
  too, the change is judged without `-D warnings`, and the result says so.
- **A worker cannot overwrite a file with the written stub** (I-083 F36): `write_file` refuses
  content that is only the `[written: …]` note standing in for an earlier write's text, and says
  the file is unchanged. Live, a model copied that note as the whole content of new files.
- **A local model gets time to build a project** (I-083 F31, the user's choice): a task delegated
  on LM Studio or Ollama ran under the same 600 s and 200 000 tokens as a cloud model, and a
  whole-crate attempt was discarded at the limit after writing six files. A task whose turn runs on
  `lm-studio` or `ollama` now gets 1800 s and 600 000 tokens; a cloud provider keeps 600 s and
  200 000.
- **A tool may run commands** (I-083 F32, the user's choice): SourcePolicy refused every file
  containing `std::process::Command`, so a terminal tool that runs `df` or `git` could not be
  written; a worker spent its attempt rewriting around it. Processes are confined by the sandbox
  and the task's grants; SourcePolicy still refuses `unsafe {` and API-key names.
- **A task stopped by its token budget reports what it spent** (I-083 F35): the delegation
  report said "0 tokens" for an attempt that failed at 606 672 of its 600 000 tokens, because only
  a completed worker reported its spend. The spend in the budget error is now counted.
- **A new `Cargo.toml` brings its entry file** (I-083 F34, the user's choice): a delegated task
  whose only target was a new manifest failed every check ("can't find bin") because its worker
  could not write the source the manifest needs, and was retried. A `Cargo.toml` target whose
  crate has no `src/main.rs` or `src/lib.rs` now gets `src/main.rs` (or `src/lib.rs` when the
  description names it) as a target too.
- **A stalled worker with no stronger tier is warned, then stopped** (I-083 F33, the user's
  choice): a worker that kept repeating one call, with no stronger model to move to, ran on to
  the end of its budget; live, one read 50 more times, 480 000 tokens. It is now told once what it
  repeats and that the attempt ends at the next stall, and a second stall ends the attempt.
- **A `test:` criterion on a crate below the project root is checked** (I-083 F30): its tests
  were listed at the root, where there is no manifest, so the criterion was reported as not
  checked though the crate's `Tests` passed. They are now listed on the crate's own manifest.
- **A crate below the project root is checked** (I-083 F30): with no root `Cargo.toml`,
  TypeCheck, Lint, and Tests were skipped, so a real model's new tool in `clipq/` merged code that
  did not compile. They now build the manifest nearest above the changed files
  (`--manifest-path`), so a compile error sends the task back with the error; a change spanning
  several such crates still skips them.
- **A chat turn stops when its tool calls keep failing** (I-083 F28): a model that kept making
  calls that all failed (refused targets, a spent task cap, malformed arguments) went on until the
  turn's timeout, half an hour in one live run. After 5 model turns in a row in which every call
  failed, the turn now ends with an answer naming the last error.
- **Agents can no longer write git metadata below the project root** (I-083 F27): a `.git` path
  part was refused only at the top of the project, so a task targeting `proj/.git` merged an empty
  `.git` file that broke git in `proj`, and a nested repository's hooks were writable. A `.git`
  part at any depth is now hidden from agent tools and refused as a write, and `run_coding_task`
  refuses such a target before any worker starts.
- **A delegated change runs on the profile you picked** (I-083 R1): in auto mode, a turn on an
  `agents.toml` profile picked as the model (the TUI's profile pick) answered on that profile, but
  the coding task it delegated ran on the daemon's own model (`mock` on a fresh install) and
  failed with no file written. The task now keeps the turn's profile as an optional
  `model_profile` and its workers, split steps, and retries run on that profile's model, with the
  worker's own role and tools; a declared risk, tier, escalation, or cost profile still routes it.
  Older task records read as before.
- **A provider logged in without a key works without one** (I-083 R6): `koteli-cli login kilo
  --base-url …` with no key succeeded, then every model was refused "API key required for
  'kilo'", though Kilo serves its free models with no key. A provider koteli has no preset for is
  now called with its key when one was given and with none otherwise.
- **A server URL without `/v1` is stored with it** (I-083 R7): `login lm-studio --base-url
  http://host:1234` was stored as given, and `models` then listed no models with no error. A URL
  naming only a server is stored with `/v1`, and `login` says so.
- **A new directory target without its `/` grants the directory** (I-083 R4): a model that
  delegated a new project as `jump` while describing `jump/Cargo.toml` had every write refused
  until the budget ran out. Such a target (no extension, not on disk, with paths under it in the
  description) is now the directory `jump/`; a refused write also names the paths the task may
  write.
- **A change keeps the new files it names** (I-083 R3): "create a new module src/stats.rs and
  declare it in src/lib.rs" was delegated with only the files that already existed, so the worker
  could not create `src/stats.rs` and put the module elsewhere. A path with a `/` (or a name in
  backticks) ending in a file extension, which a task may write, is now a target too.
- **A failed compile names its error, not a warning** (I-083): a check's message kept the first
  lines of the compiler's output, where warnings come before errors, so a change that did not
  compile was reported (to the retry, the chat, and you) as "unused import". The warnings are left
  out when the output holds an error.
- **A new crate is built on one worker** (I-083 R2): a delegation naming a build manifest
  (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, …) and files under its directory
  split them into steps that could not build alone ("can't find bin", "no targets specified in
  the manifest"), so every new project failed. A manifest now keeps the targets of its package in
  one step.
- **A delegated change runs on the model you picked** (I-082 F21): a coding task delegated from a
  turn on `ask --model` or `/model` ran on the model the daemon started with (`mock` on a fresh
  install) until a restart, so it failed with no file written. Its workers, split steps, and
  retries now run on the turn's model, kept on the task record as an optional `model`; a declared
  risk, tier, escalation, or cost profile still routes it, and a model no provider serves fails
  the attempt with that reason. Older task records read as before.
- **TUI task ids tell tasks apart** (I-082 F26): the task list showed the first 8 digits of each
  UUIDv7 id, its creation time, so a task and its retry read alike (`01a23026` twice); it shows
  `…` and the last 8, as `ask`'s progress lines do.
- **A steer survives a rejected attempt** (I-082 F25): `agent steer <id> ask "…"` reached the
  running worker, but when its change then failed validation the retry started without it, so the
  merged change lacked what the human asked; the retry's feedback now carries it.
- **`models` offers only chat models** (I-082 F24): embedding, speech, image, moderation, and
  reranking models a provider lists (LM Studio's `text-embedding-…`) are left out of `koteli-cli
  models`, the TUI `/models`, and the GUI's `/model`.
- **A stopped delegation says why** (I-082 F19, F20, F22): a delegation you did not allow is no
  longer called `destructive tool blocked by user`; `ask` exits 5 naming `--yes` instead of 0, and
  the reply says you did not allow it. A failed or cancelled routed task replies with its report
  instead of "did not run" and advice to add acceptance criteria, which is now given only when the
  refusal asked for them; the report is printed once, the stream showing its first line (a delegation the model made itself
  still shows its whole report).
- **The world credits only what a commit changed** (I-082 F18): the first koteli commit of a file
  named its task or chat turn as the maker of every definition in it (`helper v1 by task-…` for a
  task that only added `sub`); definitions already there now read `v0`, credited to no one.
- **An attempt names the world version it read** (I-082 F17): after an edit made outside koteli,
  `task status` said `read at world v1` though the worker read the outside edit's v2, and the
  change was proposed against v1; both now use the version the worker read.
- **Every command has help** (I-082 F23): `task list`, `status`, `cancel`, `retry` and `agent list`,
  `inspect`, `kill` say what they do in `--help`; a test now holds every visible command to it.
- **A status says what happened** (I-082 S4): the CLI, TUI, and GUI show a task's `Claims` check as
  `recorded (1 proven, 1 unchecked): …` instead of `passed`, since it judges nothing, and a merged
  attempt as `applied to the working tree` instead of `committed`, since a merge makes no git
  commit; the delegation report says `applied` too. `--output json` keeps `passed` and `committed`.
  The `ask` stream shows each step of a delegation (every lifecycle change, the commit, the task's
  completion) where it showed `created -> ready` and nothing more, and a tool marker starts its own
  line instead of joining the reply's text.
- **The TUI's help, task views, and delegation prompt read whole at 80 and 140 columns** (I-082 S3):
  help keys no longer run into their descriptions (`Ctrl+A / Ctrl+ELine start`), and ↑/↓ and
  PgUp/PgDn scroll the help to its end; the task list sizes Kind and State to their values (no more
  `implemen`) and ends a cut description with `…`; task detail wraps its lines (an attempt no longer
  stops at `read at world v`), counts the checks on one line on a short screen, and its Events pane
  shows the open task's own events, those the daemon kept from before the TUI connected included,
  where it showed every task's live events or none. The status bar shows `ctx 1234` with no meter
  when the model's context window is unknown, not `ctx ▬▬▬ 0/?`. A `run_coding_task` prompt is
  titled `Approval required` and asks to hand the change to a validated worker instead of calling it
  destructive, and while it waits the delegation row and the composer say `waiting for your answer`
  instead of counting or `Thinking…`; the wait is left out of the call's time.
- **The TUI renames and deletes conversations in the daemon too**: the session picker changed only
  its own copy under `~/.koteli/session`, so a deleted conversation came back as a `daemon` row, a
  renamed one kept its old title in the GUI and `koteli-cli conversation list`, and a conversation
  only the daemon had could be neither renamed nor deleted ("Conversation no longer exists"). Rename
  (F2 and `/rename`) and delete (Ctrl+D) now go through `conversation.rename` and `conversation.delete` first; a
  running turn refuses the delete with its reason, and while disconnected a conversation the daemon
  listed is left unchanged rather than changed here alone. `koteli-client` gains
  `conversation_rename` and `conversation_delete`.
- **A fresh install answers its first question offline**: the seeded `~/.koteli/agents.toml` named
  `anthropic`, `openai`, `lm-studio`, and `opencode-zen`, so the first chat turn failed with "API key
  required for 'anthropic'" while `status` said `mock`, and startup warned about four missing keys. A
  profile that names no provider now runs on the daemon's own model (`llm_provider`, `mock` by
  default), and the seeded file declares its roles that way, with providers as commented examples.
  An existing `agents.toml` is not rewritten.
- **`config show` and `config validate` read the home `koteli.toml` outside a project**: before
  `/init` they reported "No koteli.toml found" and passed a home file with an unknown key; they now
  show and check `~/.koteli/koteli.toml`, a typo failing with exit 2. `config --help` describes both.
- **A common word no longer names a definition in chat routing**: a plain word shorter than three characters, or a
  common English or generic name (`the`, `new`, `main`, …), no longer matches a definition of that name, so "what is
  a trait?" stays an ephemeral question in a project with `fn a`; a name in backticks, or with `::`, `_`, `()`, or an
  inner capital, still matches.
- **A task a graceful daemon stop interrupted resumes at the next start**: the stop removed the running
  agents' snapshots that resuming at start reads, so such a task stayed interrupted with no reason logged
  until `task retry`; the stop now keeps them, as it keeps the task's record.
- **A definition conflict no longer says "this task" to a chat turn (I-067 S3)**: the world's refusal of a
  write whose definition also changed since it was read now reads `<id> changed at world v<n> since <path>
  was read` (or `changed outside koteli since …`), true for a task's retry and a chat turn's write alike.
- **`koteli-cli chat --resume` sends what you type while a turn runs (I-067 S2)**: a line typed while it
  follows a running turn is sent at once, so it joins the turn's running task (I-063) and prints `Sent to
  task-…`, or says why not; a line answering a prompt still answers it, and `/exit` ends the chat once the
  turn ends.
- **A daemon reopened in the same process no longer fails on its own journal lock (I-067 S1)**: a child
  process forked at that moment (a check, a test's `git`) held the inherited lock descriptor until its
  `exec`, so the event journal briefly looked locked by this very process; the lock is now retried for up
  to 2 seconds in that case. A lock held by another process still stops `kotelid` at once.
- **A failed `cargo test` says which test failed and why**: its check message was only cargo's
  `error: test failed, to rerun pass --lib`, so a retry's feedback (and the project memory) never saw
  the test or its assertion; the message now starts with the test harness's `failures:` lines (the
  test's name, `panicked at`, `left`/`right`), bounded as before.
- **Real models finish Tester and split-task steps**: on Kilo's free models a Tester tried to make
  the task's change itself and ran out of budget, and a split task's step tried to edit its
  siblings' files; a Tester's brief now leads with its role, the finished change, its one file,
  and when to stop, and every step's brief names its own files and the ones other steps change.
- **The planner's and reviewer's answers fit a reasoning model**: both asked for at most 1,024
  tokens, which a free reasoning model spent thinking before its JSON (`provider truncated the
  response`), so the planner's question failed and reviews were skipped; they now ask for up to
  8,192, counted against the budget only as spent.
- **A client that joins a running turn is no longer asked what was already settled**: replaying a
  turn from its start (`koteli-cli chat --resume`, a reopened TUI or GUI) used to ask a prompt
  another client had already answered, and the next line typed went to that stale prompt. A
  settled prompt now replays as nothing.
- **`conversation.list` stops saying a prompt awaits once it is answered**: an answered delegation
  prompt kept showing as `awaiting` for as long as the delegation ran.
- **Each model call of a delegated task is its own trace span**: an agent that called its model
  twice exported one `model.call` span over its whole think loop, with the last call's tokens;
  each call is now a span of its own with that call's tokens, its start reconstructed from the
  agent's previous call or tool call.
- **A task whose written file moved on is retried, not failed**: when a chat turn's commit or undo,
  or an edit outside the daemon, changed a file a running task had changed, the task's commit was
  refused as a merge conflict and the task failed at once, after its validation, with retries left
  and its checks dropped. The workflow now fails a `writes_unchanged` check instead (hard, not
  fatal): before validation when the change is seen then, or when the repository refuses the
  commit. The task retries on the file's new version and keeps its checks in `task status`; the
  no-progress stop ignores the check, as it ignores `reads_unchanged`
  ([design](docs/core/consistency-model.md#commit-conflict-resolution-design)).
- **Empty messages and tool results no longer fail a provider call**: a request carried an empty
  system prompt, an empty user message, an empty text part beside an image, or an empty tool result
  as sent, and Cohere (behind the Kilo gateway) refused each with `400`, as Anthropic and Gemini
  refuse empty text blocks and parts. The OpenAI-compatible, Anthropic, and Gemini adapters now
  leave empty texts out, Gemini leaves out a turn with nothing to send, and an empty tool result is
  sent as `(no output)`. A tool call that arrives with no arguments now means none, where it failed
  the response as malformed JSON.
- **A model that answers with reasoning only no longer fails the next call**: the empty assistant
  turn it left was replayed on the next OpenAI-compatible request, and Cohere (behind the Kilo
  gateway) refused it with `400` "content items of type 'thinking' must be followed by content
  items of type 'text'", which failed a worker's attempt right after its push-back. Such a turn is
  now left out of the request, as the Anthropic adapter already did.
- **A model call no longer fails when its provider streams a burst**: an OpenAI-compatible,
  Anthropic, or Gemini stream parsed every event of one network read without yielding and sent
  each delta without waiting, so a gateway that buffered its stream and flushed more than 64
  events at once failed the call with "chat stream consumer could not keep up", however fast the
  consumer drained. On the Kilo gateway this ended 6 of 28 benchmark attempts. The stream reader now
  waits for room in the delta channel; a closed receiver still never fails the call.
- **A delegated coding task on a large file no longer spends its token budget re-sending it**: a
  worker was shown each target file whole, and every model turn re-sent it, so one 157 KB target
  cost about 42,000 tokens a turn and used up the default 200,000-token budget in five turns. A
  target above 32 KiB is now shown as a numbered outline of its definitions (or its first 200
  lines when it has fewer than ten), and the worker reads the ranges it needs with `read_file`. On
  a scripted seven-turn task on that file the attempt went from 332,021 tokens to 60,533
  ([design](docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)).
- **The TUI no longer spins in a focus-report loop in ghostty**: each focus report made the TUI
  re-send `?1004h`, which ghostty answers with another focus report, and each round forced a
  full-screen repaint. In ghostty 1.3.1 that drew about 590 frames every 5 s with the TUI idle, past
  the 60 fps cap, until the terminal fell behind and frames blocked for seconds on output, delaying
  keys and mouse events. A focus report while the TUI already counts itself focused now changes
  nothing, and a focus recapture no longer asks for focus reports again.
- **Opening a long session in the TUI draws its first frame sooner**: every line of every tool
  output, collapsed ones too, was split into graphemes before the TUI checked whether it fit its row.
  A line that fits now skips that work; on a 600-message, 1.5 MB session the first frame went from
  about 0.21 s to 0.12 s in a release build.
- **Scrolling a long TUI transcript costs less per frame**: each frame re-hashed every entry's text
  and tool output with SipHash to tell which entries changed, half of each scroll frame on a 1.5 MB
  transcript. The render key now uses a fast in-tree hasher, which hashes that transcript in about
  80 µs at `opt-level = 3` against 505 µs for SipHash.
- **Moving the mouse over the TUI chat no longer redraws every frame**: with mouse capture on, the
  terminal reports each pointer move, and each report drew a whole frame. A move that changes no
  hover target (tab, separator, toggle row, pinned prompt, version label, copy button) now draws
  nothing.
- **A split delegated task that a provider outage failed is resumed**: `run_coding_task` resumed a
  task the model provider failed (rate limited, overloaded, unreachable) only when it had not split,
  because a split task's merged sub-tasks were thought to have landed; since sub-tasks stage their
  changes, none had. A split task is now resumed the same way, after 30, 60, and 60 s, and its
  coordinator re-plans from the project as it was; one with a step that failed its checks is not
  ([provider outages](docs/agents/conversational-agent.md#provider-outages)).
- **A delegated task that wrote no file is no longer reported merged**: a worker whose model
  described its change in prose and wrote no file was committed as an empty change, ended `Merged`,
  and the chat was told its change was committed. The worker now pushes back once per attempt,
  naming its targets; an attempt that still writes nothing fails a new soft `files_written` check
  before validation, retries with that feedback, and ends `RetryExhausted`, and the chat's tool
  result is an error naming the check. A task delegated on the default `mock` provider, which
  writes nothing, now ends this way instead of merging
  ([design](docs/core/workflow.md#an-attempt-that-wrote-no-file-design)).
- **OCI isolation works under Docker**: with `[agent_shell] mode = "oci"` or `[validation] sandbox
  = "oci"`, Docker refused every container, because the mount carried a bare `rw` that only Podman
  accepts, so the daemon would not start with validation in a container and the shell never ran.
  The shell's container also ran as a root without capabilities that could not write into the
  workspace; it now runs as the workspace's owner, as build containers already did. Seen live under
  rootful Docker ([security model](docs/core/security-model.md#validation-in-a-container-design)).
- **`koteli-cli config show` says where each setting comes from**: it lists the home, shared
  project, and personal (`.koteli/koteli.local.toml`) files, names each key's level, and lists under
  "Set but not applied" what a file sets that nothing applies from it: a shared
  `allow_destructive = true`, a project file's daemon keys (the daemon reads only `~/.koteli`), and
  any personal-file key but `allow_destructive`. Before, it merged only the home and project files
  under one path, showed a shared `allow_destructive = true` as if it applied, and never showed the
  personal file. `--output json` keeps `found`, `path`, and `config` (now with `allow_destructive`
  as it applies) and adds `files`, `sources`, and `ignored`.
- **Refusals in a client's workspace reach the audit trail**: a file tool that a daemon client
  calls through `workspace.call` and that refuses a path outside the task's writable scope or one
  that is not a project path is now recorded as a `SecurityDecision` with the task and agent, and
  listed by `koteli-cli audit`, as an in-process task worker's refusal already was. Before, it
  appeared only in the tool result.
- **The TUI's `/init` help names `.koteli/`**: the command list said `/init` creates `./koteli/`.
  The README and the configuration page now state the two levels as they work: `~/.koteli/` is
  always loaded, `/init` gives a repository configuration of its own, and the first chat turn
  that may write files creates `.koteli/store/` in its directory, with or without `/init`.
- **`koteli-cli --help` names every `task` and `agent` subcommand**: the two summaries left out
  `cost`, `stats`, and `steer`.
- **Pages that described an earlier koteli** (`docs/`, `README.md`, `dev/gaps.md`): the pages were
  read against the code and corrected; no behavior changed. The architecture page, glossary,
  roadmap, and README no longer call the event journal and task state volatile, say no sandbox
  exists, call the web and GUI graphs planned, or name the CLI binary `koteli`. The TUI, GUI, and
  configuration pages no longer describe submitting tasks (`--connect`, submit forms, the `i`
  key). The worker and agent pages say a worker takes any number of writable targets and list
  `edit_file`, `check_change`, `spawn_subtask`, and `dispute_review`. `task.list` and `task.get`
  are spelled `list_tasks` and `get_task`, as the protocol spells them. The method table gains
  `chat_agent.input`, the event page's list the eight variants it lacked, the error page `Interrupted`
  and `PathRefused`, the daemon options `--repository-mode`, and the metrics table the two
  connection metrics. The project structure lists every module, the self-contained page lists
  what `kotelid` keeps under `~/.koteli/runtime/<project-hash>/`, and the README says the build
  needs a C compiler for tree-sitter. Ledger rows that named events nothing publishes
  (`CommitProposal`, `RollbackInitiated`) now say so.
- **The working-tree repository no longer follows a link outside its root**: `WorkingTreeRepository`
  read and wrote through a symbolic link to outside the working tree; it now refuses a link
  component with `PathRefused`, as the project store does. Only tool definitions used it in
  production, so no daemon turn was exposed.
- **A command behind `sudo` keeps its output in the `bash` result**: `pam_systemd` wraps a sudo
  session's output in OSC 3008 markers ended by `ESC \`, and the PTY output sanitizer stripped
  everything from the first such sequence to the last one, so the model and the saved session saw
  only the password prompt (e.g. none of `paru -Syu`'s pacman output). An OSC sequence now ends at
  its first terminator; OSC 8 hyperlink text is kept too.
- **Ignored files no longer enter a turn snapshot or a shell sandbox**: the documented default
  agent-ignore policy now applies even before a project has an `.agentignore`, and snapshot and
  `bash` materialization filter paths before reading their contents. `.git/`, `.koteli/`, `target/`,
  `node_modules/`, `.claude/`, `.direnv/`, local secrets and build output are never read, hashed,
  stored or staged; a read-only chat turn takes no snapshot at all.
- **A command keeps its output when staging is incomplete**: a build artifact that vanishes during
  reconcile, an ignored path, or a command-created symlink (including one that replaces a tracked
  file or directory) now produces a staging warning beside the command output instead of replacing
  it with `failed to stage sandbox changes`; a replacement link cannot stage a deletion.
- **The call that passes a token limit is recorded**: the tool loop returned its token-limit error
  before handing the answer to its observer, so an attempt stopped by its token budget left that
  last call out of its usage and cost (and a chat turn out of its log line).
- **`/details` also opens new thoughts and tool calls**: the command changed only the entries
  already in the tab, so a `bash` call started afterwards began folded and stayed at its four-row
  preview; the tab now keeps the choice and an entry created later follows it through completion.
- **A finished bash call keeps the end of its output**: the folded preview showed the first four
  rows, hiding the command's final lines; it now keeps the newest four rows, matching the running
  tail, and expanding still reveals the whole result.
- **Typing into a running bash call no longer quits the TUI**: a key the bash input consumed was
  returned as "quit" to the event loop, so the first letter typed at a `sudo` or `read -p` prompt
  closed koteli (exit code 0, no panic message).
- **A bash prompt no longer steals the confirmation dialog's keys or drops shifted characters**:
  while a destructive-command confirmation was open, hjkl, Tab, Esc and Enter went into the running
  call's bash input instead of the dialog; capital letters and symbols (`?`, `@`) and pasted text
  fell through into the hidden chat draft. The dialog now keeps its keys, and shifted characters
  and paste go to the bash input.
- **A command that prompts twice can be answered twice**: sending a line dropped the bash input's
  focus, so after a `sudo` password the `Proceed? [Y/n]` answer went into the chat draft, and a bare
  Enter (accept the default) was never sent. The input now stays on the call until it finishes or
  Ctrl+X detaches, and every Enter is sent.
- **A prompt that follows other output appears while it waits**: the live view coalesces output
  and flushes it on a timer, but the terminal runner never ticked it, so `[sudo] password` after
  `Sorry, try again.` (or the last lines before a pause) stayed hidden until more output came.
- **Output behind `sudo` reaches the model**: sudo's terminal relay ends lines with `\r\r\n`, and
  the output cleanup read the extra `\r` as in-place progress and erased every line, so a failed
  `paru -Syu` showed only its password prompts and hid pacman's error.
- **Repository paths are `/`-separated on Windows too**: `WorkspaceView` stored `PathBuf`
  strings verbatim, so on Windows a written file was tracked as `src\\lib.rs` instead of
  `src/lib.rs`. Paths are now normalized when stored, matching every other platform.
- **A `bash` call no longer reopens that lost update**: the shell's private copy of the
  workspace is taken without recording the versions it reads, so files the command did not touch
  keep the version the turn last read; a file the command changed is based on the bytes it was
  given, and conflicts only if it moved on after the copy.
- **A chat turn no longer erases an edit made after it read the file**: a workspace overlay now bases
  each change on the version of the file it last read from the base, not the version at its first
  write, so rewriting a file from a stale read is refused as a merge conflict and the newer content
  stays. A turn that reads the file again first edits the newer version as before.
- **`[prices]` is documented as a `~/.koteli/koteli.toml` setting**: like every daemon setting the daemon
  reads it from the home file only; the docs had said a project's file could replace it.
- **OpenAI-compatible reasoning tokens are no longer counted twice**: `completion_tokens` already includes
  them, so `LlmUsage.output_tokens` now holds the rest, as for Gemini, and sums that add reasoning to output
  stop double-counting it.
- **Streamed turns record the provider's token usage**: OpenAI-compatible streaming requests now ask for
  it (`stream_options.include_usage`), the stream is read past `finish_reason` for the usage chunk that
  follows (at most 3 s more when no `[DONE]` comes), and Groq's `x_groq.usage` is read too. Before,
  every streamed turn fell back to an estimate that ignored tool-call arguments, so a turn that only
  called a tool counted about 1–60 output tokens (seen live on inferx). The fallback now counts them.
- **Chat turns log their token usage** (`input_tokens`, `output_tokens`, `reasoning_tokens`) next to
  `elapsed_ms`.
- **A resumed worker that fails before its first turn keeps its checkpoint**: it saves the restored state
  under its own task before the first model call; before, the handed-over checkpoint was gone, so the
  next retry started over (seen live when a provider outage hit the resumed attempt at once). Its note
  now says the work was interrupted rather than that the daemon restarted.
- **`koteli-cli ask` no longer exits 5 for a failure the turn redid**: a failed task is left out when a
  later task of the turn with the same description did not fail, as a resumed retry does.
- **Rust targets that use each other's types are no longer split across workers**: the reference scan
  now resolves `crate::`, `super::`, and `self::` paths in `.rs` targets, so `use crate::parser::{Op}`
  couples a file to `parser.rs`. Before, a fresh code graph that saw no calls between the targets
  proved them independent, and a change adding an enum variant across lexer, parser, and evaluator
  ran as three workers that could not compile without each other (found in a live DeepSeek run).
- **A split task's sub-tasks share its token budget** (ADR-0013 slice AO3b;
  `koteli_core::execution_plan::split_tokens`): each sub-task used to copy the whole delegation
  budget, so a 200 000-token task split three ways could spend 600 000. The steps now divide it
  by target count (at least 16 000 tokens each, summing to the task's), and a re-plan's joined
  sub-task gets the shares of the steps it replaces. Duration and retries are unchanged.
- **A retried worker now sees why its earlier attempt failed** (`crates/agents/src/worker/context.rs`):
  the runtime recorded each rejected attempt's checks in `task.retry_feedback`, but no worker read
  it, so a retry repeated the same mistake until its budget ran out — including the independent
  review's findings, which AO7a meant to send back. Each entry now reaches the worker as untrusted
  data after its instruction. Found by the orchestration benchmark.
- **Live events reach the dashboard's agents from the snapshot** (`apps/kotelid/web/graph.js`):
  graph cards name an agent `agent-<uuid>` while events carry the bare uuid, so an agent loaded
  from `GET /api/graph` took no later step, control change, or approval, and a worker it spawned
  showed as a root. The page now keys agents by the bare uuid.
- **The TUI chat scrollbar keeps its drag and its distance** (`apps/tui/src/update/chat.rs`,
  `apps/tui/src/view/chat.rs`): a drag that starts on the scrollbar follows the pointer's row
  until release, even when the pointer leaves the one-column track, rather than stopping as
  soon as it slips off. A blank column now separates the transcript from the scrollbar, so
  text wraps one column earlier.
- **`koteli-cli trace` and `log` refuse an unknown task** (`apps/cli/src/commands/trace.rs`): a
  task id the daemon doesn't know (a typo, or another daemon's task) never sends an event, so the
  command waited forever. They now ask the daemon for the task first and fail with
  `task … not found` (exit 2), as `task status` does.
- **`koteli-cli task retry` names the new task** (`crates/client/src/client.rs`,
  `apps/cli/src/commands/task/query.rs`): a retry is a new task, and the daemon answered with its
  `new_task_id`, but `DaemonClient::retry_task` dropped it and the CLI printed only `Retry request
  sent for task <old id>`, so the retry could not be traced. The CLI now prints `Retried task
  <old> as <new>`, and its JSON adds `new_task_id`. New `DaemonClient::retry_task_as_new` returns
  the id; `retry_task` keeps its signature.
- **`koteli-cli trace` and `log` show a finished task** (`apps/cli/src/gateway/daemon.rs`,
  `apps/cli/src/commands/trace.rs`, `apps/cli/src/output/events.rs`): they subscribed at the
  live tail, so a task that had already ended printed nothing and the command waited forever. They
  now replay the task's retained events, follow live ones, and stop at the task's end; `log` no
  longer waits for the daemon to close the stream. When retention dropped the start of the
  history they begin at the oldest retained event. Model calls, worker messages, steering modes,
  and tool approvals print as one plain line each instead of a `Debug` dump (one model call
  printed its whole context manifest), and a step that repeats the reply before it prints once.
- **Token totals count each worker run once** (`crates/agents/src/worker/mod.rs`,
  `crates/core/src/runtime/outcome.rs`): the worker and then the runtime each published
  `AIThinkCompleted` for the same run, so the TUI's session token count and the usage line of a
  delegated coding task's report doubled every worker's tokens. The worker, which also publishes
  `AIThinkStarted`, is now the only publisher and attaches its final reasoning. Coordinators no
  longer report an empty 0 ms run, and `trace` prints one "thought completed" line per run.
- **A finished agent stays finished in every graph** (`crates/graph/src/lib.rs`,
  `apps/kotelid/web/graph.js`): a step, tool call, or output a worker reported after its task
  ended (a sibling's failure ends the task mid-turn) turned its card from `failed` back to
  `thinking`, `awaiting`, or `done`, and the TUI, GUI, and web panes offered steering that the
  daemon refused as `not running`. The step now joins the timeline without changing the state,
  and a settled node has no pending approval.
- **`koteli-cli trace` and `log` accept task ids again** (`apps/cli/src/gateway/daemon.rs`): the
  CLI parsed the id, printed it back as `task-<uuid>`, and subscribed with that string, which the
  daemon refused as `invalid task subscription filter: UUID parsing failed`, whichever form was
  typed. The event gateway now takes a `TaskId` and subscribes with `SubscribeFilter::task`.
- **A striped TUI table row is one band** (`apps/tui/src/render/markdown.rs`): the
  stripe stopped at each `│` between columns, leaving gaps; it now runs under the column
  separators, and only the outer borders keep the default background.
- **`tui.toml` keeps what the TUI does not own** (`apps/tui/src/app/config.rs`): saving a
  preference rewrote the file with only `[render]`, dropping every other table; it now
  replaces only its own tables, and leaves a file that does not parse unchanged. A file
  without `[render]` loads its other settings instead of falling back to defaults.
- **Emoji such as `▶️` no longer corrupt TUI rows** (`apps/tui/src/runtime.rs`,
  `apps/tui/src/runtime/width_guard.rs`):
  terminals size multi-code-point graphemes (`▶️`, keycaps, ZWJ sequences, flags)
  differently from ratatui, so a narrow terminal left a stale glyph beside them and a
  wide one shifted the rest of the row. While scrolling, ratatui's diff also printed a
  VS16 grapheme's trailing cell where the cursor happened to be, which on kitty and
  ghostty shifted the row or erased the glyph. The TUI now blanks such a grapheme's
  trailing cells before drawing it, drops the trailing cells the diff sends after it,
  and moves the cursor explicitly past it (`apps/tui/src/runtime/terminal_model.rs`
  replays frames on per-cluster and per-code-point terminals in tests).
- **TUI markdown keeps what the answer wrote** (`apps/tui/src/markdown/{mod,sanitize,table}.rs`):
  unknown inline tags render as text, so `Vec<String>` and `Option<T>` no longer lose
  their type parameter; HTML blocks such as `<div>` and `<details>` render their
  contents as markdown instead of one tag-stripped line with literal `**`; and while an
  answer streams, a table header renders as a table before its delimiter row arrives
  instead of showing raw pipes (or a heading) for a frame.
- **The TUI bounds streamed reasoning** (`apps/tui/src/model/tasks.rs`): the thinking
  buffer grew with every token and was re-rendered whole each time; it now stops at
  800 characters like the GUI's.
- **TUI and GUI input validation agree**: the TUI trims task descriptions (whitespace
  is no longer a description) and explains a rejected manual port; the GUI rejects
  port 0.
- **Session-picker titles fit their columns** (`apps/tui/src/view/chat/overlays.rs`):
  truncation counted characters, so wide (CJK, emoji) titles overflowed.
- **Task targets use core's path rule** (`crates/application/src/daemon/tasks.rs`):
  `.KOTELI/store/...` was accepted at submission and refused only at commit.
- **Daemon shutdown no longer aborts a commit halfway** (`crates/core/src/runtime/lifecycle.rs`,
  `crates/infrastructure/src/workflow.rs`): commits run detached behind a gate and
  `WorkflowDriver::quiesce` waits for them before workflow tasks are aborted, so a
  stop can no longer leave originals in backups and an interrupted transaction that
  blocks the next start.
- **`auto_compact_threshold` now sets the daemon's context warning** (`crates/core/src/tool_loop.rs`,
  `crates/application/src/daemon/chat/agent.rs`): the tool loop warned at a hard-coded 80%.
- **Task states colour and count correctly in the GUI and TUI** (`crates/protocol/src/task.rs`):
  clients matched lowercase literals the daemon never sends; `TaskStateCategory` maps
  every `TaskState` once.
- **A completion carrying an error renders as a failure** (`crates/shared/src/event.rs`).
- **CLI confirmation hint reads `[y/N]`**, matching the blank-answer-denies default.
- **The TUI no longer overwrites an unparsable `koteli.toml`** when saving `allow_destructive`.
- **`WorkingTreeRepository` returns `LockPoisoned` instead of panicking** on a poisoned lock.
- **Automatic compaction no longer repeats before every turn** (`apps/tui/src/model/chat/mod.rs`):
  it cut history to the manual target of half the window, which sits just
  under the lowest threshold (51%), so the next request was over the trigger
  again. It now cuts to half its trigger, less the request's fixed part and
  the summary budget, and runs only when the result leaves room for another
  turn. While only one turn exists it waits; when the system prompt and
  tools take so much of the window that compacting cannot help, it says so
  once per tab instead of compacting on every turn. `/compact` keeps its
  half-window target. The TUI estimate was not the cause, as first recorded.
- **Daemon tasks that create a file start again** (`crates/infrastructure/src/repository/`):
  `FilesystemRepository` and `WorkingTreeRepository` reported reading a
  missing file as an I/O error rather than `FileNotFound`, so a worker could
  not tell a target it may create from a broken read, and every project-mode
  task creating a new file failed before its worker started.
- **Chat learns the daemon's context window on connect** (`apps/tui/src/app/chat/session.rs`):
  chat is the start page, so its tab is built before the first connection
  and knew no context window; the context gauge showed `?` and automatic
  compaction never ran, even after `/compact auto`. Connecting now applies
  the agent profile's window and the daemon's auto-compaction defaults; a
  tab's own `/compact auto` choice still wins.
- **ConPTY acceptance scenarios match the chat-first TUI** (`apps/tui/tests/`):
  they start on chat, reach tasks with `/tasks`, and quit with `/quit` or
  `q`. The TUI under test is isolated through `HOME`/`USERPROFILE`, which
  configuration now reads, instead of the app-data variables it no longer
  does.

### Security
- **The project's `.agentignore` holds in every folder of it**: a turn started below the project's root
  loaded only that folder's ignore files, so `koteli-cli ask` in `sub/` read `sub/private.txt`, which the
  root's `.agentignore` hides, and the file's content was kept in koteli's snapshots for `/undo`. The
  project's rules now hold for the turn's file tools, searches, agents, and snapshots, for the check that
  asks before a command names a hidden path, for what a container is given, and for the TUI's `@` and
  sidebar. A folder's own `.agentignore` can hide more, and no longer shows what the project hides. A
  folder the project hides itself, as a git worktree under `.claude/`, keeps only its own rules. The project
  is the folder that `kotelid`, or a plain `koteli-cli chat`, was started in (I-104 S2, T-481).
- **Started in a subfolder, koteli keeps hidden what the git repository's `.agentignore` hides**: a plain
  `koteli-cli chat` and a `kotelid` take the folder they start in for the project, so they read files that
  the rules at the repository's top hide. Those rules now hold there too, and only hide: a `!` line of theirs
  shows nothing that was hidden before. A git worktree and a nested repository follow their own top
  (I-104 S5, T-484).
- **A `!` line in `.gitignore` no longer puts a hidden file in the `/undo` snapshots**: Git heeds
  `.gitignore` over the rules koteli gives it, so in a project whose `.gitignore` lists what is allowed
  (`*`, `!*.txt`), files that `.agentignore` hides were recorded under `~/.koteli/runtime/`. Each new file
  is now checked against the hidden-file rules themselves, and what was recorded is dropped at the daemon's
  next start (I-104 S5, T-484).
- **An `.agentignore` rule with braces holds for the `/undo` snapshots too**: `secret.{txt,md}` hid both files
  from a turn's tools, but Git, which records the snapshots, reads braces as plain characters, so their
  content was kept under `~/.koteli/runtime/`. It is no longer recorded, and what was is dropped at the
  daemon's next start (I-104 S5, T-484).
- **A command naming a hidden path is asked first (I-098 S4b)**: on the host, a `bash` command one
  of whose words names a path the agent policy hides, or `.git/` (`cat .env`, `ls target`), opens
  the confirmation, as does a `[[command_tool]]` whose values name one, even one declared
  `destructive = false`; `koteli-cli ask` without `--yes` denies it. It is a usability guard: a
  command can still read a hidden file without naming it, and `mode = "oci"` is the confinement.
- **Delegated checks can run in a Firecracker microVM (I-058 S3)**: `[validation] sandbox =
  "firecracker"` with a `[firecracker]` kernel and rootfs runs each cargo check in a fresh microVM,
  reading its result from the console; the daemon refuses to start, naming what is missing (the
  binary, `/dev/kvm`, the kernel, the rootfs), and never falls back to the host. Not yet seen on a
  host with KVM.
- **Each worker's grants are signed by the daemon's node and checked before every write (I-058
  S2)**: the daemon keeps a node identity (`~/.koteli/node.json`, and `node.key`, mode 0600) and
  signs the capability grants it compiles for each worker; an edited, foreign, expired, or
  misplaced grant allows nothing. The task's host-run checks get the grant as `KOTELI_GRANT`
  (redacted from their output), `koteli-cli grant check <token>` says whether one is valid and
  why not, and `koteli-cli status` shows the node.

- **Daemon clients authenticate** (`apps/kotelid/src/auth.rs`,
  `crates/client/src/client.rs`): each daemon start writes a 256-bit token
  to `~/.koteli/auth/<tcp-port>.token`, readable by the daemon's user only
  and removed when the daemon stops. Every TCP connection must send
  `authenticate { token }` first; anything else is refused with
  `permission_denied` and closed. Every HTTP route needs the token as a
  bearer token or the `koteli_session` cookie, which a `koteli dashboard`
  link sets (`HttpOnly`, `SameSite=Strict`). `koteli-client` reads the token
  by port for every socket it opens, so the CLI, TUI, and GUI authenticate
  on their own. Clients from before this change are refused. The token is
  never written to a project's `.koteli` or into `daemon.json`, and is
  redacted from debug output. Adds the `getrandom` dependency. See
  `docs/adr/0009-authenticated-daemon-clients.md`.
- **The HTTP API serves only its own origin** (`apps/kotelid/src/http.rs`):
  the loopback listener answered every origin with permissive CORS, so any web
  page open in a browser could submit or retry tasks — whose validation runs
  model-written code — and read the event stream. A request is now refused
  with `403` and `permission_denied` when its `Host` is not a loopback address
  (defeating DNS rebinding) or when it carries an `Origin` other than
  `http://<Host>` (including body-less `cancel`/`retry` POSTs, which need no
  preflight). No CORS headers are sent, and the `tower-http` dependency is
  gone. The dashboard, the CLI, and other clients that send no `Origin` are
  unaffected.

## [0.1.0] — 2026-07-26

### Compatibility release

- Completed the package-by-package ownership refactor across all 12 workspace
  packages: core ports/runtime, protocol framing and DTOs, infrastructure
  adapters, agent behavior, application services, client discovery, and thin
  CLI/daemon/TUI/GUI adapters.
- Added a generated `cargo metadata` dependency graph and source-level
  boundary enforcement for dependency direction, bounded UI/chat flows, GUI
  purity, and experimental semantic isolation.
- Added repository-wide local Markdown-link verification, four repeatable
  Criterion benchmark groups, and a documented Windows release/binary-size
  baseline.
- Rewrote required architecture/operations/quality documentation against the
  final code and marked remaining MCP, memory, semantic locking, model routing,
  distributed, and richer observability work as Future.
- Added the consolidated
  `docs/migrations/phase-12-compatibility-release.md` guide covering Rust
  paths, `RuntimeHandle`, exact-workspace validation, protocol version 1,
  endpoint schema 1, mock-default strict configuration, and TUI session schema
  1.
- Recorded reproducible Phase 0/12 evidence against baseline commit
  `fb0b4738b914d0acf8aa97910e83a906630371c7`: paired Criterion results,
  release binary sizes, retained daemon memory, package/source counts, and
  stable line/function/region coverage. Transactional session persistence
  costs above 10% are explicitly accepted as the cost of durable recovery and
  archive preservation.
- Breaking Rust API changes are intentional for 0.1.0. Versionless protocol
  envelopes, legacy endpoint files, and legacy TUI sessions remain readable;
  malformed/future schemas fail explicitly. Back up `.koteli/session/` before
  upgrading when downgrade may be required.
- The Cargo package remains `koteli-cli`; its installed executable is now
  explicitly named `koteli`.

### Added
- **Phase 11 GUI isolation** (`apps/gui/src/{model,gateway,app,views}.rs`):
  Added a GPUI-independent reducer/model and fakeable active-client gateway;
  bounded event forwarding to 256 items, retained event history to 200 lines,
  and reasoning retention to 800 characters; unified Unicode-safe text
  editing; rejected stale connections; and surfaced connection/task failures.
- **Phase 11 semantic quarantine** (`crates/semantic`): Added the
  non-publishable experimental crate to workspace validation, retained only
  real in-memory graph/table behavior, replaced parser/index/cache false
  successes with explicit `NotImplemented` errors, and prohibited production
  dependencies.
- **Phase 11 verification**: Added 10 GUI reducer/gateway tests and 6 semantic
  contract tests. The checkpoint passes 640 workspace tests across 32 suites
  with 3 ignored terminal scenarios, all-target checks, strict Clippy,
  dependency/source boundaries, formatting, and diff hygiene.
- **Phase 11 migration documentation**
  (`docs/migrations/phase-11-gui-semantic-quarantine.md`): Documented
  ownership, bounds, error behavior, breaking internal APIs, compatibility,
  and verification evidence.
- **Phase 10 TUI state/effect checkpoint** (`apps/tui/src/{app,state,update}`):
  Grouped connection, task, chat, session, overlay, shell, and render state;
  routed disconnected/manual/task/submit input through a tested
  `Action -> reducer -> Effect` seam; and surfaced typed daemon command
  failures.
- **Owned bounded TUI services** (`apps/tui/src/{daemon,shell,supervisor.rs}`):
  Added a bounded daemon command/result service, abort-on-drop connection and
  compaction tasks, retained PTY workers, bounded shell input, and explicit
  disconnect/backpressure reporting.
- **Versioned transactional TUI sessions** (`apps/tui/src/session/`): Added
  version-1 index/message/archive formats, legacy fixtures and dual reads,
  multi-file append/compaction transactions, Windows write-through atomic
  replacement, and deterministic startup replay/cleanup.
- **TUI prototype removal** (`apps/tui/src/compaction/`): Removed the uncalled
  crusher/router/CCR/offload/auto-tune/progressive/skeleton family and the
  unused learning log while retaining the tested production compaction path.
- **Bounded cross-package chat delivery** (`crates/{core,agents,application,
  client,infrastructure}`, `apps/{cli,tui}`): Replaced unbounded chat-event and
  provider-stream APIs with 256-item event and 64-item stream channels.
  Synchronous provider parsers now report saturation and tolerate a closed
  presentation receiver without losing the final RPC result.
- **TUI render/domain boundary** (`apps/tui/src/{app,model,view,shell}`):
  Moved transcript/tool caches, overlay/input/detail geometry, tab/pane hit
  areas, and hover state into `RenderState`; added immutable session catalogs
  and shell render snapshots; moved theme and `/init` I/O to executable/app
  composition.
- **Phase 10 migration documentation**
  (`docs/migrations/phase-10-tui-state-persistence.md`): Documented state and
  service ownership, bounded chat APIs, render snapshots, session
  migration/recovery, breaking Rust APIs, compatibility, verification, and
  the signed-off Windows terminal matrix.
- **Windows terminal acceptance matrix**
  (`apps/tui/tests/terminal_acceptance.rs`): Added three ignored ConPTY
  scenarios covering discovery/manual input/reconnect, task/graph lifecycle,
  positive cancellation and retry, chat streaming/interruption/destructive
  confirmation, sessions, manual and automatic compaction, embedded
  PowerShell, resize/theme behavior, and alternate-screen restoration. Tests
  use isolated projects and Windows app-data, unique loopback ports, an
  explicit Windows PowerShell executable, real `kotelid`, and controlled local
  providers without external credentials.
- **Phase 10 checkpoint verification**: 253 focused TUI tests and 624
  workspace tests across 26 suites, 3 explicitly selected Windows acceptance
  scenarios, all-target compilation, strict Clippy, expanded
  dependency/render/I/O/channel boundaries, formatting, and diff hygiene pass.
- **Phase 9 CLI application adapters** (`apps/cli/src/{lib,error,gateway}.rs`,
  `apps/cli/src/commands/`): Added a library-backed binary boundary, fakeable
  task/chat/status/agent/event gateways, application-owned self-contained
  bootstrap, and one connected/local task submission/wait/render use case.
- **CLI output and exit contracts** (`apps/cli/src/output/format.rs`): Added
  global `--output text|json`, NDJSON trace/log streams, API-key-safe config
  JSON, and stable exit statuses for internal, invalid, unavailable,
  unsupported, and operation-failed outcomes.
- **CLI contract coverage** (`apps/cli/src/help_snapshot.txt`,
  `apps/cli/tests/binary_smoke.rs`): Added parser/help snapshots,
  deterministic render tests, fake-gateway use-case tests, config conformance,
  typed error mapping tests, and real-binary smoke tests.
- **Typed daemon rejection propagation** (`crates/client`): Coded response
  failures now retain `ProtocolErrorCode` so presentation adapters do not
  classify daemon invalid/not-found responses as internal bugs.
- **Phase 9 migration documentation**
  (`docs/migrations/phase-9-cli-adapters.md`): Documented gateway ownership,
  shared task flow, config precedence, text/JSON contracts, exit statuses, and
  intentionally broken placeholder-success behavior.
- **Phase 9 verification**: Dependency/source rules, formatting, workspace
  all-target compilation, strict Clippy, 602 workspace tests across 16 suites,
  focused client/CLI and binary smoke tests, and diff hygiene pass on the
  current Windows toolchain.
- **Phase 8 typed client and discovery** (`crates/client/src/`,
  `crates/protocol/src/status.rs`): Added complete `DaemonEndpoint` identity,
  deterministic project/user/default discovery reports, strict typed
  protocol-violation errors, disconnect checkpoints, same-endpoint reconnect,
  and explicit post-gap resume checkpoints.
- **Diagnostic endpoint records** (`crates/client/src/discovery.rs`,
  `apps/kotelid/src/server.rs`): Endpoint files now record the actual bound
  host/port, endpoint and RPC versions, PID/version, opaque instance ID,
  startup time, and project root. Writes atomically replace the destination;
  cleanup preserves replacement instances.
- **Phase 8 migration documentation**
  (`docs/migrations/phase-8-typed-client-discovery.md`): Documented Rust API
  mappings, JSON compatibility, discovery order and platform paths, strict
  framing failures, and the disconnect-versus-gap recovery contract.
- **Phase 8 verification**: Dependency/source rules, formatting, workspace
  all-target compilation, strict Clippy, 555 workspace tests, 274 focused
  client/daemon/TUI tests, changed-document link checks, separate `koteli-gui`
  check, and diff hygiene pass on the current Windows toolchain.
- **Phase 7 daemon application services**
  (`crates/application/src/daemon/`): Added application-owned configuration,
  runtime bootstrap, provider health, and typed task/agent/chat/event/status
  services behind one immutable `DaemonApplication`.
- **Cursor-recoverable daemon subscriptions**
  (`crates/core/src/event.rs`, `crates/application/src/daemon/events.rs`,
  `crates/protocol`, `crates/client`): Added bounded journal cursors,
  subscribe-before-replay de-duplication, retained-history lag recovery,
  explicit terminal gap frames, resumable client subscriptions, and
  `ClientError::EventGap`.
- **Phase 7 controller and shutdown coverage** (`apps/kotelid/src/`): Added
  TCP/HTTP typed-use-case conformance, acknowledgement ordering, stable error
  mapping, and open TCP/SSE connection shutdown tests.
- **Phase 7 migration documentation**
  (`docs/migrations/phase-7-daemon-application.md`): Documented removed
  daemon-local APIs, HTTP/SSE changes, cursor/gap resynchronization,
  configuration precedence/defaults, and lifecycle ownership.
- **Phase 7 verification**: Dependency/source rules, formatting, workspace
  all-target compilation, strict Clippy, 504 workspace tests, 55 focused
  application/daemon/client tests, the separate `koteli-gui` check, and diff
  hygiene pass on the current Windows toolchain.
- **Phase 6 validated agent behavior construction**
  (`crates/agents/src/worker/`, `crates/application/src/agent/`):
  Added agent-owned `CodeBehaviorFactory`, immutable `WorkerContext`,
  explicit `CodeWorkerInput`/`CodeModelContext`, application-owned profile
  resolution, backend registry/health tracking, repository scoping, and
  one-shot runtime installation.
- **Reliable coordinator child lifecycle** (`crates/agents/src/coordinator.rs`,
  `crates/core/src/runtime.rs`, `crates/core/src/scheduler.rs`):
  Added owner-validated child submission, runtime-snapshot reconciliation,
  fail-fast sibling cancellation, cleanup for partial/query/shutdown failures,
  and scheduler-capacity yielding while a coordinator waits.
- **Phase 6 migration documentation**
  (`docs/migrations/phase-6-agent-behaviors.md`): Documented the removed
  worker/factory APIs, typed replacement inputs and errors, coordinator
  semantics, resource bounds, and unchanged wire/provider/tool contracts.
- **Phase 6 verification**: Dependency/source rules, formatting, workspace
  all-target compilation, strict Clippy, 488 workspace tests, the separate
  `koteli-gui` check, and diff hygiene pass on the current Windows toolchain.
- **Phase 5 cohesive infrastructure adapters**
  (`crates/infrastructure/src/{model,repository,tools,test_support}`):
  Reorganized model/provider, repository/store, project tool, and test-fake
  code by responsibility; provider wire DTOs are private and test fakes are
  compiled only for tests.
- **Bounded adapter resources** (`crates/infrastructure/src/process.rs`,
  `crates/infrastructure/src/model/`): Subprocess stdout/stderr, provider
  bodies, accumulated streams, and SSE events now have explicit limits with
  typed overflow/timeout behavior.
- **Secret-safe debug formatting** (`crates/core/src/agent.rs`,
  `crates/infrastructure/src/model/secret.rs`): Provider backend secrets and
  process-local agent profile API keys are redacted from debug/display output.
- **Phase 5 migration documentation**
  (`docs/migrations/phase-5-infrastructure-adapters.md`): Documented removed
  Rust paths, production type renames, retained serialized/provider selector
  spellings, validation status changes, limits, and fault coverage.
- **Phase 4 versioned protocol contracts** (`crates/protocol`,
  `crates/shared/src/protocol/`): Split the public contract into focused DTO
  modules, added envelope versions and stable response error codes, checked-in
  legacy/current compatibility fixtures, and enforced typed RPC method usage.
- **Explicit chat boundary conversion**
  (`crates/application/src/protocol_conversion.rs`): Added lossless conversion
  between daemon wire chat DTOs and the single core-owned conversation model.
- **Phase 4 migration documentation**
  (`docs/migrations/phase-4-protocol-decomposition.md`): Documented version
  negotiation, Rust path changes, removed secret-bearing fields, compatibility
  reads, and fixture coverage.
- **Phase 3 package skeleton** (`crates/protocol`, `crates/application`):
  Added a neutral daemon frame codec and typed `RpcMethod`, plus an
  application-composition crate for provider/agent/tool assembly.
- **Enforced dependency boundaries**
  (`scripts/check_dependency_boundaries.py`, `.github/workflows/rust.yml`):
  CI now derives reusable-crate edges from `cargo metadata` and checks the
  symbol-level daemon framing, agent/infrastructure, client/protocol, and TUI
  presentation boundaries.
- **Phase 3 migration and current package documentation**
  (`docs/migrations/phase-3-package-skeleton.md`,
  `docs/architecture/project-structure.md`): Documented changed Rust paths,
  compatibility bridges, the checked-in dependency graph, and remaining
  Phase 4/6 decomposition work.
- **Exact workspace validation contract** (`crates/core/src/validation.rs`,
  `crates/infrastructure/src/validation.rs`): Added `WorkspaceView`,
  `ValidationStatus::{Passed, Failed, Skipped}`, isolated overlay
  materialization, required original hashes, and validated-byte hash binding.
- **Shared project path and process boundaries**
  (`crates/infrastructure/src/project_path.rs`,
  `crates/infrastructure/src/process.rs`): Added canonical project resolution,
  portable logical path validation, link/reparse and internal-store rejection,
  structured process calls, explicit `CommandPolicy`, timeout caps, and
  path-bearing argument checks.
- **Phase 2 migration and current-state security documentation**
  (`docs/migrations/phase-2-workspace-security.md`, `docs/core/`,
  `docs/agents/conversational-agent.md`): Documented API moves, behavior
  breaks, transaction recovery, and the absence of an OS sandbox.
- **Reliable runtime outcome path** (`crates/core/src/runtime.rs`): Worker
  completion now reaches the runtime over a reliable internal channel; event
  broadcast remains observational and cannot determine task correctness.
- **Isolated worker repositories** (`crates/infrastructure/src/repository.rs`, `crates/agents/src/`): Worker writes now stay in a per-worker overlay until the validation/workflow pipeline commits the resulting changes. Modified files carry their original content hash for optimistic conflict detection.
- **Fallible repository/runtime initialization** (`crates/infrastructure/src/fs_repo/`, `apps/kotelid/`): Added `try_new`, `try_create`, and `try_bootstrap_runtime` paths so application startup reports typed initialization errors while retaining the existing constructors for API compatibility.
- **Repository security regression coverage**: Added tests for path traversal, forged rollback snapshots, scoped rollback, internal-store exclusion, transactional preflight, worker isolation, capability enforcement, bounded subscribers, malformed task input, and credential redaction.
- **TUI session deletion control** (`apps/tui/src/update/chat/session_picker.rs`): The session picker now supports `d` on the selected session, followed by a `y`/`n` confirmation dialog. Deleting the active session clears the chat into a blank unsaved state.
- **Code-worker refactor design doc** (`docs/agents/worker-agent.md`): Documents the split between shared tool-loop control, repository-backed worker tools, validated immutable context assembly, runtime event reporting, and deterministic output/change tracking.
- **Shared tool loop** (`crates/core/src/tool_loop.rs`): Added reusable turn control for `ChatBackend` + `Tool` execution, including token accounting, assistant tool-call messages, unknown-tool handling, max-turn handling, and observer hooks.
- **Repository-backed worker tools** (`crates/agents/src/repository_tools.rs`): Added reusable `read_file`, `write_file`, `search_files`, and `grep_code` tools backed by the `Repository` trait and task writable paths.
- **Code-worker tests** (`crates/agents/src/worker/tests.rs`): Added coverage for validated task shapes, text responses, tool calls, permission-specific context/catalogs, write-scope denial, unknown tools, provider failures, resource limits, deterministic latency, and output change tracking.

### Changed
- Chat backend, sampling backend, client stream, daemon forwarding, and agent
  event Rust APIs now use bounded Tokio senders/receivers. Consumers that may
  exceed channel capacity must receive concurrently.
- TUI compaction persistence now accepts `CompactionWrite`; theme imports move
  from `crate::view::theme` to `crate::theme`; spatial focus receives pane
  geometry explicitly.
- TUI session writes use version-1 index/message/archive envelopes. Legacy
  formats migrate automatically, but older binaries cannot read new session
  files after downgrade.
- `DaemonClient` now retains the endpoint that completed its handshake and
  reuses it for request, chat, and subscription connections. TUI chat and GUI
  subscriptions preserve the connected endpoint instead of reconstructing a
  loopback address from a port.
- Client RPCs use typed protocol parameters/results and fail immediately on
  response, chat-delta, or subscription ID mismatch; wrong frame shapes,
  unsupported versions, missing/invalid results, malformed/oversized frames,
  and early disconnects are explicit errors rather than skipped responses.
- Daemon discovery now tries nearest project records through parent records,
  then user-wide state, then `127.0.0.1:42137`. Malformed/unreadable records
  are diagnostic and do not hide lower-precedence candidates; duplicate
  host/port pairs keep their highest-precedence source.
- **Thin daemon transports and owned lifecycle** (`apps/kotelid/src/`): Replaced
  exposed runtime/config/provider/subscriber state with
  `Arc<DaemonApplication>`, split TCP responsibilities into focused modules,
  made HTTP return the same task/status DTOs, and supervise every
  listener/connection/runtime task with graceful and abort-and-join deadlines.
- **Daemon configuration behavior** (`crates/application/src/daemon/config.rs`,
  `apps/kotelid/src/config.rs`): The provider now defaults to offline `mock`;
  malformed or unknown TOML is a startup error; CLI/file/environment
  precedence and loopback HTTP-always-on behavior are explicit.
- **HTTP event contract** (`apps/kotelid/src/http.rs`,
  `apps/kotelid/web/index.html`): SSE IDs now use journal cursors, event data is a
  protocol `EventFrame`, and terminal gaps trigger snapshot refresh and cursor
  resubscription.
- Agent behavior and application composition now have separate contracts:
  `CodeWorkerAgent` consumes only a complete immutable context, while
  `ApplicationBehaviorFactory` owns profile/provider resolution, backend
  caching/health, concrete repository capability composition, and coordinator
  routing.
- Coordinator correctness now uses runtime task snapshots rather than
  observation-event delivery. Multi-file tasks remain visible as running
  while yielding their execution slot to one-writable-path children.
- Production implementations are named by behavior:
  `InMemoryRepository`, `BaselineValidationPipeline`,
  `TransactionalWorkflowDriver`, and `OfflineBackend`. The compatible provider
  selector string remains `mock`.
- Historical infrastructure paths `llm`, `chat`, `chat_tools`, `fs_repo`,
  `sandbox`, and the standalone `capability` module are replaced by `model`,
  `tools`, and the cohesive `repository` hierarchy. `SandboxConfig` is now
  `RepositoryStoreConfig`; the TOML section remains `[sandbox]`.
- `BaselineValidationPipeline` binds proposed hashes but reports unavailable
  external checks as `Skipped` instead of claiming they passed.
- Transport consumers now import DTOs through `koteli-protocol`; core, agents,
  infrastructure, application internals, and executable adapters no longer
  import `koteli_shared::protocol` directly.
- `ProviderStatus`, `DaemonStatusResult`, and `AgentProfileEntry` no longer
  represent provider endpoints, credentials, sampling temperature, or private
  prompt text. Legacy JSON keys are discarded on read and cannot be re-encoded.
- Provider-neutral sampling conversations, responses, context preparation, and
  token estimation are canonically owned by `koteli-core`; infrastructure
  exposes them only through its `model` adapter surface while provider JSON
  stays private.
- Application behavior composition, chat tool-catalog composition, and
  local/daemon child task tools moved to `koteli-application`. `koteli-agents`
  now depends only on core/shared ports, and infrastructure no longer depends
  on the client.
- Client and daemon framing now use `koteli-protocol` independently. The client
  interprets responses through its private strict connection module.
- TUI repository mention traversal/attachment reads moved from chat model code
  to application composition, and CLI/TUI terminal animations are now
  executable-local presentation state rather than infrastructure.
- Repository, validation, and workflow ports are now owned by `koteli-core`;
  infrastructure retains compatibility re-exports while concrete adapters stay
  in infrastructure.
- `ToolPermissions` adds `execute` with a backward-compatible serialized
  default of `false`.
- `run_command` now accepts `{ program, args, workdir, timeout_secs }` and an
  explicit `CommandPolicy`; shell command strings and the boolean constructor
  are removed.
- Search and grep results are project-relative rather than absolute.
- Filesystem proposals are normalized and validated when proposed, before any
  commit preflight or mutation.
- **Repository transactions and storage integrity** (`crates/infrastructure/src/fs_repo/`, `crates/infrastructure/src/sandbox/`): Commits, snapshot application, and rollback now stage changes before mutation, preserve recoverable backups, serialize conflicting filesystem operations, and recover originals when installation or commit logging fails. Content-addressed blob/tree IDs and loaded hashes are validated, and store writes use unique atomic temporary files.
- **Cancellation and subscriber backpressure** (`crates/core/src/`, `crates/shared/src/task.rs`, `apps/kotelid/`): Explicit cancellation is accepted from every non-final task state, removes queued work, sends shutdown to running/coordinator agents, cascades to coordinator-owned sub-tasks, and is serialized against the commit boundary. Slow or disconnected event subscribers are removed instead of accumulating dropped events, and malformed subscription filters are rejected.
- **Task request validation** (`apps/kotelid/src/task_service.rs`): Task parameters now reject malformed, oversized, escaping, or internal-store targets instead of silently filtering values; `retry_limit` is applied to the task budget and task listings are deterministic.
- **Development tracking** (`dev/tasks.md`, `dev/progress.md`, `dev/status.md`, `docs/INDEX.md`): Updated T-027 and current package documentation for the file-scoped `CodeWorkerAgent` contract and Phase 6 verification gate.
- **Code-worker implementation** (`crates/agents/src/worker/`): Replaced the large legacy mock-worker module with `CodeWorkerAgent`, split into validated context assembly, an injected backend adapter, event observer, clock, repository tools, and deterministic change tracking. No generic worker compatibility alias remains.
- **Conversational agent loop** (`crates/core/src/chat.rs`): Migrated chat processing onto the shared tool loop while preserving chat events and destructive-tool confirmation behavior.

### Fixed
- **Endpoint and subscription drift**: Non-default-host clients now open every
  subscription and TUI chat connection against that host. Subscription close
  queues frames received before acknowledgement, reconnect resumes from the
  next undelivered cursor, and post-gap recovery resumes only after snapshot
  refresh from `gap.next_cursor`.
- **Coordinator hangs and orphaned child work**: Child completion no longer
  depends on lossless broadcast events. Failed children cancel unfinished
  siblings; partial submission, missing/incomplete snapshots, query errors,
  and parent shutdown cancel every submitted child; a concurrency limit of
  one no longer deadlocks multi-file execution.
- **Silent profile fallback and incomplete worker inputs**: Unknown named
  profiles now return `ProfileResolutionError::UnknownProfile`, and malformed
  code-worker task shapes fail with `CodeWorkerBuildError` before any provider
  call.
- **Truncated protocol headers and response serialization**: A partial frame
  length prefix is now a protocol I/O failure rather than clean EOF. Daemon
  response serialization failures produce an explicit internal error response
  instead of plausible JSON `null`, and stream/forwarder shutdown results are
  observed and logged.
- **Validation of the wrong checkout**: Cargo checks now run against a
  materialized create/modify/delete overlay, and workflow refuses to commit
  bytes that differ from the validated hashes.
- **Interactive I/O capability escapes**: Chat/TUI/repository/search/grep,
  prompt/ignore-file, snapshot/tree, and process-workdir paths now share the
  canonical project boundary. Read-only/no-execute profiles no longer receive
  write, child-task, or process tools.
- **Multi-file partial installation**: Filesystem commit/rollback preserves all
  affected originals and restores them after an ordinary mid-install failure.
  Repository startup reports and retains interrupted transaction residue.
- **Misleading validation success without Cargo**: Required unavailable checks
  fail closed; optional unavailable or disabled checks are explicitly
  `Skipped`.
- **Repository boundary escapes and destructive rollback**: Repository paths now reject absolute paths, parent traversal, symbolic-link traversal, root-as-file access, and `.koteli/store`; full snapshots exclude the internal store. Rollback trusts repository-owned snapshot metadata and only removes newly introduced files inside the original snapshot scope.
- **Capability deny-default bypass** (`crates/application/src/agent/repository_scope.rs`, `crates/infrastructure/src/repository/capability.rs`): Empty capability sets no longer unwrap to unrestricted repository access. Change proposals are checked per action and can only be committed by the enforcer that authorized them.
- **Credential exposure over daemon RPC** (`crates/shared/src/protocol.rs`, `apps/kotelid/`, `apps/tui/`): Resolved daemon/profile API keys are no longer serialized to clients; local TUI provider setup resolves credentials from local configuration or environment variables.
- **Daemon/runtime cleanup and response consistency**: Task detail kinds no longer contain debug quotes, missing task cancellation returns a not-found error, agent mailboxes no longer leak after task completion/cancellation, connection-owned subscriptions are unregistered on disconnect, retained-history lag is recovered or reported explicitly, and response write failures close the connection cleanly.

### Removed
- Removed the client-local `transport.rs`, `send_frame_tcp`,
  `send_frame_raw`, `recv_frame_stream`, and catch-all
  `UnexpectedResponse` contract. Framing is owned by `koteli-protocol`; the
  deprecated `DaemonInfo` and old port-oriented discovery function names
  remain one-release migration aliases.
- Removed daemon-local `task_service`, `provider_health`,
  `runtime_bootstrap`, and `subscriber` modules. Their responsibilities now
  belong to `koteli-application::daemon`; see the Phase 7 migration guide.
- Removed the misleading `koteli_agents::WorkerAgent` and
  `koteli_application::AppBehaviorFactory` APIs, the
  `WorkerAgent::new_with_prepared_repository` constructor, and the mutable
  `set_runtime(runtime, event_bus)` replacement path. See the Phase 6
  migration guide for the breaking Rust API mapping.
- Removed the unused `koteli_agents::MockWorkerAgent` compatibility alias and the
  misplaced public `koteli_infrastructure::thinking` presentation module.
- Removed tracked but uncompiled `learn_add`, `learn_search`, and
  `learn_consolidate` tool implementations. Historical TUI rendering for those
  persisted tool names remains.

## [0.0.10] — 2026-05-16

### Fixed
- **`DaemonConfig` missing `llm_api_key` field** (`apps/kotelid/src/config.rs`): The `DaemonConfig` struct did not include `llm_api_key: Option<String>`, so writing `llm_api_key = "..."` in `koteli.toml` was silently ignored by serde (unknown field dropped). Added the field and merged it into the brain creation chain: `cli.llm_api_key.or(file_config.llm_api_key)`.
- **3 dead-code config fields never merged** (`apps/kotelid/src/config.rs`): `port`, `workers`, `llm_temperature` were parsed from `koteli.toml` but never applied — CLI defaults always won. Changed to `file_config.{field}.unwrap_or(cli.{field})` so koteli.toml values take effect. Removed all `#[allow(dead_code)]` annotations.
- **`llm_provider` merge logic fragile** (`apps/kotelid/src/main.rs`): Used `if cli.llm_provider == "mock" && file_config.llm_provider.is_some()` heuristic that couldn't distinguish clap's default from explicit `--llm-provider mock`. Changed `Cli.llm_provider` from `String` with `default_value = "mock"` to `Option<String>`, merge: `cli.llm_provider.or(file_config.llm_provider).unwrap_or("mock")`.
- **All 4 provider paths silently accept empty API keys** (`apps/kotelid/src/main.rs`): `opencode`, `anthropic`, `gemini`, and the generic `OpenAiCompatibleBrain` path all used `resolve_api_key(...).unwrap_or_default()` — empty string → no `Authorization` header → 401 at runtime. Changed to `ok_or_else(|| anyhow!("...Provide --llm-api-key, set {PROVIDER}_API_KEY..."))?` — fails at daemon startup with a clear error message. Matches CLI behavior from `init.rs`.
- **Empty string `Some("")` bypasses key resolution** (`apps/kotelid/src/main.rs`, `apps/cli/src/commands/init.rs`): `KOTELI_LLM_API_KEY=""` env or `llm_api_key = ""` in koteli.toml produced `Some("")`. `resolve_api_key` checked `cli_key.or_else(...)` where `cli_key` was `Some`, so the `.filter(|k| !k.is_empty())` inside the closure never ran. Added `.filter(|k| !k.is_empty())` on `cli_key` before `.or_else()` in all 3 resolve functions (daemon `resolve_api_key`, CLI `resolve_api_key`, CLI `resolve_opencode_key`).
- **`DaemonConfig::load` signature**: Changed `&PathBuf` to `&Path` (idiomatic, accepts both `&PathBuf` and `&Path`).

### Added
- **Auto-generated config template** (`apps/kotelid/src/main.rs`): `generate_config_template()` writes a commented-out `.koteli/koteli.toml` on daemon first start — all fields documented, never overwrites existing file. Users discover available options without reading source.
- **`opencode-zen` provider preset**: Base URL `https://opencode.ai/zen/v1`, model `big-pickle`. Added to daemon and CLI `PROVIDER_PRESETS`, config template, and `--llm-provider` help text. Uses standard `OpenAiCompatibleBrain` — any `OPENCODE_ZEN_API_KEY` env var or `llm_api_key` in koteli.toml works.

### Changed
- **`PROVIDER_PRESETS` destructuring** (`apps/kotelid/src/main.rs`): Changed from tuple destructuring `(preset_base_url, preset_model)` to full `preset` reference — preserves `needs_key` field for conditional startup validation. All values use `preset.map(|p| p.field).unwrap_or(default)`.
- **`lm-studio` preset `_needs_key` renamed to `needs_key`**: Matches CLI's `ProviderDefaults` naming convention. Field now actively read at startup.
- **Config + daemon data consolidated under `.koteli/`**: All kotelid state now lives in a single `.koteli/` directory at project root. Config file moved from `koteli.toml` → `.koteli/koteli.toml`. Blob store moved from `.koteli-store/` → `.koteli/store/`. Port file already at `.koteli/daemon.json` (unchanged). All 6 source locations updated across discovery, daemon config, CLI init, CLI config, fs_repo, and docs.

## [0.0.9] — 2026-05-16

### Removed
- **`KOTELI_LIB_SEARCH_PATH` build gate**: `crates/shared/build.rs` no longer reads or validates this env var. No native libraries are linked anywhere in the workspace. `cargo build --workspace --exclude koteli-gui` now succeeds with zero env vars.
- **`koteli-semantic` from workspace members**: Stub crate with no code, no tests, and no dependents. Removed from root `Cargo.toml`.
- **`.koteli/config.toml` convention**: Config file location changed to `koteli.toml` at project root (daemon and CLI).

### Changed
- **Config file moved to `koteli.toml`**: `apps/kotelid/src/config.rs` now reads `project_root/koteli.toml` instead of `.koteli/config.toml`. `apps/cli/src/commands/init.rs` added `FileConfig` struct + `resolve_config()` — CLI runtime merges `koteli.toml` values with CLI args (CLI args take priority).
- **`CommandValidationPipeline` gracefully degrades without `cargo`**: `crates/infrastructure/src/validation.rs` probes for `cargo` at construction. When absent, `TypeCheck`, `Lint`, and `Tests` checks return `passed: true` with a "cargo not available on PATH, skipping" message instead of failing.
- **`dev/status.md`**: Build/test commands simplified — `cargo build --workspace --exclude koteli-gui` and `cargo test --workspace --exclude koteli-gui`. No env var gymnastics.
- **`dev/tasks.md`**: T-011 through T-015 (sandbox) and T-017 (isolation) marked done.

### Added
- **Content-addressable sandbox** (`crates/infrastructure/src/sandbox/`):
  - `ContentStore` trait + `FsContentStore` — blake3-addressed blob store, flat `.blob` directory, content dedup by hash.
  - `TreeStore` trait + `FsTreeStore` — canonical sorted JSON tree hashed to `TreeId`, `diff()` returns added/removed/modified entries with old/new `BlobId`s.
  - `SnapshotStore` trait + `FsSnapshotStore` — `snapshot(scope)` walks files, `apply(tree_id)` restores atomically, `commit()` creates permanent references in a chain, `rollback()` restores original base_path. All files written to temp then `fs::rename` (atomic/crash-safe).
- **`CapabilityEnforcer`** (`crates/infrastructure/src/capability.rs`): Wraps `Arc<dyn Repository>`, checks `ResourcePattern + Action` on read/write/delete before delegating.
- **Atomic writes in `FilesystemRepository`**: `write_file` and `commit` use `write-to-temp → fs::rename` pattern. Temp files are `{target}.koteli-tmp`.
- **Real rollback in `FilesystemRepository`**: `rollback()` now restores files from content store and cleans up orphaned files. No longer a stub.
- **`MockWorkflowDriver::with_capabilities()`**: Constructor that wraps repository in `CapabilityEnforcer` for per-agent permission control.
- **Docs reorganized into subdirectories**: `vision/`, `architecture/`, `core/`, `agents/`, `quality/`, `operations/` — all cross-references updated across 29 files.
- **`docs/workflow.md` condensed**: Removed ASCII diagrams and embedded code while preserving all meaning-critical content.

### Fixed
- **`CommandValidationPipeline` tests**: `semantic_validation_rejects_out_of_scope_change` and `security_validation_rejects_forbidden_pattern` now use `CommandValidationPipeline::new()` directly (no `cargo` subprocess needed for pure-logic tests).
- **`resolve()` handles non-existent parent directories**: When writing a file to a path whose parent directory doesn't exist yet, `resolve()` now falls back to a structural prefix check instead of failing. Previously, `write_file` to a new subdirectory would fail because `canonicalize()` on the non-existent parent returned an error.

### Added
- **Sandbox integration tests** (`crates/infrastructure/src/fs_repo.rs`):
  - `sandbox_full_lifecycle`: snapshot → propose → commit → rollback → verify both files restored correctly.
  - `sandbox_capability_deny_on_real_fs`: `CapabilityEnforcer` wrapping a real `FilesystemRepository` rejects writes outside the granted `ResourcePattern`.
  - `sandbox_rollback_cleans_orphans`: rollback removes files that were created after the snapshot point.
- **19/19 tests passing** (was 16, added 3 sandbox integration tests).

### Added
- **EventRecord broadcast channel in EventBus** (`crates/core/src/event.rs`): New `record_tx` broadcast channel alongside existing `tx`. `publish()` now sends the full `EventRecord` (with id, timestamp, agent_id, reasoning, parent_id) to `record_tx` after storing in the log and broadcasting `Event`. New `subscribe_records()` method returns a `broadcast::Receiver<EventRecord>` for external consumers.
- **Real TCP cancel/retry handlers** (`apps/kotelid/src/handler.rs`): `handle_cancel_task` now parses `task_id` from params, sends `RuntimeCommand::CancelTask(task_id)`. `handle_retry_task` looks up the original task from `state.tasks`, clones it with a fresh `TaskId` and `TaskState::Pending`, and submits via `RuntimeCommand::SubmitTask`. Both return structured JSON responses with proper error handling (missing param, invalid parse, send failure, task not found).
- **Event filtering in SubscriberRegistry** (`crates/shared/src/protocol.rs`, `apps/kotelid/src/subscriber.rs`): Added `SubscribeFilter::matches()` that evaluates `kind` field ("all"|"task"|"agent") against `EventRecord` before forwarding. `spawn_fan_out()` now skips subscribers whose filter doesn't match. Filter evaluation matches existing `EventBus::events_for_task` / `events_for_agent` patterns.

### Changed
- **SubscriberRegistry now wired to EventBus** (`apps/kotelid/src/subscriber.rs`): `spawn_fan_out()` subscribes to `event_bus.subscribe_records()` and forwards every `EventRecord` to all registered TCP subscriber channels via `try_send`. Previously the per-subscriber `mpsc` channels existed but nothing wrote to them — TCP subscribers received zero events.
- **Subscriber fields renamed**: `_sender` → `sender`, `_filter` → `filter` in `Subscriber` struct — no longer underscore-prefixed since both are now in use.
- **Daemon wires fan-out** (`apps/kotelid/src/main.rs`): `subs.spawn_fan_out(&event_bus)` called after `SubscriberRegistry::new()`.
- **Capability enforcement wired into agent creation** (`crates/agents/src/factory.rs`): `AppBehaviorFactory::create_behavior()` now derives `Vec<Capability>` from `task.context_refs` — maps `File` + `ReadWrite` scope to `[Read, Write]`, `ReadOnly` scope to `[Read]`. Wraps the agent's `Arc<dyn Repository>` in `CapabilityEnforcer` before passing to `MockWorkerAgent`. Non-File or empty context_refs fall back to the raw repo (no change in behavior).
- **CLI stubs → real implementations** (`apps/cli/src/commands/`):
  - `status.rs`: connects to daemon, calls `daemon_status()`, displays running/queued tasks, total events, uptime in table.
  - `trace.rs`: `trace <id>` subscribes to task events via daemon, prints them until terminal event. `log <id>` same but with timestamps. `metrics` calls `daemon_status()`.
  - `agent.rs`: `list` calls daemon `list_agents()`. `kill <id>` calls `kill_agent()`. `inspect` remains a stub (no RPC exists).
  - `config.rs`: `show` reads `koteli.toml` via `discovery::find_project_root()` and displays parsed table. `validate` checks TOML parse validity.
- **`AgentId::FromStr` impl** (`crates/shared/src/id.rs`): same `"agent-"` prefix stripping pattern as `TaskId` — enables `agent_id.parse()` in CLI and client code.
- **Real LLM provider support for daemon** (`apps/kotelid/src/main.rs`):
  - Added `ProviderDefaults` + `PROVIDER_PRESETS` (12 providers) with per-provider default base URLs and models
  - Added `resolve_api_key()` helper — fallback chain: `--llm-api-key` → `{PROVIDER}_API_KEY` env → `KOTELI_LLM_API_KEY` env
  - Added native `AnthropicBrain` and `GeminiBrain` branches for correct wire protocol handling
  - Daemon catch-all now looks up provider presets for base_url/model instead of hardcoded OpenAI defaults
  - `kotelid --llm-provider anthropic` now works natively (previously fell through to wrong brain type)
  - All 12 providers supported: openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy
- **Config-driven sandbox blob size limit** (`crates/infrastructure/src/sandbox/`):
  - `SandboxConfig` struct in new `sandbox_config.rs` — parsed from `[sandbox]` section in `koteli.toml` (`max_blob_size` field, `Option<u64>`)
  - `FsContentStore::new()` accepts `max_blob_size: Option<u64>`, checks in `store_blob()` before writing — returns `RepoError::BlobTooLarge` when exceeded
  - `FilesystemRepository::create()` accepts `Option<SandboxConfig>`, passes through to blob store
  - Both daemon (`DaemonConfig`) and CLI (`FileConfig`/`CliConfig`) parse the `[sandbox]` section and thread it through to repository creation
  - No `[sandbox]` in config = no limit enforced (backward compatible)

## [0.0.8] — 2026-05-16

### Removed
- **28 empty sub-directories**: Removed all empty planned-module scaffolding under `crates/*/` (agents/backend, agents/frontend, agents/planner, agents/reviewer, agents/tester, apps/*, core/agent, core/event, core/memory, core/message, core/runtime, core/scheduler, core/task, infrastructure/*, semantic/*, shared/*). Actual source code lives in `crates/*/src/` files, not separate directories.
- **`apps/coordinator/`**: Deleted entirely. Its functionality (submit task + wait for completion) was already fully duplicated in `apps/cli/src/commands/task.rs:handle_task_create_self_contained()` and `apps/kotelid/src/main.rs`. The `AppBehaviorFactory` and `create_brain` were also duplicated.
- **`chatlog.txt`**: Stale 2563-line AI chat log from early development.
- **`scripts/cc-wrapper`**: Linux bash script, unused on Windows.
- **Root `src/`**: Empty stub directory.

### Changed
- **Workspace `Cargo.toml`**: Version bumped to `0.0.8`.
- **`crates/semantic/`**: Populated with real module stubs — `parser.rs` (AST parsing interface), `symbols.rs` (SymbolTable), `graph.rs` (DependencyGraph, CallGraph, OwnershipGraph, TraitImplGraph), `indexing.rs` (SemanticIndex + ImpactAnalysis). Interfaces aligned with `docs/semantic-indexing.md`.
- **`crates/agents/src/factory.rs`**: New shared module. `AppBehaviorFactory` moved from both `kotelid/main.rs` and `cli/init.rs` into a single definition here. Both binaries now import from `koteli_agents::factory`.
- **`apps/kotelid/src/main.rs`**: Replaced inline `AppBehaviorFactory`/`BehaviorFactory` impl with import from `koteli_agents::factory`. Removed `StdArc` alias — now uses `Arc` directly.
- **`apps/cli/src/commands/init.rs`**: Replaced inline `AppBehaviorFactory` with import from `koteli_agents::factory::AppBehaviorFactory`.
- **`apps/kotelid/src/subscriber.rs`**: Switched from `mpsc::unbounded_channel()` to `mpsc::channel(1024)` — prevents OOM from slow subscribers.
- **`crates/core/src/event.rs`**: EventBus `publish()` now logs a warning via `tracing::warn!` when `tx.send()` fails (zero active subscribers).
- **`crates/core/src/scheduler.rs`**: `calculate_priority()` now includes age weight from `chrono::Utc::now() - task.created_at` — stale tasks get priority boost up to +999.
- **`crates/infrastructure/src/fs_repo.rs`**: `walk_files()` converted from recursive to iterative stack-based traversal — prevents stack overflow on deep directory trees.
- **`docs/project-structure.md`**: Tree diagram updated to match current flat module layout. App list reflects actual binaries (`kotelid`, `cli`, `tui`, `gui`). Key design rules and dependency diagram updated.
- **`dev/tasks.md`**: T-006 (dead code cleanup) marked done. T-001 updated (fan_out removed). T-010 marked partial (project-structure.md synced).
- **`dev/status.md`**: GUI build status updated. Known gaps refreshed with bounded channel rate-limiting note.

### Fixed
- **GUI crash on startup**: `apps/gui/src/app.rs` `cx.spawn()` ran on gpui's executor (no Tokio runtime), so `DaemonClient::connect()` → `TcpStream::connect()` → `Handle::current()` panicked with "there is no reactor running". Fixed by creating and entering a `tokio::runtime::Runtime` in `main.rs` before the gpui event loop, making the Tokio runtime available to all gpui-spawned tasks.
- **All 14 compiler warnings eliminated**:
  - `koteli-gui`: Removed unused `ACCENT_PURPLE`, `BORDER_FOCUS` from `theme.rs`
  - `koteli`: Removed unused `running_count` field from `App`
  - `koteli-cli`: Removed `JsonOutput`, `print_json`, `print_key_value`, `SummaryBuilder` from `format.rs`
  - `kotelid`: Removed unused `send_event` fn, `fan_out` method; prefixed unused fields with `_`/`#[allow(dead_code)]`
  - `koteli-semantic`: Added `#[derive(Clone)]` to `SourceSpan`, removed unused `Range` import, prefixed unused `old_source` param

### Added
- **gpui GUI** (`apps/gui/`): Native desktop app with dark theme (github-dark palette). `App` model with `Nav` enum (TaskList/TaskDetail/Submit) and `DaemonState` (Disconnected/Connecting/Connected). Async daemon connect via `koteli-client`, event subscription via `mpsc` channel, `WeakView<App>` callback pattern for `'static` closures. Views: task list table, task detail with event log + Cancel/Retry, submit form placeholder, disconnected/connecting splash. Uses gpui 0.2 from crates.io, opens 1024×720 window.
- **ratatui TUI** (`apps/tui/`): Terminal dashboard with `App` state machine (`Mode` enum: TaskList/TaskDetail/Submit). Async daemon connect/subscribe with `mpsc` event channel, 5-second auto-refresh timer. Keyboard navigation: `j/k` scroll, `Enter` detail, `esc` back, `r` refresh, `c` cancel, `t` retry, `q`/`Ctrl-C` quit. Dark theme render with task table (ID/Desc/Kind/State/Created), detail panel with info + 100-event log, status bar with connection indicator + key hints, centered disconnect splash. Crossterm raw mode + alternate screen.
- **`FromStr` for `TaskId`**: Added `FromStr` impl to `koteli_shared::id::TaskId` — strips optional `"task-"` prefix, parses inner UUID. Required by GUI and TUI for `task.id.parse::<TaskId>()`.
- **HTTP dashboard** (`apps/kotelid/src/http.rs`): Axum 0.8 REST server with 7 endpoints — `GET /` (SPA), `GET/POST /api/tasks`, `POST /api/tasks/{id}/cancel`, `POST /api/tasks/{id}/retry`, `GET /api/status`, `GET /api/events` (SSE). Bridges EventBus broadcast channel to SSE for live event streaming.
- **SPA dashboard** (`apps/kotelid/web/index.html`): Dark-themed single-page app with sidebar task list + filter, detail panel with live event log, Cancel/Retry buttons, submit modal, SSE for real-time updates, periodic status refresh.
- **`DaemonState::tasks` field**: Exposes the runtime's `Arc<RwLock<HashMap<TaskId, Task>>>` to both TCP and HTTP handlers.
- **Daemon `--http-port` flag**: Optional HTTP server on configurable port. Start with `kotelid --http-port 8080`, open `http://127.0.0.1:8080`.
- **Project dev tracking** (`dev/`): `INDEX.md` (directory manifest), `tasks.md` (10 active + 4 backlog tasks), `status.md` (live project snapshot), `progress.md` (comprehensive progress by work stream).
- **`tower-http` workspace dependency**: CORS middleware for HTTP dashboard.

### Changed
- **Workspace `Cargo.toml`**: Added `apps/gui`, `apps/tui` to workspace members. Added `axum`, `tower-http` workspace deps.
- **`apps/kotelid/Cargo.toml`**: Added `axum`, `tower-http`, `futures` dependencies.
- **`apps/kotelid/src/handler.rs`**: Added `tasks: Arc<RwLock<HashMap<TaskId, Task>>>` field to `DaemonState`.
- **`apps/kotelid/src/main.rs`**: Extracts `tasks_arc()` from runtime, passes to DaemonState. Replaces HTTP placeholder with real server spawn on `--http-port`. Clean abort on shutdown.
- **CLI stubs**: `task list` auto-detects daemon with graceful fallback; `cancel`/`retry`/`status` attempt daemon connection.

### Fixed
- **Unused import warnings**: Removed unused `AsyncWriteExt`, `RuntimeCommand`, `AnthropicBrain`, `GeminiBrain` imports across daemon and CLI.

## [0.0.6] — 2026-05-15

### Added
- **CLI module structure**: New `apps/cli/src/commands/` (init, task, agent, start, config, status, trace) and `apps/cli/src/output/` (format) subdirectories following `docs/project-structure.md`.
- **`RuntimeCommand::CancelTask(TaskId)`**: New command variant on `Runtime` for cancelling running tasks.
- **`Runtime::tasks_arc()` / `Runtime::running_agents_arc()`**: Public accessors exposing shared state Arcs for CLI introspection.
- **`EventBus::events_for_task()` / `EventBus::events_for_agent()`**: Filter methods returning events scoped to a specific task or agent.
- **`Scheduler::queued_tasks()`**: Peek method returning cloned list of queued tasks without consuming from the priority queue.
- **`koteli task create`**: Self-contained single-process task submission — validates targets, initializes runtime, streams live event stream to console, prints results table, shuts down cleanly.
- **`koteli start`**: Daemon mode with 30s heartbeat ticks and ctrl-c shutdown.
- **`koteli config show` / `koteli config validate`**: Configuration introspection with provider listing.
- **Output formatting**: `print_table()`, `print_json()`, `print_key_value()`, `SummaryBuilder` in `apps/cli/src/output/format.rs`.

### Changed
- **Coordinator merged into CLI**: All provider preset logic, `AppBehaviorFactory`, `create_brain()`, key resolution helpers extracted from `apps/coordinator/src/main.rs` into `apps/cli/src/commands/init.rs`. Coordinator crate removed from workspace members.
- **`apps/cli/src/main.rs`**: Rewritten from stub to full command dispatcher with clap subcommands (task, agent, start, status, trace, log, metrics, config).
- **`apps/cli/Cargo.toml`**: Added `serde`, `async-trait` dependencies and `env` feature for clap.
- **Workspace `Cargo.toml`**: Removed `apps/coordinator` from `[workspace.members]`.

### Removed
- **`apps/coordinator`**: Removed from workspace build. Provider init logic preserved in `apps/cli/src/commands/init.rs`.

### Added
- **Daemon IPC protocol** (`crates/shared/src/protocol.rs`): Wire types for length-prefixed JSON-over-TCP — `RequestEnvelope`, `ResponseEnvelope`, `EventFrame`, `SubscribeFilter`, `DaemonInfo`, structured method params/results. String-based method dispatch for forward compatibility.
- **Client library** (`crates/client/`): `DaemonClient` with typed methods for all daemon RPCs (submit_task, list_tasks, cancel_task, retry_task, list_agents, kill_agent, daemon_status). `EventStream` for dedicated connection event subscription. Discovery via `.koteli/daemon.json` port file with directory-walking resolution. Generic length-prefixed TCP frame I/O (`transport.rs`) supporting `AsyncRead`/`AsyncWrite`.
- **Daemon binary** (`apps/kotelid/`): TCP listener on `127.0.0.1` with split-stream connection handler, `SubscriberRegistry` with event forwarder spawning per subscription, `DaemonState` shared struct. Config file support (`.koteli/config.toml`) with CLI overrides.
- **CLI `--connect` flag**: `koteli task create --connect` discovers and submits to a running daemon, opens dedicated `EventStream` connection for live events, prints results. `koteli task list` auto-detects daemon when available. `koteli task status/cancel/retry` similarly attempt daemon connection with graceful fallback.
- **`serde_json` dependency** added to `koteli-shared`.
- **`toml` workspace dependency** added for daemon config file support.

### Changed
- **Workspace `Cargo.toml`**: Added `crates/client`, `apps/kotelid` to workspace members.
- **`crates/client/src/transport.rs`**: Refactored to generic `AsyncRead`/`AsyncWrite` traits so both client and daemon share the same framing functions.
- **`apps/kotelid/src/handler.rs`**: Refactored to `tokio::io::split` TcpStream into read/write halves with `Arc<Mutex<WriteHalf>>`, enabling concurrent response and event writing.

## [0.0.5] — 2026-05-14

### Added
- **Multi-provider LLM adapter system**: Three provider families behind a shared `Brain` trait:
  - `OpenAiCompatibleBrain` — OpenAI-compatible API (OpenAI, DeepSeek, Groq, LM Studio, Ollama, OpenRouter, z.ai, 302.ai, and any provider sharing the `/chat/completions` wire format)
  - `AnthropicBrain` — Anthropic/Claude Messages API with `x-api-key` auth and `anthropic-version` header
  - `GeminiBrain` — Google Gemini AI Studio `generateContent` API with `x-goog-api-key` auth
- **`reqwest` HTTP client** (`rustls-tls`) added to `koteli-infrastructure` for all LLM provider calls
- **Coordinator `--llm-provider` CLI arg**: Selects provider at runtime (`mock`, `openai`, `anthropic`, `gemini`, `deepseek`, `groq`, `lm-studio`, `ollama`, `openrouter`, `z-ai`, `302-ai`, `opencode`, `opencode-proxy`)
- **Provider presets**: Each named provider maps to a default `base_url` and `model` — overridable via `--llm-base-url` and `--llm-model`
- **API key resolution**: Priority chain — `--llm-api-key` CLI arg → `{PROVIDER}_API_KEY` env var → `KOTELI_LLM_API_KEY` env var
- **`model_name` field on `MockWorkerAgent`**: Threaded from coordinator through `BehaviorFactory`, used in `AIThinkStarted` and `AgentOutput` observability events instead of hardcoded `"mock-brain"`
- **`OpencodeBrain`** — Native adapter for `opencode serve` REST API (`POST /session/:id/message`), HTTP Basic Auth, session reuse across `think()` calls
- **Two new provider presets**: `--llm-provider opencode` (native adapter, default `http://localhost:4096`) and `--llm-provider opencode-proxy` (OpenAI-compatible via opencode-cli-proxy, default `http://localhost:18080/v1`)
- **`OPENCODE_API_KEY` env var**: Resolved with priority `--llm-api-key` > `OPENCODE_API_KEY` > `KOTELI_LLM_API_KEY`

### Changed
- **`crates/infrastructure/src/llm.rs`**: Converted to `llm/mod.rs` directory module with per-adapter sub-modules (`mock.rs`, `openai_compat.rs`, `anthropic.rs`, `gemini.rs`). All existing import paths (`koteli_infrastructure::llm::*`) unchanged.
- **`AppBehaviorFactory`**: Stores `Arc<dyn Brain>` instead of `Arc<MockBrain>` to support any LLM provider
- **`MockWorkerAgent::new()`**: Accepts additional `model_name: String` parameter for observability
- **Documentation**: Updated `docs/configuration.md` (provider list, env vars, CLI flags), `docs/project-structure.md` (llm/ directory listing), and `README.md` (Stack line) to reflect opencode provider additions

## [0.0.4] — 2026-05-13

### Added
- **Explicit task descriptions and target scopes**: `Task` now carries a human-facing `description`, and file targets are expressed separately through scoped `context_refs`.
- **Scoped worker execution metadata**: `AgentOutput` now includes `latency_ms`, `model`, and `snapshot_id` so the runtime can publish richer observability events for real task execution.
- **Task-scope enforcement tests**: Added repository-level tests covering in-scope vs out-of-scope writes, plus workflow and validation tests for the Phase 2 single-agent path.

### Changed
- **Coordinator CLI task contract**: `--task` remains the human description, and repository-relative file targets are now passed explicitly with `--targets`.
- **`MockWorkerAgent` execution flow**: The worker now snapshots task target paths, reads repository content into the mock-brain context, emits `AIThinkStarted`, and writes changes only to declared writable task paths instead of always producing `generated.rs`.
- **`WorkflowDriver::complete_task()` inputs**: Workflow completion now uses the real `Task` and `SnapshotId` rather than reconstructing placeholder task metadata.
- **`MockRepository` proposal lifecycle**: Proposed changes are now stored separately and only applied on commit, matching workflow semantics more closely.

### Added
- **Rust-focused deterministic validation pipeline**: `CommandValidationPipeline` runs practical Phase 2 checks for Rust workspaces using `cargo check`, `cargo clippy`, `cargo test`, and deterministic AST/security/semantic checks.

### Fixed
- **Out-of-scope change handling**: Workflow completion now rejects changes that target paths outside the task’s writable scope before validation or commit.
- **Observability event accuracy**: Runtime `AIThinkCompleted` events now use the worker’s real token, latency, model, and reasoning data instead of placeholder values.

## [0.0.3] — 2026-05-12

### Added
- **`is_hard: bool` field on `ValidationResult`**: Each validation gate now carries an `is_hard` flag. Hard gates (AST, TypeCheck, Security, Semantic) cause immediate fatal failure; soft gates (Lint, Tests) are eligible for retry.
- **`ValidationFailed` variant on `TaskError`**: Carries `Vec<String>` reasons and `bool is_fatal` — signals retryable vs fatal failure to the runtime event loop.
- **`AIThinkStarted` / `AIThinkCompleted` variants on `Event`**: Carry `agent_id`, `task_id`, `token_usage`, `latency_ms`, `model` for observability.
- **`WorkflowResult` enum in `koteli_core::workflow`**: Three variants — `Committed(CommitId)`, `ValidationFailed { results, is_fatal }`, `Fatal(SystemError)` — replaces raw `Result<CommitId, SystemError>` return type.
- **`retry_counts` field on `Runtime`**: `Arc<RwLock<HashMap<TaskId, u8>>>` tracking per-task retry attempts.
- **Retry handling in `Runtime::handle_event()`**: On `ValidationFailed { is_fatal: false }` with retry budget remaining, transitions task to `Retry → Queued`, increments count, re-enqueues for dispatch. On hard failure or exhausted retries, transitions to `RetryExhausted`/`Failed`.
- **Per-phase event publishing in `Runtime::dispatch_pending()`**: Spawned task now publishes `AIThinkCompleted`, `CommitAccepted`, or `TaskFailed` with appropriate error details.

### Changed
- **`WorkflowDriver::complete_task()` return type**: Now returns `Result<WorkflowResult, SystemError>` — validation failures are `Ok(WorkflowResult::ValidationFailed)` rather than `Err(...)`, treating them as recoverable workflow outcomes.
- **`TaskStateMachine::can_transition_to`**: Added `(Retry, Queued) => true` transition to unblock retry re-enqueue by scheduler.

### Fixed
- **`MockValidationPipeline`**: Added `is_hard` field to all 6 `ValidationResult` literals — AST, TypeCheck, Security, Semantic are hard; Lint, Tests are soft.
- **`MockWorkflowDriver::complete_task()`**: Updated to return `WorkflowResult`. Validation failures now return `Ok(WorkflowResult::ValidationFailed { results, is_fatal })` with `is_fatal` computed from hard gate failures. Repository errors remain `Err(SystemError)`.
- **Removed unused `CommitId` import** from `MockWorkflowDriver`.

## [0.0.2] — 2026-05-12

### Fixed
- **MockRepository::write_file**: Was a no-op due to `&self` HashMap access. Changed to `RwLock<HashMap>` for interior mutability; writes now persist to in-memory store.
- **MockRepository::propose_change**: Was a no-op. Now applies `FileChange`s to the in-memory store (create/modify/delete).
- **MockWorkflowDriver::proposal_id mismatch**: `propose_change` and `commit` used different `ProposalId::new()` calls, so commit could never find the proposal. Now uses a single `proposal_id`.
- **MockWorkflowDriver::snapshot_id**: Removed unused `snapshot_id` variable that was disconnected from the agent's actual snapshot.

### Changed
- **AppBehaviorFactory**: Stores `Arc<dyn Repository>` instead of `Arc<MockRepository>` to support both mock and filesystem backends.

### Added
- **infrastructure::fs_repo::FilesystemRepository**: Real `Repository` implementation backed by `tokio::fs`:
  - `read_file`/`write_file`/`exists` via `tokio::fs` with path traversal protection
  - `glob` via recursive directory walk + `globset` pattern matching
  - `snapshot` by walking scope files and hashing content
  - `propose_change` stores proposals in memory
  - `commit` applies all `FileChange`s to disk (create dirs, write content, delete files)
  - `diff` compares file entries between two stored snapshots
  - `rollback` returns `RollbackFailed` (not yet implemented)
- **coordinator --repo-path**: New CLI argument. When set, creates `FilesystemRepository` rooted at the given path. When absent, uses `MockRepository` (existing behavior).

## [0.0.1] — 2026-05-11

### Added
- **Workspace foundation**: Root workspace `Cargo.toml` with all crate paths, workspace dependency declarations, `rust-toolchain.toml`.
- **shared/types**: Core type definitions used across all crates:
  - ID types (TaskId, AgentId, EventId, SnapshotId, ProposalId, CommitId, TraitId, InterfaceId, ResourceId)
  - Task types (TaskKind, TaskState, TaskBudget, ContextRef, ContextKind, Scope, Task struct)
  - Event system (Event enum, EventRecord, RepoSnapshot, ChangeProposal, FileChange, Conflict)
  - Message protocol (Message enum, TaskResultPayload)
  - Capability security (Capability, ResourcePattern, Action)
  - Full error hierarchy (SystemError, TaskError, AgentError, RepoError, BuildError, LLMError, ConsistencyError, CapabilityViolation, ResourceError)
- **core/task**: Task state machine with transition validation, DAG with cycle detection and topological sort, parallelizable group detection, budget enforcement.
- **core/event**: In-process EventBus using Tokio broadcast channels, event sourcing with append-only log, subscription manager with pattern matching, causality tracking.
- **core/message**: Mailbox implementation using Tokio mpsc channels.
- **core/agent**: Agent struct with role/capabilities/lifecycle, AgentState machine, AgentBehavior trait, Mailbox integration.
- **core/scheduler**: Priority queue with age weighting, topological scheduling, concurrency limiting, dependency resolution.
- **core/agent**: AgentOutput struct for execution results, BehaviorFactory trait, Agent struct now holds optional Box<dyn AgentBehavior>. Simplified AgentBehavior trait to single execute() method.
- **core/validation**: ValidationPipeline trait with 6-stage deterministic check interface (AST, TypeCheck, Lint, Security, Tests, Semantic).
- **core/workflow**: WorkflowDriver trait for post-agent validation + propose + commit orchestration.
- **core/memory**: MemoryStore trait with 4-layer hierarchy skeleton (Global, Domain, Task, Ephemeral).
- **core/runtime**: Rewritten with event bus subscription for task lifecycle, full task state machine (Pending→Queued→Running→Passed→Merged/Failed), agent execution spawning, WorkflowDriver integration.
- **infrastructure/llm**: Brain trait (async think method), MockBrain implementation.
- **infrastructure/repository**: Repository trait (read/write/snapshot/propose/commit/rollback), MockRepository implementation.
- **infrastructure/validation**: MockValidationPipeline — always passes all 6 checks (AST, TypeCheck, Lint, Security, Tests, Semantic).
- **infrastructure/workflow**: MockWorkflowDriver — validates, proposes, and commits using MockRepository.
- **agents**: MockWorkerAgent implementing AgentBehavior — performs snapshot → Brain::think → produce FileChanges lifecycle.
- **apps/coordinator**: Rewritten with clap CLI args (--task, --kind, --workers), wiring of all infrastructure components (MockBrain, MockRepository, MockValidationPipeline, MockWorkflowDriver), AppBehaviorFactory that creates MockWorkerAgent for each task.
- **apps/cli**: CLI stub binary.
- **Crate structure**: All 7 crate Cargo.toml files with proper dependency declarations.
