//! How many cells a grapheme takes on the terminal in use.

use std::borrow::Cow;
use std::cell::Cell;

use unicode_segmentation::UnicodeSegmentation;

use crate::markdown::grapheme_width;

/// U+FE0F: asks for emoji presentation of the symbol before it.
const VS16: char = '\u{FE0F}';
/// U+200D: joins emoji into one cluster.
const ZWJ: char = '\u{200D}';

/// The grapheme printed at startup to measure the terminal: two cells per
/// cluster, one per code point.
pub(crate) const PROBE_GRAPHEME: &str = "\u{25B6}\u{FE0F}";

thread_local! {
    static ACTIVE_PROFILE: Cell<Option<TerminalWidthProfile>> = const { Cell::new(None) };
}

/// How the terminal in use sizes a grapheme cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TerminalWidthProfile {
    /// kitty, ghostty, tmux 3.7: one width per cluster, as ratatui measures it.
    #[default]
    PerCluster,
    /// Code point widths add up, so `▶️` takes one cell. Also the guess for a
    /// terminal that cannot be measured.
    PerCodePoint,
}

/// The profile the transcript is laid out with: the one measured at startup,
/// or `PerCluster` before any measurement (tests, headless renders).
///
/// WHY: per thread, as `theme()` is, so tests that set a profile cannot leak
/// it into each other; the UI draws on the thread that measured.
pub fn active_profile() -> TerminalWidthProfile {
    ACTIVE_PROFILE.get().unwrap_or_default()
}

pub fn set_active_profile(profile: TerminalWidthProfile) {
    ACTIVE_PROFILE.set(Some(profile));
}

impl TerminalWidthProfile {
    /// The profile a terminal has when printing `PROBE_GRAPHEME` moved the
    /// cursor `cells` columns; `None` for an advance no profile explains.
    pub fn from_advance(cells: u16) -> Option<Self> {
        match cells {
            2 => Some(Self::PerCluster),
            1 => Some(Self::PerCodePoint),
            _ => None,
        }
    }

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
    fn advance_of_the_probe_picks_the_profile() {
        assert_eq!(
            TerminalWidthProfile::from_advance(2),
            Some(TerminalWidthProfile::PerCluster)
        );
        assert_eq!(
            TerminalWidthProfile::from_advance(1),
            Some(TerminalWidthProfile::PerCodePoint)
        );
        assert_eq!(TerminalWidthProfile::from_advance(0), None);
        assert_eq!(TerminalWidthProfile::from_advance(3), None);
        assert_eq!(
            TerminalWidthProfile::PerCluster.width(PROBE_GRAPHEME),
            2,
            "the probe must tell the profiles apart"
        );
        assert_eq!(TerminalWidthProfile::PerCodePoint.width(PROBE_GRAPHEME), 1);
    }

    #[test]
    fn active_profile_is_per_cluster_until_set() {
        std::thread::spawn(|| {
            assert_eq!(active_profile(), TerminalWidthProfile::PerCluster);
            set_active_profile(TerminalWidthProfile::PerCodePoint);
            assert_eq!(active_profile(), TerminalWidthProfile::PerCodePoint);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn per_cluster_keeps_the_grapheme() {
        let profile = TerminalWidthProfile::PerCluster;
        assert_eq!(profile.display("▶\u{FE0F}"), "▶\u{FE0F}");
        assert_eq!(profile.width("▶\u{FE0F}"), 2);
        assert_eq!(TerminalWidthProfile::PerCodePoint.width("▶\u{FE0F}"), 1);
    }
}
