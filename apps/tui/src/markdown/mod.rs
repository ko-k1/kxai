//! Markdown helpers shared by the transcript's Render Blocks: source
//! preparation, syntax highlighting, terminal-text sanitizing, and grapheme
//! widths.

mod code;
mod sanitize;
mod table;
mod wrap;

pub(crate) use self::code::highlight_code_line_spans;
pub(crate) use self::code::{
    deferred_highlight_lines, highlight_rows, prewarm_highlighting, with_highlight_deadline,
    without_highlighting,
};
pub(crate) use self::sanitize::strip_terminal_controls;
pub(crate) use self::sanitize::{HtmlContext, html_to_text};
pub(crate) use self::table::fit_table_width;
pub(crate) use self::wrap::str_display_width;
pub(crate) use self::wrap::{
    ellipsize, ellipsize_title, grapheme_width, pad_to_width, wide_break_before,
};

use pulldown_cmark::{HeadingLevel, Options};
use ratatui::style::Color;

use crate::theme::theme;

use self::sanitize::strip_escape_sequences;
use self::table::complete_streaming_table_header;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkdownRenderMode {
    Streaming,
    Final,
}

/// The source a render parses, or `None` when it renders nothing.
pub(crate) fn prepare_source(text: &str, mode: MarkdownRenderMode) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let text = strip_escape_sequences(text);
    Some(match mode {
        MarkdownRenderMode::Streaming => complete_streaming_table_header(&text).into_owned(),
        MarkdownRenderMode::Final => text.into_owned(),
    })
}

pub(crate) fn parser_options() -> Options {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_GFM);
    options
}

pub(crate) fn heading_color(level: HeadingLevel) -> Color {
    let colors = theme();
    match level {
        HeadingLevel::H1 => colors.heading_1,
        HeadingLevel::H2 => colors.heading_2,
        HeadingLevel::H3 => colors.heading_3,
        HeadingLevel::H4 => colors.heading_3,
        HeadingLevel::H5 => colors.muted,
        HeadingLevel::H6 => colors.muted,
    }
}
