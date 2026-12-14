//! How a pane's one-shot motions colour a frame. Every fade blends RGB
//! colours; a named palette colour cannot blend, so it shows the motion's
//! end at once.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
};

use crate::app::Motion;
use crate::theme::*;

use super::shimmer::{WaveColors, wave_spans};

/// Share of a bar's intro its text takes to fade in.
const INTRO_FADE_SHARE: f64 = 1.0 / 3.0;

/// The colour `progress` of the way from `from` to `to`.
pub(super) fn fade(from: Color, to: Color, progress: f64) -> Color {
    match (from, to) {
        (Color::Rgb(..), Color::Rgb(..)) => blend(from, to, progress),
        _ => to,
    }
}

/// `line` with each foreground faded in from `background`, as far as a
/// bar's intro has run; the line as it is once the intro ends.
pub(super) fn faded_in(
    line: Line<'static>,
    background: Color,
    intro: Option<Motion>,
) -> Line<'static> {
    let Some(intro) = intro else {
        return line;
    };
    fade_line(line, background, intro.eased_until(INTRO_FADE_SHARE))
}

/// `line` with each foreground `progress` of the way from `background` to
/// its own colour: 0 hides the text, 1 leaves it as it is.
pub(super) fn fade_line(line: Line<'static>, background: Color, progress: f64) -> Line<'static> {
    let style = line.style;
    let spans = line
        .spans
        .into_iter()
        .map(|span| {
            let color = span.style.fg.unwrap_or(theme().text);
            let style = span.style.fg(fade(background, color, progress));
            Span::styled(span.content, style)
        })
        .collect::<Vec<_>>();
    Line::from(spans).style(style)
}

/// Fade the text of the `width` cells at (`x`, `y`) in from `background`:
/// `progress` 0 hides it, 1 leaves it as it is.
pub(super) fn fade_in_cells(
    buffer: &mut Buffer,
    (x, y): (u16, u16),
    width: u16,
    background: Color,
    progress: f64,
) {
    let area = Rect::new(x, y, width, 1).intersection(buffer.area);
    for column in area.left()..area.right() {
        let cell = &mut buffer[(column, y)];
        if cell.fg != Color::Reset {
            cell.fg = fade(background, cell.fg, progress);
        }
    }
}

/// Light the outcome mark (`✓` or `✗`) that leads the `width` cells at
/// (`x`, `y`): it starts in the text colour and settles to its own by
/// `progress`. Returns whether a mark was found.
pub(super) fn light_mark(
    buffer: &mut Buffer,
    (x, y): (u16, u16),
    width: u16,
    progress: f64,
) -> bool {
    let area = Rect::new(x, y, width, 1).intersection(buffer.area);
    let Some(column) = (area.left()..area.right())
        .find(|&column| !buffer[(column, y)].symbol().trim().is_empty())
        .filter(|&column| matches!(buffer[(column, y)].symbol(), "✓" | "✗"))
    else {
        return false;
    };
    let cell = &mut buffer[(column, y)];
    cell.fg = fade(theme().text, cell.fg, progress);
    true
}

/// A bar's name: its colour, with one shimmer sweep of the text colour over
/// it while the bar's intro runs.
pub(super) fn bar_name(name: &'static str, style: Style, intro: Option<Motion>) -> Line<'static> {
    let Some(intro) = intro else {
        return Line::from(Span::styled(name, style));
    };
    let colors = WaveColors {
        dim: style.fg.unwrap_or(theme().text),
        bright: theme().text,
    };
    let phase = intro.eased() * std::f64::consts::TAU;
    Line::from(wave_spans(
        name,
        phase,
        (0, name.chars().count()),
        colors,
        style,
    ))
}

/// Blend the background of the cells at `columns` of row `y` toward `tint`
/// by `strength`: 1 is the tint, 0 leaves them as they are. A cell with no
/// background of its own blends from `base`; one that cannot blend keeps
/// its own, the end of a fading flash.
pub(super) fn tint_cells(
    buffer: &mut Buffer,
    (x, y): (u16, u16),
    columns: &[std::ops::Range<u16>],
    (base, tint): (Color, Color),
    strength: f64,
) {
    for range in columns {
        let area = Rect::new(x.saturating_add(range.start), y, range.end - range.start, 1)
            .intersection(buffer.area);
        for column in area.left()..area.right() {
            let cell = &mut buffer[(column, y)];
            let under = match cell.bg {
                Color::Reset => base,
                color => color,
            };
            cell.bg = match fade(tint, under, 1.0 - strength) {
                faded if faded == under => cell.bg,
                faded => faded,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn run(length: Duration, ran: Duration) -> Motion {
        let mut motion = Motion::new(length);
        motion.advance(Duration::ZERO);
        motion.advance(ran);
        motion
    }

    #[test]
    fn a_fade_blends_rgb_and_shows_a_palette_colour_at_its_end() {
        let (black, white) = (Color::Rgb(0, 0, 0), Color::Rgb(200, 100, 50));
        assert_eq!(fade(black, white, 0.0), black);
        assert_eq!(fade(black, white, 0.5), Color::Rgb(100, 50, 25));
        assert_eq!(fade(black, white, 1.0), white);
        assert_eq!(fade(Color::Red, white, 0.0), white, "no motion");
        assert_eq!(fade(black, Color::Red, 0.0), Color::Red);
    }

    #[test]
    fn text_fades_in_over_the_first_third_of_an_intro() {
        let background = Color::Rgb(10, 10, 10);
        let line = || {
            Line::from(Span::styled(
                "keys",
                Style::default().fg(Color::Rgb(250, 250, 250)),
            ))
        };
        let length = Duration::from_millis(300);
        let at = |ran| {
            faded_in(line(), background, Some(run(length, ran))).spans[0]
                .style
                .fg
        };

        assert_eq!(at(Duration::ZERO), Some(background), "hidden at the start");
        let half = at(Duration::from_millis(50)).unwrap();
        assert!(
            half != background && half != Color::Rgb(250, 250, 250),
            "{half:?}"
        );
        assert_eq!(
            at(Duration::from_millis(100)),
            Some(Color::Rgb(250, 250, 250))
        );
        assert_eq!(
            faded_in(line(), background, None),
            line(),
            "no intro, no change"
        );
    }

    #[test]
    fn a_name_shimmers_once_and_ends_in_its_own_colour() {
        let accent = Color::Rgb(90, 140, 250);
        let style = Style::default().fg(accent);
        let length = Duration::from_millis(450);
        let colours = |motion: Option<Motion>| {
            bar_name("Transcript", style, motion)
                .spans
                .iter()
                .map(|span| span.style.fg)
                .collect::<Vec<_>>()
        };
        assert!(
            colours(Some(run(length, Duration::ZERO)))
                .iter()
                .all(|fg| *fg == Some(accent))
        );
        let middle = colours(Some(run(length, Duration::from_millis(120))));
        assert!(
            middle.iter().any(|fg| *fg != Some(accent)),
            "the band is on the name"
        );
        assert_eq!(colours(None), vec![Some(accent)]);
    }

    #[test]
    fn a_tint_blends_each_cell_from_its_own_background() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer[(1, 0)].bg = Color::Rgb(100, 100, 100);
        let (base, tint) = (Color::Rgb(0, 0, 0), Color::Rgb(0, 200, 0));
        tint_cells(
            &mut buffer,
            (0, 0),
            std::slice::from_ref(&(0..2)),
            (base, tint),
            0.5,
        );
        assert_eq!(buffer[(0, 0)].bg, Color::Rgb(0, 100, 0), "from the base");
        assert_eq!(buffer[(1, 0)].bg, Color::Rgb(50, 150, 50), "from its own");
        assert_eq!(buffer[(2, 0)].bg, Color::Reset, "outside the columns");

        buffer[(3, 0)].bg = Color::Blue;
        tint_cells(
            &mut buffer,
            (0, 0),
            std::slice::from_ref(&(3..4)),
            (base, tint),
            1.0,
        );
        assert_eq!(
            buffer[(3, 0)].bg,
            Color::Blue,
            "a palette colour cannot fade"
        );
        tint_cells(
            &mut buffer,
            (0, 0),
            std::slice::from_ref(&(2..3)),
            (Color::Reset, tint),
            1.0,
        );
        assert_eq!(
            buffer[(2, 0)].bg,
            Color::Reset,
            "nor can the terminal's own"
        );
    }
}
