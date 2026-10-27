# Large graphs keep live agents; the dashboard graph works by keyboard and screen reader

Status: complete — 2026-10-27

## Goal

Close Phase 2's last roadmap box, "Complete accessibility and large-graph
behavior". When a graph is full, it drops finished agents before a running
one or one that waits for a human. The dashboard's canvas can be walked with
Tab in tree order, a focused card is always in view, a screen reader hears
when a worker needs a human, and the canvas respects reduced motion.

## Today (checked in code)

- Every graph holds at most 256 nodes and drops the oldest one, whatever its
  state: `AgentGraph::add_node` (`crates/graph/src/lib.rs`, `nodes.remove(0)`)
  and `applyEvent` in `apps/kotelid/web/graph.js` (`graph.nodes.shift()`).
  Since D1 the daemon keeps one graph for its whole life, so after 256 agents
  a running coordinator, or a worker waiting for approval, can leave every
  client's graph while its own workers stay, as roots.
- The dashboard's cards are focusable (`tabIndex = 0`, `role="group"`, an
  `aria-label` with title, label, and state), Enter or Space opens the pane,
  and the arrow keys move the focused card. But:
  - `renderGraph` (`index.html`) appends a card when its agent first appears,
    so the order of the DOM, which is the Tab order, is arrival order rather
    than the tree. A worker spawned after a later sibling's subtree comes
    last.
  - Tab to a card outside the view does not pan to it. The canvas is
    `overflow: hidden` with a CSS transform, so the browser's own scroll
    into view can shift the canvas's scroll offset instead (to check live).
  - `needs you` is a border and a word on the card. Only the open pane's
    body is a live region, so a screen reader hears nothing when a worker on
    another card starts to wait.
  - `.card` has `transition: transform 0.15s`, as do list rows, and there is
    no `prefers-reduced-motion` rule.
- The TUI's `j`/`k` selection already reveals the selected card
  (`reveal_selected`, `apps/tui/src/update/graph.rs`), and its states are
  words, not only colours. The GUI's Tab and Shift+Tab select in layout
  order and pan into view.
- GPUI 0.2.2 has no accessibility API (no AccessKit, nothing in its
  source), so the GUI cannot expose cards to a screen reader.

## Scope

- In: `koteli-graph` eviction, `graph.js` eviction and tests, the dashboard
  canvas (`index.html`), docs.
- Out: GUI screen-reader support (no GPUI API; recorded in `dev/gaps.md`);
  a larger node bound or per-session bounds (256 stays the bound; the
  snapshot frame budget in the daemon-graph plan assumes it); search or
  filtering of agents; TUI changes (already keyboard-driven and textual).

## Phases (one PR each, in order)

### G1: a full graph drops finished agents first

| File | Change and why |
|---|---|
| `crates/graph/src/lib.rs` | `add_node` at the bound drops the oldest node that is done or failed; only when every node is live does it drop the oldest. It still returns the dropped id, so the TUI and GUI let go of selection and pane as today. Tests: a settled node goes before an older live one; with no settled node the oldest goes; the existing bound test keeps passing |
| `apps/kotelid/web/graph.js`, `graph.test.js` | the same rule for `AgentNodeSpawned`, with the same tests |
| `docs/operations/node-graph.md`, `CHANGELOG.md` | the bound's rule in "The daemon's graph" and in the three clients' bullets |

The daemon's graph gets this through `koteli-graph`, so the snapshot, the
TUI, the GUI, and the dashboard drop the same agents.

### G2: the dashboard's canvas by keyboard and screen reader

| File | Change and why |
|---|---|
| `apps/kotelid/web/index.html` | `renderGraph` keeps the cards in layout order in the DOM (moves only cards that are out of place, and puts focus back if a move took it away), so Tab walks the tree; a focused card that is not wholly in view is panned into view, and the canvas's own scroll offset is held at 0; a visually hidden `role="status"` region says "<title> needs you" when a worker starts to wait for a human (once per wait, not on replay of the snapshot); a `prefers-reduced-motion: reduce` rule drops the transitions |
| `apps/kotelid/web/graph.js`, `graph.test.js` | if the "starts to wait" test needs a pure helper (a node's waiting state before and after an event), it lives here with a test |
| `docs/operations/node-graph.md`, `docs/vision/roadmap.md`, `dev/gaps.md`, `CHANGELOG.md` | the dashboard bullets; the roadmap box ticked; `dev/gaps.md` keeps the GUI's missing screen-reader support as the one open item |

## Behavior and compatibility

- Visible: a long-lived daemon's graph keeps running agents and agents that
  wait for a human; finished ones go first. In the dashboard, Tab follows
  the tree and brings each card into view, a screen reader announces a
  worker that needs a human, and reduced motion turns off the transitions.
- No wire, persisted, API, config, or CLI change. The snapshot holds the
  same fields; which nodes it holds changes.

## Tests

- Success: `koteli-graph` and `bun test` cases for the eviction rule; the
  TUI and GUI bound tests keep passing (`cargo test -p koteli -p
  koteli-gui`).
- Failure: a graph whose nodes are all live still drops the oldest; a
  needs-you announcement does not repeat while the same wait lasts.
- The dashboard's DOM order, focus panning, and the live region are checked
  in headless Chromium (no DOM test harness in the repo).

## Verification

`cargo test -p koteli-graph -p koteli-application`, `bun test
apps/kotelid/web/`, the full gate. Live, on the scratch daemon with the
delegating fake model in headless Chromium: Tab order equals the layout
order after a late worker, Tab to an off-screen card pans to it, the status
region gets the announcement when a worker waits for approval, and the
emulated `prefers-reduced-motion` media turns off the card transition.

## Risks and rollback

- Moving a focused card in the DOM blurs it in Chromium; G2 restores focus
  and is checked live.
- An eviction that skips live nodes keeps a graph of 256 live agents
  working as today (oldest dropped). Each phase is one PR to revert.

## Approvals needed

None: no dependencies, deletions, renames, persisted schemas, or migration
guides. Ticking the roadmap box with the GUI's screen-reader support left
open in `dev/gaps.md` is a call for you; the alternative is to leave the
box open for it.

## Progress log

- 2026-10-27 — drafted on `feat/graph-large-accessible` from origin/master
  694d990 (after #59). Next: agreement.
- 2026-10-27 — agreed ("next implementation"); the roadmap question was
  not answered, so G2 takes the plan's default (tick the box, the GUI's
  screen-reader support stays open in `dev/gaps.md`). G1 built: `add_node`
  and `graph.js` drop the oldest settled node first. Verified:
  `koteli-graph` 30 (1 new), `bun test` 54 (1 new), the TUI, GUI, and
  application graph tests, full gate (10 steps). Not live: filling a
  daemon to 256 agents; the daemon folds through the same `add_node`.
  Next: G2.
- 2026-10-27 — G1 merged (#61). G2 built on `feat/graph-canvas-a11y`.
  Changes from the draft: `layout` lists cards in scope order (all
  session roots first in the overview), so the Tab order needs a new
  `treeOrder` walk, not the layout's order; the pan on focus is for
  keyboard focus only (`:focus-visible`), so a press on a card at the edge
  does not move the view under a drag; no announcements while the page
  rebuilds from the event history. The live check found a D3 bug, fixed
  here: cards name agents `agent-<uuid>` and events the bare uuid, so no
  live event reached an agent from the snapshot (its control, steps, and
  approvals froze, and its new workers became roots); the D3 tests used
  the prefixed id on both sides. Verified: `bun test` 58 (4 new), full
  gate. Live in headless Chromium on the scratch daemon, two sessions in
  the overview: before, DOM and Tab order were both roots first, Tab to an
  off-screen card left it out of view, no status region, transitions on
  under reduced motion; after, the Tab walk equals the tree walk, Tab pans
  to the off-screen card (canvas scroll 0,0), a press at the edge keeps
  the view, reduced motion gives `0s`; taking control of a worker (fake
  model with 6 s worker calls) announced "… — notes/a.md needs you." and
  the card said `needs you`; a page opened while that worker waited
  announced nothing. The plan is complete.
