# TUI transcript search (ADR-0011 P3)

Status: complete — 2026-10-22 (real-terminal check still to be run by the user)

## Goal

`Ctrl+F` finds text anywhere in a chat pane's transcript, as
[ADR-0011](../../docs/adr/0011-tui-render-blocks.md) decision 7 describes: a
search bar in place of the composer (the draft is kept), literal smart-case
matching over every entry's Text Projection whether laid out or not,
including collapsed thoughts and tool output, `current/total`, next and
previous, the current match scrolled into view (its block expanded if
collapsed), and visible matches highlighted with the current one distinct.

## Scope

- In: per-pane search state and bar; search text per entry (cached); match
  list kept current while entries stream, are added, or change; navigation
  with expand and scroll; highlight painting; two derived theme colors;
  docs and changelog.
- Out (ADR non-goals and later phases): regex or cross-session search,
  search inside the composer or overlays, `/` search in a keyboard transcript
  mode (P4), P1d width detection.

## Design

- **Search text per entry.** The entry's projection as if every collapsible
  part were expanded: answers and thoughts use `markdown_projection` (a
  collapsed thought already projects its text); a finished tool call is laid
  out with `expanded: true` into a throwaway cache. Cached per pane by entry
  render key. INVARIANT checked by tests: this text equals the projection the
  entry has once expanded, at any width, so a match's byte range highlights
  the right columns after expansion.
- **Matches.** `render::find` over each search text gives
  `(entry, byte range)` in transcript order. Recomputed on a query edit; on
  an entry change only that entry's matches are redone. The current match is
  kept by `(entry, range)` and re-found after a recompute; opening the bar
  picks the first match at or below the viewport top.
- **Navigation.** `Enter`/`↓` next, `Shift+Enter`/`↑` previous, wrapping at
  both ends. A current match in a collapsed thought or tool expands it
  (`expanded = true`, the same as clicking its toggle). The match's entry is
  laid out, the row holding its first byte is found from the line text map,
  and scroll moves so that row sits a third of the way down the viewport;
  `auto_scroll` turns off, as with any manual scroll.
- **Bar.** Replaces the composer rows while open: `find: <query>` with a
  cursor, then `current/total` (or `no matches`) right-aligned. `Esc` closes
  it and the composer reappears with its draft, cursor, and attachments as
  they were. `PageUp`/`PageDown` and the mouse still scroll; other keys edit
  the query. `Ctrl+F` while open keeps it open. Each pane has its own bar.
- **Highlight.** After the selection pass, `render_transcript` paints
  visible matches with `theme().search_match` and the current one with
  `theme().search_current`, through `render::columns` and `render::paint`.
  Both colors are mixed from the palette like `selection`, so saved custom
  themes need no new keys.

## File changes

| File | Change |
|---|---|
| `apps/tui/src/app/state.rs` | `ChatPaneRenderState::search: Option<TranscriptSearch>` (query, cursor, matches, current, search-text cache) |
| `apps/tui/src/update/chat/search.rs` (new) | Open/close, query editing, next/previous, recompute, expand-and-scroll to the current match |
| `apps/tui/src/update/chat.rs` | Route `Ctrl+F` and keys while the bar is open to `search.rs` |
| `apps/tui/src/view/chat.rs` | Search text per entry; paint match highlights in `render_transcript`; current-match row lookup |
| `apps/tui/src/view/chat/overlays.rs` | Draw the search bar in place of the composer |
| `apps/tui/src/theme.rs` | `search_match`, `search_current` derived colors |
| `docs/agents/interaction-model.md`, `CHANGELOG.md`, this plan | Key binding, behavior, progress |

`render/overlay.rs` keeps `find`, `columns`, and `paint` as they are.

## Behavior and compatibility

New key `Ctrl+F` in the chat view (unbound today). No wire, persisted,
config, or CLI change. Theme files are unchanged.

## Tests

- Success: search text equals the expanded projection for every entry kind
  at widths 40, 80, and 200; matches in entries never laid out are found and
  counted; next/previous wrap at both ends; a match in a collapsed thought
  and in a collapsed tool output expands it and scrolls its row into view;
  highlight columns land on the matched text at several widths, including a
  wide grapheme; `Esc` restores the draft and cursor; smart-case; a streamed
  token that adds a match updates the total and keeps the current match.
- Failure: an empty query shows no count and paints nothing; no matches
  shows `no matches` and `Enter` does nothing; a current match whose entry
  disappears (compaction, `/clear`) moves to the nearest remaining match or
  clears; a zero-height pane does not panic.
- Budget: first search on the 450-entry seeded session measured by a new
  bench `tui/search_first_887k` and a probe; target within the spike's
  projection build (37.9 ms) plus `find` (1.14 ms), later keystrokes under
  2 ms.

## Verification

```sh
cargo test -p koteli
cargo bench -p koteli --features phase0-bench --bench phase0 -- "tui/search"
python .agents/skills/verify-change/scripts/gate.py --exclude-gui
```

Manual (user): `Ctrl+F` in a real terminal on the seeded session.

## Steps

Each step is a commit with the gate green; one PR.

| Step | Change |
|---|---|
| S1 | Search text per entry, its cache, match list; equality and finding tests; bench |
| S2 | Bar, key routing, open/close with the draft kept |
| S3 | Next/previous, expand collapsed blocks, scroll to the current match |
| S4 | Highlights and theme colors |
| S5 | Docs, changelog, plan log |

## Risks

- Tool-call layout may not be width-independent in its projection (diff
  gutters, wrapped headings). S1's equality test catches it; the fallback is
  to search the laid-out projection at the pane width and redo matches on
  resize.
- Laying out every tool call for its search text costs syntect time on the
  first search; if the bench misses the budget, tool search texts are built
  over frames like deferred highlights.

## Approvals needed

- More than two files and a behavior change (new key): this plan.
- No new dependency, deletion, rename, or persisted schema.

## Progress log

- 2026-10-21 — Plan drafted after P4a merged (PR #24).
- 2026-10-22 — Agreed ("go ahead") and done in one PR. Deviations: the
  view-side search lives in `view/chat/search.rs` (not `view/chat.rs`);
  `render_transcript` takes the selection and search as `TranscriptMarks`
  (Clippy's argument limit); the budget is measured by the ignored
  `search_probe` test, not a criterion bench, because the bench library does
  not export `view` or `app`. The equality invariant held at 40/80/200 for
  every entry kind on the first try. The first probe (887 KB, 2,175 entries,
  725 collapsed tool calls) took 905 ms, 894 ms of it tool calls:
  `highlight_code_line_spans` ignored the highlight deadline and built a
  syntect highlighter per line. A `without_highlighting` scope (search only)
  brought it to 125 ms, still over the ~40 ms target, so the planned
  fallback went in: texts build 8 ms a frame, the count shows `…` (or
  `searching…`) until complete, the pane keeps frames coming, and a new
  query wraps to the top only once every text is in. Probe now: 16 frames,
  longest 10.4 ms, 152 ms wall; keystroke 2.4 ms (target was 2 ms). Tests:
  10 in `view/chat/search.rs`, 10 in `update/chat/search.rs`; 566 bin tests
  pass; Clippy clean with and without `phase0-bench`.
