use ratatui::buffer::CellWidth;
use unicode_segmentation::UnicodeSegmentation;

/// Return the terminal cells one grapheme cluster occupies.
///
/// WHY: ratatui lays text out one grapheme cluster at a time and sizes each
/// with `CellWidth`. Summing per-`char` widths instead over-counts modifier,
/// ZWJ and flag sequences (`👍🏽` = 4, `👨‍👩‍👧` = 6) and pulls padded borders
/// out of line, so every measurement here uses ratatui's own rule.
pub(crate) fn grapheme_width(grapheme: &str) -> usize {
    // INVARIANT: ratatui drops graphemes containing control characters
    // (`Span::styled_graphemes`), so they occupy no cells.
    if grapheme.contains(char::is_control) {
        return 0;
    }
    usize::from(grapheme.cell_width())
}

/// Return the terminal display width of a string slice.
pub(crate) fn str_display_width(s: &str) -> usize {
    s.graphemes(true).map(grapheme_width).sum()
}

/// Whether a line may break between `before` and `after` without a space.
///
/// WHY: CJK text has no spaces, so a space-only wrapper falls back to the
/// last space it saw — stranding a list bullet or an English word on its
/// own row. Wide (CJK) cells may break between each other, except where
/// line-start/line-end punctuation rules (kinsoku) forbid it.
pub(crate) fn wide_break_before(before: &str, after: &str) -> bool {
    const NO_LINE_START: &str =
        "、。，．・：；？！ー）」』】〕〉》｝］〙〗ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ々";
    const NO_LINE_END: &str = "（「『【〔〈《｛［〘〖";
    (grapheme_width(before) == 2 || grapheme_width(after) == 2)
        && !after.chars().all(|ch| NO_LINE_START.contains(ch))
        && !before.chars().all(|ch| NO_LINE_END.contains(ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_width_matches_cells_ratatui_draws() {
        for (grapheme, cells) in [
            ("a", 1),
            ("界", 2),
            ("🚀", 2),
            ("👍🏽", 2),
            ("👨‍👩‍👧", 2),
            ("🇯🇵", 2),
            ("\n", 0),
            ("\r\n", 0),
        ] {
            assert_eq!(grapheme_width(grapheme), cells, "{grapheme:?}");
        }
        assert_eq!(str_display_width("a👍🏽b"), 4);
    }
}
