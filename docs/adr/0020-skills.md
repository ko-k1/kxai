---
title: "ADR-0020: Skills"
tags: [adr, decision, skills, instructions, tools, commands]
related: [0019-taught-memory.md, ../agents/conversational-agent.md, ../architecture/configuration.md, ../quality/parity-baseline.md]
glossary: [Skill]
priority: recommended
reading_order: 20
---

# ADR-0020: Skills

Status: **Current — accepted decision; built: finding skills, the catalog,
and the `skill` tool (I-095 S2), and `skills.list`, a turn's skill,
`/skills`, `/<name>`, and `koteli-cli skills list` (S3,
[conversational agent](../agents/conversational-agent.md#skills)); seen live
on both models, P17 and P18 passing
([parity baseline](../quality/parity-baseline.md#skills-live-2026-12-09), S4)** as of 2026-12-09. D24–D27 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user) were decided by the
user on 2026-12-09, and at S1's checkpoint the user chose to build S2 as
designed. Built as decided, with one mechanism: the tool trait gained a
default method saying how a call's result is presented, which only the
`skill` tool overrides, so every other tool's result is untrusted output as
before. S3 built decision 5 with two placements: `koteli-cli skills list`
takes the global `--output json`, as every command does, rather than a
`--json` of its own; and a client asks the daemon which skills it has
before running a `/<name>` line, answering any other name as an unknown
command rather than sending a turn the daemon refuses, which a pty run of
`koteli-cli chat` showed reading as a refused turn for a typo.

**Date:** 2026-12-09

## Context

The user's addendum to the reset asks for skills management, and koteli
loads no skill (the plan's F11). A skill is a folder whose `SKILL.md` starts
with frontmatter naming it (`name`) and saying when to use it
(`description`), followed by its instructions, with any scripts or
references beside it. The reference harnesses read this one package, show
the model each skill's name and description, and load its body only when it
is used ([I-095 evidence](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills)). koteli's own
repository keeps its 13 agent skills this way in `.agents/skills/`, and
koteli cannot use them; the root's file tools stay inside the project, so a
skill in the user's home is out of a turn's reach.

I-095 S1 measured it ([parity baseline](../quality/parity-baseline.md#p17-and-p18-2026-12-09)):
P17 needs a project skill's convention (a `docs/commands/<name>.md` page for
each new `ledger` command, beside a decoy skill), and P18 a user skill's
(the version alone in `.release` when preparing a release). Claude Code,
Codex, pi, Kilo, and opencode, with the skills in its own folders, passed
both, each loading the right skill and none the decoy. koteli read PARTIAL
in 3 of 3 runs of each, doing the obvious part of each task and not the
skill's: shown no catalog, its model listed the project, saw `.agents`, and
did not look in.

## Decision

1. **A skill is the shared package.** A folder holding `SKILL.md`, whose
   frontmatter between two `---` lines has `name` (lowercase letters,
   digits, and hyphens, at most 64 characters) and `description` (at most
   1,024 characters), and optionally `disable-model-invocation: true`;
   other fields (`license`, `allowed-tools`, `metadata`, and the rest) are
   read and ignored, as pi ignores `allowed-tools`. koteli reads the
   frontmatter's flat `key: value` lines itself, with no YAML dependency; a
   `SKILL.md` it cannot read, or with no name or description, is skipped
   with its reason.
2. **Where skills are found** (D24): the project's `.agents/skills/` and
   `.claude/skills/`, from the working directory up to the repository root,
   nearest first; the user's `~/.koteli/skills/` and `~/.agents/skills/`.
   They are looked up when each turn starts, so a skill added or edited
   applies from the next turn. On a name found more than once the user's
   skill wins over the project's, so a cloned repository cannot replace a
   skill the user installed; within a scope the nearer folder wins, then
   the folder listed first.
3. **How the model gets one** (D25): every root turn gets the catalog after
   `AGENTS.md` and taught memory, never stored in the transcript: each
   skill's name, scope, and description, at most 8 KiB, past which skills
   are listed by name only. One tool, `skill`, takes a name and optionally
   a file in the skill's folder, and returns the body of `SKILL.md` with
   its folder, or that file, at most 32 KiB; it refuses an unknown name, an
   absolute path, `..`, and a link. The catalog and the tool are sent only
   when a skill exists, so a turn with none sends the request it sends
   today. A `disable-model-invocation: true` skill is left out of the
   catalog and loaded only by `/<name>`. A delegated task's workers get no
   skill.
4. **What a skill may do** (D26): nothing a turn could not already do. A
   command it names is confirmed and a write follows the profile, as in any
   turn. Its text: a user's skill comes back as the user's own instruction,
   labelled `skill:user:<name>`, as taught memory does
   ([ADR-0019](0019-taught-memory.md)); a project's as `AGENTS.md` and every
   other tool result do, untrusted data from the repository, labelled
   `skill:project:<name>`.
5. **The user's controls** (D27): `/skills` in the TUI and in
   `koteli-cli chat`, and `koteli-cli skills list` (`--json`), list each
   skill's name, scope, folder, and description, and each skipped or hidden
   one with why. `/<name> <request>` runs a skill: the turn carries its name
   (an additive field on a turn request, so a remote daemon loads its own),
   the daemon loads it as the `skill` tool would, and the request is the
   user's message. A built-in command keeps its name, and `/skills` shows
   the skill it hides. The user adds or removes a skill as a folder: koteli
   has no installer and no on/off setting.

## Rationale

- One package, read where the others read it, means a project written for
  Claude Code, Codex, pi, Kilo, or opencode guides koteli too, as its
  `AGENTS.md` does, and koteli's own skills work in its repository.
- A catalog of descriptions and a tool keep long instructions out of every
  request until a task needs them, as every reference harness does; the
  description is what each of them routed on in S1.
- A tool rather than pi's way, the model reading `SKILL.md` with its file
  tools, because koteli's file tools stay inside the project, where the
  user's skills are not.
- The user's skill over the project's, and the project's as untrusted
  data, because a repository arrives with a clone and a user's skill does
  not.

## Consequences

- A new tool, and up to 8 KiB more in the root's requests when skills
  exist. I-095 S4 reruns P1–P12 with unrelated skills installed to see the
  cost.
- Two additive wire changes (`skills.list`, a turn's optional skill name)
  and a new subcommand.
- `.claude/skills/` may hold skills written for Claude Code's own tools:
  they load as text, a tool koteli lacks fails as any unknown tool does,
  and `/skills` shows each skill's folder.
- S1 gives no evidence on decision 4, as koteli's model never opened a
  skill. S4 shows on both models whether a project skill returned as
  untrusted data is followed; if it is refused, as taught memory was before
  D23, the user decides then.

## Alternatives considered

- **Only `.agents/skills/` and `~/.koteli/skills/`**: fewer folders, but a
  project written for Claude Code or opencode would not reach koteli.
- **The model reads `SKILL.md` itself**, as pi and Codex do: no new tool,
  but no user skill, and a project skill only when the model lists the
  right folder, which koteli's did not in S1.
- **`/skill <name>`**: no clash with a built-in command, but not the
  `/<name>` Claude Code's users type.
- **A YAML parser** for the frontmatter: reads every YAML form, at the cost
  of a new production dependency for three flat fields.
- **Skills for workers**: a delegated change would follow the same skills,
  but the root does the work since I-087; revisited with S4's numbers.

## Verification

The [I-095 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-095-skills) holds each slice's acceptance:
S2 skills found at both scopes, the catalog, and the `skill` tool, on the
fixture model; S3 `/skills`, `/<name>`, and `koteli-cli skills list`; S4 P17
and P18 on both models, with P1–P12 rerun with unrelated skills installed.

## Related documents

- [ADR-0019: Taught Memory](0019-taught-memory.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Configuration](../architecture/configuration.md)
- [Parity baseline](../quality/parity-baseline.md)
