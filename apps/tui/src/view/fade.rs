//! How fades draw. Every fade is one cell cross-fade ([`crossfade_cell`]):
//! the background blends from the old cell's to the new one's, the old
//! glyph fades into that background over the first half and the new one
//! fades in from it over the second, since a cell shows one glyph at a time.
//! A named palette colour cannot blend, so such a cell shows the end at once.
//!
//! A transparent cell (`Color::Reset`) blends with the colour the terminal
//! reported behind it. A terminal that did not say gets no colour painted
//! on such a cell: its background switches at the midpoint, and its glyph
//! fades through the theme's surface, the nearest colour the theme knows.

use ratatui::{
    Frame,
    buffer::{Buffer, Cell},
    layout::{Position, Rect},
    style::Color,
};
use unicode_width::UnicodeWidthStr;

use crate::app::Motion;
use crate::app::fade::{
    FadeDirection, FadeLayer, LAYER_FADE_IN, LAYER_FADE_OUT, SCREEN_FADE, SceneKey, ScreenFade,
};
use crate::theme::{blend, theme};

/// The colours `Color::Reset` stands for while it blends.
#[derive(Clone, Copy)]
pub(crate) struct Resets {
    /// Behind a transparent cell: what the terminal reported, or `None`.
    background: Option<Color>,
    /// The theme's text, for a foreground left to the terminal.
    foreground: Color,
    /// What a glyph on a transparent cell fades through when `background`
    /// is unknown: the theme's surface.
    faint: Color,
}

impl Resets {
    pub(crate) fn of_theme() -> Self {
        let colours = theme();
        let painted = matches!(colours.background, Color::Rgb(..)).then_some(colours.background);
        Self {
            background: crate::theme::backdrop().or(painted),
            foreground: colours.text,
            faint: colours.surface,
        }
    }
}

fn rgb(color: Color, reset: Option<Color>) -> Option<Color> {
    match color {
        Color::Rgb(..) => Some(color),
        Color::Reset => reset.filter(|reset| matches!(reset, Color::Rgb(..))),
        _ => None,
    }
}

/// Show `to` as `progress` (0 to 1) of the way from `from`.
pub(crate) fn crossfade_cell(to: &mut Cell, from: &Cell, progress: f64, resets: Resets) {
    if progress >= 1.0 || to == from {
        return;
    }
    if progress <= 0.0 {
        *to = from.clone();
        return;
    }
    let (Some(from_fg), Some(to_fg)) = (
        rgb(from.fg, Some(resets.foreground)),
        rgb(to.fg, Some(resets.foreground)),
    ) else {
        return;
    };
    let named = |color: Color| !matches!(color, Color::Rgb(..) | Color::Reset);
    if named(from.bg) || named(to.bg) {
        return;
    }
    // The ground each glyph fades through: the old glyph its own, the new
    // glyph its own, the two the same while the background can blend.
    let (old_ground, new_ground) = match (
        rgb(from.bg, resets.background),
        rgb(to.bg, resets.background),
    ) {
        (Some(from_bg), Some(to_bg)) => {
            let ground = blend(from_bg, to_bg, progress);
            if from.bg != to.bg {
                to.bg = ground;
            }
            (ground, ground)
        }
        (from_bg, to_bg) => {
            // WHY no colour on a transparent cell: painting a guess draws
            // a box the terminal's own background does not match.
            let Some(faint) = rgb(resets.faint, None) else {
                return;
            };
            if progress < 0.5 {
                to.bg = from.bg;
            }
            (from_bg.unwrap_or(faint), to_bg.unwrap_or(faint))
        }
    };
    let shown_ground = if progress < 0.5 {
        old_ground
    } else {
        new_ground
    };
    // WHY: a wide glyph or its trailing cell cannot swap alone without
    // breaking the row, so such a cell only blends its colours.
    let swappable = |cell: &Cell| cell.symbol().width() == 1;
    if from.symbol() == to.symbol() || !swappable(from) || !swappable(to) {
        if from.fg != to.fg {
            to.fg = blend(from_fg, to_fg, progress);
        }
        return;
    }
    let blank = |cell: &Cell| cell.symbol() == " ";
    let old_fading = |to: &mut Cell, ground: Color, share: f64| {
        to.set_symbol(from.symbol());
        to.fg = blend(from_fg, ground, share);
        to.modifier = from.modifier;
    };
    if blank(from) {
        to.fg = blend(shown_ground, to_fg, progress);
    } else if blank(to) {
        old_fading(to, shown_ground, progress);
    } else if progress < 0.5 {
        old_fading(to, old_ground, progress * 2.0);
    } else {
        to.fg = blend(new_ground, to_fg, progress * 2.0 - 1.0);
    }
}

/// Fade the cells of `area` in from blank cells on `background`, as far as
/// `progress` has run.
pub(crate) fn fade_area_in(buffer: &mut Buffer, area: Rect, background: Color, progress: f64) {
    if progress >= 1.0 {
        return;
    }
    let resets = Resets::of_theme();
    let mut blank = Cell::default();
    blank.bg = background;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            crossfade_cell(&mut buffer[(x, y)], &blank, progress, resets);
        }
    }
}

/// The cells of `area`, row by row.
fn cells_in(buffer: &Buffer, area: Rect) -> Vec<Cell> {
    let mut cells = Vec::with_capacity(area.area() as usize);
    for y in area.top()..area.bottom() {
        let start = buffer.index_of(area.x, y);
        cells.extend_from_slice(&buffer.content[start..start + area.width as usize]);
    }
    cells
}

/// Draw a surface that fades in as it opens (when `fades_in`) and out as
/// it closes. `bound` holds every cell it may draw this frame, `None` while
/// it is closed. `frame` counts drawn frames: a layer whose pane missed a
/// frame (a hidden tab, another screen, an unfocused terminal) takes up
/// what it shows now without fading, as nothing saw it change.
pub(crate) fn fade_layer(
    f: &mut Frame,
    layer: &mut FadeLayer,
    frame: u64,
    bound: Option<Rect>,
    fades_in: bool,
    draw: impl FnOnce(&mut Frame),
) {
    if frame == 0 {
        if bound.is_some() {
            draw(f);
        }
        return;
    }
    let resumed = layer.seen.saturating_add(1) != frame;
    if resumed {
        *layer = FadeLayer::default();
    }
    layer.seen = frame;
    let mut changed = Vec::new();
    if let Some(bound) = bound
        .map(|bound| bound.intersection(f.area()))
        .filter(|bound| !bound.is_empty())
    {
        let under = cells_in(f.buffer_mut(), bound);
        draw(f);
        let buffer = f.buffer_mut();
        let positions = (bound.top()..bound.bottom())
            .flat_map(|y| (bound.left()..bound.right()).map(move |x| (x, y)));
        for ((x, y), under) in positions.zip(under) {
            if buffer[(x, y)] != under {
                changed.push((x, y, under));
            }
        }
    }
    let drawn = !changed.is_empty();
    if !resumed && drawn != layer.drawn {
        layer.fade = if drawn {
            fades_in.then(|| (FadeDirection::In, Motion::new(LAYER_FADE_IN)))
        } else {
            Some((FadeDirection::Out, Motion::new(LAYER_FADE_OUT)))
        };
    }
    layer.drawn = drawn;

    let resets = Resets::of_theme();
    let buffer = f.buffer_mut();
    let playing = layer.fade.filter(|(_, motion)| motion.is_running());
    if drawn {
        if let Some((FadeDirection::In, motion)) = playing {
            let progress = motion.eased();
            for (x, y, under) in &changed {
                crossfade_cell(&mut buffer[(*x, *y)], under, progress, resets);
            }
        }
        // As it showed, so closing mid-fade starts from what was seen.
        layer.cells = changed
            .into_iter()
            .map(|(x, y, _)| (x, y, buffer[(x, y)].clone()))
            .collect();
    } else if let Some((FadeDirection::Out, motion)) = playing {
        let progress = motion.eased();
        let area = buffer.area;
        for (x, y, shown) in &layer.cells {
            if area.contains(Position::new(*x, *y)) {
                crossfade_cell(&mut buffer[(*x, *y)], shown, progress, resets);
            }
        }
    } else {
        layer.cells.clear();
        layer.fade = None;
    }
}

/// Cross-fade the frame just drawn from the last one when `scene` differs
/// from the last frame's, and keep this frame for the next.
pub(crate) fn screen_fade(buffer: &mut Buffer, screen: &mut ScreenFade, scene: SceneKey) {
    let changed = screen.scene.as_ref().is_some_and(|last| *last != scene);
    if changed && let Some(last) = screen.last.take().filter(|last| last.area == buffer.area) {
        screen.from = Some(last);
        screen.motion = Some(Motion::new(SCREEN_FADE));
    }
    match (
        screen.motion.filter(|motion| motion.is_running()),
        screen.from.as_ref(),
    ) {
        (Some(motion), Some(from)) if from.area == buffer.area => {
            let progress = motion.eased();
            let resets = Resets::of_theme();
            for (cell, old) in buffer.content.iter_mut().zip(&from.content) {
                crossfade_cell(cell, old, progress, resets);
            }
        }
        _ => {
            screen.from = None;
            screen.motion = None;
        }
    }
    screen.scene = Some(scene);
    match &mut screen.last {
        Some(last) if last.area == buffer.area => last.content.clone_from_slice(&buffer.content),
        last => *last = Some(buffer.clone()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend, style::Modifier, widgets::Paragraph};

    use super::*;
    use crate::model::Mode;

    const DARK: Color = Color::Rgb(10, 10, 10);
    const PANEL: Color = Color::Rgb(90, 90, 90);
    const INK: Color = Color::Rgb(250, 250, 250);
    const FAINT: Color = Color::Rgb(40, 40, 40);
    const RESETS: Resets = Resets {
        background: Some(DARK),
        foreground: INK,
        faint: FAINT,
    };
    /// A terminal that did not say what is behind a transparent cell.
    const UNKNOWN: Resets = Resets {
        background: None,
        ..RESETS
    };

    fn cell(symbol: &'static str, fg: Color, bg: Color) -> Cell {
        let mut cell = Cell::new(symbol);
        cell.fg = fg;
        cell.bg = bg;
        cell
    }

    fn crossfaded(from: &Cell, to: &Cell, progress: f64) -> Cell {
        let mut shown = to.clone();
        crossfade_cell(&mut shown, from, progress, RESETS);
        shown
    }

    #[test]
    fn a_cell_swaps_its_glyph_at_the_midpoint_through_its_background() {
        let from = cell("a", INK, DARK);
        let to = cell("b", INK, PANEL);
        let start = crossfaded(&from, &to, 0.0);
        assert_eq!((start.symbol(), start.fg, start.bg), ("a", INK, DARK));
        let early = crossfaded(&from, &to, 0.25);
        assert_eq!(early.symbol(), "a", "the old glyph shows first");
        assert_eq!(early.bg, blend(DARK, PANEL, 0.25));
        assert_eq!(
            early.fg,
            blend(INK, early.bg, 0.5),
            "fading into the ground"
        );
        let late = crossfaded(&from, &to, 0.75);
        assert_eq!(late.symbol(), "b", "the new glyph shows second");
        assert_eq!(
            late.fg,
            blend(late.bg, INK, 0.5),
            "fading in from the ground"
        );
        assert_eq!(
            crossfaded(&from, &to, 1.0),
            to,
            "it ends exactly on the new cell"
        );
    }

    #[test]
    fn a_transparent_cell_is_never_painted_when_the_terminal_did_not_say() {
        let crossfaded = |from: &Cell, to: &Cell, progress| {
            let mut shown = to.clone();
            crossfade_cell(&mut shown, from, progress, UNKNOWN);
            shown
        };
        let clear = cell("a", INK, Color::Reset);
        let other = cell("b", INK, Color::Reset);
        for progress in [0.1, 0.4, 0.6, 0.9] {
            assert_eq!(crossfaded(&clear, &other, progress).bg, Color::Reset);
        }
        let early = crossfaded(&clear, &other, 0.25);
        assert_eq!(early.fg, blend(INK, FAINT, 0.5), "through the surface");

        // A panel opening on a transparent cell: no colour until the
        // midpoint, then the panel's own, its glyph rising out of it.
        let panel = cell("p", INK, PANEL);
        let opening = crossfaded(&clear, &panel, 0.25);
        assert_eq!((opening.symbol(), opening.bg), ("a", Color::Reset));
        let opened = crossfaded(&clear, &panel, 0.75);
        assert_eq!((opened.symbol(), opened.bg), ("p", PANEL));
        assert_eq!(opened.fg, blend(PANEL, INK, 0.5));
        let closing = crossfaded(&panel, &clear, 0.25);
        assert_eq!((closing.bg, closing.fg), (PANEL, blend(INK, PANEL, 0.5)));
        assert_eq!(crossfaded(&panel, &clear, 0.75).bg, Color::Reset);
    }

    #[test]
    fn a_transparent_cell_blends_with_what_the_terminal_reported() {
        let clear = cell("a", INK, Color::Reset);
        let panel = cell("p", INK, PANEL);
        let opening = crossfaded(&clear, &panel, 0.25);
        assert_eq!(opening.bg, blend(DARK, PANEL, 0.25));
        assert_eq!(opening.fg, blend(INK, opening.bg, 0.5));
        let other = cell("b", INK, Color::Reset);
        let swapping = crossfaded(&clear, &other, 0.25);
        assert_eq!(swapping.bg, Color::Reset, "transparent stays transparent");
        assert_eq!(
            swapping.fg,
            blend(INK, DARK, 0.5),
            "through the real colour"
        );
    }

    #[test]
    fn a_glyph_over_a_blank_fades_over_the_whole_length() {
        let blank = cell(" ", INK, DARK);
        let text = cell("x", INK, DARK);
        let opening = crossfaded(&blank, &text, 0.25);
        assert_eq!(opening.symbol(), "x", "no half spent on the blank");
        assert_eq!(opening.fg, blend(DARK, INK, 0.25));
        let closing = crossfaded(&text, &blank, 0.25);
        assert_eq!(
            closing.symbol(),
            "x",
            "the closing glyph stays while it fades"
        );
        assert_eq!(closing.fg, blend(INK, DARK, 0.25));
        let mut bold = text.clone();
        bold.modifier = Modifier::BOLD;
        assert_eq!(crossfaded(&bold, &blank, 0.25).modifier, Modifier::BOLD);
    }

    #[test]
    fn equal_palette_and_wide_cells_keep_what_they_can() {
        let text = cell("x", INK, DARK);
        assert_eq!(
            crossfaded(&text, &text, 0.3),
            text,
            "an unchanged cell is left alone"
        );
        let named = cell("y", Color::Red, DARK);
        assert_eq!(
            crossfaded(&text, &named, 0.3),
            named,
            "a palette colour shows its end"
        );
        let reset = cell("y", Color::Reset, Color::Reset);
        let shown = crossfaded(&cell(" ", INK, PANEL), &reset, 0.5);
        assert_eq!(
            shown.bg,
            blend(PANEL, DARK, 0.5),
            "Reset blends as the terminal's background"
        );
        let wide = cell("漢", INK, DARK);
        let shown = crossfaded(&text, &wide, 0.25);
        assert_eq!(shown.symbol(), "漢", "a wide glyph never swaps out");
    }

    /// Draw one frame of a layer that shows `text` at the top left when
    /// `open`, over a row of dots.
    fn layer_frame(
        terminal: &mut Terminal<TestBackend>,
        layer: &mut FadeLayer,
        frame: u64,
        open: bool,
    ) -> Buffer {
        terminal
            .draw(|f| {
                f.render_widget(Paragraph::new(".........."), f.area());
                let bound = open.then_some(Rect::new(0, 0, 4, 1));
                fade_layer(f, layer, frame, bound, true, |f| {
                    f.render_widget(Paragraph::new("OPEN"), Rect::new(0, 0, 4, 1));
                });
            })
            .unwrap()
            .buffer
            .clone()
    }

    fn step(layer: &mut FadeLayer, ms: u64) {
        layer.advance(Duration::from_millis(ms));
    }

    #[test]
    fn a_layer_fades_in_as_it_opens_and_out_as_it_closes() {
        let mut terminal = Terminal::new(TestBackend::new(10, 1)).unwrap();
        let mut layer = FadeLayer::default();
        let closed = layer_frame(&mut terminal, &mut layer, 1, false);
        assert_eq!(closed[(0, 0)].symbol(), ".");

        let opening = layer_frame(&mut terminal, &mut layer, 2, true);
        assert_eq!(
            opening[(0, 0)],
            closed[(0, 0)],
            "it opens from what was under it"
        );
        assert!(layer.is_running());
        step(&mut layer, 16); // the fresh step
        step(&mut layer, 60);
        let midway = layer_frame(&mut terminal, &mut layer, 3, true);
        assert_ne!(midway[(0, 0)], closed[(0, 0)]);
        step(&mut layer, 200);
        let open = layer_frame(&mut terminal, &mut layer, 4, true);
        assert_eq!(open[(0, 0)].symbol(), "O");
        assert!(!layer.is_running());

        let closing = layer_frame(&mut terminal, &mut layer, 5, false);
        assert_eq!(
            closing[(0, 0)],
            open[(0, 0)],
            "it closes from what it showed"
        );
        assert_eq!(
            closing[(5, 0)],
            open[(5, 0)],
            "cells it never drew are not touched"
        );
        step(&mut layer, 16);
        step(&mut layer, 200);
        let gone = layer_frame(&mut terminal, &mut layer, 6, false);
        assert_eq!(gone[(0, 0)], closed[(0, 0)]);
        assert!(layer.cells.is_empty(), "nothing kept once it faded");
    }

    #[test]
    fn a_layer_whose_pane_missed_a_frame_neither_fades_in_nor_out() {
        let mut terminal = Terminal::new(TestBackend::new(10, 1)).unwrap();
        let mut layer = FadeLayer::default();
        layer_frame(&mut terminal, &mut layer, 1, true);
        step(&mut layer, 16);
        step(&mut layer, 400);
        // Frames 2 and 3 drew another screen; the layer closed meanwhile.
        let back = layer_frame(&mut terminal, &mut layer, 4, false);
        assert_eq!(back[(0, 0)].symbol(), ".", "no stale fade out");
        assert!(!layer.is_running());

        // Frames 5 and 6 drew without the clock; it opened meanwhile.
        let open = layer_frame(&mut terminal, &mut layer, 7, true);
        assert_eq!(open[(0, 0)].symbol(), "O", "no second fade in");
        assert!(!layer.is_running());
        let closing = layer_frame(&mut terminal, &mut layer, 8, false);
        assert!(layer.is_running(), "it still fades as it closes after");
        assert_eq!(closing[(0, 0)], open[(0, 0)]);
    }

    fn scene(welcome: bool) -> SceneKey {
        SceneKey {
            mode: Mode::Chat,
            disconnected: false,
            tab: None,
            session: None,
            agent: None,
            welcome,
            sidebar: false,
            shell: false,
        }
    }

    fn filled(symbol: &str) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        for cell in &mut buffer.content {
            cell.set_symbol(symbol);
            cell.fg = INK;
            cell.bg = DARK;
        }
        buffer
    }

    #[test]
    fn switching_screens_or_tabs_cross_fades_the_view_but_typing_does_not() {
        let mut app = crate::app::App::new_disconnected();
        // WHY connected: a disconnected app draws one screen for every task
        // view, so only the mode tells them apart.
        app.connection.connected = true;
        app.mode = Mode::Chat;
        app.render.fades.live = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut frame = |app: &mut crate::app::App| {
            terminal
                .draw(|f| crate::view::draw(f, app))
                .unwrap()
                .buffer
                .clone()
        };
        let settle = |app: &mut crate::app::App| {
            app.render.fades.advance(Duration::ZERO);
            app.render.fades.advance(SCREEN_FADE);
        };
        frame(&mut app);
        app.chat_model_mut().unwrap().input = "hello".into();
        let typed = frame(&mut app);
        assert!(
            !app.render.fades.screen.is_running(),
            "typing never cross-fades"
        );

        app.mode = Mode::TaskList;
        assert_eq!(
            frame(&mut app),
            typed,
            "a new screen starts from the last frame"
        );
        assert!(app.render.fades.screen.is_running());
        app.render.fades.advance(Duration::ZERO);
        app.render.fades.advance(Duration::from_millis(60));
        let midway = frame(&mut app);
        assert_ne!(midway, typed);
        settle(&mut app);
        let tasks = frame(&mut app);
        app.render.fades.live = false;
        assert_eq!(tasks, frame(&mut app), "it ends on the new screen");
        app.render.fades.live = true;

        app.mode = Mode::Chat;
        frame(&mut app);
        settle(&mut app);
        let first_tab = frame(&mut app);
        let other = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("other");
        let workspace = app.chat_workspace_mut().unwrap();
        let tab = workspace.add_tab(None, other);
        workspace.focus_tab(tab);
        assert_eq!(
            frame(&mut app),
            first_tab,
            "another tab starts from the last one"
        );
        assert!(app.render.fades.screen.is_running());
    }

    /// The sidebar cross-fades in as it opens; hiding one the window had
    /// already hidden changes nothing drawn, so it plays nothing.
    #[test]
    fn a_sidebar_fades_only_when_what_is_drawn_changes() {
        let mut app = crate::app::App::new_disconnected();
        app.mode = Mode::Chat;
        app.render.fades.live = true;
        let mut wide = Terminal::new(TestBackend::new(100, 20)).unwrap();
        wide.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        app.toggle_sidebar();
        wide.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        assert!(
            app.render.fades.screen.is_running(),
            "opening it cross-fades"
        );
        app.render.fades.finish();

        // The window shrinks below the sidebar's width: the layout hides it.
        let mut narrow = Terminal::new(TestBackend::new(50, 20)).unwrap();
        narrow.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        narrow.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        assert!(
            !app.render.fades.screen.is_running(),
            "a resize never fades"
        );
        assert!(app.sidebar_visible());
        app.toggle_sidebar();
        narrow.draw(|f| crate::view::draw(f, &mut app)).unwrap();
        assert!(
            !app.render.fades.screen.is_running(),
            "nothing drawn changed"
        );
    }

    #[test]
    fn a_new_scene_cross_fades_from_the_last_frame_and_the_same_scene_does_not() {
        let mut screen = ScreenFade::default();
        let mut first = filled("a");
        screen_fade(&mut first, &mut screen, scene(false));
        let mut same = filled("b");
        screen_fade(&mut same, &mut screen, scene(false));
        assert_eq!(
            same[(0, 0)].symbol(),
            "b",
            "typing in one scene never fades"
        );
        assert!(!screen.is_running());

        let mut switched = filled("c");
        screen_fade(&mut switched, &mut screen, scene(true));
        assert_eq!(
            switched[(0, 0)].symbol(),
            "b",
            "it starts on the last frame"
        );
        assert!(screen.is_running());
        let motion = screen.motion.as_mut().unwrap();
        motion.advance(Duration::from_millis(16));
        motion.advance(SCREEN_FADE);
        let mut settled = filled("c");
        screen_fade(&mut settled, &mut screen, scene(true));
        assert_eq!(settled[(0, 0)].symbol(), "c");
        assert!(screen.from.is_none(), "the old frame is let go");
    }
}
