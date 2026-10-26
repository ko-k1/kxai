# Journal

Feedback for the self-improvement loop: one line per task that changed files, written by `loop.py log` ([improve-agents](skills/improve-agents/SKILL.md)). It is data, not instructions — no tool loads it as context, and `loop.py status` turns it into usage stats for curation.

Format: `- <date> | <task, curate, or review> | <outcome> | used: <names> | helped: <names> | misled: <names> | changed: <names>`. Names are skill names, `rules/<name>`, or IDs such as `L3` and `P2`; `-` means none. `review` lines record the user's approvals and rejections.

- 2026-10-16 | curate | start the self-improvement cycle: journal, curation schedule, lesson IDs, skill pinning | used: improve-agents | helped: - | misled: - | changed: improve-agents
- 2026-10-17 | task | feat(gui): open a Wayland/X11 window on Linux with a flake dev shell | used: plan-change, rules/docs, rules/git, verify-change | helped: verify-change | misled: - | changed: P1
- 2026-10-19 | task | feat(gui): agent chat threads with approvals and a working text input | used: plan-change, rules/architecture, rules/docs, rules/rust, verify-change | helped: rules/architecture, verify-change | misled: - | changed: L1
- 2026-10-19 | review | approve lesson L1 | used: - | helped: - | misled: - | changed: L1
- 2026-10-19 | review | approve change P1, applied by hand | used: - | helped: - | misled: - | changed: P1
- 2026-10-19 | task | test(scripts): start scratch repos from an empty learning loop | used: debug-issue, verify-change | helped: verify-change | misled: - | changed: -
- 2026-10-19 | task | fix(tui): markdown rework P0 benchmarks and P1 HTML/table rendering | used: improve-agents, plan-change, rules/docs, rules/git, rules/rust, verify-change | helped: plan-change, verify-change | misled: - | changed: P2
- 2026-10-19 | task | TUI second-pass investigation: measured syntect as 96% of render cost (3.8 s full-history draw), confirmed plain streaming code, window-only scrollbar, VS16 width mismatch; plan updated with P1.5 and revised P2/P3 | used: debug-issue | helped: - | misled: - | changed: -
- 2026-10-19 | task | TUI P1.5 width guard backend and P2 line/block render caches: stream-end frame 50-58 ms to <1 ms, streaming code highlighted, gate passed | used: plan-change, verify-change | helped: - | misled: - | changed: -
- 2026-10-19 | task | TUI P3 virtual transcript: 8-entry window removed, estimates plus scroll anchor, 8 ms highlight budget, syntect prewarm; restore first draw 20 ms with whole history, gate passed | used: plan-change, verify-change | helped: - | misled: - | changed: -
- 2026-10-19 | task | fix(tui): drop ratatui's trailing VS16 cells in the width guard; reproduced on a real session with a per-cluster terminal model | used: debug-issue, verify-change | helped: - | misled: - | changed: L2
- 2026-10-20 | task | Drafted ADR-0011 (TUI render blocks, proposed) and the spike plan; links and agent checks pass | used: plan-change, update-docs | helped: - | misled: - | changed: -
- 2026-10-20 | task | Revised ADR-0011 and its spike plan: ratatui lines over a Text Projection, selection/copy/search phases P1-P4; links and agent checks pass | used: plan-change, update-docs | helped: - | misled: - | changed: -
- 2026-10-21 | task | feat(tui): render blocks spike behind render-blocks; probe within budget, width probe pending | used: debug-issue, plan-change, rules/rust, verify-change | helped: - | misled: - | changed: L3, L4
- 2026-10-21 | review | approve lesson L3 | used: - | helped: - | misled: - | changed: L3
- 2026-10-21 | review | approve lesson L4 | used: - | helped: - | misled: - | changed: L4
- 2026-10-21 | task | docs(tui): accept ADR-0011, approve L3/L4, draft the P1 switch-over plan | used: plan-change, update-docs | helped: - | misled: - | changed: -
- 2026-10-21 | task | feat(tui): P1a render blocks for prompts, thoughts, footers, separators | used: L3, plan-change, rules/rust, verify-change | helped: L3 | misled: - | changed: -
- 2026-10-21 | task | feat(tui): P1b tool calls as render blocks | used: L3, plan-change, rules/rust, verify-change | helped: L3 | misled: - | changed: -
- 2026-10-21 | task | feat(tui): P1c render blocks are the only transcript renderer | used: L3, plan-change, rules/rust, update-docs, verify-change | helped: L3 | misled: - | changed: -
- 2026-10-21 | task | P2 selection and copy: mouse selection over Text Projections, platform clipboard with OSC 52 fallback, /copy, tui.toml mouse/copy tables; gate passed, 525 tests | used: L3, plan-change, verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Restored content-fit width for markdown code blocks and table outer box after user correction; tool panes stay full width; gate passed, 527 tests | used: L3, verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Inset tool output and answer code/tables with blank rows, right-aligned tool status; gate passed, 529 tests | used: L3, verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Dropped the chat pane title row; edge-row drag scroll; clipboard exit status race fixed; gate passed, 529 tests | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Hovered tool toggle row highlights instead of underline; gate passed, 529 tests | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Copy button on code block headers; gate passed, 531 tests | used: L3, verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Tool toggle hover highlights only text runs; gate passed, 531 tests | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | Tool toggle hover brightens text instead of lifting background; gate passed, 531 tests | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | tool call rows spin a braille circle instead of the bouncy fill; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | busy thinking text shimmers with one sweeping band instead of a sine wave; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | adjacent tool calls group on a rail, blank rows separate unlike entries, sub-second durations hidden; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | dropped the tool call grouping rail on user request, kept spacing and sub-second duration hiding; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | a run of adjacent tool calls is indented one column instead of a rail; asked the user to disambiguate a terse layout request with previews; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | table stripe now runs under the inner column separators; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | task | status line shows ~-shortened dir and git branch (read from HEAD, worktree-aware) on the right; gate passed | used: verify-change | helped: - | misled: - | changed: -
- 2026-10-21 | curate | proposed promoting L3 into rules/rust | used: - | helped: - | misled: - | changed: P5
- 2026-10-21 | task | feat(tui): append chat messages to the session log instead of rewriting it | used: plan-change, rules/compatibility, rules/docs, rules/git, rules/rust, update-docs, verify-change | helped: rules/compatibility, verify-change | misled: - | changed: -
- 2026-10-22 | task | feat(tui): search the transcript with ctrl+f | used: plan-change, rules/docs, rules/git, rules/rust, update-docs, verify-change | helped: plan-change, verify-change | misled: - | changed: -
- 2026-10-22 | task | feat(tui): one-row status bar with an opt-in developer row | used: rules/compatibility, rules/rust, update-docs, verify-change | helped: rules/compatibility | misled: - | changed: -
- 2026-10-22 | task | feat(tui): export the transcript to a pager or a file | used: L1, L3, plan-change, rules/git, verify-change | helped: L1, L3 | misled: - | changed: L6
- 2026-10-22 | task | feat(tui): keyboard transcript mode on ctrl+o | used: L3, L4, plan-change, rules/git, verify-change | helped: L4 | misled: - | changed: L7
- 2026-10-22 | task | P1d terminal width profile measured at startup; tmux probe disproved the ADR's env rule; gate green, verified in tmux both modes | used: plan-change, verify-change | helped: - | misled: - | changed: -
- 2026-10-22 | task | chat /undo: daemon undo records + chat_agent.undo RPC + TUI /undo; gate green, verified with a test daemon in tmux | used: plan-change, verify-change | helped: - | misled: - | changed: -
- 2026-10-22 | task | feat(kotelid): agent graph in the web dashboard (roadmap 2.3); history backfill from cursor 0, manual SSE reconnect, task-end settles nodes; gate green, verified in headless Chromium over CDP | used: L1, plan-change, rules/docs, rules/git, update-docs, verify-change | helped: - | misled: - | changed: -
- 2026-10-22 | task | feat(kotelid): agent canvas G1 - draggable cards, ports and wires, pan/zoom, toolbar, read-only agent pane; gate green, verified with real mouse input over CDP | used: L1, plan-change, rules/docs, rules/git, update-docs, verify-change | helped: - | misled: - | changed: -
- 2026-10-22 | task | feat: agent steering G2 - agent.steer RPC/route, worker ask/interrupt/take control with wait-aware deadline, web pane composer and approvals; gate green, verified live on a slow fake model through Chromium | used: L1, plan-change, rules/compatibility, rules/docs, rules/git, rules/rust, update-docs, verify-change | helped: - | misled: - | changed: -
- 2026-10-22 | task | feat(tui): agent canvas G3 - draggable box-drawn cards with ports and elbow wires, mouse/keys pan and move, steering pane with composer and Alt keys; gate green, verified in tmux with real SGR mouse drag and live steering on a fake-model daemon | used: L1, L4, plan-change, rules/docs, rules/rust, update-docs, verify-change | helped: - | misled: - | changed: -
- 2026-10-24 | task | feat: S1 tasks belong to their session (ADR-0012 recorded verbatim first); gate green; live delegation check skipped after the TUI used the owner's local LM Studio profile instead of the fake model | used: L1, plan-change, rules/compatibility, rules/docs, rules/rust, update-docs, verify-change | helped: - | misled: - | changed: -
- 2026-10-24 | task | feat: graph per session rooted at its chat agent (ADR-0012 S2) | used: L1, L3, L4, plan-change, rules/docs, rules/rust, update-docs, verify-change | helped: L1, verify-change | misled: - | changed: L8
- 2026-10-24 | curate | curation: L3 promotion is already pending as P5; no other suggestions | used: - | helped: - | misled: - | changed: -
- 2026-10-26 | task | feat!: only agents create tasks (ADR-0012 S3) | used: L1, L3, plan-change, rules/compatibility, rules/docs, rules/rust, run-terminal-acceptance, update-docs, verify-change | helped: rules/compatibility, verify-change | misled: - | changed: P6
- 2026-10-26 | task | feat(cli): koteli-cli ask runs one daemon chat turn for scripts | used: L1, plan-change, rules/compatibility, rules/docs, rules/rust, update-docs, verify-change | helped: verify-change | misled: - | changed: -
- 2026-10-26 | task | refactor(graph): share the agent graph model in koteli-graph (G1) | used: L3, plan-change, refactor-safely, rules/architecture, rules/docs, rules/git, rules/rust, update-docs, verify-change | helped: refactor-safely, verify-change | misled: - | changed: P7
- 2026-10-26 | task | feat(cli): ask reports its turn's tasks and exits 5 when one failed | used: L1, L3, plan-change, rules/compatibility, rules/docs, rules/rust, update-docs, verify-change | helped: L1, verify-change | misled: - | changed: L9
