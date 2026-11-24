---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-049
- **Status**: approved (by the user 2026-11-24, "approve")
- **Outcome**: every GUI flow built since I-045 (daemon conversations and their list, `awaiting you`, prompts and text answers, a prompt settled elsewhere, unattended mode, the agent graph, `--daemon` remotes, the I-048 wording, the disconnected state) is seen working on a real display, and what is wrong on screen is fixed.
- **Why now**: the user chose it on 2026-11-24 when `now.md` was None after I-048: those GUI changes were checked only by model tests and are UNVERIFIED on screen in I-045 to I-048, and the GUI is a release target (Windows, Linux).
- **Source gaps**: none (verification of Done rows); owning pages: [interaction model](../docs/agents/interaction-model.md#gui-koteli-gui), [node graph](../docs/operations/node-graph.md).
- **Scope**:
  - S1 (look, no code): a scratch daemon (stub model) and `koteli-gui` on the user's Hyprland display, driven from `koteli-cli` (conversations, waiting prompts, answers from another client, a remote via `--daemon`) and by keys sent to the GUI's window only (`hyprctl dispatch sendshortcut`); screenshots cropped to the GUI window by its geometry (`hyprctl clients`, `grim -g`), kept under the job's tmp and never committed; a checklist of each flow with what it showed, and each defect with a proposed fix, for the user to pick.
  - S2 onward: one slice per picked batch of fixes, each seen fixed on screen.
- **Non-goals**: a visual redesign; Windows on-screen checks (no Windows host here); accessibility (GPUI 0.2 has no API for it).
- **Decisions to make**: S1 opens windows on the user's display and sends keys to the GUI window, with the user's approval of this Initiative; which defects to fix (at S1's checkpoint).
- **First Vertical Slice**: S1's checklist with cropped screenshots.
- **Dependencies**: the user's Hyprland session (`WAYLAND_DISPLAY`), `grim`, `hyprctl`; no new tools.
- **Verification**: each flow seen on screen (cropped screenshot plus what the daemon recorded); fixes with model tests seen failing first, then seen fixed on screen; gate per build slice.
- **Feedback checkpoint**: after S1 (the user picks fixes), and after the first fix slice.
- **Exit criteria**: every flow on the S1 checklist is seen working on screen or its defect is fixed or dropped by the user.
- **Deferred**: Windows on-screen checks.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A checklist in `.agents/plans/` covers each GUI flow from I-045 to I-048, each with what the screen showed (screenshots cropped to the GUI window, kept out of git) and the daemon's record; each defect has a proposed fix; the user picks; `check_agent_files.py` passes. | T-222 | done |
| S2 | State and wording ([checklist](../.agents/plans/2026-11-24-gui-on-screen.md) G1, G5, G10, G11): the list reloads when a turn starts, waits, or ends on a conversation the GUI is not following; no "thread" left; a lost connection reads as the shared not-reachable sentence, not an error banner; a remote is named in the status with its advice on loss; model tests seen failing first; each seen on screen; gate passes. | T-223 | done |
| S3 | Layout (G3, G4, G6, G8, G9): the tasks table shows descriptions with an ellipsis and local times; `Ctrl+L` returns to the last open conversation; waiting rows say `awaiting you`, and rows show their last-updated time; seen on screen; gate passes. | T-224 | done |
| S4 | Keyboard (G7): `Alt+Up`/`Alt+Down` open a sidebar conversation, `Ctrl+G` opens the agent graph, `Alt+1`–`Alt+4` answer a prompt card, and `Ctrl+R` refreshes (keys chosen in S4: the composer keeps Up/Down and Tab); seen working by keys alone on screen; gate passes. | T-225 | done |
| S5 | `default_agent` (G2): a new key in the user's `koteli.toml` (default `build`) that the daemon reports and the TUI, GUI, and `koteli-cli ask` start with; documented in configuration; seen in all three; gate passes. | to create | pending |

## Last closed

I-048 (consistency and polish) closed 2026-11-24 on its exit criteria; the
user picked the audit's items and moved on after each slice without other
feedback ("next"). S1 (T-217): the [consistency audit](../.agents/plans/2026-11-24-consistency-audit.md)
(12 items; M3 dropped by the user). S2 (T-218): one name, "conversation", in
every client; TUI `/stop`; bare `koteli-cli conversation` and `remote`;
shared slash descriptions; `ask --agent`. S3 (T-219): one sentence per event
from `koteli_protocol::wording` (a prompt settled elsewhere, an unreachable
daemon) and the JSON list shapes documented. S4 (T-220): the TUI's slash
commands listed and held by `check_docs.py`. S5 (T-221): every Current page
checked mechanically and the six oldest by hand; four drifted (compaction,
self-contained, architecture, and the TUI text moved in S4) and were fixed.
UNVERIFIED: the GUI on screen; pages after 2026-11-12 were not read line by
line beyond what `check_docs.py` holds.

## Overrides in force

None.
