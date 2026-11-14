//! The chat screen's regions around the chat panes: a bottom terminal pane
//! and a right sidebar, each behind a one-cell line separator the user can
//! drag or move from the keyboard.
//!
//! WHY a pure model: the geometry decides what fits, which region keeps a
//! too-small screen, and how a drag maps to a size; keeping it free of
//! frames and terminals lets reducer and view tests share one answer.

use ratatui::layout::Rect;

/// Narrowest chat area the sidebar may leave beside it.
pub const MIN_PANES_WIDTH: u16 = 40;
/// Shortest chat area the terminal pane may leave above it.
pub const MIN_PANES_HEIGHT: u16 = 6;
/// Fewest terminal rows below its separator.
pub const MIN_TERMINAL_ROWS: u16 = 3;
/// Terminal rows when it first opens.
pub const DEFAULT_TERMINAL_ROWS: u16 = 12;
/// Narrowest sidebar.
pub const MIN_SIDEBAR_COLS: u16 = 24;
/// Sidebar columns when it first opens.
pub const DEFAULT_SIDEBAR_COLS: u16 = 34;

/// Where keyboard input goes on the chat screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatRegion {
    /// The focused chat pane's composer and transcript.
    #[default]
    Panes,
    /// The bottom terminal pane.
    Terminal,
    /// The right sidebar.
    Sidebar,
}

/// One of the two draggable line separators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionSeparator {
    /// The row above the terminal pane.
    Terminal,
    /// The column left of the sidebar.
    Sidebar,
}

/// What is shown around the chat panes, how big it is, and which region has
/// focus. Lives for the TUI run; nothing here is persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdeLayout {
    pub terminal_visible: bool,
    /// Wanted terminal rows below the separator; clamped to what fits.
    pub terminal_rows: u16,
    pub sidebar_visible: bool,
    /// Wanted sidebar columns right of the separator; clamped to what fits.
    pub sidebar_cols: u16,
    focus: ChatRegion,
}

impl Default for IdeLayout {
    fn default() -> Self {
        Self {
            terminal_visible: false,
            terminal_rows: DEFAULT_TERMINAL_ROWS,
            sidebar_visible: false,
            sidebar_cols: DEFAULT_SIDEBAR_COLS,
            focus: ChatRegion::Panes,
        }
    }
}

/// The screen split for one frame. A region that is hidden or does not fit
/// is `None` together with its separator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdeAreas {
    pub panes: Rect,
    pub terminal_separator: Option<Rect>,
    pub terminal: Option<Rect>,
    pub sidebar_separator: Option<Rect>,
    pub sidebar: Option<Rect>,
}

impl IdeLayout {
    /// The region keys go to. A hidden region never keeps focus.
    pub fn focus(&self) -> ChatRegion {
        match self.focus {
            ChatRegion::Terminal if !self.terminal_visible => ChatRegion::Panes,
            ChatRegion::Sidebar if !self.sidebar_visible => ChatRegion::Panes,
            focus => focus,
        }
    }

    /// Focus `region`; a hidden region is ignored and `false` returned.
    pub fn set_focus(&mut self, region: ChatRegion) -> bool {
        let visible = match region {
            ChatRegion::Panes => true,
            ChatRegion::Terminal => self.terminal_visible,
            ChatRegion::Sidebar => self.sidebar_visible,
        };
        if visible {
            self.focus = region;
        }
        visible
    }

    pub fn show_terminal(&mut self) {
        self.terminal_visible = true;
        self.focus = ChatRegion::Terminal;
    }

    pub fn hide_terminal(&mut self) {
        self.terminal_visible = false;
        if self.focus == ChatRegion::Terminal {
            self.focus = ChatRegion::Panes;
        }
    }

    pub fn show_sidebar(&mut self) {
        self.sidebar_visible = true;
        self.focus = ChatRegion::Sidebar;
    }

    pub fn hide_sidebar(&mut self) {
        self.sidebar_visible = false;
        if self.focus == ChatRegion::Sidebar {
            self.focus = ChatRegion::Panes;
        }
    }

    /// Whether `area` is wide enough for the sidebar beside a usable chat
    /// area. WHY: below this the sidebar would squeeze the transcript into
    /// unreadable wraps, so it is not drawn at all until the window grows.
    pub fn sidebar_fits(area: Rect) -> bool {
        area.width >= Self::min_width_with_sidebar()
    }

    /// Columns the chat area needs before the sidebar is drawn.
    pub fn min_width_with_sidebar() -> u16 {
        MIN_PANES_WIDTH + 1 + MIN_SIDEBAR_COLS
    }

    /// Split `area` (everything below the tab bar) for this frame.
    pub fn areas(&self, area: Rect) -> IdeAreas {
        let mut out = IdeAreas {
            panes: area,
            ..IdeAreas::default()
        };
        let mut main = area;
        if self.sidebar_visible && Self::sidebar_fits(area) {
            let cols = clamp_sidebar_cols(self.sidebar_cols, area.width);
            let main_width = area.width - cols - 1;
            main = Rect {
                width: main_width,
                ..area
            };
            out.sidebar_separator = Some(Rect {
                x: area.x + main_width,
                width: 1,
                ..area
            });
            out.sidebar = Some(Rect {
                x: area.x + main_width + 1,
                width: cols,
                ..area
            });
        }
        out.panes = main;

        if !self.terminal_visible || main.height == 0 {
            return out;
        }
        if main.height >= MIN_PANES_HEIGHT + 1 + MIN_TERMINAL_ROWS {
            let rows = clamp_terminal_rows(self.terminal_rows, main.height);
            let panes_height = main.height - rows - 1;
            out.panes = Rect {
                height: panes_height,
                ..main
            };
            out.terminal_separator = Some(Rect {
                y: main.y + panes_height,
                height: 1,
                ..main
            });
            out.terminal = Some(Rect {
                y: main.y + panes_height + 1,
                height: rows,
                ..main
            });
        } else if self.focus() == ChatRegion::Terminal {
            // WHY: too short for both; the region being typed into keeps
            // the whole height rather than both becoming unusable.
            out.panes = Rect { height: 0, ..main };
            out.terminal = Some(main);
        }
        out
    }

    /// Move `separator` so it sits at `position` (a row for the terminal,
    /// a column for the sidebar) within `area`, clamped to what fits.
    pub fn drag_separator_to(&mut self, separator: RegionSeparator, area: Rect, position: u16) {
        match separator {
            RegionSeparator::Terminal => {
                // WHY: the sidebar only takes columns, so the terminal's
                // column of the screen is always `area`'s full height.
                let rows = area
                    .bottom()
                    .saturating_sub(position.max(area.y))
                    .saturating_sub(1);
                self.terminal_rows = clamp_terminal_rows(rows, area.height);
            }
            RegionSeparator::Sidebar => {
                let cols = area.right().saturating_sub(position).saturating_sub(1);
                self.sidebar_cols = clamp_sidebar_cols(cols, area.width);
            }
        }
    }

    /// Grow (positive) or shrink the terminal by `delta` rows within `area`.
    pub fn grow_terminal(&mut self, area: Rect, delta: i16) {
        let current = clamp_terminal_rows(self.terminal_rows, area.height);
        self.terminal_rows = clamp_terminal_rows(current.saturating_add_signed(delta), area.height);
    }

    /// Grow (positive) or shrink the sidebar by `delta` columns within
    /// `area`.
    pub fn grow_sidebar(&mut self, area: Rect, delta: i16) {
        let current = clamp_sidebar_cols(self.sidebar_cols, area.width);
        self.sidebar_cols = clamp_sidebar_cols(current.saturating_add_signed(delta), area.width);
    }
}

/// Terminal rows that leave `MIN_PANES_HEIGHT` above the separator in a
/// main area `height` tall.
fn clamp_terminal_rows(rows: u16, height: u16) -> u16 {
    let max = height
        .saturating_sub(MIN_PANES_HEIGHT + 1)
        .max(MIN_TERMINAL_ROWS);
    rows.clamp(MIN_TERMINAL_ROWS, max)
}

/// Sidebar columns that leave `MIN_PANES_WIDTH` beside it in `width`.
fn clamp_sidebar_cols(cols: u16, width: u16) -> u16 {
    let max = width
        .saturating_sub(MIN_PANES_WIDTH + 1)
        .max(MIN_SIDEBAR_COLS);
    cols.clamp(MIN_SIDEBAR_COLS, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0,
        y: 1,
        width: 120,
        height: 40,
    };

    #[test]
    fn hidden_regions_leave_the_whole_area_to_the_panes() {
        let areas = IdeLayout::default().areas(SCREEN);
        assert_eq!(
            areas,
            IdeAreas {
                panes: SCREEN,
                ..IdeAreas::default()
            }
        );
    }

    #[test]
    fn terminal_sits_below_a_one_row_separator_under_the_panes_only() {
        let mut layout = IdeLayout::default();
        layout.show_terminal();
        layout.show_sidebar();
        let areas = layout.areas(SCREEN);

        let sidebar = areas.sidebar.unwrap();
        assert_eq!(sidebar, Rect::new(86, 1, DEFAULT_SIDEBAR_COLS, 40));
        assert_eq!(areas.sidebar_separator, Some(Rect::new(85, 1, 1, 40)));
        assert_eq!(areas.panes, Rect::new(0, 1, 85, 40 - 13));
        assert_eq!(areas.terminal_separator, Some(Rect::new(0, 28, 85, 1)));
        assert_eq!(
            areas.terminal,
            Some(Rect::new(0, 29, 85, DEFAULT_TERMINAL_ROWS))
        );
    }

    #[test]
    fn sidebar_hides_when_the_screen_is_below_its_minimum_width() {
        let mut layout = IdeLayout::default();
        layout.show_sidebar();
        let fits = Rect {
            width: MIN_PANES_WIDTH + 1 + MIN_SIDEBAR_COLS,
            ..SCREEN
        };
        let narrow = Rect {
            width: fits.width - 1,
            ..SCREEN
        };

        assert!(layout.areas(fits).sidebar.is_some());
        let areas = layout.areas(narrow);
        assert_eq!(areas.sidebar, None);
        assert_eq!(areas.sidebar_separator, None);
        assert_eq!(areas.panes, narrow);
    }

    #[test]
    fn a_too_short_screen_gives_the_focused_region_the_whole_height() {
        let short = Rect {
            height: MIN_PANES_HEIGHT + MIN_TERMINAL_ROWS,
            ..SCREEN
        };
        let mut layout = IdeLayout::default();
        layout.show_terminal();
        let areas = layout.areas(short);
        assert_eq!(areas.terminal, Some(short));
        assert_eq!(areas.terminal_separator, None);
        assert_eq!(areas.panes.height, 0);

        layout.set_focus(ChatRegion::Panes);
        let areas = layout.areas(short);
        assert_eq!(areas.terminal, None);
        assert_eq!(areas.panes, short);
    }

    #[test]
    fn dragging_the_terminal_separator_resizes_within_limits() {
        let mut layout = IdeLayout::default();
        layout.show_terminal();

        layout.drag_separator_to(RegionSeparator::Terminal, SCREEN, 20);
        let areas = layout.areas(SCREEN);
        assert_eq!(areas.terminal_separator.unwrap().y, 20);
        assert_eq!(areas.terminal.unwrap().height, 20);

        layout.drag_separator_to(RegionSeparator::Terminal, SCREEN, 0);
        let areas = layout.areas(SCREEN);
        assert_eq!(areas.panes.height, MIN_PANES_HEIGHT);

        layout.drag_separator_to(RegionSeparator::Terminal, SCREEN, 200);
        assert_eq!(
            layout.areas(SCREEN).terminal.unwrap().height,
            MIN_TERMINAL_ROWS
        );
    }

    #[test]
    fn dragging_the_sidebar_separator_resizes_within_limits() {
        let mut layout = IdeLayout::default();
        layout.show_sidebar();

        layout.drag_separator_to(RegionSeparator::Sidebar, SCREEN, 70);
        assert_eq!(layout.areas(SCREEN).sidebar_separator.unwrap().x, 70);

        layout.drag_separator_to(RegionSeparator::Sidebar, SCREEN, 0);
        assert_eq!(layout.areas(SCREEN).panes.width, MIN_PANES_WIDTH);

        layout.drag_separator_to(RegionSeparator::Sidebar, SCREEN, 119);
        assert_eq!(
            layout.areas(SCREEN).sidebar.unwrap().width,
            MIN_SIDEBAR_COLS
        );
    }

    #[test]
    fn keyboard_resizing_steps_and_clamps() {
        let mut layout = IdeLayout::default();
        layout.show_terminal();
        layout.grow_terminal(SCREEN, 2);
        assert_eq!(layout.terminal_rows, DEFAULT_TERMINAL_ROWS + 2);
        layout.grow_terminal(SCREEN, -100);
        assert_eq!(layout.terminal_rows, MIN_TERMINAL_ROWS);

        layout.show_sidebar();
        layout.grow_sidebar(SCREEN, -3);
        assert_eq!(layout.sidebar_cols, DEFAULT_SIDEBAR_COLS - 3);
        layout.grow_sidebar(SCREEN, 500);
        assert_eq!(layout.sidebar_cols, SCREEN.width - MIN_PANES_WIDTH - 1);
    }

    #[test]
    fn a_hidden_region_never_keeps_focus() {
        let mut layout = IdeLayout::default();
        assert!(!layout.set_focus(ChatRegion::Terminal));
        assert_eq!(layout.focus(), ChatRegion::Panes);

        layout.show_terminal();
        assert_eq!(layout.focus(), ChatRegion::Terminal);
        layout.hide_terminal();
        assert_eq!(layout.focus(), ChatRegion::Panes);

        layout.show_sidebar();
        layout.sidebar_visible = false;
        assert_eq!(layout.focus(), ChatRegion::Panes);
    }
}
