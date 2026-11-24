# GUI on screen (I-049 S1)

Status: complete — walk done and picked 2026-11-24 (T-222); the fixes run as I-049 S2 to S5.

`koteli-gui` (debug build) on the user's Hyprland display against a scratch `kotelid` with the stub model, driven from `koteli-cli` and by keys sent only to the check's own window (`hyprctl dispatch 'hl.dsp.send_shortcut({...window = "pid:<pid>"})'`, Hyprland 0.57's Lua form). Screenshots were cropped to that window by its geometry (`hyprctl clients`, `grim -g`); 16 of them are in the job's tmp (`gui/shots/`), not committed. The user's own `koteli-gui` (another pid) was never captured or sent keys. The GUI has no click input here, so flows that need the mouse are marked.

## Flows

| # | Flow | What the screen showed | Result |
|---|---|---|---|
| 1 | Connect, empty state | "Conversations" / "No conversations yet", I-048 wording, `Agent: default · Unattended: daemon default`, `Connected · 127.0.0.1:<port>` | Works |
| 2 | A conversation another client starts | Not listed until the GUI reconnects | G1 |
| 3 | Type and send a prompt | Sent; the GUI's own conversation is listed and titled | Works; the default agent ran the daemon's provider (G2) |
| 4 | `/agent build` | "Agent set to build for this conversation."; header `Agent · build` | Works |
| 5 | A delegation prompt | Card with the tool, its arguments, `Allow once` / `Allow for this conversation` / `Allow in this directory` / `Deny`, "Or type an answer in the composer"; header `Needs approval` | Works (answer buttons need a click; not tried) |
| 6 | The prompt answered by another client | Card closes as `run_coding_task allowed by client-12`; the turn finishes | Works |
| 7 | `/unattended automate` | Hint shows `Unattended: automate` | Works |
| 8 | `/help` | The eight shared commands with the I-048 descriptions | Works |
| 9 | Background tasks (`Ctrl+T`) | Task `Merged`, but the description column shows `Appen` and the time `2026-11-24T07:59:39.39521…` runs off the edge | G3, G4 |
| 10 | `Ctrl+L` back from the tasks, then `/graph` | Opened a new conversation instead of the last one; `/graph` then said "Open a thread before opening its graph." | G6, G5 |
| 11 | A conversation left `awaiting` by `koteli-cli ask --unattended wait` | Listed after a reconnect with an orange dot only; two rows share the title "TARGETS: src/a.rs" | G8, G9; opening it needs a click (G7) |
| 12 | The daemon stops | Sidebar `Not connected · click to retry`, composer `Not connected to the daemon; reconnect to send`, plus a red banner `Error · Daemon event stream closed.`; a row answered before the stop still shows awaiting | G10, G1 |
| 13 | `--daemon home` (a stored remote with a client token) | Connects and lists conversations; the status reads `Connected · 127.0.0.1:<port>` without the remote's name | G11 |
| 14 | The remote daemon stops | Same banner as 12; no remote name or advice | G10, G11 |

## Defects

| ID | Defect | Where | Proposed fix | Cost |
|---|---|---|---|---|
| G1 | The conversation list reloads only on connect or Refresh: a conversation another client starts never appears, and a waiting row stays marked after its prompt is answered elsewhere. | `apps/gui/src/model.rs` (`LoadConversations` on connect and `RequestRefresh` only) | Reload the list when a turn starts, waits, or ends on a conversation the GUI is not following (`ChatTurnStarted`, `ChatTurnAwaiting`, `ChatTurnEnded` from the event stream). | Small, model-tested |
| G2 | Three default agent profiles: the TUI starts on `ask`, `koteli-cli ask` on `build`, the GUI on none (the daemon's own provider), so the same first message does different things. | `apps/tui/src/model/chat/mod.rs:537`; `apps/cli/src/commands/ask.rs`; GUI composer | Decide one default for all three (for example `build`, or a daemon setting every client reads). | A behavior change; a user decision |
| G3 | The tasks table cuts the description to a few characters. | `apps/gui/src/views.rs` (tasks list) | Give the description the flexible column; truncate with an ellipsis. | Small |
| G4 | Created times show raw RFC 3339 with fractional seconds and overflow. | same | Show local time to the minute, as the CLI and TUI do. | Small |
| G5 | Three user-facing "thread" strings survived I-048 N1. | `apps/gui/src/model.rs:2094`, `:2150`, `:2175` | Say "conversation". | Trivial |
| G6 | `Ctrl+L` from another view opens a new conversation instead of returning to the last open one. | `apps/gui/src/app.rs` `on_focus_composer` | Return to the last open conversation (a new one only when none was open). | Small |
| G7 | No keyboard path to open a sidebar conversation, the agent graph, a prompt's answer buttons, or Refresh. | `apps/gui/src/app.rs` key bindings | Up/Down + Enter in the sidebar, a key for the graph (as `Ctrl+G` in the TUI), Tab to the prompt card's buttons. | Medium |
| G8 | "Awaiting" is shown only by an orange dot. | sidebar rows | Add the text `awaiting you`, as the TUI and `koteli-cli conversation list` do. | Small |
| G9 | Rows with the same title cannot be told apart. | sidebar rows | Show the last-updated time on each row. | Small |
| G10 | A lost connection raises a red `Error · Daemon event stream closed.` banner, outside the I-048 wording. | `Action::EventStreamClosed` | Show the shared not-reachable sentence (with the remote's advice) as the state, not an error banner. | Small |
| G11 | A remote connection is not named: the status shows only `host:port`, and losing it gives no remote advice. | sidebar status | Show `Connected · home (127.0.0.1:<port>)`, and the remote's advice when it drops. | Small |

## User's picks

Recorded 2026-11-24 at the S1 checkpoint: fix all eleven.

- S2, state and wording: G1, G5, G10, G11.
- S3, layout: G3, G4, G6, G8, G9.
- S4, keyboard: G7.
- S5, G2 as one daemon setting: `default_agent` in the user's `koteli.toml` (default `build`), which every client starts with; `/agent` and `--agent` still choose per conversation. The new config key was approved with this pick.
