---
title: "ADR-0023: Extensions and a Project's Servers"
tags: [adr, decision, extensions, plugins, mcp, skills, trust, configuration]
related: [0021-extensions-mcp-first.md, 0020-skills.md, ../agents/conversational-agent.md, ../agents/interaction-model.md, ../architecture/configuration.md, ../quality/parity-baseline.md]
glossary: [Extension, MCP Server]
priority: recommended
reading_order: 23
---

# ADR-0023: Extensions and a Project's Servers

Status: **Current — accepted decision; I-097 S2 built a project's
`.mcp.json` servers, their approval, and `/mcp approve` (decisions 5 and
6, `mcp.*` only); S3 built extensions, `koteli-cli extension`, and
`/plugins` (decisions 1–4 and 6); S4 measured them live, P26 passing on
both models and P25 on LM Studio and on Kilo nemotron in 2 of 3 runs; S5's
review fixed five findings** as of 2026-12-13.
D43–D47 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-12; at S1's checkpoint the same day the
user changed D43 to Claude Code's plugin folder only, added to D47 that a
pending server is named to the turn, and had S2 build a project's servers
before S3 builds extensions ("apply all three plan changes").

**Date:** 2026-12-12

## Context

[ADR-0021](0021-extensions-mcp-first.md) built koteli's MCP client (I-096)
and designed two things for a later Initiative: an extension, a folder of
skills, MCP servers, and command tools installed with one command
(decision 6), and a project's servers, read only once the user approves
each (decision 7). koteli has neither: the TUI answers `/plugins` with "koteli
has no plugins", there is no `koteli-cli extension`, and nothing reads a
project's `.mcp.json`, so a project written for Claude Code brings its skills
(`.claude/skills`) but not its servers. Skills are found anew for each turn;
`[mcp_servers]` and `[[command_tool]]` are read once when the daemon starts.

What the reference harnesses do, from their own help and a scratch project
(2026-12-12, [I-097 evidence](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers)):
each installs a package with one command. Claude Code's plugin is a folder
with `.claude-plugin/plugin.json`, `skills/`, and `.mcp.json`, installed
from a marketplace (a URL, a path, or a GitHub repository); Codex 0.174.0
reads that same folder and marketplace beside its own `.codex-plugin`, and
installed the one I-097 S1 built for Claude Code; pi's package carries
skills and TypeScript extensions running inside pi, but no servers;
opencode's and Kilo's plugins are JavaScript modules running inside them.
Of a project's servers, Claude Code keeps a `.mcp.json` server "Pending
approval" until the user approves it, Codex reads `.codex/config.toml` only
in a project its user trusted, and pi reads `.pi/mcp.json` only after
project trust; opencode (`.opencode/opencode.json`) and Kilo (`kilo.json`)
start a project's server unasked.

Measured in S1 on LM Studio
([parity baseline](../quality/parity-baseline.md#extensions-and-a-projects-servers-2026-12-12)):
given a package of a skill and a server (P25), opencode, Codex, and pi
passed, and Claude Code and Kilo read the skill and called the server but
left out a line of the skill's form; koteli, with neither part, wrote no
codename, here and on Kilo nemotron. Given a project's server (P26), the
five reference harnesses passed once it was approved, opencode's and
Kilo's listing having started it before any approval; koteli's model, with
no tool for it, ran the server itself with `bash` and got the codename
outside koteli's client, on both models.

## Decision

1. **What an extension is** (D43). A Claude Code plugin folder under
   `~/.koteli/extensions/<name>/`: `.claude-plugin/plugin.json` naming it,
   read for its `skills/` folder of `SKILL.md` packages
   ([ADR-0020](0020-skills.md)) and the servers in its `.mcp.json`,
   `${CLAUDE_PLUGIN_ROOT}` in a server's command, arguments, and `env`
   read as the extension's folder. Every other part it has (commands,
   agents, hooks, apps, output styles) is named by `extension list` as not
   loaded. koteli adds no manifest of its own, and an extension brings no
   command tool: a command tool stays in `koteli.toml`, or ships as an MCP
   server. Nothing an extension adds runs inside koteli (ADR-0021 decision
   6): its servers run under ADR-0021 decision 4, each call confirmed
   unless the user's own file allows it, each result untrusted data.
2. **Names, and who wins a clash** (D44). An extension's parts keep the
   names it gives them. Its skills are found as the user's, after the
   user's own skill folders, so the user's own skill wins a name; they are
   the user's instruction, as the user chose to install them. A server
   whose name `koteli.toml`, or an extension earlier in name order,
   already uses is skipped and reported by `extension list` and the
   daemon log, never renamed, so a skill that names
   `mcp__release_info__release_codename` still finds that tool.
3. **When a change takes effect, and a broken extension** (D45). The
   daemon reads `~/.koteli/extensions/` and `~/.koteli/extensions.toml`
   when each turn starts, as it finds skills, so an install, a removal, or
   a switch changes the next turn with no restart. A server an extension
   added starts on first use; one removed or disabled stops once its last
   call ends. A malformed `plugin.json` or `.mcp.json`, or a folder with
   no `plugin.json`, skips that extension, reported by `extension list`, `/plugins`, and the daemon log,
   the daemon and the other extensions going on; a malformed entry in
   `koteli.toml` still stops the daemon at start, as the user wrote it.
4. **Where an extension comes from, and what `add` shows** (D46).
   `koteli-cli extension add <path | git URL> [--yes]` copies a path, or
   clones a git URL with the `git` on `PATH` and pins it to the commit
   cloned, with no new dependency. It first lists what the extension adds
   (each skill, and each server's command line) and
   copies only after a yes, which `--yes` gives, as `ask --yes` does;
   nothing runs at install. A name already installed is refused, naming
   `remove`; there is no `update`. `list`, `remove <name>`,
   `enable <name>`, and `disable <name>` complete the command. `add`,
   `remove`, `enable`, and `disable` change files in the user's
   `~/.koteli` where they run, as `koteli-cli login` writes its
   credentials; `~/.koteli/extensions.toml` keeps each extension's source,
   commit, and whether it is enabled. `extension list` and `/plugins` ask
   the daemon (`extension.list`), so they show what its turns get,
   skipped parts and clashes included.
5. **A project's servers** (D47). Only the project's `.mcp.json`, the
   shared `{"mcpServers": …}` file Claude Code reads, is read; not
   `.pi/mcp.json`, `opencode.json`, `kilo.json`, or `.codex/config.toml`.
   Each of its servers stays pending, never started and its tools never
   offered, until the user approves it: `/mcp` in the TUI and `koteli-cli
   chat`, and `koteli-cli mcp list`, show a project's servers apart, a
   pending one with its command line; `/mcp approve <name>` and
   `koteli-cli mcp approve <name>` approve it, and `revoke` takes the
   approval back. A session's first turn in a project with a pending
   server shows one line naming `/mcp`. The daemon keeps each approval in
   the project's runtime directory as a hash of the server's command,
   arguments, `env`, and `cwd`, so any change makes it pending again and
   no value is copied. An approved server is trusted as the user's are
   (ADR-0021 decision 4), except that the file's `allow` is never read: a
   project cannot spare its own tools the confirmation. A name the user's
   servers or an extension's hold is kept by them, the project's reported.
   Each turn's request names each pending server, by its name only, as
   waiting for the user's `/mcp approve`, so a turn that needs it asks the
   user rather than running its command; the command line never goes to
   the model, and a name outside `[A-Za-z0-9_.-]{1,64}`, being the
   project's text, is left out and only counted. An extension's
   `.mcp.json` is read by the same reader as a project's (S3 after S2).
6. **The wire.** `extension.list`, and `mcp.approve` and `mcp.revoke`
   (`{ name }` for the daemon's project), each listed in
   `daemon_status.features` (`extensions`, `project_mcp_servers`) and used
   by a client only when listed; `mcp.list` gains a project's servers, each
   with a `source` of `project` and a `pending` state, as additive fields.
   A daemon that lists neither feature is answered in the client with one
   line saying it is too old.

## Rationale

- An extension made of things koteli already runs needs no plugin API and
  keeps ADR-0021 decision 4 the only trust boundary for its programs.
- Reading Claude Code's plugin folder, and only it, lets one folder serve
  Claude Code, Codex, and koteli, as `AGENTS.md`, skills, and MCP servers
  already do: Codex 0.174.0 installed S1's Claude Code folder unchanged. A
  second, koteli-only manifest would be a format to keep for a command
  tool an MCP server can also be.
- Reading extensions as each turn starts matches skills, and makes an
  install take effect where the user expects it, on the next message.
- Showing every command line before copying is the one moment the user
  sees what an extension will run; Claude Code asks the same before a
  marketplace's command runs.
- A project's servers arrive with a clone and run with the user's
  permissions; approving each exact command line is Claude Code's model,
  and refusing a project's `allow` keeps a project from approving its own
  tool calls.
- A model that knows a server waits for approval can ask for it: in S1,
  with no tool for a project's server, koteli's model ran it with `bash`
  in 4 of 4 runs. Its name alone tells the model what to ask for, and
  limiting it keeps the project's text from carrying an instruction.
- A project's servers come first: koteli's MCP client is built, the five
  reference harnesses pass P26, and the `.mcp.json` reader they need is
  the one an extension's servers then use.

## Consequences

- A new folder, `~/.koteli/extensions/`, of Claude Code plugin folders,
  and a new file, `~/.koteli/extensions.toml`; no new manifest format.
  With neither, a daemon behaves as today.
- An extension cannot bring a command tool; one written for koteli ships
  it as an MCP server.
- A new file of approvals under each project's runtime directory.
- Three methods and two feature entries, all additive; `mcp.list`'s new
  fields are optional.
- `koteli-cli extension` and `mcp approve` and `revoke`; `/plugins` stops
  being a hint, and `/mcp` gains `approve` and `revoke`.
- The servers' manager stops being fixed at start: its set can change
  between turns.
- A pending server is one koteli does not start; it does not stop the model
  running the same command line itself. In S1, koteli on both models, with
  no project servers and every call allowed (`ask --yes`), read
  `.mcp.json` and the server's code and started the server with `bash`,
  speaking MCP over its stdio, in 4 of 4 runs. That call is confirmed as
  any `bash` call is, its command shown, unless the user allowed it; D47
  names the pending server to the turn so the model asks instead, and adds
  no check of its own on `bash`.
- A pending server's name, the project's text, reaches every turn's
  request, limited in its characters and length.
- Each turn reads a folder and a small file more; S4 reruns P1–P10 with an
  extension installed to see the cost.

## Alternatives considered

- **koteli's own manifest beside Claude Code's and Codex's plugin
  folders** (D43 as first decided): command tools in an extension, and a
  second format to define and keep.
- **koteli's manifest only**: a new format, and a plugin from another
  harness needs a manifest added by hand.
- **Prefixing each part with the extension's name** (D44's): no clash, but
  the names an extension's own skills cite would change.
- **Reading extensions at start only** (D45's): today's servers' manager
  as built, and a running daemon ignoring the install the user just made.
- **Marketplaces and npm sources** (D46's): a catalog to browse, deferred;
  a path and git cover a shared folder and a repository.
- **pi's project trust** (D47's): one approval for all of a project's
  servers, quicker where there are many, and a server added to the file
  later starting unasked.
- **Telling the model nothing of a pending server**, as Claude Code does:
  a model that needs it runs it by hand, as koteli's did in S1.
- **Extensions running inside koteli**, as pi's, opencode's, and Kilo's
  plugins do: events, rendering, and commands, and every extension able
  to see every prompt, key, and tool result (ADR-0021's alternative).

## Placements made in the build

- S2: a project's server name follows the `[mcp_servers]` rule (letters,
  digits, `_`, and `-`, at most 48), stricter than decision 5's
  `[A-Za-z0-9_.-]{1,64}`: a name outside it is skipped, so it is never
  pending, never named to the turn, and cannot be approved; the turn's line
  names at most 20 and counts the rest.
- S2: `koteli-cli chat`'s in-process runtime keeps approvals where it keeps
  what the user taught (`~/.koteli`), so an approval there is the daemon's
  too; a runtime with no home reads no project's servers.
- S2: `/mcp` shows a pending server's `env` and `cwd` with its program and
  arguments, since the approval covers them; `${VAR}` in `.mcp.json` is not
  expanded.
- S2: the approval key hashes a fixed-order text, tagged
  `koteli-mcp-approval/1` (`env` as sorted pairs, no JSON object), because
  serde_json orders an object's keys by a feature another crate of a build
  may turn on: the gate's build of `koteli-cli` and its own `kotelid`
  hashed one server differently, and an approval made in the chat was
  pending in the daemon.
- S3: an extension's `.mcp.json` is read by S2's reader, `${CLAUDE_PLUGIN_ROOT}`
  read as the installed folder in `command`, `args`, `env`, and `cwd`; it
  may also hold the servers map bare, with no `mcpServers` key, as Claude
  Code's plugin form does, which a project's file may not. A `.mcp.json`
  that is not a JSON object is refused, a project's included, where S2 read
  one as naming no server.
- S3: `add` stages the copy in `~/.koteli/extensions/.staging-*` and
  installs it with one rename, so a turn never reads half a copy; a path's
  links are left out and listed, a top-level `.git` is not copied, and a
  source over 10,000 files or 100 MiB is refused. A git source is cloned
  with `--no-recurse-submodules`, the `ext::` transport refused, and no
  terminal prompt; the clone's `.git` is not kept. `remove` moves the
  folder aside before deleting it, so a turn never reads half of one.
- S3: a folder in `~/.koteli/extensions/` whose `plugin.json` names another
  name, or whose name is outside `[A-Za-z0-9_-]{1,64}`, is skipped with
  why; while `extensions.toml` cannot be read no extension loads.
- S3: an extension's servers are listed by `/plugins` and `koteli-cli
  extension list`, not `/mcp`; a project's server whose name an
  extension's holds is listed `shadowed` with that extension's name, and
  cannot be approved. The TUI shows `/plugins` as one notice with each
  extension's skills and servers by name, since its notice pane holds
  eight rows; `koteli-cli extension list` prints the command lines.

## Verification

The [I-097 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers)
holds each slice's acceptance: S2 a fixture project's server pending,
never started, and named to the turn without its command line until
approved, then offered and each call confirmed, a changed command line
pending again; S3 a fixture Claude Code plugin's skill and server in the
next turn with no restart, `add` showing each command line, a broken
extension skipped, and `/plugins`; S4 P25 and P26 on both models, P26 once
with no approval (koteli asks for `/mcp approve`), and P1–P10 rerun with
an extension installed. S4's results are in the
[parity baseline](../quality/parity-baseline.md#extensions-live-2026-12-12):
P25 and P26 pass on LM Studio and Kilo nemotron where S1 read FAIL and
PARTIAL, P26 unapproved asks for `/mcp approve release-info` on both, and
P1–P10 pass with `release-tools` installed.

## Related documents

- [ADR-0021: Extensions, MCP First](0021-extensions-mcp-first.md)
- [ADR-0020: Skills](0020-skills.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Interaction Model](../agents/interaction-model.md)
- [Configuration](../architecture/configuration.md)
- [Parity baseline](../quality/parity-baseline.md)
