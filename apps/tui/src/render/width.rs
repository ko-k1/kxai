//! How many cells a grapheme takes on the terminal in use.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;

use crate::markdown::grapheme_width;

/// U+FE0F: asks for emoji presentation of the symbol before it.
const VS16: char = '\u{FE0F}';
/// U+200D: joins emoji into one cluster.
const ZWJ: char = '\u{200D}';

/// How the terminal in use sizes a grapheme cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TerminalWidthProfile {
    /// kitty, ghostty: one width per cluster, as ratatui measures it.
    #[default]
    PerCluster,
    /// tmux, screen, foot, alacritty: code point widths add up, so `▶️` takes
    /// one cell.
    PerCodePoint,
}

impl TerminalWidthProfile {
    /// What to draw for one source grapheme.
    ///
    /// WHY: ratatui sizes a cluster as a whole while a per-code-point terminal
    /// adds up its code points. Without the presentation selector and the
    /// joiners the two agree, at the cost of text presentation on such a
    /// terminal. The projection keeps the source grapheme, so copies are exact.
    pub fn display(self, grapheme: &str) -> Cow<'_, str> {
        match self {
            Self::PerCodePoint if grapheme.contains([VS16, ZWJ]) => Cow::Owned(
                grapheme
                    .chars()
                    .filter(|ch| *ch != VS16 && *ch != ZWJ)
                    .collect(),
            ),
            _ => Cow::Borrowed(grapheme),
        }
    }

    /// Cells one source grapheme takes once drawn.
    pub fn width(self, grapheme: &str) -> usize {
        self.display(grapheme)
            .graphemes(true)
            .map(grapheme_width)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    fn per_code_point(text: &str) -> usize {
        text.chars().map(|ch| ch.width().unwrap_or(0)).sum()
    }

    #[test]
    fn per_code_point_display_matches_what_such_a_terminal_draws() {
        let profile = TerminalWidthProfile::PerCodePoint;
        for grapheme in [
            "▶\u{FE0F}",
            "1\u{FE0F}\u{20E3}",
            "👨\u{200D}👩\u{200D}👧",
            "漢",
            "a",
        ] {
            for shown in profile.display(grapheme).graphemes(true) {
                assert_eq!(
                    grapheme_width(shown),
                    per_code_point(shown),
                    "{shown:?} from {grapheme:?}"
                );
            }
        }
    }

    #[test]
    fn per_cluster_keeps_the_grapheme() {
        let profile = TerminalWidthProfile::PerCluster;
        assert_eq!(profile.display("▶\u{FE0F}"), "▶\u{FE0F}");
        assert_eq!(profile.width("▶\u{FE0F}"), 2);
        assert_eq!(TerminalWidthProfile::PerCodePoint.width("▶\u{FE0F}"), 1);
    }
}
