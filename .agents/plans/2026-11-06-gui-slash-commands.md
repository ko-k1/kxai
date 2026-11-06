# GUI slash commands and per-thread agent selection

Status: complete — 2026-11-06

## Goal

The `koteli-gui` composer runs slash commands, with `/agent` switching the
daemon agent profile used by the current thread's next turn.

## Scope

- In: `apps/gui` model, app orchestration, gateway, and views; the GUI section
  of `docs/agents/interaction-model.md`; `CHANGELOG.md`.
- Out: profile editing, system-prompt overrides, persistence across restarts,
  a modal command palette, and any wire or persisted-format change.

## Changes

| File | Change and why |
|---|---|
| `apps/gui/src/model.rs` | Pure command parser/suggestions, profile roster and per-thread selection, reducer actions, tests. |
| `apps/gui/src/input.rs` | Completion-list navigation events so arrow keys and Tab drive the command list without moving the caret. |
| `apps/gui/src/app.rs` | Intercept slash input in the composer, fetch profiles on connect, focus the destination view. |
| `apps/gui/src/gateway.rs` | Additive defaulted `agent_profiles()` gateway method backed by `get_agent_profiles`. |
| `apps/gui/src/views.rs` | Show the active agent and the selected thread's profile in the composer/header; render suggestions and command output. |
| `docs/agents/interaction-model.md` | Document GUI slash commands and per-thread agent selection. |
| `CHANGELOG.md` | Entry under `[Unreleased] / Added`. |

## Behavior and compatibility

- Commands: `/help`, `/agent [name]`, `/new`, `/tasks`, `/graph`, `/retry`,
  `/stop`. A single-line input starting with `/` is a command; a multi-line
  prompt stays a prompt.
- `/agent` lists the daemon's profiles and the current choice; `/agent <name>`
  switches the current thread (or the draft) and is refused while that thread
  runs or when the name is unknown. New threads inherit the last choice.
- The selected profile travels through the existing
  `ChatAgentStartParams.profile`; `get_agent_profiles` already exists. Adding a
  defaulted method to the GUI gateway trait is additive and does not break
  other implementations. No wire, persisted, or migration change.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| Known commands parse; unknown and multi-line input do not | unit | parser test / same test |
| `/agent build` makes the next turn start with `profile: Some("build")` | unit | model reducer test / — |
| A busy thread or unknown profile leaves the selection unchanged and reports why | unit | — / reducer tests |
| `/agent` and `/help` produce visible command output | unit | reducer tests / — |
| `/new`, `/tasks`, `/graph` navigate; `/retry` and `/stop` reuse turn actions | unit | reducer tests / — |
| Suggestions filter command names and profile names | unit | reducer test / — |
| The gateway reads the daemon's roster | integration | fake TCP daemon test / same test for method-not-found if practical |

## Verification

- `cargo test -p koteli-gui --all-targets`
- `cargo check -p koteli-gui --all-targets`
- Launch the GUI where a display exists; otherwise report the visual and
  keyboard path as UNVERIFIED.
- `python .agents/skills/verify-change/scripts/gate.py` before calling done.

## Risks and rollback

- GPUI input/focus behavior is only observable in a running window; model
  tests cover command semantics and a launch check covers startup.
- A vanished profile roster only affects discovery; direct `/agent <name>` is
  still accepted when the daemon reports no roster, and the daemon validates
  the profile on the next turn.
- Roll back by reverting the GUI files, docs page, and changelog entry; no
  data or wire format is touched.

## Approvals needed

None: no new production dependencies, deletions, renames, persisted schemas,
or migration guides.

## Progress log

- 2026-11-06 — plan agreed; implementation started.
- 2026-11-06 — implemented commands, profile selection, suggestions, gateway
  roster (including a daemon without the method), docs, and changelog.
  `cargo test -p koteli-gui --all-targets` (52 passed),
  `cargo check -p koteli-gui --all-targets`, and the full gate (10 steps) pass.
  GUI launched against a scratch `kotelid` with a scratch `HOME`: it connected
  (the daemon logged the client connections, and the GUI logged no connect or
  profile-refresh failure) and stayed up. The live typing path remains
  UNVERIFIED because this host has no input tool for the window.
- 2026-11-06 — follow-up polish: the command list now renders above the
  composer, Up/Down move a wrapping highlight, Tab completes the highlighted
  row, and Esc trims a slash command before stopping a turn. The text field
  reports list-navigation events and text changes; `cargo test -p koteli-gui
  --all-targets` (53 passed) and `cargo check -p koteli-gui --all-targets`
  pass. A launch against a scratch `kotelid` connected and stayed up; live key
  handling stays UNVERIFIED without an input tool.
- 2026-11-06 — review follow-up: a leading newline no longer turns a prompt
  into a command; the composer and `/agent` report an existing thread's own
  profile instead of the draft's; `/agent` accepts spaced profile names and
  `/agent default` resets to the daemon default (a declared `default` profile
  still wins); the GUI docs no longer call node-graph views Future;
  `ListAction` pins Up/Down/Tab to their events and a bin test covers that
  mapping. A full GPUI `TestAppContext` keyboard test was attempted, but the
  bin's `App` type overflows rustc's stack when instantiated under `cfg(test)`
  (`recursion_limit` 1024, then SIGSEGV), so the live key path remains
  UNVERIFIED. Xvfb cannot host the GUI because GPUI's Vulkan surface needs
  DRI3, and injecting keys into the real desktop session was out of scope.
