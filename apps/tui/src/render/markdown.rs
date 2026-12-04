//! Markdown laid out into cells that carry their projection offsets.
//!
//! WHY: the same walk builds the Text Projection and, given a width, the
//! rows; the projection never depends on the width, so it can be built for
//! search without laying anything out.

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::markdown::{
    HtmlContext, fit_table_width, heading_color, highlight_rows, html_to_text, parser_options,
    strip_terminal_controls, wide_break_before,
};
use crate::theme::theme;

use super::lines::{Cell, push_grapheme};
use super::surface::Surface;
use super::width::TerminalWidthProfile;

#[derive(Clone, Debug, Default)]
struct Inline {
    strong: u32,
    emphasis: u32,
    strike: u32,
    heading: Option<HeadingLevel>,
    link: bool,
}

#[derive(Clone, Debug)]
struct ListFrame {
    ordered_next: Option<u64>,
    depth: usize,
    content_indent: usize,
}

#[derive(Debug, Default)]
struct Table {
    rows: Vec<(Vec<Vec<Cell>>, bool)>,
    row: Vec<Vec<Cell>>,
    cell: Vec<Cell>,
    in_cell: bool,
    in_head: bool,
}

/// The narrowest an answer's code block gets, so a one-word block still
/// reads as a block.
const MIN_CODE_WIDTH: usize = 8;

/// An answer's code blocks and tables sit this far in from its prose, with
/// a column free at the right, once the block is at least `INSET_MIN_WIDTH`
/// wide; a narrower one keeps every column for content.
const INSET_LEFT: usize = 2;
const INSET_RIGHT: usize = 1;
const INSET_MIN_WIDTH: usize = 20;

/// One markdown walk: the projection always, rows when it has a width.
#[derive(Debug, Default)]
pub(crate) struct Walker {
    /// `None` builds only the projection.
    width: Option<usize>,
    profile: TerminalWidthProfile,
    pub(crate) text: String,
    pub(crate) rows: Vec<Vec<Cell>>,
    pending: Vec<Cell>,
    /// Content was added since the last line ended.
    line_open: bool,
    inline: Inline,
    quote_depth: usize,
    lists: Vec<ListFrame>,
    item_marker: Option<String>,
    code: Option<(Option<String>, String)>,
    table: Option<Table>,
    html_block: Option<String>,
    literal_html: bool,
    /// Rows precede this walk (a heading then starts with a blank row).
    preceded: bool,
    /// Code Surfaces span the whole width instead of fitting their content
    /// (a tool's code pane, not an answer's code block).
    full_width_code: bool,
}

impl Walker {
    pub(crate) fn new(width: Option<usize>, profile: TerminalWidthProfile, preceded: bool) -> Self {
        Self {
            width,
            profile,
            preceded,
            ..Self::default()
        }
    }

    /// Code Surfaces span the whole width (see `full_width_code`).
    pub(crate) fn full_width_code(mut self) -> Self {
        self.full_width_code = true;
        self
    }

    pub(crate) fn render(&mut self, source: &str) {
        for event in Parser::new_ext(source, parser_options()) {
            self.event(event);
        }
        self.finish();
    }

    pub(crate) fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) => {
                // WHY no background: a background of its own hid a table's
                // stripe under the code; its colour alone sets it apart.
                let style = Style::default().fg(theme().inline_code_fg);
                self.push_content(&strip_terminal_controls(&text), style);
            }
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.hard_break(),
            Event::Rule => self.rule(),
            Event::Html(html) => match &mut self.html_block {
                Some(block) => block.push_str(&html),
                None => self.inline_html(&html),
            },
            Event::InlineHtml(html) => self.inline_html(&html),
            Event::TaskListMarker(checked) => {
                let style = Style::default().fg(theme().list_marker);
                self.push_content(if checked { "[x] " } else { "[ ] " }, style);
            }
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    pub(crate) fn finish(&mut self) {
        if let Some((lang, code)) = self.code.take() {
            self.code_block(&code, lang.as_deref());
        }
        if self
            .table
            .as_ref()
            .is_some_and(|table| !table.rows.is_empty())
        {
            self.end_table();
        }
        self.html_block_end();
        self.flush();
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                if (self.preceded || !self.rows.is_empty())
                    && self.rows.last().is_none_or(|row| !row.is_empty())
                {
                    self.rows.push(Vec::new());
                }
                self.inline.heading = Some(level);
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.quote_depth += 1;
                if let Some(kind) = kind {
                    let (label, color) = match kind {
                        BlockQuoteKind::Note => ("Note", theme().accent),
                        BlockQuoteKind::Tip => ("Tip", theme().success),
                        BlockQuoteKind::Important => ("Important", theme().accent),
                        BlockQuoteKind::Warning => ("Warning", theme().warn),
                        BlockQuoteKind::Caution => ("Caution", theme().error),
                    };
                    let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
                    self.push_content(label, style);
                    self.flush();
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let lang = strip_terminal_controls(
                            info.split_whitespace().next().unwrap_or("").trim(),
                        );
                        (!lang.is_empty()).then_some(lang)
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                let depth = self.lists.len();
                self.lists.push(ListFrame {
                    ordered_next: start,
                    depth,
                    content_indent: depth * 2,
                });
            }
            Tag::Item => self.start_item(),
            Tag::Emphasis => self.inline.emphasis += 1,
            Tag::Strong => self.inline.strong += 1,
            Tag::Strikethrough => self.inline.strike += 1,
            Tag::Link { .. } => self.inline.link = true,
            Tag::HtmlBlock => {
                self.flush();
                self.html_block = Some(String::new());
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Table::default());
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = true;
                }
            }
            Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.row.clear();
                }
            }
            Tag::TableCell => {
                let first = self.table.as_ref().is_none_or(|table| table.row.is_empty());
                // Cells of a row are tab-separated in the projection.
                if !first {
                    self.text.push('\t');
                }
                if let Some(table) = &mut self.table {
                    table.in_cell = true;
                    table.cell.clear();
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                self.inline.heading = None;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some((lang, code)) = self.code.take() {
                    self.code_block(&code, lang.as_deref());
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Emphasis => self.inline.emphasis = self.inline.emphasis.saturating_sub(1),
            TagEnd::Strong => self.inline.strong = self.inline.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.inline.strike = self.inline.strike.saturating_sub(1),
            TagEnd::Link => self.inline.link = false,
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table {
                    let cell = std::mem::take(&mut table.cell);
                    table.row.push(cell);
                    table.in_cell = false;
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                let head = matches!(tag, TagEnd::TableHead);
                if let Some(table) = &mut self.table
                    && !table.row.is_empty()
                {
                    let row = std::mem::take(&mut table.row);
                    table.rows.push((row, head || table.in_head));
                    self.text.push('\n');
                }
                if head && let Some(table) = &mut self.table {
                    table.in_head = false;
                }
            }
            TagEnd::Table => self.end_table(),
            TagEnd::HtmlBlock => self.html_block_end(),
            _ => {}
        }
    }

    fn style(&self) -> Style {
        let theme = theme();
        let mut style = Style::default().fg(if self.quote_depth > 0 {
            theme.quote
        } else {
            theme.text
        });
        if let Some(level) = self.inline.heading {
            style = style.fg(heading_color(level)).add_modifier(Modifier::BOLD);
        }
        if self.inline.strong > 0 {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.inline.emphasis > 0 {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.inline.strike > 0 {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        if self.inline.link {
            style = style.fg(theme.link).add_modifier(Modifier::UNDERLINED);
        }
        style
    }

    fn push_text(&mut self, text: &str) {
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
            return;
        }
        let style = self.style();
        self.push_content(&strip_terminal_controls(text), style);
    }

    /// Append content: its graphemes go into the projection and, when laying
    /// out, become cells pointing at them.
    fn push_content(&mut self, text: &str, style: Style) {
        let in_cell = self.table.as_ref().is_some_and(|table| table.in_cell);
        for (idx, piece) in text.split('\n').enumerate() {
            if idx > 0 {
                if in_cell {
                    self.push_content(" ", style);
                } else {
                    self.flush();
                }
            }
            // WHY whole: a projection-only walk lays out no cells, so the piece
            // goes in as one copy; per grapheme it was half the walk's time.
            if self.width.is_none() {
                if !piece.is_empty() {
                    self.text.push_str(piece);
                    self.line_open |= !in_cell;
                }
                continue;
            }
            for grapheme in piece.graphemes(true) {
                let start = self.text.len();
                self.text.push_str(grapheme);
                if !in_cell {
                    self.line_open = true;
                }
                let range = start..self.text.len();
                let target = match &mut self.table {
                    Some(table) if in_cell => &mut table.cell,
                    _ => &mut self.pending,
                };
                push_grapheme(target, grapheme, style, range, self.profile);
            }
        }
    }

    fn hard_break(&mut self) {
        if let Some((_, code)) = &mut self.code {
            code.push('\n');
        } else if self.table.as_ref().is_some_and(|table| table.in_cell) {
            self.push_content(" ", self.style());
        } else {
            self.flush();
        }
    }

    fn inline_html(&mut self, html: &str) {
        let text = if self.literal_html {
            html.replace('\n', " ")
        } else {
            html_to_text(html, HtmlContext::Inline)
        };
        if !text.is_empty() {
            self.push_text(&text);
        }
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
            None => ["• ", "◦ ", "▪ "][frame.depth.min(2)].to_string(),
        };
        let marker = format!("{}{marker}", "  ".repeat(frame.depth));
        frame.content_indent = crate::markdown::str_display_width(&marker);
        self.item_marker = Some(marker);
    }

    fn list_indent(&self) -> usize {
        self.lists.last().map_or(0, |frame| frame.content_indent)
    }

    fn quote_prefix(&self) -> Vec<Cell> {
        let style = Style::default().fg(theme().quote_bar);
        (0..self.quote_depth)
            .map(|_| Cell::chrome("┃ ", style))
            .collect()
    }

    /// Quote bars, then the list item's indent: what every row of a nested
    /// block starts with.
    fn block_prefix(&self) -> Vec<Cell> {
        let mut prefix = self.quote_prefix();
        let indent = self.list_indent();
        if indent > 0 {
            prefix.push(Cell::chrome(" ".repeat(indent), Style::default()));
        }
        prefix
    }

    fn block_width(&self, width: usize) -> usize {
        let prefix: usize = self.block_prefix().iter().map(|cell| cell.width).sum();
        width.saturating_sub(prefix).max(1)
    }

    /// End the current logical line: a newline in the projection, wrapped rows
    /// on screen.
    fn flush(&mut self) {
        let marker = self.item_marker.take();
        if !self.line_open && self.pending.is_empty() && marker.is_none() {
            return;
        }
        if self.line_open {
            self.text.push('\n');
            self.line_open = false;
        }
        let Some(width) = self.width else {
            self.pending.clear();
            return;
        };
        let cells = std::mem::take(&mut self.pending);
        let prefix = self.quote_prefix();
        let indent = self.list_indent();
        let prefix_width: usize = prefix.iter().map(|cell| cell.width).sum();
        let available = width.saturating_sub(prefix_width + indent).max(1);
        let mut wrapped = wrap_words(cells, available);
        if wrapped.is_empty() {
            wrapped.push(Vec::new());
        }
        let marker_style = Style::default().fg(theme().list_marker);
        for (idx, row) in wrapped.into_iter().enumerate() {
            let mut out = prefix.clone();
            match &marker {
                Some(marker) if idx == 0 => out.push(Cell::chrome(marker.clone(), marker_style)),
                _ if indent > 0 => out.push(Cell::chrome(" ".repeat(indent), Style::default())),
                _ => {}
            }
            out.extend(row);
            self.rows.push(out);
        }
    }

    /// Columns an inset block (code, table) may use, and its left indent.
    fn inset(&self, width: usize) -> (usize, usize) {
        let available = self.block_width(width);
        if self.full_width_code || available < INSET_MIN_WIDTH {
            (available, 0)
        } else {
            (available - INSET_LEFT - INSET_RIGHT, INSET_LEFT)
        }
    }

    /// Push an inset block's rows `indent` columns in, set apart by a blank
    /// row above and below when it is not nested in a quote or list.
    fn push_inset_rows(&mut self, rows: Vec<Vec<Cell>>, indent: usize) {
        let top_level = !self.full_width_code && self.block_prefix().is_empty();
        if top_level
            && (self.preceded || !self.rows.is_empty())
            && self.rows.last().is_none_or(|row| !row.is_empty())
        {
            self.rows.push(Vec::new());
        }
        let rows = rows
            .into_iter()
            .map(|row| {
                if indent == 0 {
                    return row;
                }
                std::iter::once(Cell::chrome(" ".repeat(indent), Style::default()))
                    .chain(row)
                    .collect()
            })
            .collect();
        self.push_block_rows(rows);
        if top_level {
            self.rows.push(Vec::new());
        }
    }

    fn push_block_rows(&mut self, rows: Vec<Vec<Cell>>) {
        let prefix = self.block_prefix();
        for row in rows {
            let mut out = prefix.clone();
            out.extend(row);
            self.rows.push(out);
        }
    }

    fn rule(&mut self) {
        self.flush();
        if let Some(width) = self.width {
            let width = self.block_width(width);
            let style = Style::default().fg(theme().rule);
            self.push_block_rows(vec![vec![Cell::chrome("─".repeat(width), style)]]);
        }
    }

    /// A code block on a code Surface: the language in the header, the code in
    /// the projection exactly as drawn.
    fn code_block(&mut self, code: &str, lang: Option<&str>) {
        self.flush();
        let lines: Vec<String> = code
            .split_inclusive('\n')
            .map(|line| strip_terminal_controls(line.strip_suffix('\n').unwrap_or(line)))
            .collect();
        let Some(width) = self.width else {
            for line in &lines {
                self.text.push_str(line);
                self.text.push('\n');
            }
            return;
        };

        let theme = theme();
        let surface = Surface {
            bg: theme.code_bg,
            accent: None,
            header: Some(lang.unwrap_or("code").to_string()),
            header_fg: theme.muted,
        };
        let highlighted = highlight_rows(code, lang, theme.code_bg);
        let code_start = self.text.len();
        let mut line_cells = Vec::with_capacity(lines.len());
        for (idx, line) in lines.iter().enumerate() {
            // INVARIANT: the highlighter strips each line as `lines` does, so
            // its spans spell the line; a mismatch falls back to plain text.
            let spans = highlighted.get(idx).filter(|spans| {
                spans
                    .iter()
                    .flat_map(|span| span.content.chars())
                    .eq(line.chars())
            });
            let mut cells = Vec::new();
            let mut push = |text: &str, style: Style, walker: &mut Self| {
                for grapheme in text.graphemes(true) {
                    let start = walker.text.len();
                    walker.text.push_str(grapheme);
                    let range = start..walker.text.len();
                    push_grapheme(&mut cells, grapheme, style, range, walker.profile);
                }
            };
            match spans {
                Some(spans) => {
                    for span in spans {
                        push(&span.content, span.style, self);
                    }
                }
                None => push(
                    line,
                    Style::default().fg(theme.text).bg(theme.code_bg),
                    self,
                ),
            }
            self.text.push('\n');
            line_cells.push(cells);
        }
        // The copy button takes the code without its last newline.
        let copies = code_start..self.text.len().saturating_sub(1).max(code_start);
        let (available, indent) = self.inset(width);
        let block_width = if self.full_width_code {
            available
        } else {
            // An answer's code block fits its longest line and its header's
            // label and copy button, up to the width there is; longer lines
            // wrap.
            let longest = line_cells
                .iter()
                .map(|cells| cells.iter().map(|cell| cell.width).sum::<usize>())
                .max()
                .unwrap_or(0);
            let label = surface.header_with_copy_width();
            surface
                .width_for(longest.max(label))
                .max(MIN_CODE_WIDTH)
                .min(available)
        };
        let content_width = surface.content_width(block_width);
        let mut rows: Vec<Vec<Cell>> = line_cells
            .into_iter()
            .flat_map(|cells| wrap_graphemes(cells, content_width))
            .collect();
        if rows.is_empty() {
            rows.push(Vec::new());
        }
        let framed = surface.frame_with_copy(rows, block_width, Some(copies));
        self.push_inset_rows(framed, indent);
    }

    fn end_table(&mut self) {
        self.flush();
        let Some(table) = self.table.take() else {
            return;
        };
        let Some(width) = self.width else {
            return;
        };
        let cols = table
            .rows
            .iter()
            .map(|(row, _)| row.len())
            .max()
            .unwrap_or(0);
        if cols == 0 {
            return;
        }
        let mut widths = vec![3usize; cols];
        for (row, _) in &table.rows {
            for (idx, cell) in row.iter().enumerate() {
                let cell_width: usize = cell.iter().map(|cell| cell.width).sum();
                widths[idx] = widths[idx].max(cell_width);
            }
        }
        let (available, indent) = self.inset(width);
        fit_table_width(&mut widths, available);
        let border = Style::default().fg(theme().table_border);
        // A horizontal border: `left`, each column's run of `─`, `cross`
        // between columns, and `right`.
        let rule = |left: &str, cross: &str, right: &str| {
            let runs: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
            vec![Cell::chrome(
                format!("{left}{}{right}", runs.join(cross)),
                border,
            )]
        };
        let mut rows = vec![rule("┌", "┬", "┐")];
        let mut body_rows = 0usize;
        for (row, head) in table.rows {
            // Every second body row is striped across the table's width.
            let stripe = if head {
                None
            } else {
                body_rows += 1;
                body_rows.is_multiple_of(2).then(|| theme().surface)
            };
            let parts: Vec<Vec<Vec<Cell>>> = (0..cols)
                .map(|idx| {
                    let mut cells = row.get(idx).cloned().unwrap_or_default();
                    if head {
                        for cell in &mut cells {
                            cell.style = cell.style.add_modifier(Modifier::BOLD);
                        }
                    }
                    wrap_words(cells, widths[idx].max(1))
                })
                .collect();
            let height = parts.iter().map(Vec::len).max().unwrap_or(1).max(1);
            // The stripe runs under the separators between columns too, so a
            // striped row reads as one band between the outer borders.
            let separator = Cell::chrome("│", stripe.map_or(border, |stripe| border.bg(stripe)));
            for line in 0..height {
                let mut out = vec![Cell::chrome("│", border)];
                for (idx, part) in parts.iter().enumerate() {
                    if idx > 0 {
                        out.push(separator.clone());
                    }
                    // A cell is padded to its column, so a stripe spans the
                    // table between the borders.
                    let mut cell = vec![Cell::chrome(" ", Style::default())];
                    let cells = part.get(line).cloned().unwrap_or_default();
                    let used: usize = cells.iter().map(|cell| cell.width).sum();
                    cell.extend(cells);
                    cell.push(Cell::chrome(
                        " ".repeat(widths[idx].saturating_sub(used) + 1),
                        Style::default(),
                    ));
                    if let Some(stripe) = stripe {
                        for cell in &mut cell {
                            // Inline code keeps its own background.
                            if cell.style.bg.is_none() {
                                cell.style = cell.style.bg(stripe);
                            }
                        }
                    }
                    out.extend(cell);
                }
                out.push(Cell::chrome("│", border));
                rows.push(out);
            }
            if head {
                rows.push(rule("├", "┼", "┤"));
            }
        }
        rows.push(rule("└", "┴", "┘"));
        self.push_inset_rows(rows, indent);
    }

    /// An HTML block's text, laid out as markdown inside the current
    /// container.
    fn html_block_end(&mut self) {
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
        let source = html_to_text(&html, HtmlContext::Block)
            .lines()
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        let mut nested = Walker {
            width: self.width.map(|width| self.block_width(width)),
            profile: self.profile,
            literal_html: true,
            ..Self::default()
        };
        nested.render(&source);
        let offset = self.text.len();
        self.text.push_str(&nested.text);
        let rows = nested
            .rows
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|mut cell| {
                        cell.text = cell.text.map(|text| text.start + offset..text.end + offset);
                        cell
                    })
                    .collect()
            })
            .collect();
        self.push_block_rows(rows);
    }
}

/// Whether `cells[idx]` starts a new source grapheme; chrome always does.
///
/// INVARIANT: wraps break only where a grapheme starts, so a source grapheme
/// drawn as several cells (a ZWJ sequence on a per-code-point terminal)
/// stays on one row and its segment keeps the whole grapheme.
fn starts_grapheme(cells: &[Cell], idx: usize) -> bool {
    idx == 0 || cells[idx].text.is_none() || cells[idx].text != cells[idx - 1].text
}

fn is_whitespace(cell: &Cell) -> bool {
    cell.symbol.chars().all(char::is_whitespace)
}

fn cells_width(cells: &[Cell]) -> usize {
    cells.iter().map(|cell| cell.width).sum()
}

/// Word-wrap cells to `width`, breaking at spaces or between wide (CJK)
/// cells; the spaces at a break are dropped from the screen but stay in the
/// projection, so a copy rejoins the words.
pub(crate) fn wrap_words(cells: Vec<Cell>, width: usize) -> Vec<Vec<Cell>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current: Vec<Cell> = Vec::new();
    let mut current_width = 0usize;
    for cell in cells {
        current_width += cell.width;
        current.push(cell);
        if current_width > width {
            let last_start = (0..current.len())
                .rev()
                .find(|&idx| starts_grapheme(&current, idx))
                .unwrap_or(0);
            let (line_end, rest_start) = (1..current.len())
                .rev()
                .filter(|&idx| starts_grapheme(&current, idx))
                .find_map(|idx| {
                    if is_whitespace(&current[idx]) {
                        Some((idx, idx + 1))
                    } else if wide_break_before(&current[idx - 1].symbol, &current[idx].symbol) {
                        Some((idx, idx))
                    } else {
                        None
                    }
                })
                .unwrap_or((last_start, last_start));
            let mut rest = current.split_off(rest_start);
            current.truncate(line_end);
            trim_end(&mut current);
            rows.push(std::mem::take(&mut current));
            let leading = rest.iter().take_while(|cell| is_whitespace(cell)).count();
            rest.drain(..leading);
            current_width = cells_width(&rest);
            current = rest;
        }
    }
    trim_end(&mut current);
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

fn trim_end(cells: &mut Vec<Cell>) {
    while cells.last().is_some_and(is_whitespace) {
        cells.pop();
    }
}

/// Hard-wrap cells to `width` at any source grapheme, as code wraps.
pub(crate) fn wrap_graphemes(cells: Vec<Cell>, width: usize) -> Vec<Vec<Cell>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current: Vec<Cell> = Vec::new();
    let mut current_width = 0usize;
    // Width of the cells from the start of the grapheme being added.
    for cell in cells {
        let continues = cell.text.is_some()
            && current
                .last()
                .is_some_and(|last: &Cell| last.text == cell.text);
        if !continues && cell.width > 0 && !current.is_empty() && current_width + cell.width > width
        {
            rows.push(std::mem::take(&mut current));
            current_width = 0;
        }
        current_width += cell.width;
        current.push(cell);
    }
    rows.push(current);
    rows
}
