---
title: "ADR-0023: Extensions and a Project's Servers"
tags: [adr, decision, extensions, plugins, mcp, skills, trust, configuration]
related: [0021-extensions-mcp-first.md, 0020-skills.md, ../agents/conversational-agent.md, ../agents/interaction-model.md, ../architecture/configuration.md, ../quality/parity-baseline.md]
glossary: [Extension, MCP Server]
priority: recommended
reading_order: 23
---

# ADR-0023: Extensions and a Project's Servers

Status: **Future — accepted decision; nothing built: I-097 S2 builds
extensions, `koteli-cli extension`, and `/plugins`, and S3 a project's
`.mcp.json` servers, their approval, and `/mcp approve`** as of 2026-12-12.
D43–D47 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-12; whether S2 and S3 are built as
designed is the user's, at S1's checkpoint.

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

1. **What an extension is** (D43). A folder under
   `~/.koteli/extensions/<name>/`, of one of two kinds:
   - koteli's own: `koteli-extension.toml` with `name`, `version`, and
     `description`, `[mcp_servers.<name>]` and `[[command_tool]]` entries
     written as in `koteli.toml`, and a `skills/` folder of `SKILL.md`
     packages ([ADR-0020](0020-skills.md));
   - a Claude Code or Codex plugin (`.claude-plugin/plugin.json` or
     `.codex-plugin/plugin.json`), read for its `skills/` and the servers
     in its `.mcp.json`, `${CLAUDE_PLUGIN_ROOT}` in a server's command,
     arguments, and `env` read as the extension's folder. Every other part
     it has (commands, agents, hooks, apps, output styles) is named by
     `extension list` as not loaded.

   A folder with both is read by koteli's manifest. Nothing an extension
   adds runs inside koteli (ADR-0021 decision 6): its programs run as MCP
   servers and command tools under ADR-0021 decision 4, each call confirmed
   unless the user's own file allows it, each result untrusted data.
2. **Names, and who wins a clash** (D44). An extension's parts keep the
   names it gives them. Its skills are found as the user's, after the
   user's own skill folders, so the user's own skill wins a name; they are
   the user's instruction, as the user chose to install them. A server or
   command tool whose name `koteli.toml`, or an extension earlier in name
   order, already uses is skipped and reported by `extension list` and the
   daemon log, never renamed, so a skill that names
   `mcp__release_info__release_codename` still finds that tool.
3. **When a change takes effect, and a broken extension** (D45). The
   daemon reads `~/.koteli/extensions/` and `~/.koteli/extensions.toml`
   when each turn starts, as it finds skills, so an install, a removal, or
   a switch changes the next turn with no restart. A server an extension
   added starts on first use; one removed or disabled stops once its last
   call ends. A malformed manifest, or a folder of neither kind, skips that
   extension, reported by `extension list`, `/plugins`, and the daemon log,
   the daemon and the other extensions going on; a malformed entry in
   `koteli.toml` still stops the daemon at start, as the user wrote it.
4. **Where an extension comes from, and what `add` shows** (D46).
   `koteli-cli extension add <path | git URL> [--yes]` copies a path, or
   clones a git URL with the `git` on `PATH` and pins it to the commit
   cloned, with no new dependency. It first lists what the extension adds
   (each skill, and each server's and command tool's command line) and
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
- Reading a Claude Code plugin's skills and servers lets one folder serve
  Claude Code, Codex, and koteli, as `AGENTS.md`, skills, and MCP servers
  already do; Codex chose the same.
- Reading extensions as each turn starts matches skills, and makes an
  install take effect where the user expects it, on the next message.
- Showing every command line before copying is the one moment the user
  sees what an extension will run; Claude Code asks the same before a
  marketplace's command runs.
- A project's servers arrive with a clone and run with the user's
  permissions; approving each exact command line is Claude Code's model,
  and refusing a project's `allow` keeps a project from approving its own
  tool calls.

## Consequences

- A new folder, `~/.koteli/extensions/`, a new manifest,
  `koteli-extension.toml`, and a new file, `~/.koteli/extensions.toml`,
  all user-facing formats; with none, a daemon behaves as today.
- A new file of approvals under each project's runtime directory.
- Three methods and two feature entries, all additive; `mcp.list`'s new
  fields are optional.
- `koteli-cli extension` and `mcp approve` and `revoke`; `/plugins` stops
  being a hint, and `/mcp` gains `approve` and `revoke`.
- The servers' manager stops being fixed at start: its set can change
  between turns.
- A pending server is one koteli does not start; it does not stop the model
  running the same command line itself. In S1, koteli on Kilo nemotron,
  with no project servers and every call allowed (`ask --yes`), read
  `.mcp.json` and the server's code and started the server with `bash`,
  speaking MCP over its stdio. That call is confirmed as any `bash` call
  is, its command shown, unless the user allowed it; D47 adds no check of
  its own there.
- Each turn reads a folder and a small file more; S4 reruns P1–P10 with an
  extension installed to see the cost.

## Alternatives considered

- **koteli's manifest only** (D43's alternative): less to read, and a
  plugin from another harness needs a manifest added by hand.
- **Prefixing each part with the extension's name** (D44's): no clash, but
  the names an extension's own skills cite would change.
- **Reading extensions at start only** (D45's): today's servers' manager
  as built, and a running daemon ignoring the install the user just made.
- **Marketplaces and npm sources** (D46's): a catalog to browse, deferred;
  a path and git cover a shared folder and a repository.
- **pi's project trust** (D47's): one approval for all of a project's
  servers, quicker where there are many, and a server added to the file
  later starting unasked.
- **Extensions running inside koteli**, as pi's, opencode's, and Kilo's
  plugins do: events, rendering, and commands, and every extension able
  to see every prompt, key, and tool result (ADR-0021's alternative).

## Verification

The [I-097 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-097-extensions-and-a-projects-servers)
holds each slice's acceptance: S2 a fixture extension's skill, server, and
command tool in the next turn with no restart, `add` showing each command
line, a broken extension skipped, and `/plugins`; S3 a fixture project's
server pending and never started until approved, then offered and each
call confirmed, a changed command line pending again; S4 P25 and P26 on
both models, with P1–P10 rerun with an extension installed.

## Related documents

- [ADR-0021: Extensions, MCP First](0021-extensions-mcp-first.md)
- [ADR-0020: Skills](0020-skills.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Interaction Model](../agents/interaction-model.md)
- [Configuration](../architecture/configuration.md)
- [Parity baseline](../quality/parity-baseline.md)
