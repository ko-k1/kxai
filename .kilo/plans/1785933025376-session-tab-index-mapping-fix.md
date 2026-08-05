# Plan: Fix Alt+index / session-tab number mismatch after Ctrl+Click split

## Problem

When a session tab is opened in a split view via **Ctrl+Click** (or Ctrl+Enter), the
numbered **tab labels** on the tab bar no longer match the sessions that **Alt+1..4**
jumps to, and the `/tabs` summary reorders them. The user lands on the wrong session
and the displayed "session number" is wrong.

## Root Cause (confirmed)

Three consumers of the "session tab order" use **two different orderings** for the
same set of tabs:

1. **Tab bar display** — `apps/tui/src/view/chat.rs` `render_tab_bar` →
   `tab_bar_tab_groups` / `tab_bar_tab_ids`. This groups split-pane tabs together:
   it flattens `[tabs within each split group, in group order]` followed by
   `[ungrouped session tabs in insertion order]`, and numbers each `index + 1`.
2. **Alt+N jump** — `apps/tui/src/app/chat.rs:863` `focus_chat_tab_index`, which does
   `workspace.tabs().iter().filter(session_id.is_some()).nth(index)` — i.e. raw
   **insertion order**.
3. **`/tabs` summary** — `apps/tui/src/update/chat/slash.rs:443` `live_tab_summary`,
   which iterates `workspace.tabs()` (insertion order) and numbers
   `labels.len() + 1`.

`focus_chat_tab_index` and `live_tab_summary` (2,3) use insertion order, while the
visual tab bar (1) uses group-first order. They only agree when no split group has
reordered tabs relative to insertion order.

A split group is created as `[focused_pane, clicked_tab]` (`workspace.rs:297`
`SplitGroup::new(vec![self.focused_pane, tab_id])`). Since the focused pane almost
always precedes the clicked tab in insertion order only by accident, the group order
diverges from insertion order → the displayed number and the Alt+N target disagree.

### Minimal repro (matches existing test `tab_bar_combines_split_tabs_and_separates_saved_tabs`)
- Insertion order: `[first(One), hidden(Two), third(Three)]`
- `split_focused_with_tab(third)` then `focus_tab(hidden)` → split group `[first, third]`,
  `hidden` ungrouped.
- Tab bar display order (`tab_bar_tab_ids`): `[first, third, hidden]` → shown as
  `1 One, 2 Three, 3 Two`.
- `focus_chat_tab_index` (insertion order): Alt+1→first, **Alt+2→hidden(Two)**, **Alt+3→third(Three)**.
- Mismatch: Alt+2 focuses "Two" but the bar labels "Two" as **3**; Alt+3 focuses "Three"
  but the bar labels it as **2**.

The Ctrl+Click path itself is correct (it splits/ focuses by visual hit area); only
the keyboard index mapping and the summary text diverge from the bar.

## Design Decision

Unify on the **tab-bar display order** as the single source of truth:
`[tabs within each split group, in group order] + [ungrouped session tabs in
insertion order]`. This preserves the intentional visual grouping (split panes stay
adjacent) and makes the bar numbers, Alt+N jumps, and `/tabs` summary consistent.

The canonical ordering lives in the model (which owns `tabs` / `split_groups`), not the
view, so the view and keyboard handlers cannot drift again.

## Implementation Tasks

1. **`apps/tui/src/model/chat/workspace.rs`** — add model methods (next to
   `split_tab_groups` at line 208):
   - `pub fn session_tab_groups(&self) -> Vec<Vec<ChatTabId>>` — replicates the current
     view `tab_bar_tab_groups` body: for each split group keep only tabs whose
     `session_id.is_some()`, drop empty groups; then append each ungrouped session tab
     (not present in any group) as a singleton group, preserving insertion order.
   - `pub fn session_tab_ids(&self) -> Vec<ChatTabId>` — flatten of the above
     (equivalent to current view `tab_bar_tab_ids`).

2. **`apps/tui/src/view/chat.rs`** — make the view helpers delegate so the model is
   the only definition:
   - `tab_bar_tab_groups` → `workspace.session_tab_groups()`
   - `tab_bar_tab_ids` → `workspace.session_tab_ids()`
   - `render_tab_bar` (line 377) keeps using `tab_bar_tab_groups`; `show_tab_bar`
     (line 292) keeps using `tab_bar_tab_ids`. Existing `tab_bar_*` tests must stay
     green (behavior identical via delegation).

3. **`apps/tui/src/app/chat.rs`** — fix `focus_chat_tab_index` (line 863):
   - Replace `workspace.tabs().iter().filter(|tab| tab.session_id.is_some()).nth(index)`
     with `workspace.session_tab_ids().get(index)`.
   - `set_current_session_to_focused()` already runs afterward; no other change.

4. **`apps/tui/src/update/chat/slash.rs`** — fix `live_tab_summary` (line 443):
   - Iterate `workspace.session_tab_ids()` instead of `workspace.tabs()` filtered, so
     the `/tabs` summary order and numbering match the tab bar. Keep the existing
     title/agent-busy/focus-marker lookups (resolve the tab via `workspace.tab(id)`).

## Validation

- `cargo test -p kxai-tui` (workspace + view + update + session tests). Existing
  `tab_bar_*` tests prove delegation preserves exact ordering.
- `cargo clippy -p kxai-tui` / `cargo check -p kxai-tui` clean.
- Add tests:
  - Model: `session_tab_groups`/`session_tab_ids` return group-first order after a split
    that reorders (e.g. `[first, third]` group + `hidden` ungrouped →
    `[first, third, hidden]`).
  - Integration: after `split_focused_with_tab` reorders tabs, `focus_chat_tab_index(N)`
    focuses the same tab the bar labels `N+1` (i.e. `session_tab_ids()[N]`); assert
    `focused_tab_id() == session_tab_ids()[N]`.
  - `live_tab_summary` order matches `session_tab_ids()`; displayed `display_idx` equals
    the tab-bar position + 1.

## Risks / Edge Cases

- Blank tabs (Ctrl+N, `session_id == None`) are excluded from numbering AND jumping in
  both the bar and the jump path — consistent; `session_tab_ids` already filters them.
- Alt+1..4 only covers indices 0..=3 (`chat.rs:414` `('1'..='4')`). `session_tab_ids().get(index)`
  returns `None` beyond the list → no-op, same as today.
- `set_current_session_to_focused()` must keep running after a successful jump so the
  session store `current_id` and shell sync update (unchanged).
- No existing test asserts the old (buggy) insertion-order behavior of
  `focus_chat_tab_index`; none found via `focus_chat_tab_index` grep (single caller
  `chat.rs:415`).

## Out of Scope

- Changing the visual split-grouping UX of the tab bar.
- Session picker (`up/down/enter`) indexing — separate, filtered list.
- `live_tab_summary` token/model/detail fields — only the ordering/numbering changes.
