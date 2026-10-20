mod blocks;
mod code;
mod sanitize;
mod table;
mod wrap;

pub use self::blocks::MarkdownBlockCache;
pub(crate) use self::code::highlight_code_line_spans;
pub(crate) use self::code::{code_block_label, code_block_width};
pub(crate) use self::code::{
    deferred_highlight_lines, prewarm_highlighting, with_highlight_deadline,
};
pub(crate) use self::sanitize::strip_terminal_controls;
pub(crate) use self::wrap::spans_text_width;
pub(crate) use self::wrap::str_display_width;
pub(crate) use self::wrap::truncate_spans_to_width;
#[cfg(feature = "render-blocks")]
pub(crate) use self::{
    code::highlight_rows,
    wrap::{grapheme_width, wide_break_before},
};

use pulldown_cmark::{
    BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::theme;

use self::code::{code_pane_line, highlight_code_lines};
use self::sanitize::strip_escape_sequences;
pub(crate) use self::sanitize::{HtmlContext, html_to_text};
pub(crate) use self::table::fit_table_width;
use self::table::{complete_streaming_table_header, table_border};
use self::wrap::{prefix_width, quote_prefix, trim_blank_edges, wrap_spans};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkdownRenderMode {
    Streaming,
    Final,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkdownRenderOptions {
    pub max_width: Option<usize>,
    pub mode: MarkdownRenderMode,
}

impl Default for MarkdownRenderOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            mode: MarkdownRenderMode::Final,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct RenderState {
    strong: u32,
    emphasis: u32,
    strike: u32,
    heading: Option<HeadingLevel>,
    quote_depth: usize,
    link: bool,
}

impl RenderState {
    fn style(&self) -> Style {
        let mut style = Style::default().fg(if self.quote_depth > 0 {
            theme().quote
        } else {
            theme().text
        });

        if let Some(level) = self.heading {
            style = style.fg(heading_color(level)).add_modifier(Modifier::BOLD);
        }
        if self.strong > 0 {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.emphasis > 0 {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.strike > 0 {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        if self.link {
            style = style.fg(theme().link).add_modifier(Modifier::UNDERLINED);
        }

        style
    }
}

#[derive(Debug, Clone)]
struct ListFrame {
    ordered_next: Option<u64>,
    depth: usize,
    /// Column where the current item's text starts (its marker's width).
    content_indent: usize,
}

#[derive(Debug, Clone)]
struct TableCell {
    spans: Vec<Span<'static>>,
}

#[derive(Debug, Clone)]
struct TableRow {
    cells: Vec<TableCell>,
    is_head: bool,
}

#[derive(Debug, Default)]
struct Renderer {
    options: MarkdownRenderOptions,
    lines: Vec<Line<'static>>,
    spans: Vec<Span<'static>>,
    state: RenderState,
    lists: Vec<ListFrame>,
    table_rows: Vec<TableRow>,
    table_row: Vec<TableCell>,
    table_cell: Vec<Span<'static>>,
    in_table: bool,
    in_table_head: bool,
    in_table_cell: bool,
    in_code: bool,
    code_lang: Option<String>,
    code_buf: String,
    /// Marker of an item whose first row has not been emitted yet.
    item_marker: Option<Span<'static>>,
    /// Source of the HTML block being collected, rendered at its end.
    html_block: Option<String>,
    /// Render HTML as written instead of re-parsing it.
    ///
    /// WHY: set on the renderer for an HTML block's own text, so a tag left in
    /// that text cannot start another nested render.
    literal_html: bool,
    /// Earlier blocks of the same document produced rows.
    ///
    /// WHY: a block rendered on its own (see `blocks`) must still put the
    /// blank row before a heading that a whole-document render would.
    preceded: bool,
}

pub fn render_markdown(text: &str, options: MarkdownRenderOptions) -> Vec<Line<'static>> {
    let Some(text) = prepare_source(text, options.mode) else {
        return Vec::new();
    };
    let mut renderer = Renderer {
        options,
        ..Renderer::default()
    };
    renderer.render(&text);
    renderer.lines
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

impl Renderer {
    fn render(&mut self, text: &str) {
        for event in Parser::new_ext(text, parser_options()) {
            self.event(event);
        }
        self.finish();
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) => self.push_inline_code(&text),
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.push_break(),
            Event::Rule => self.push_rule(),
            Event::Html(html) => match &mut self.html_block {
                Some(block) => block.push_str(&html),
                None => self.push_inline_html(&html),
            },
            Event::InlineHtml(html) => self.push_inline_html(&html),
            Event::TaskListMarker(checked) => self.push_task_marker(checked),
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                self.flush();
                if self.preceded || !self.lines.is_empty() {
                    self.lines.push(Line::from(""));
                }
                self.state.heading = Some(level);
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.state.quote_depth += 1;
                // GitHub alerts: the parser consumes the `[!NOTE]` marker, so
                // without a label row the alert reads as a plain quote.
                if let Some(kind) = kind {
                    let (label, color) = match kind {
                        BlockQuoteKind::Note => ("Note", theme().accent),
                        BlockQuoteKind::Tip => ("Tip", theme().success),
                        BlockQuoteKind::Important => ("Important", theme().accent),
                        BlockQuoteKind::Warning => ("Warning", theme().warn),
                        BlockQuoteKind::Caution => ("Caution", theme().error),
                    };
                    self.spans.push(Span::styled(
                        label,
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ));
                    self.flush();
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.in_code = true;
                self.code_buf.clear();
                self.code_lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let lang = strip_terminal_controls(
                            info.split_whitespace().next().unwrap_or("").trim(),
                        );
                        (!lang.is_empty()).then_some(lang)
                    }
                    CodeBlockKind::Indented => None,
                };
            }
            Tag::List(start) => {
                // The parent item's text must flush at the parent's indent.
                self.flush();
                let depth = self.lists.len();
                self.lists.push(ListFrame {
                    ordered_next: start,
                    depth,
                    content_indent: depth * 2,
                });
            }
            Tag::Item => self.start_item(),
            Tag::Emphasis => self.state.emphasis += 1,
            Tag::Strong => self.state.strong += 1,
            Tag::Strikethrough => self.state.strike += 1,
            Tag::Link { .. } => self.state.link = true,
            Tag::HtmlBlock => {
                self.flush();
                self.html_block = Some(String::new());
            }
            Tag::Table(_) => {
                self.flush();
                self.in_table = true;
                self.table_rows.clear();
            }
            Tag::TableHead => self.in_table_head = true,
            Tag::TableRow => self.table_row.clear(),
            Tag::TableCell => {
                self.in_table_cell = true;
                self.table_cell.clear();
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                self.state.heading = None;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.state.quote_depth = self.state.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                let code = std::mem::take(&mut self.code_buf);
                let lang = self.code_lang.take();
                self.render_code_block(&code, lang.as_deref());
                self.in_code = false;
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => self.flush(),
            TagEnd::Emphasis => self.state.emphasis = self.state.emphasis.saturating_sub(1),
            TagEnd::Strong => self.state.strong = self.state.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.state.strike = self.state.strike.saturating_sub(1),
            TagEnd::Link => self.state.link = false,
            TagEnd::TableHead => {
                if !self.table_row.is_empty() {
                    self.table_rows.push(TableRow {
                        cells: std::mem::take(&mut self.table_row),
                        is_head: true,
                    });
                }
                self.in_table_head = false;
            }
            TagEnd::TableCell => {
                self.table_row.push(TableCell {
                    spans: std::mem::take(&mut self.table_cell),
                });
                self.in_table_cell = false;
            }
            TagEnd::TableRow => {
                self.table_rows.push(TableRow {
                    cells: std::mem::take(&mut self.table_row),
                    is_head: self.in_table_head,
                });
            }
            TagEnd::HtmlBlock => self.render_html_block(),
            TagEnd::Table => {
                self.render_table();
                self.in_table = false;
                self.table_rows.clear();
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.close_open_blocks();
        trim_blank_edges(&mut self.lines);
    }

    /// Render whatever the source left open, without trimming the edges.
    fn close_open_blocks(&mut self) {
        if self.in_code {
            let code = std::mem::take(&mut self.code_buf);
            let lang = self.code_lang.take();
            self.render_code_block(&code, lang.as_deref());
            self.in_code = false;
        }
        if self.in_table && !self.table_rows.is_empty() {
            self.render_table();
        }
        self.render_html_block();
        self.flush();
    }

    fn push_text(&mut self, text: &str) {
        if self.in_code {
            self.code_buf.push_str(&strip_terminal_controls(text));
            return;
        }

        let span = Span::styled(strip_terminal_controls(text), self.state.style());
        if self.in_table_cell {
            self.table_cell.push(span);
        } else {
            self.spans.push(span);
        }
    }

    fn push_inline_code(&mut self, text: &str) {
        let span = Span::styled(
            strip_terminal_controls(text),
            Style::default()
                .fg(theme().inline_code_fg)
                .bg(theme().inline_code_bg),
        );
        if self.in_table_cell {
            self.table_cell.push(span);
        } else {
            self.spans.push(span);
        }
    }

    fn push_break(&mut self) {
        if self.in_code {
            self.code_buf.push('\n');
        } else if self.in_table_cell {
            self.table_cell.push(Span::raw("\n"));
        } else {
            self.flush();
        }
    }

    fn push_inline_html(&mut self, html: &str) {
        let text = if self.literal_html {
            html.replace('\n', " ")
        } else {
            html_to_text(html, HtmlContext::Inline)
        };
        if !text.is_empty() {
            self.push_text(&text);
        }
    }

    /// Render an HTML block's text as markdown, inside the current container.
    ///
    /// WHY: LLMs wrap markdown in `<div>` or `<details>`; flattening the
    /// block into one tag-stripped paragraph printed its `**` and list
    /// markers literally and joined its lines.
    fn render_html_block(&mut self) {
        let Some(html) = self.html_block.take() else {
            return;
        };
        self.flush();
        if self.literal_html {
            for line in html.lines().map(str::trim).filter(|line| !line.is_empty()) {
                self.push_text(line);
                self.flush();
            }
            return;
        }

        // WHY: tag indentation would otherwise turn the text into an indented
        // code block once the tags are gone.
        let source = html_to_text(&html, HtmlContext::Block)
            .lines()
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        let max_width = self.options.max_width.map(|width| {
            width
                .saturating_sub(prefix_width(&self.block_prefix()))
                .max(1)
        });
        let mut nested = Renderer {
            options: MarkdownRenderOptions {
                max_width,
                ..self.options
            },
            literal_html: true,
            ..Renderer::default()
        };
        nested.render(&source);

        let start = self.lines.len();
        self.lines.append(&mut nested.lines);
        self.prefix_block_lines(start);
    }

    fn push_task_marker(&mut self, checked: bool) {
        let marker = if checked { "[x] " } else { "[ ] " };
        let span = Span::styled(marker, Style::default().fg(theme().list_marker));
        if self.in_table_cell {
            self.table_cell.push(span);
        } else {
            self.spans.push(span);
        }
    }

    fn push_rule(&mut self) {
        self.flush();
        let start = self.lines.len();
        let width = self
            .options
            .max_width
            .unwrap_or(72)
            .saturating_sub(prefix_width(&self.block_prefix()))
            .max(1);
        self.lines.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(theme().rule),
        )));
        self.prefix_block_lines(start);
    }

    fn start_item(&mut self) {
        self.flush();
        let Some(frame) = self.lists.last_mut() else {
            return;
        };
        let marker = match frame.ordered_next {
            Some(next) => {
                frame.ordered_next = Some(next + 1);
                format!("{next}. ")
            }
            None => {
                let bullets = ["• ", "◦ ", "▪ "];
                bullets[frame.depth.min(bullets.len() - 1)].to_string()
            }
        };
        let marker = format!("{}{marker}", "  ".repeat(frame.depth));
        frame.content_indent = str_display_width(&marker);
        self.item_marker = Some(Span::styled(
            marker,
            Style::default().fg(theme().list_marker),
        ));
    }

    /// Column where text inside the innermost list item starts.
    fn list_indent(&self) -> usize {
        self.lists.last().map_or(0, |frame| frame.content_indent)
    }

    /// Prefix every row of a non-paragraph block: quote bars, then the list
    /// item's indent, so code, tables and rules stay inside their container.
    fn block_prefix(&self) -> Vec<Span<'static>> {
        let mut prefix = quote_prefix(self.state.quote_depth);
        let indent = self.list_indent();
        if indent > 0 {
            prefix.push(Span::raw(" ".repeat(indent)));
        }
        prefix
    }

    fn prefix_block_lines(&mut self, start: usize) {
        let prefix = self.block_prefix();
        if prefix.is_empty() {
            return;
        }
        for line in &mut self.lines[start..] {
            let mut spans = prefix.clone();
            spans.append(&mut line.spans);
            line.spans = spans;
        }
    }

    fn flush(&mut self) {
        let marker = self.item_marker.take();
        if self.spans.is_empty() && marker.is_none() {
            return;
        }

        let spans = std::mem::take(&mut self.spans);
        let prefix = quote_prefix(self.state.quote_depth);
        // WHY: wrapped item rows hang under the item's text, not its marker;
        // the marker is wrapped apart from the text so it never strands alone.
        let indent = self.list_indent();
        let width = self
            .options
            .max_width
            .unwrap_or(usize::MAX)
            .saturating_sub(prefix_width(&prefix) + indent)
            .max(1);

        let mut wrapped = wrap_spans(spans, width);
        if wrapped.is_empty() {
            wrapped.push(Line::from(""));
        }

        for (idx, line) in wrapped.into_iter().enumerate() {
            let mut spans = prefix.clone();
            match &marker {
                Some(marker) if idx == 0 => spans.push(marker.clone()),
                _ if indent > 0 => spans.push(Span::raw(" ".repeat(indent))),
                _ => {}
            }
            spans.extend(line.spans);
            self.lines.push(Line::from(spans));
        }
    }

    fn render_code_block(&mut self, code: &str, lang: Option<&str>) {
        self.flush();
        let start = self.lines.len();

        let max_width = self
            .options
            .max_width
            .unwrap_or(80)
            .saturating_sub(prefix_width(&self.block_prefix()))
            .max(4);
        let label = lang.unwrap_or("code");
        let width = code_block_width(code, label, max_width);
        let label_text = code_block_label(label, width);
        let top_fill = width.saturating_sub(str_display_width(&label_text) + 2);
        self.lines.push(Line::from(Span::styled(
            format!("▁{label_text}{}▁", "▁".repeat(top_fill)),
            Style::default().fg(theme().code_border),
        )));

        let content_width = width.saturating_sub(4).max(1);
        // Streaming code is highlighted too: complete lines come from the
        // line cache, so a frame highlights only the lines that just arrived.
        let rendered_lines = highlight_code_lines(code, lang, content_width);

        if rendered_lines.is_empty() {
            self.lines.push(code_pane_line(Vec::new(), width));
        } else {
            self.lines.extend(
                rendered_lines
                    .into_iter()
                    .map(|spans| code_pane_line(spans, width)),
            );
        }

        self.lines.push(Line::from(Span::styled(
            format!("▔{}▔", "▔".repeat(width.saturating_sub(2))),
            Style::default().fg(theme().code_border),
        )));
        self.prefix_block_lines(start);
    }

    fn render_table(&mut self) {
        self.flush();
        if self.table_rows.is_empty() {
            return;
        }

        let cols = self
            .table_rows
            .iter()
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(0);
        if cols == 0 {
            return;
        }

        let mut widths = vec![3usize; cols];
        for row in &self.table_rows {
            for (idx, cell) in row.cells.iter().enumerate() {
                widths[idx] = widths[idx].max(spans_text_width(&cell.spans));
            }
        }
        let start = self.lines.len();
        fit_table_width(
            &mut widths,
            self.options
                .max_width
                .unwrap_or(usize::MAX)
                .saturating_sub(prefix_width(&self.block_prefix())),
        );

        self.lines
            .push(table_border("┌", "┬", "┐", &widths, theme().table_border));

        let mut body_row_idx = 0usize;
        for row in &self.table_rows {
            let row_background = if row.is_head {
                None
            } else {
                let background = (body_row_idx % 2 == 1).then_some(theme().surface);
                body_row_idx += 1;
                background
            };

            let cells = (0..cols)
                .map(|idx| {
                    row.cells
                        .get(idx)
                        .map(|cell| wrap_spans(cell.spans.clone(), widths[idx]))
                        .unwrap_or_else(|| vec![Line::from("")])
                })
                .collect::<Vec<_>>();
            let height = cells.iter().map(Vec::len).max().unwrap_or(1);

            for line_idx in 0..height {
                let mut spans = vec![
                    Span::styled("│", Style::default().fg(theme().table_border)),
                    Span::styled(" ", row_bg_style(row_background)),
                ];
                for col_idx in 0..cols {
                    let line = cells[col_idx]
                        .get(line_idx)
                        .cloned()
                        .unwrap_or_else(|| Line::from(""));
                    let content_width = line.width();
                    for span in line.spans {
                        let style = if row.is_head {
                            span.style.add_modifier(Modifier::BOLD)
                        } else {
                            span.style
                        };
                        spans.push(Span::styled(
                            span.content.into_owned(),
                            row_bg_style_applied(style, row_background),
                        ));
                    }
                    if widths[col_idx] > content_width {
                        spans.push(Span::styled(
                            " ".repeat(widths[col_idx] - content_width),
                            row_bg_style(row_background),
                        ));
                    }
                    if col_idx + 1 == cols {
                        spans.push(Span::styled(" ", row_bg_style(row_background)));
                        spans.push(Span::styled("│", Style::default().fg(theme().table_border)));
                    } else {
                        spans.push(Span::styled(
                            " │ ",
                            row_bg_style_applied(
                                Style::default().fg(theme().table_border),
                                row_background,
                            ),
                        ));
                    }
                }
                self.lines.push(Line::from(spans));
            }

            if row.is_head {
                self.lines
                    .push(table_border("├", "┼", "┤", &widths, theme().table_border));
            }
        }

        self.lines
            .push(table_border("└", "┴", "┘", &widths, theme().table_border));
        self.prefix_block_lines(start);
    }
}

fn row_bg_style(background: Option<Color>) -> Style {
    match background {
        Some(bg) => Style::default().bg(bg),
        None => Style::default(),
    }
}

fn row_bg_style_applied(style: Style, background: Option<Color>) -> Style {
    match background {
        Some(bg) if style.bg.is_none() => style.bg(bg),
        _ => style,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn render(text: &str, max_width: usize) -> Vec<Line<'static>> {
        render_markdown(
            text,
            MarkdownRenderOptions {
                max_width: Some(max_width),
                mode: MarkdownRenderMode::Final,
            },
        )
    }

    fn plain(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    /// Extract every line from the first code-block border through the last.
    fn code_block_lines<'a>(lines: &'a [Line<'static>]) -> Vec<&'a Line<'static>> {
        let is_code_border = |line: &Line<'static>, border| {
            line.spans.iter().any(|span| span.content.contains(border))
                && !line.spans.iter().any(|span| {
                    span.content.contains('┬')
                        || span.content.contains('┼')
                        || span.content.contains('┴')
                })
        };
        let Some(start) = lines.iter().position(|line| is_code_border(line, '▁')) else {
            return Vec::new();
        };
        let Some(end) = lines.iter().rposition(|line| is_code_border(line, '▔')) else {
            return Vec::new();
        };

        lines[start..=end].iter().collect()
    }

    fn assert_no_terminal_controls(lines: &[Line<'static>]) {
        assert!(
            !lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .flat_map(|span| span.content.chars())
                .any(char::is_control)
        );
    }

    // ── inline rendering ─────────────────────────────────────────

    #[test]
    fn renders_heading_emphasis_inline_code_links_and_strike() {
        let lines = render(
            "# Title\nA **bold** _em_ `code` [link](https://x) ~~old~~",
            80,
        );
        let text = plain(&lines).join("\n");
        assert!(text.contains("Title"));
        assert!(text.contains("bold"));
        assert!(text.contains("em"));
        assert!(text.contains("code"));
        assert!(text.contains("link"));
        assert!(text.contains("old"));
    }

    #[test]
    fn wraps_long_paragraphs() {
        let lines = render("alpha beta gamma delta epsilon", 12);
        assert!(lines.len() > 1);
        assert!(plain(&lines).iter().all(|line| line.chars().count() <= 12));
    }

    // ── lists & blockquotes ─────────────────────────────────────

    #[test]
    fn renders_task_and_nested_lists() {
        let lines = render("- [x] done\n- [ ] todo\n  - child", 40);
        let text = plain(&lines).join("\n");
        assert!(text.contains("[x] done"));
        assert!(text.contains("[ ] todo"));
        assert!(text.contains("  ◦ child"));
    }

    #[test]
    fn list_blocks_hang_under_item_text() {
        for (source, width, expected) in [
            (
                "- alpha beta gamma delta epsilon zeta",
                16,
                vec!["• alpha beta", "  gamma delta", "  epsilon zeta"],
            ),
            (
                "10. alpha beta gamma delta",
                14,
                vec!["10. alpha beta", "    gamma", "    delta"],
            ),
            (
                "- a\n  - bbb ccc ddd eee",
                12,
                vec!["• a", "  ◦ bbb ccc", "    ddd eee"],
            ),
            (
                "- First.\n\n  Second paragraph.\n\n- Next.",
                40,
                vec!["• First.", "  Second paragraph.", "• Next."],
            ),
            // Outside lists nothing is indented.
            ("alpha beta gamma", 12, vec!["alpha beta", "gamma"]),
        ] {
            assert_eq!(plain(&render(source, width)), expected, "{source:?}");
        }

        let lines = render("1. Install:\n\n   ```sh\n   cargo build\n   ```", 30);
        let text = plain(&lines);
        assert_eq!(text[0], "1. Install:");
        assert!(
            text[1..].iter().all(|line| line.starts_with("   ")),
            "{text:?}"
        );
        assert!(lines.iter().all(|line| line.width() <= 30));
    }

    #[test]
    fn cjk_wraps_between_characters_with_line_break_rules() {
        for (source, width, expected) in [
            // The bullet keeps its text instead of stranding on its own row.
            ("- 日本語の文章です", 10, vec!["• 日本語の", "  文章です"]),
            // `。` may not start a line, so `お` moves down with it.
            ("あいうえお。かきく", 10, vec!["あいうえ", "お。かきく"]),
            (
                "English 日本語テキスト",
                12,
                vec!["English 日本", "語テキスト"],
            ),
            // Latin words still break only at spaces.
            ("alpha betagamma", 10, vec!["alpha", "betagamma"]),
        ] {
            assert_eq!(plain(&render(source, width)), expected, "{source:?}");
        }
    }

    #[test]
    fn quoted_blocks_keep_the_quote_bar_and_alerts_keep_their_label() {
        let lines = render("> ```rust\n> let x = 1;\n> ```\n>\n> ---", 24);
        let text = plain(&lines);
        assert!(text.len() > 3);
        assert!(text.iter().all(|line| line.starts_with("┃ ")), "{text:?}");
        assert!(lines.iter().all(|line| line.width() <= 24));

        assert_eq!(
            plain(&render("> [!WARNING]\n> Careful.", 40)),
            vec!["┃ Warning", "┃ Careful."]
        );
        // An unknown marker is not an alert: no label, text kept as written.
        assert_eq!(plain(&render("> [!FOO] text", 40)), vec!["┃ [!FOO] text"]);
    }

    #[test]
    fn renders_blockquotes_and_rules() {
        let lines = render("> quoted\n\n---", 24);
        let text = plain(&lines).join("\n");
        assert!(text.contains("┃ quoted"));
        assert!(text.contains("────────"));
        assert!(lines.iter().any(|line| line.spans.iter().any(|span| {
            span.content.contains('─')
                && span.style.fg == Some(theme().rule)
                && span.style.bg.is_none()
        })));
    }

    // ── HTML & terminal sanitization ────────────────────────────

    #[test]
    fn details_summary_marks_only_the_summary() {
        let text = plain(&render(
            "<details><summary>Click to expand</summary>Hidden body.</details>",
            80,
        ))
        .join(" ");
        assert_eq!(text, "▶ Click to expand Hidden body.");
    }

    #[test]
    fn strips_html_tags() {
        let lines = render("a <span>hidden</span><br>b", 80);
        let text = plain(&lines).join(" ");
        assert!(!text.contains("<span>"));
        assert!(text.contains("a hidden b"));
    }

    #[test]
    fn unknown_inline_tags_render_as_written() {
        assert_eq!(
            plain(&render("Use Vec<String> and Option<T>, then </Foo>.", 80)),
            vec!["Use Vec<String> and Option<T>, then </Foo>."]
        );
        // Known tags and comments still disappear.
        assert_eq!(
            plain(&render("a <span>x</span> <kbd>K</kbd><!-- note --> b", 80)),
            vec!["a x K b"]
        );
    }

    #[test]
    fn html_blocks_render_their_text_as_markdown() {
        let lines = render("<div>\n**bold** text\n\n- item\n</div>", 80);
        assert_eq!(plain(&lines), vec!["bold text", "• item"]);
        assert!(lines[0].spans.iter().any(|span| {
            span.content == "bold" && span.style.add_modifier.contains(Modifier::BOLD)
        }));

        for (source, expected) in [
            // Tag indentation does not turn the text into an indented code block.
            ("<div>\n    <p>Hello</p>\n</div>", vec!["Hello"]),
            ("<!-- hidden -->\n\nshown", vec!["shown"]),
            // Unknown tags stay, and their block is not parsed a second time.
            (
                "<Widget>\nbar\n</Widget>",
                vec!["<Widget>", "bar", "</Widget>"],
            ),
        ] {
            assert_eq!(plain(&render(source, 80)), expected, "{source:?}");
        }

        let quoted = plain(&render(
            "> <details>\n> <summary>More</summary>\n>\n> body\n> </details>",
            40,
        ));
        assert_eq!(quoted, vec!["┃ ▶ More", "┃ body"]);
    }

    #[test]
    fn strips_terminal_controls_from_markdown_output() {
        let lines = render(
            "\x1b]52;c;secret\x07plain `co\x1b[31mde`\n\n```ru\x1b[31mst\nfn\x1b[2J main() {}\n```\n<span>x\x1b[2Jy</span>",
            80,
        );
        assert_no_terminal_controls(&lines);
        let text = plain(&lines).join("\n");
        assert!(text.contains("plain"));
        assert!(text.contains("code"));
        assert!(text.contains("fn main"));
    }

    #[test]
    fn markdown_fuzz_cases_do_not_emit_terminal_controls() {
        for case in [
            "\0\x1b[31mred",
            "<a\x1b[1m>text</a>",
            "```text\n\x1b]0;title\x07body\n```",
            "| a |\n| - |\n| \x1b[2J |",
            "> quote\x08\n- item\x1f",
        ] {
            assert_no_terminal_controls(&render(case, 24));
        }
    }

    #[test]
    fn escapes_split_by_markdown_brackets_leave_no_visible_remnant() {
        let text = plain(&render(
            "Red: \x1b[31mRED\x1b[0m end. OSC: \x1b]0;pwned\x07done.",
            80,
        ))
        .join("\n");
        assert_eq!(text, "Red: RED end. OSC: done.");

        // Bracketed text that is not an escape sequence stays as written.
        let text = plain(&render("keep [31m] and ]0; as typed", 80)).join("\n");
        assert_eq!(text, "keep [31m] and ]0; as typed");
    }

    #[test]
    fn terminal_text_drops_bidi_overrides_and_resolves_carriage_returns() {
        assert_eq!(
            strip_terminal_controls("a\u{202e}b\u{2066}c\u{2069}"),
            "abc"
        );
        assert_eq!(
            strip_terminal_controls("10%\r50%\r100%\r\nnext\tcol"),
            "100%\nnext    col"
        );
        // Ordinary text, including RTL letters themselves, is untouched.
        assert_eq!(strip_terminal_controls("שלום abc"), "שלום abc");
    }

    #[test]
    fn keeps_symbols_and_emoji_in_prose_and_table_cells() {
        let text = plain(&render(
            "Symbols © ™ ✓ ★ ☐ → ▶ and 🎌 emoji.\n\n| State |\n| - |\n| ✅ |",
            40,
        ))
        .join("\n");
        assert!(text.contains("Symbols © ™ ✓ ★ ☐ → ▶ and 🎌 emoji."));
        assert!(
            text.contains("│ ✅"),
            "emoji-only cell rendered empty: {text}"
        );
    }

    // ── code blocks ─────────────────────────────────────────────

    #[test]
    fn streaming_code_blocks_are_highlighted_like_final() {
        let source = "```rust\nfn main() {}\n```";
        let streaming = render_markdown(
            source,
            MarkdownRenderOptions {
                max_width: Some(40),
                mode: MarkdownRenderMode::Streaming,
            },
        );
        let final_lines = render_markdown(
            source,
            MarkdownRenderOptions {
                max_width: Some(40),
                mode: MarkdownRenderMode::Final,
            },
        );
        assert!(plain(&streaming).join("\n").contains("rust"));
        assert!(plain(&streaming).join("\n").contains("fn main"));
        assert_eq!(streaming, final_lines);
        let syntax_colors = streaming
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| span.style.bg == Some(theme().code_bg))
            .filter_map(|span| span.style.fg)
            .collect::<std::collections::HashSet<_>>();
        assert!(syntax_colors.len() > 1);
    }

    #[test]
    fn code_blocks_fill_width_and_preserve_wrapped_indentation() {
        let source = "```text\n    abcdefghijklmnopqrstuvwxyz\n```";
        let lines = render_markdown(
            source,
            MarkdownRenderOptions {
                max_width: Some(16),
                mode: MarkdownRenderMode::Final,
            },
        );
        let text = plain(&lines);
        assert!(text.iter().all(|line| line.chars().count() == 16));
        assert!(text.first().is_some_and(|line| line.starts_with('▁')));
        assert!(text.last().is_some_and(|line| line.starts_with('▔')));
        assert!(text.iter().any(|line| line.ends_with('▕')));
        assert!(text.iter().any(|line| line.contains("    abcdefgh")));
    }

    #[test]
    fn code_blocks_fit_content_while_rules_use_full_requested_width() {
        let lines = render_markdown(
            "```text\nwide\n```\n\n---",
            MarkdownRenderOptions {
                max_width: Some(140),
                mode: MarkdownRenderMode::Final,
            },
        );
        let text = plain(&lines);
        assert!(
            text.iter()
                .any(|line| line.starts_with('▁') && line.chars().count() == 9)
        );
        assert!(
            text.iter()
                .any(|line| line.starts_with('▔') && line.chars().count() == 9)
        );
        assert!(
            text.iter()
                .any(|line| { line.chars().all(|ch| ch == '─') && line.chars().count() == 140 })
        );
    }

    // ── code block width uniformity (CJK / emoji) ───────────────

    #[test]
    fn code_block_emoji_borders_are_uniform_width() {
        let lines = render("```text\nhello 👋\n```", 80);
        let cb = code_block_lines(&lines);
        assert!(!cb.is_empty(), "should have code block lines");
        let widths: Vec<usize> = cb.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "code block lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn code_block_cjk_borders_are_uniform_width() {
        let lines = render("```text\n你好世界\n```", 80);
        let cb = code_block_lines(&lines);
        assert!(!cb.is_empty());
        let widths: Vec<usize> = cb.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "CJK code block lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn code_block_mixed_emoji_cjk_borders_are_uniform_width() {
        let lines = render("```rust\n// 注释 👋\nlet x = 1;\n```", 80);
        let cb = code_block_lines(&lines);
        assert!(!cb.is_empty());
        let widths: Vec<usize> = cb.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "mixed code block lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn code_block_emoji_wrapping_stays_within_bounds() {
        let lines = render("```text\nabcdefghij 👋 klmnopqrst\n```", 20);
        let cb = code_block_lines(&lines);
        assert!(!cb.is_empty());
        let widths: Vec<usize> = cb.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "wrapped emoji code block lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn code_block_emoji_sequences_keep_right_border_aligned_on_screen() {
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;

        // Modifier (👍🏽), ZWJ (👨‍👩‍👧) and flag (🇯🇵) sequences each occupy one
        // two-cell grapheme on screen, whatever their codepoint count.
        let source =
            "```text\nplain line\nemoji 🚀🎉👍🏽 family 👨‍👩‍👧 flag 🇯🇵 end\nmixed 漢字🙂abc\n```";
        let lines = render(source, 80);
        let block = code_block_lines(&lines);
        assert_eq!(block.len(), 5, "border + 3 code lines + border");

        let mut buffer = Buffer::empty(Rect::new(0, 0, 80, block.len() as u16));
        for (y, line) in block.iter().enumerate() {
            buffer.set_line(0, y as u16, line, 80);
        }
        let last_drawn = |y: u16| {
            (0..80u16)
                .rev()
                .find(|&x| !buffer[(x, y)].symbol().trim().is_empty())
                .unwrap()
        };
        let edges: Vec<u16> = (0..block.len() as u16).map(last_drawn).collect();
        assert!(
            edges.iter().all(|&edge| edge == edges[0]),
            "every code-block row must end in the same screen column, got: {edges:?}"
        );
        for y in 1..block.len() as u16 - 1 {
            assert_eq!(buffer[(edges[0], y)].symbol(), "▕", "row {y} right border");
        }
    }

    #[test]
    fn code_block_fullwidth_emoji_borders_are_uniform_width() {
        let lines = render("```text\na🎉b\n```", 80);
        let cb = code_block_lines(&lines);
        assert!(!cb.is_empty());
        let widths: Vec<usize> = cb.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "fullwidth emoji code block lines must all have same display width, got: {widths:?}"
        );
    }

    // ── tables ──────────────────────────────────────────────────

    #[test]
    fn renders_tables_at_wide_and_narrow_widths() {
        let table = "| Name | Notes |\n| --- | --- |\n| alpha | a long note with words |";
        let wide = render(table, 80);
        let narrow = render(table, 24);
        assert!(plain(&wide).join("\n").contains("Name"));
        assert!(plain(&narrow).iter().all(|line| line.chars().count() <= 24));
    }

    #[test]
    fn streaming_table_header_renders_as_a_table_before_its_delimiter_row() {
        let streaming = |source| {
            plain(&render_markdown(
                source,
                MarkdownRenderOptions {
                    max_width: Some(40),
                    mode: MarkdownRenderMode::Streaming,
                },
            ))
        };
        for source in [
            "| h1 | h2 |",
            "| h1 | h2 |\n",
            "| h1 | h2 |\n| --",
            "| h1 | h2 |\n-",
            "Intro.\n\n| h1 | h2 \\| x |",
        ] {
            let text = streaming(source);
            assert!(
                text.iter().any(|line| line.starts_with('┌')),
                "{source:?}: {text:?}"
            );
            assert!(text.iter().any(|line| line.contains("h1")), "{source:?}");
        }

        // A finished answer, a fenced or blank-terminated row, and a body row
        // are left to the parser.
        assert_eq!(plain(&render("| h1 | h2 |", 40)), vec!["| h1 | h2 |"]);
        assert!(
            !streaming("```\n| a |")
                .iter()
                .any(|line| line.contains('┌'))
        );
        assert_eq!(streaming("| a |\n\n"), vec!["| a |"]);
        let body = streaming("| a |\n|---|\n| 1");
        assert_eq!(body.iter().filter(|line| line.starts_with('├')).count(), 1);
        assert!(body.iter().any(|line| line.contains("│ 1")), "{body:?}");
    }

    #[test]
    fn table_all_lines_have_uniform_width() {
        let lines = render("| Name | Value |\n| --- | --- |\n| foo | 42 |", 80);
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "table lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn table_cjk_cells_borders_are_uniform_width() {
        let lines = render("| 名前 | 値 |\n| --- | --- |\n| 你好 | 42 |", 80);
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "CJK table lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn table_emoji_cells_borders_are_uniform_width() {
        let lines = render(
            "| Status | Note |\n| --- | --- |\n| 👍 ok | done |\n| 👎 fail | err |",
            80,
        );
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "emoji table lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn table_mixed_cjk_emoji_borders_are_uniform_width() {
        let lines = render("| 項目 📋 | 状態 |\n| --- | --- |\n| 你好 👋 | ok |", 80);
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "mixed table lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn stripes_every_second_table_body_row() {
        let lines = render(
            "| Header |\n| --- |\n| first |\n| second |\n| third |\n| fourth |",
            80,
        );

        for (text, expected_background) in [
            ("Header", None),
            ("first", None),
            ("second", Some(theme().surface)),
            ("third", None),
            ("fourth", Some(theme().surface)),
        ] {
            let line = lines
                .iter()
                .find(|line| line.spans.iter().any(|span| span.content.contains(text)))
                .unwrap_or_else(|| panic!("missing rendered table row: {text}"));

            if let Some(background) = expected_background {
                assert_eq!(
                    line.spans.first().map(|span| span.content.as_ref()),
                    Some("│")
                );
                assert_eq!(line.spans.first().and_then(|span| span.style.bg), None);
                assert_eq!(
                    line.spans.last().map(|span| span.content.as_ref()),
                    Some("│")
                );
                assert_eq!(line.spans.last().and_then(|span| span.style.bg), None);
                assert!(
                    line.spans[1..line.spans.len() - 1]
                        .iter()
                        .all(|span| span.style.bg == Some(background)),
                    "unexpected inner background in rendered table row: {text}"
                );
            } else {
                assert!(
                    line.spans.iter().all(|span| span.style.bg.is_none()),
                    "unexpected background in rendered table row: {text}"
                );
            }
        }

        assert!(
            lines
                .iter()
                .filter(|line| line.spans.iter().any(|span| span.content.contains('─')))
                .all(|line| line.spans.iter().all(|span| span.style.bg.is_none()))
        );
    }

    #[test]
    fn striped_table_rows_fill_every_wrapped_visual_line() {
        let lines = render(
            "| Value |\n| --- |\n| first |\n| a striped row with enough words to wrap |",
            16,
        );
        let striped_lines = lines
            .iter()
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(theme().surface))
            })
            .collect::<Vec<_>>();

        assert!(
            striped_lines.len() > 1,
            "the striped logical row should wrap onto multiple visual lines"
        );
        for line in striped_lines {
            assert_eq!(
                line.spans.first().map(|span| span.content.as_ref()),
                Some("│")
            );
            assert_eq!(line.spans.first().and_then(|span| span.style.bg), None);
            assert_eq!(
                line.spans.last().map(|span| span.content.as_ref()),
                Some("│")
            );
            assert_eq!(line.spans.last().and_then(|span| span.style.bg), None);
            assert!(
                line.spans[1..line.spans.len() - 1]
                    .iter()
                    .all(|span| span.style.bg == Some(theme().surface))
            );
        }
    }

    #[test]
    fn striped_table_rows_preserve_inline_code_backgrounds() {
        let lines = render("| Value |\n| --- |\n| first |\n| before `code` after |", 80);
        let striped_line = lines
            .iter()
            .find(|line| line.spans.iter().any(|span| span.content.contains("code")))
            .expect("missing striped row with inline code");

        assert!(striped_line.spans.iter().any(|span| {
            span.content.contains("code") && span.style.bg == Some(theme().inline_code_bg)
        }));
        assert_eq!(
            striped_line.spans.first().map(|span| span.content.as_ref()),
            Some("│")
        );
        assert_eq!(
            striped_line.spans.first().and_then(|span| span.style.bg),
            None
        );
        assert_eq!(
            striped_line.spans.last().map(|span| span.content.as_ref()),
            Some("│")
        );
        assert_eq!(
            striped_line.spans.last().and_then(|span| span.style.bg),
            None
        );
        assert!(
            striped_line.spans[1..striped_line.spans.len() - 1]
                .iter()
                .all(|span| {
                    if span.content.contains("code") {
                        span.style.bg == Some(theme().inline_code_bg)
                    } else {
                        span.style.bg == Some(theme().surface)
                    }
                })
        );
    }

    // ── blockquote width uniformity ──────────────────────────────

    #[test]
    fn blockquote_emoji_bars_are_uniform_width() {
        let lines = render("> hello 👋 world", 40);
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "blockquote lines must all have same display width, got: {widths:?}"
        );
    }

    #[test]
    fn blockquote_cjk_bars_are_uniform_width() {
        let lines = render("> 你好世界 test", 40);
        assert!(!lines.is_empty());
        let widths: Vec<usize> = lines.iter().map(|l| l.width()).collect();
        assert!(
            widths.iter().all(|&w| w == widths[0]),
            "CJK blockquote lines must all have same display width, got: {widths:?}"
        );
    }
}
