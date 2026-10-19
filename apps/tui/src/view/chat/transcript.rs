//! Row arithmetic for the virtual transcript: entry offsets and the scroll
//! anchor that keeps the visible rows still while heights change.

use std::ops::Range;

use crate::app::ScrollAnchor;

/// Start row of every entry, plus the total row count at the end.
pub(super) fn entry_starts(heights: &[usize]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(heights.len() + 1);
    let mut row = 0;
    starts.push(row);
    for height in heights {
        row += height;
        starts.push(row);
    }
    starts
}

/// Entries with at least one row in `rows`.
pub(super) fn entries_in(starts: &[usize], rows: Range<usize>) -> Range<usize> {
    let count = starts.len().saturating_sub(1);
    // The first entry ending after the top row, then up to the first starting
    // at or after the bottom row.
    let first = starts[1..].partition_point(|&end| end <= rows.start);
    let end = first + starts[first..count].partition_point(|&start| start < rows.end);
    first..end.min(count)
}

/// The entry the viewport at `scroll` is pinned to: the first entry in view
/// whose height is exact (`exact`), or else the entry under the top row.
///
/// WHY: anchoring on rows the user has actually seen keeps them still when an
/// estimated entry above or around them renders at its real height.
pub(super) fn anchor_at(
    starts: &[usize],
    scroll: usize,
    rows: usize,
    exact: impl Fn(usize) -> bool,
) -> ScrollAnchor {
    let in_view = entries_in(starts, scroll..scroll + rows.max(1));
    let entry_idx = in_view
        .clone()
        .find(|&idx| exact(idx) && starts[idx + 1] > starts[idx])
        .unwrap_or(in_view.start);
    ScrollAnchor {
        entry_idx,
        entry_row: starts.get(entry_idx).copied().unwrap_or(0) as isize - scroll as isize,
        scroll,
    }
}

/// The scroll that puts the anchor's entry back on its viewport row.
///
/// An entry that shrank keeps at least its last row in view.
pub(super) fn anchored_scroll(starts: &[usize], anchor: ScrollAnchor) -> usize {
    let Some((&start, &end)) = starts
        .get(anchor.entry_idx)
        .zip(starts.get(anchor.entry_idx + 1))
    else {
        return anchor.scroll;
    };
    let last_row = end.saturating_sub(1).max(start);
    let scroll = start as isize - anchor.entry_row;
    let scroll = scroll.min(last_row as isize).max(0);
    scroll as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_in_finds_every_entry_touching_the_rows() {
        let starts = entry_starts(&[3, 0, 2, 5]);
        assert_eq!(starts, [0, 3, 3, 5, 10]);

        assert_eq!(entries_in(&starts, 0..1), 0..1);
        assert_eq!(entries_in(&starts, 2..4), 0..3);
        assert_eq!(
            entries_in(&starts, 3..5),
            2..3,
            "an empty entry touches no row"
        );
        assert_eq!(entries_in(&starts, 9..20), 3..4);
        assert_eq!(entries_in(&starts, 10..12), 4..4);
        assert_eq!(entries_in(&entry_starts(&[]), 0..5), 0..0);
    }

    #[test]
    fn an_anchor_keeps_its_row_when_an_entry_above_changes_height() {
        // Entry 1 is in view from row 8 of 10; entry 0 above is an estimate.
        let before = entry_starts(&[10, 6, 4]);
        let anchor = anchor_at(&before, 8, 5, |idx| idx != 0);
        assert_eq!(anchor.entry_idx, 1);
        assert_eq!(anchor.entry_row, 2);

        // Entry 0 rendered at 25 rows: entry 1 moved down 15 rows, and so
        // does the scroll.
        let after = entry_starts(&[25, 6, 4]);
        assert_eq!(anchored_scroll(&after, anchor), 23);
    }

    #[test]
    fn an_anchor_inside_an_entry_survives_that_entry_shrinking() {
        let before = entry_starts(&[2, 20, 4]);
        let anchor = anchor_at(&before, 15, 5, |_| true);
        assert_eq!((anchor.entry_idx, anchor.entry_row), (1, -13));

        let after = entry_starts(&[2, 6, 4]);
        assert_eq!(anchored_scroll(&after, anchor), 7, "its last row stays");
    }
}
