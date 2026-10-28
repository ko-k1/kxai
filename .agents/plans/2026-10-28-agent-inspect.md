# Inspect an agent from the CLI

Status: complete — 2026-10-28

## Goal

Close the `dev/gaps.md` row "`koteli agent inspect`": `koteli-cli agent
inspect <agent-id>` shows one agent's card and timeline from the running
daemon instead of exiting unsupported (4).

## Scope

- In: `apps/cli` (the agent command and its daemon gateway), the CLI binary
  smoke test, and the docs that describe `agent inspect` or use it as the
  unsupported example.
- Out: any protocol, client, or daemon change — the daemon already serves
  `graph.node` (`DaemonClient::graph_node`), which the TUI, GUI, and
  dashboard use for their agent pane. No follow mode (`--watch`).

## Changes

| File | Change and why |
|---|---|
| `apps/cli/src/gateway/mod.rs` | `AgentGateway::inspect_agent(&AgentId) -> GraphNodeDetail` |
| `apps/cli/src/gateway/daemon.rs` | implement it over `graph_node(id, None)` with the shared error mapping |
| `apps/cli/src/commands/agent.rs` | `inspect` parses the id, calls the gateway, renders text (field table, then the timeline) or JSON (the detail as the daemon sent it) |
| `apps/cli/tests/binary_smoke.rs` | the unsupported-exit smoke test moves to `--output json chat`; a new one checks that an invalid id exits 2 |
| `docs/agents/interaction-model.md`, `docs/quality/error-handling.md`, `dev/gaps.md`, `dev/status.md`, `dev/progress.md`, `CHANGELOG.md` | describe the shipped command; exit 4's example becomes interactive JSON output |

## Behavior and compatibility

- `agent inspect <id>`: exit 0 with the agent; an invalid id or an agent the
  daemon's graph does not hold (`NotFound`) is invalid input (2), like
  `task status`; no daemon is unavailable (3).
- Text: a Field/Value table (agent, label, title, task, session, parent,
  state, control, model, calls and tokens, run time, pending approval when
  any), then `Timeline (n)` with one `[kind]` line per entry and multi-line
  text indented under it.
- `--output json`: the `GraphNodeDetail` unchanged.
- CLI-compatible: a command that exited 4 now succeeds; no option changes.

## Tests

- Success: a fake gateway's detail renders every field and each timeline kind
  in text; JSON round-trips to the same detail.
- Failure: the gateway's not-found and unavailable errors pass through with
  their exit categories; an invalid id exits 2 in the binary without a daemon.

## Verification

`cargo test -p koteli-cli`, the full gate, and a live check: a scratch
`kotelid` on a stub model, one `ask` that delegates, then `agent list` and
`agent inspect` on a worker (text and JSON) and on an unknown id.

## Risks and rollback

Low: CLI-only and additive. Revert the PR.

## Approvals needed

None (no dependency, schema, deletion, or migration guide).

## Progress log

- 2026-10-28 — proposed in the session's next-work review; the user answered
  "ok then phase by phase implementation", taken as agreement. Building on
  `feat/agent-inspect`.
- 2026-10-28 — built as drafted. The old smoke test failed first (it pinned
  exit 4), then moved to `--output json chat`. Verified: CLI 70 unit and 13
  binary tests; full gate (10 steps); strict Clippy on Rust 1.99.0. Live,
  scratch daemon on a stub model: `ask --yes` delegated one task; `agent
  list` showed no agents once it finished, while `agent inspect` printed the
  worker's card and 5-entry timeline (exit 0), JSON printed the detail, and
  an unknown id printed `graph node … not found` (exit 2). The plan is
  complete.
