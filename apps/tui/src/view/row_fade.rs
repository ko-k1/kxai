//! The row fade, after btop's process list: in a list with a chosen row,
//! every other row's text recedes toward its background the farther it is
//! from the choice, so the eye lands on the choice and the rows beside it.

use ratatui::{buffer::Buffer, layout::Rect, style::Color};

use crate::theme::{blend, theme};

/// Rows from the choice at which the fade reaches its floor.
const REACH: u16 = 6;
/// How far toward its background a row at [`REACH`] or beyond moves.
/// WHY half: the farthest rows still read; they only stop competing.
const FLOOR: f64 = 0.5;

/// How far toward its background a row `distance` rows from the choice
/// moves.
pub(crate) fn row_fade_amount(distance: u16) -> f64 {
    FLOOR * f64::from(distance.min(REACH)) / f64::from(REACH)
}

/// Fade the rows of `rows` by their distance from the chosen one at screen
/// row `chosen_y`, which keeps its colours. A named palette colour has no
/// channels to blend and keeps its own.
pub(crate) fn fade_rows(buffer: &mut Buffer, rows: Rect, chosen_y: u16) {
    #[cfg(test)]
    if SKIP.get() {
        return;
    }
    let rows = rows.intersection(buffer.area);
    for y in rows.top()..rows.bottom() {
        let distance = y.abs_diff(chosen_y);
        if distance == 0 {
            continue;
        }
        for x in rows.left()..rows.right() {
            let cell = &mut buffer[(x, y)];
            cell.fg = faded(cell.fg, cell.bg, distance);
        }
    }
}

/// `fg` on `bg` as a row `distance` rows from the choice shows it.
pub(crate) fn faded(fg: Color, bg: Color, distance: u16) -> Color {
    let rgb = |color: Color| matches!(color, Color::Rgb(..)).then_some(color);
    let shown_fg = match fg {
        Color::Reset => rgb(theme().text),
        _ => rgb(fg),
    };
    // WHY the surface last: on a transparent theme whose terminal did not
    // say its colour, it is the nearest the theme knows.
    let shown_bg = match bg {
        Color::Reset => crate::theme::ground().or_else(|| rgb(theme().surface)),
        _ => rgb(bg),
    };
    match (shown_fg, shown_bg) {
        (Some(shown_fg), Some(shown_bg)) => blend(shown_fg, shown_bg, row_fade_amount(distance)),
        _ => fg,
    }
}

#[cfg(test)]
thread_local! {
    static SKIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `draw` with the row fade off, to compare a list with and without it.
#[cfg(test)]
pub(crate) fn without_row_fade<R>(draw: impl FnOnce() -> R) -> R {
    SKIP.set(true);
    let drawn = draw();
    SKIP.set(false);
    drawn
}

/// Assert `shown` is `plain` with the row fade around the first row that
/// holds `chosen`: that row exactly as drawn, each other row's text kept or
/// receding by its distance and nothing else changed, and every row holding
/// one of `kept` exactly as drawn. Returns how many rows receded.
#[cfg(test)]
pub(crate) fn assert_faded_around(
    plain: &Buffer,
    shown: &Buffer,
    chosen: &str,
    kept: &[&str],
) -> usize {
    let area = plain.area;
    let text = |y: u16| {
        (area.left()..area.right())
            .map(|x| plain[(x, y)].symbol())
            .collect::<String>()
    };
    let screen = (area.top()..area.bottom())
        .map(text)
        .collect::<Vec<_>>()
        .join("\n");
    let row_of = |needle: &str| {
        (area.top()..area.bottom())
            .find(|y| text(*y).contains(needle))
            .unwrap_or_else(|| panic!("no row holds {needle:?}:\n{screen}"))
    };
    let chosen_y = row_of(chosen);
    let mut receded = 0;
    for y in area.top()..area.bottom() {
        let distance = y.abs_diff(chosen_y);
        let mut changed = false;
        for x in area.left()..area.right() {
            let (was, now) = (&plain[(x, y)], &shown[(x, y)]);
            let mut expected = was.clone();
            expected.fg = faded(was.fg, was.bg, distance);
            assert!(
                now == was || now == &expected,
                "({x}, {y}), {distance} rows from {chosen:?}: {was:?} became {now:?}\n{screen}"
            );
            changed |= now != was;
        }
        receded += usize::from(changed);
    }
    for needle in kept {
        let y = row_of(needle);
        let row = |buffer: &Buffer| {
            (area.left()..area.right())
                .map(|x| buffer[(x, y)].clone())
                .collect::<Vec<_>>()
        };
        assert!(row(plain) == row(shown), "{needle:?} faded:\n{screen}");
    }
    receded
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Cell;

    use super::*;

    const INK: Color = Color::Rgb(200, 200, 200);
    const PANEL: Color = Color::Rgb(20, 20, 20);

    fn list(rows: u16) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, rows));
        for y in 0..rows {
            for x in 0..3 {
                let mut cell = Cell::new("x");
                cell.fg = INK;
                cell.bg = PANEL;
                buffer[(x, y)] = cell;
            }
        }
        buffer
    }

    #[test]
    fn rows_recede_with_their_distance_from_the_choice_down_to_a_floor() {
        let mut buffer = list(12);
        fade_rows(&mut buffer, Rect::new(0, 0, 3, 12), 3);
        let fg = |y: u16| buffer[(1, y)].fg;
        assert_eq!(fg(3), INK, "the choice keeps its colour");
        assert_eq!(fg(2), fg(4), "as far above as below");
        assert_eq!(fg(2), blend(INK, PANEL, row_fade_amount(1)));
        assert_ne!(fg(2), INK, "a neighbour already recedes");
        assert_eq!(fg(9), blend(INK, PANEL, FLOOR), "the floor");
        assert_eq!(fg(11), fg(9), "and no further");
        let luma = |color: Color| match color {
            Color::Rgb(r, ..) => r,
            _ => 0,
        };
        assert!((4..9).all(|y| luma(fg(y)) > luma(fg(y + 1))), "monotonic");
    }

    #[test]
    fn a_transparent_row_recedes_toward_the_terminals_own_colour() {
        let backdrop = Color::Rgb(0, 0, 60);
        crate::theme::set_backdrop(Some(backdrop));
        let toward = faded(INK, Color::Reset, REACH);
        crate::theme::set_backdrop(None);
        assert_eq!(toward, blend(INK, backdrop, FLOOR));
        assert_eq!(
            faded(INK, Color::Reset, REACH),
            blend(INK, theme().surface, FLOOR),
            "the surface when the terminal did not say"
        );
    }

    #[test]
    fn a_fade_stays_inside_its_rows_and_keeps_named_colours() {
        let mut buffer = list(6);
        buffer[(0, 5)].fg = Color::Red;
        buffer[(1, 5)].fg = Color::Reset;
        fade_rows(&mut buffer, Rect::new(1, 0, 1, 5), 0);
        assert_eq!(buffer[(0, 4)].fg, INK, "outside the columns");
        assert_eq!(buffer[(2, 4)].fg, INK, "outside the columns");
        assert_eq!(buffer[(1, 5)].fg, Color::Reset, "outside the rows");
        assert_ne!(buffer[(1, 4)].fg, INK);
        let mut named = list(REACH + 1);
        named[(1, REACH)].fg = Color::Red;
        fade_rows(&mut named, Rect::new(0, 0, 3, REACH + 1), 0);
        assert_eq!(named[(1, REACH)].fg, Color::Red, "no channels to blend");
        let mut clipped = list(2);
        fade_rows(&mut clipped, Rect::new(0, 0, 9, 9), 0);
        assert_ne!(clipped[(2, 1)].fg, INK, "a rect past the buffer is clipped");
    }
}
