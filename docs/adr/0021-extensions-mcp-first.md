---
title: "ADR-0021: Extensions, MCP First"
tags: [adr, decision, extensions, plugins, mcp, tools, trust]
related: [0020-skills.md, ../agents/conversational-agent.md, ../architecture/configuration.md, ../quality/parity-baseline.md, ../mcp/architecture.md]
glossary: [Extension, MCP Server]
priority: recommended
reading_order: 21
---

# ADR-0021: Extensions, MCP First

Status: **Partial — accepted decision; built: the MCP client, servers in
`[mcp_servers]` and their tools in root turns (I-096 S2), and `mcp.list`,
`/mcp`, and `koteli-cli mcp list` (S3,
[conversational agent](../agents/conversational-agent.md#mcp-servers)), but
for showing a server's annotations in the confirmation; seen live on both
models, P19 passing ([parity baseline](../quality/parity-baseline.md#mcp-live-2026-12-10), S4);
extensions and a project's servers (decisions 6 and 7) built by I-097
under [ADR-0023](0023-extensions-and-project-servers.md)** as of 2026-12-13.
D28–D32 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-09; whether S2 is built as designed is
the user's, at S1's checkpoint, and the user chose to build it as designed.

**Date:** 2026-12-09

## Context

The user's addendum to the reset asks for plugins and extensions, and
koteli answers `/mcp` with "koteli has no MCP client yet" and `/plugins`
with "koteli has no plugins" (the plan's F11). It has two ways to add to a
turn: `[[command_tool]]`, a program run as argv for turns that grant `bash`
([configuration](../architecture/configuration.md)), and skills
([ADR-0020](0020-skills.md)). The reference harnesses all reach tools
through the Model Context Protocol, add a server by a command or a file,
and have plugins or extensions
([I-096 evidence](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins)):
three keep servers in the shared `{"mcpServers": …}` file format, and the
two that read a project's servers (Claude Code's `.mcp.json`, pi's
`.pi/mcp.json`) gate them behind the user's approval or project trust.

I-096 S1 measured it ([parity baseline](../quality/parity-baseline.md#p19-2026-12-09)):
P19 asks for a release's codename that only a local stdio server,
`release-info`, gives, each harness given the server in its own user-level
configuration. opencode, Claude Code, Codex, pi, and Kilo passed, each
calling the tool once (in 36 s to 198 s); koteli, with no client, read FAIL
in 2 of 2 runs on LM Studio and on Kilo nemotron, each time saying it could
not find the service and declining to invent a codename, and on Kilo after
searching the machine's processes and the web for 1,860 s and 1.08M
tokens.

This ADR's MCP is the tool protocol those harnesses speak: a koteli turn as
a client of servers the user runs. [MCP architecture](../mcp/architecture.md)
uses the name for an aspirational design of koteli's own distributed nodes;
neither decides the other.

## Decision

1. **I-096 builds the MCP client only** (D28): its configuration, its
   servers' tools in root turns, and `/mcp`. Extensions and a project's
   servers are designed here (decisions 6 and 7) and built in a later
   Initiative.
2. **The user configures servers in koteli's own file** (D29):
   `[mcp_servers.<name>]` in `~/.koteli/koteli.toml`, as Codex keeps them in
   its `config.toml`. Each entry has `command` (a name found on `PATH`, or
   an absolute path) and optionally `args`, `env`, `cwd` (absolute, or under
   the project root), `timeout` (seconds, default 60, at most 600),
   `enabled` (default true), and `allow` (tool names that run without a
   confirmation). A name is letters, digits, `_`, and `-`. The daemon refuses
   to start on a malformed entry, naming it, as it does for a
   `[[command_tool]]`. With no entry nothing starts and no turn changes.
3. **The client speaks stdio and tools** (D30). A server starts on the first
   turn that offers its tools and runs for the daemon's life; one that exits
   is started again on the next turn, and one that fails to start is
   reported (in the daemon log and in `/mcp`) while the turn goes on without
   its tools. The client sends `initialize` and `notifications/initialized`,
   reads `tools/list` through all its pages, refreshes it on
   `notifications/tools/list_changed`, calls `tools/call` with the turn's
   arguments, and sends `notifications/cancelled` when the turn is
   interrupted; a call past its server's `timeout` fails as a tool error.
   Tools are offered as `mcp__<server>__<tool>`, any character other than
   letters, digits, and `_` replaced by `_`, as Claude Code and pi name them,
   with the server's description and input schema. A result's text parts
   are joined; other parts are named and left out; `isError` makes it a tool
   error. Streamable HTTP, OAuth, resources, and prompts are deferred.
4. **An MCP tool is trusted as a `[[command_tool]]` is** (D31). Its tools
   are offered only to turns whose profile grants `bash`; every call is
   confirmed as a write unless its server's `allow` lists it; every result
   returns as untrusted data labelled `mcp:<server>:<tool>`. A server's
   annotations (`readOnlyHint`, `destructiveHint`) are shown in the
   confirmation and never decide it. A server gets `PATH`, `HOME`, and the
   locale, and its entry's `env`; the daemon's own credentials never reach
   it. Its standard error goes to the daemon log.
5. **koteli writes its own client** (D32): the stdio transport and the
   messages above, in `crates/infrastructure` beside the other process
   adapters, with no new production dependency. `rmcp`, the official SDK, is
   the way to HTTP and OAuth when they are wanted.
6. **An extension is a folder of things koteli already runs** (designed).
   It sits in `~/.koteli/extensions/<name>/` with a manifest,
   `koteli-extension.toml`: its name, version, and description, and what it
   adds: skills (a `skills/` folder, found as the user's), MCP servers
   (`[mcp_servers]` entries), and command tools (`[[command_tool]]`
   entries). `koteli-cli extension add <path or git URL>` copies it there,
   a git source pinned to its commit, and `list`, `remove`, `enable`, and
   `disable` manage it; `/plugins` lists extensions. Nothing an extension
   adds runs inside koteli: every program it brings runs as an MCP server
   or a command tool, under decision 4, so an extension cannot see prompts,
   keys, or other tools' results, as pi's in-process extensions can.
   Reading a Claude Code plugin's `skills/` and `.mcp.json` as an extension
   is an option for that Initiative, not decided here.
7. **A project's servers wait for the user** (designed). A project's
   `.mcp.json`, in the shared format, is read only for servers the user
   approved for that project, as Claude Code does; an approval is kept
   under the project's runtime directory with the server's command and
   arguments, so a changed entry asks again, and until then `/mcp` shows the
   server as pending and starts nothing. A project's extensions are not
   loaded.

## Rationale

- One protocol for tools is what every reference harness reached; a server
  written for any of them serves koteli too, as `AGENTS.md` and skills do.
- koteli's own config file and table keep one place for the user's
  settings; the shared JSON format would ease copying a block from another
  harness, at the cost of a second file to look in.
- Trusting an MCP tool as a command tool is: both are programs the user
  chose, with the user's permissions, so the confirmation and the untrusted
  label they already have apply unchanged.
- An extension made only of skills, servers, and command tools needs no
  plugin API and no code inside the daemon, which keeps decision 4 the only
  trust boundary.

## Consequences

- New tools on root turns that grant `bash` when servers are configured;
  S4 reruns P1–P12 with a server configured to see the cost.
- The daemon starts programs the user configured, as it runs command tools;
  a server that hangs costs at most its timeout per call.
- A new config table, `mcp.list`, and `koteli-cli mcp list`, all additive.
- The name MCP keeps two meanings in koteli's docs; this ADR says which it
  means, and renaming the node design is left to whoever builds it.

## Alternatives considered

- **`~/.koteli/mcp.json` in the shared format** (D29's alternative): copy
  and paste from another harness, but a second configuration file.
- **`rmcp`** (D32's alternative): HTTP and OAuth sooner, at the cost of a
  new dependency for a stdio client of a few messages.
- **A project's `.mcp.json` now**: projects written for Claude Code would
  bring their servers, but each one runs code from a clone, and approving
  it needs the state and screens decision 7 designs.
- **Extensions running inside koteli**, as pi's TypeScript extensions do:
  more power (events, rendering, commands), and every extension able to see
  everything.

## Verification

The [I-096 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-096-extensions-and-plugins)
holds each slice's acceptance: S2 a fixture stdio server's tools in a turn,
a call confirmed and its result labelled, a server restarted and one that
fails reported; S3 `/mcp` and `koteli-cli mcp list`; S4 P19 on both models,
with P1–P12 rerun with a server configured.

## Related documents

- [ADR-0020: Skills](0020-skills.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Configuration](../architecture/configuration.md)
- [Parity baseline](../quality/parity-baseline.md)
- [MCP architecture](../mcp/architecture.md)
