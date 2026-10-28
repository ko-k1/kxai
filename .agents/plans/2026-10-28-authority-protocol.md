# AO4a: the authority protocol, first slice

Status: complete — 2026-10-28

## Goal

Every agent gets a typed authority the system compiles from its plan, and
the runtime and repository enforce it: no agent holds more than its grants,
and no child more than its parent.

## Scope

- In: `Role`, `Grant`, `Authority` in `koteli-core`; compiled by the factory
  from the plan; file capabilities built from it; the runtime registers each
  behavior's authority and refuses a child its parent's authority does not
  admit; the authority ends with the agent; tests; docs.
- Out: `approve:` grants, A2A messages, a chat-root authority object (the
  chat keeps `ToolPermissions`), narrowing reads below `**`, removing the
  unused `AgentRole`/`Agent` prototype.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/authority.rs` (new), `lib.rs` | `Role { Manager, Implementer }`, `Grant { Read, Write, Execute, Network, Spawn(Role) }` shown as `read:**`, `write:src/a.rs`, `execute`, `network`, `spawn:implementer`; `Authority { agent, task, role, grants, expires_at }`; `compile`, `admits_child`, `file_capabilities` |
| `crates/core/src/agent.rs` | `AgentBehavior::authority()` (default `None`) |
| `crates/core/src/runtime/{mod,dispatch,submit,lifecycle}.rs` | register each created behavior's authority; refuse a child outside it (`RuntimeError::ChildOutsideAuthority`); drop it when the agent ends |
| `crates/application/src/agent/{factory,repository_scope}.rs` | compile the authority and attach it to each behavior (`Authorized` wrapper, so the coordinator and worker stay unchanged — changed mid-task from "the coordinator holds it"); capabilities from it; `daemon/tasks.rs` maps the new error |
| docs | adaptive orchestration, security model, gaps, roadmap, tasks, changelog |

## Behavior and compatibility

Routing and file access are unchanged. New refusals: a child outside its
parent's authority, and a spawn by an agent without a spawn grant; today's
coordinator children always fit. `Task` is in memory only (not in the
protocol, never written to disk), so no wire, persisted, or config change
and no migration guide. Workspace-internal constructor and error changes.

## Tests

Authority: compiled per shape; each refusal of `admits_child`; capabilities
equal today's. Runtime: refuses a child without a spawn grant, with a wider
write, with a tool the parent lacks, after expiry; admits a fitting one.
Factory: a coordinator gets `spawn:implementer`, a worker none.

## Verification

Focused tests, full gate, strict Clippy on latest stable, a live check with
live-check-delegation on `[lib.rs, parser.rs, util.rs]`.

## Risks and rollback

A grant comparison that is too strict refuses legitimate children; the
coordinator's children are covered by tests. Revert the branch.

## Progress log

- 2026-10-28 — drafted after #74; agreed ("go ahead"). Built on
  `feat/authority-protocol`.
- 2026-10-28 — built. The authority is attached by the factory through an
  `Authorized` wrapper instead of being held by the coordinator, and
  `daemon/tasks.rs` maps `ChildOutsideAuthority` to invalid input (its match
  is exhaustive). Verified: authority 5, runtime 20 (1 new, 1 moved to a
  managing parent), factory 10 (1 new); `koteli-core` lib 86,
  `koteli-application` lib 206, `koteli-agents` 77 passed; full gate (10
  steps) and strict Clippy on Rust 1.99.1 (latest stable). Live, with
  live-check-delegation on `[src/lib.rs, src/parser.rs, src/util.rs]`: the
  parent logged `authority granted role="manager" grants=read:**
  write:src/lib.rs write:src/parser.rs write:src/util.rs network
  spawn:implementer`, each child `role="implementer"` with only its step's
  writes; the runtime admitted both children, the workers wrote their files,
  all three tasks merged. Not covered: `approve:` grants, A2A message
  grants, a chat-root authority, narrower reads.

