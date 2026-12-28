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

/// `text` cut to at most `max_width` terminal cells, ending in `…` when it
/// does not fit; measured like [`str_display_width`], so wide and combined
/// characters never overshoot the budget.
pub(crate) fn ellipsize(text: &str, max_width: usize) -> String {
    const ELLIPSIS: &str = "…";
    if str_display_width(text) <= max_width {
        return text.to_string();
    }
    let budget = max_width.saturating_sub(grapheme_width(ELLIPSIS));
    if max_width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let width = grapheme_width(grapheme);
        if used + width > budget {
            break;
        }
        out.push_str(grapheme);
        used += width;
    }
    out.push_str(ELLIPSIS);
    out
}

/// What the daemon ends a fork's title with (`session.fork`).
const FORK_MARK: &str = " (fork)";

/// A session's title in at most `max_width` cells. A fork's keeps its mark:
/// cut like any text, it read as the session it was made from (T-514).
pub(crate) fn ellipsize_title(title: &str, max_width: usize) -> String {
    // The least of the title itself worth keeping the mark beside.
    const LEAST: usize = 4;
    let room = max_width.saturating_sub(str_display_width(FORK_MARK));
    match title.strip_suffix(FORK_MARK) {
        Some(source) if room >= LEAST => format!("{}{FORK_MARK}", ellipsize(source, room)),
        _ => ellipsize(title, max_width),
    }
}

/// `text` followed by spaces up to `max_width` terminal cells; text already
/// that wide comes back as it is. `format!("{text:<width$}")` pads by
/// `char`s, so a wide character there takes two cells and pushes the next
/// column out of line.
pub(crate) fn pad_to_width(mut text: String, max_width: usize) -> String {
    let pad = max_width.saturating_sub(str_display_width(&text));
    text.extend(std::iter::repeat_n(' ', pad));
    text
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

    #[test]
    fn ellipsize_cuts_by_cells_and_keeps_what_fits() {
        assert_eq!(ellipsize("short", 5), "short");
        assert_eq!(ellipsize("longer", 5), "long…");
        // A wide cell that would cross the budget is left out whole.
        assert_eq!(ellipsize("漢字漢字", 6), "漢字…");
        assert_eq!(ellipsize("漢字漢字", 5), "漢字…");
        assert_eq!(ellipsize("漢字漢字", 4), "漢…");
        assert_eq!(ellipsize("👨‍👩‍👧👨‍👩‍👧", 3), "👨‍👩‍👧…");
        assert_eq!(ellipsize("ab", 1), "…");
        assert_eq!(ellipsize("ab", 0), "");
        for (text, width) in [("漢字漢字", 5), ("a👍🏽b👍🏽c", 4), ("🇯🇵🇯🇵🇯🇵", 5)]
        {
            assert!(
                str_display_width(&ellipsize(text, width)) <= width,
                "{text:?}"
            );
        }
    }

    /// T-514: a fork's title is its source's with a mark at the end, which
    /// the cut took, so both read the same.
    #[test]
    fn a_cut_session_title_keeps_its_fork_mark() {
        assert_eq!(
            ellipsize_title("tell me about the fox (fork)", 18),
            "tell me ab… (fork)"
        );
        assert_eq!(ellipsize_title("Parser (fork)", 18), "Parser (fork)");
        assert_eq!(
            ellipsize_title("tell me about the fox", 18),
            "tell me about the…"
        );
        assert_eq!(ellipsize_title("漢字漢字漢字 (fork)", 12), "漢字… (fork)");
        // No room for the mark and any of the title.
        assert_eq!(ellipsize_title("a title (fork)", 8), "a title…");
    }

    #[test]
    fn pad_to_width_counts_cells_and_never_cuts() {
        assert_eq!(pad_to_width("ab".into(), 4), "ab  ");
        // A wide character fills two of the cells: `{:<6}` would add four.
        assert_eq!(pad_to_width("設定".into(), 6), "設定  ");
        assert_eq!(pad_to_width("too wide".into(), 3), "too wide");
        assert_eq!(pad_to_width(String::new(), 0), "");
    }
}
