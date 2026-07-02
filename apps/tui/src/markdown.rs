use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

const CODE_BG: Color = Color::Rgb(33, 37, 45);
const CODE_BORDER: Color = Color::Rgb(82, 92, 112);
const CODE_LABEL: Color = Color::Rgb(183, 196, 218);
const HEADING_1: Color = Color::Rgb(246, 174, 45);
const HEADING_2: Color = Color::Rgb(230, 184, 92);
const HEADING_3: Color = Color::Rgb(212, 196, 132);
const LINK_COLOR: Color = Color::Rgb(88, 166, 255);
const TEXT: Color = Color::Rgb(230, 237, 243);
const QUOTE: Color = Color::Rgb(166, 184, 216);
const QUOTE_BAR: Color = Color::Rgb(88, 166, 255);
const LIST_MARKER: Color = Color::Rgb(170, 186, 204);
const TABLE_BORDER: Color = Color::Rgb(100, 110, 126);
const RULE_FG: Color = Color::Rgb(54, 61, 73);
const INLINE_CODE_FG: Color = Color::Rgb(121, 192, 255);
const INLINE_CODE_BG: Color = Color::Rgb(40, 44, 52);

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
        let mut style = Style::default().fg(if self.quote_depth > 0 { QUOTE } else { TEXT });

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
            style = style.fg(LINK_COLOR).add_modifier(Modifier::UNDERLINED);
        }

        style
    }
}

#[derive(Debug, Clone)]
struct ListFrame {
    ordered_next: Option<u64>,
    depth: usize,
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
}

pub fn render_markdown(text: &str, options: MarkdownRenderOptions) -> Vec<Line<'static>> {
    if text.trim().is_empty() {
        return Vec::new();
    }

    let mut parser_options = Options::empty();
    parser_options.insert(Options::ENABLE_TABLES);
    parser_options.insert(Options::ENABLE_STRIKETHROUGH);
    parser_options.insert(Options::ENABLE_TASKLISTS);
    parser_options.insert(Options::ENABLE_GFM);

    let parser = Parser::new_ext(text, parser_options);
    let mut renderer = Renderer {
        options,
        ..Renderer::default()
    };

    for event in parser {
        renderer.event(event);
    }
    renderer.finish();
    renderer.lines
}

#[allow(dead_code)]
pub fn render_markdown_into(lines: &mut Vec<Line<'static>>, text: &str, max_width: Option<usize>) {
    lines.extend(render_markdown(
        text,
        MarkdownRenderOptions {
            max_width,
            mode: MarkdownRenderMode::Final,
        },
    ));
}

impl Renderer {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) => self.push_inline_code(&text),
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.push_break(),
            Event::Rule => self.push_rule(),
            Event::Html(html) | Event::InlineHtml(html) => self.push_html(&html),
            Event::TaskListMarker(checked) => self.push_task_marker(checked),
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                self.flush();
                if !self.lines.is_empty() {
                    self.lines.push(Line::from(""));
                }
                self.state.heading = Some(level);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.state.quote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.in_code = true;
                self.code_buf.clear();
                self.code_lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let lang = info.split_whitespace().next().unwrap_or("").trim();
                        (!lang.is_empty()).then(|| lang.to_string())
                    }
                    CodeBlockKind::Indented => None,
                };
            }
            Tag::List(start) => {
                let depth = self.lists.len();
                self.lists.push(ListFrame {
                    ordered_next: start,
                    depth,
                });
            }
            Tag::Item => self.start_item(),
            Tag::Emphasis => self.state.emphasis += 1,
            Tag::Strong => self.state.strong += 1,
            Tag::Strikethrough => self.state.strike += 1,
            Tag::Link { .. } => self.state.link = true,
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
            TagEnd::Table => {
                self.render_table();
                self.in_table = false;
                self.table_rows.clear();
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        if self.in_code {
            let code = std::mem::take(&mut self.code_buf);
            let lang = self.code_lang.take();
            self.render_code_block(&code, lang.as_deref());
            self.in_code = false;
        }
        if self.in_table && !self.table_rows.is_empty() {
            self.render_table();
        }
        self.flush();
        trim_blank_edges(&mut self.lines);
    }

    fn push_text(&mut self, text: &str) {
        if self.in_code {
            self.code_buf.push_str(text);
            return;
        }

        let span = Span::styled(strip_emojis(text), self.state.style());
        if self.in_table_cell {
            self.table_cell.push(span);
        } else {
            self.spans.push(span);
        }
    }

    fn push_inline_code(&mut self, text: &str) {
        let span = Span::styled(
            text.to_string(),
            Style::default().fg(INLINE_CODE_FG).bg(INLINE_CODE_BG),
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

    fn push_html(&mut self, html: &str) {
        if self.in_code {
            self.code_buf.push_str(html);
            return;
        }

        if html.trim().eq_ignore_ascii_case("<br>") || html.trim().eq_ignore_ascii_case("<br/>") {
            self.push_text(" ");
            return;
        }

        let cleaned = strip_html_tags(html);
        if !cleaned.is_empty() {
            self.push_text(&cleaned);
        }
    }

    fn push_task_marker(&mut self, checked: bool) {
        let marker = if checked { "[x] " } else { "[ ] " };
        let span = Span::styled(marker, Style::default().fg(LIST_MARKER));
        if self.in_table_cell {
            self.table_cell.push(span);
        } else {
            self.spans.push(span);
        }
    }

    fn push_rule(&mut self) {
        self.flush();
        let width = self.options.max_width.unwrap_or(72).max(1);
        self.lines.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(RULE_FG),
        )));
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
        let indent = "  ".repeat(frame.depth);
        self.spans.push(Span::styled(
            format!("{indent}{marker}"),
            Style::default().fg(LIST_MARKER),
        ));
    }

    fn flush(&mut self) {
        if self.spans.is_empty() {
            return;
        }

        let spans = std::mem::take(&mut self.spans);
        let prefix = quote_prefix(self.state.quote_depth);
        let width = self
            .options
            .max_width
            .unwrap_or(usize::MAX)
            .saturating_sub(prefix_width(&prefix))
            .max(1);

        let mut wrapped = wrap_spans(spans, width);
        if wrapped.is_empty() {
            wrapped.push(Line::from(""));
        }

        for mut line in wrapped {
            if !prefix.is_empty() {
                let mut spans = prefix.clone();
                spans.extend(line.spans);
                line = Line::from(spans);
            }
            self.lines.push(line);
        }
    }

    fn render_code_block(&mut self, code: &str, lang: Option<&str>) {
        self.flush();

        let max_width = self.options.max_width.unwrap_or(80).max(4);
        let label = lang.unwrap_or("code");
        let width = code_block_width(code, label, max_width);
        let label_text = code_block_label(label, width);
        let top_fill = width.saturating_sub(label_text.chars().count() + 2);
        self.lines.push(Line::from(Span::styled(
            format!("┌{label_text}{}┐", "─".repeat(top_fill)),
            Style::default().fg(CODE_BORDER),
        )));

        let content_width = width.saturating_sub(4).max(1);
        let plain = self.options.mode == MarkdownRenderMode::Streaming;
        let rendered_lines = if plain {
            code.lines()
                .flat_map(|line| wrap_code_line(line, content_width))
                .map(|line| {
                    vec![Span::styled(
                        line,
                        Style::default().fg(CODE_LABEL).bg(CODE_BG),
                    )]
                })
                .collect::<Vec<_>>()
        } else {
            highlight_code_lines(code, lang, content_width)
        };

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
            format!("└{}┘", "─".repeat(width.saturating_sub(2))),
            Style::default().fg(CODE_BORDER),
        )));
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
        fit_table_width(&mut widths, self.options.max_width.unwrap_or(usize::MAX));

        self.lines
            .push(table_border("┌", "┬", "┐", &widths, TABLE_BORDER));

        for (row_idx, row) in self.table_rows.iter().enumerate() {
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
                let mut spans = vec![Span::styled("│ ", Style::default().fg(TABLE_BORDER))];
                for col_idx in 0..cols {
                    let line = cells[col_idx]
                        .get(line_idx)
                        .cloned()
                        .unwrap_or_else(|| Line::from(""));
                    let content_width = line.width();
                    for span in line.spans {
                        let span = if row.is_head {
                            Span::styled(
                                span.content.into_owned(),
                                span.style.add_modifier(Modifier::BOLD),
                            )
                        } else {
                            span
                        };
                        spans.push(span);
                    }
                    if widths[col_idx] > content_width {
                        spans.push(Span::raw(" ".repeat(widths[col_idx] - content_width)));
                    }
                    let separator = if col_idx + 1 == cols { " │" } else { " │ " };
                    spans.push(Span::styled(separator, Style::default().fg(TABLE_BORDER)));
                }
                self.lines.push(Line::from(spans));
            }

            if row.is_head || row_idx + 1 == self.table_rows.len() {
                let (left, mid, right) = if row_idx + 1 == self.table_rows.len() {
                    ("└", "┴", "┘")
                } else {
                    ("├", "┼", "┤")
                };
                self.lines
                    .push(table_border(left, mid, right, &widths, TABLE_BORDER));
            }
        }
    }
}

fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme() -> &'static Theme {
    static T: OnceLock<Theme> = OnceLock::new();
    T.get_or_init(|| {
        let ts = ThemeSet::load_defaults();
        ts.themes["base16-ocean.dark"].clone()
    })
}

fn find_syntax(lang: Option<&str>) -> &'static SyntaxReference {
    let ss = syntax_set();
    lang.and_then(|lang| {
        ss.find_syntax_by_token(lang).or_else(|| {
            std::path::Path::new(lang)
                .extension()
                .and_then(|ext| ext.to_str())
                .and_then(|ext| ss.find_syntax_by_extension(ext))
        })
    })
    .unwrap_or_else(|| ss.find_syntax_plain_text())
}

fn syntect_style_to_ratatui(style: &syntect::highlighting::Style) -> Style {
    let mut out = Style::default();
    if style.foreground.a != 0 {
        out = out.fg(Color::Rgb(
            style.foreground.r,
            style.foreground.g,
            style.foreground.b,
        ));
    }
    if style.background.a != 0 {
        out = out.bg(Color::Rgb(
            style.background.r,
            style.background.g,
            style.background.b,
        ));
    }
    if style.font_style.contains(FontStyle::BOLD) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    out
}

fn highlight_code_lines(
    code: &str,
    lang: Option<&str>,
    content_width: usize,
) -> Vec<Vec<Span<'static>>> {
    let syntax = find_syntax(lang);
    let mut highlighter = HighlightLines::new(syntax, theme());
    let mut out = Vec::new();

    for raw_line in code.lines() {
        let spans = highlight_code_line_with(&mut highlighter, raw_line, CODE_BG);
        out.extend(wrap_code_spans(spans, content_width));
    }

    out
}

pub(crate) fn highlight_code_line_spans(
    code: &str,
    lang: Option<&str>,
    bg: Color,
) -> Vec<Span<'static>> {
    let syntax = find_syntax(lang);
    let mut highlighter = HighlightLines::new(syntax, theme());
    highlight_code_line_with(&mut highlighter, code, bg)
}

fn highlight_code_line_with(
    highlighter: &mut HighlightLines<'_>,
    raw_line: &str,
    bg: Color,
) -> Vec<Span<'static>> {
    let ranges = highlighter
        .highlight_line(raw_line, syntax_set())
        .unwrap_or_else(|_| vec![(syntect::highlighting::Style::default(), raw_line)]);
    ranges
        .iter()
        .map(|(style, text)| {
            let mut ratatui_style = syntect_style_to_ratatui(style).bg(bg);
            if ratatui_style.fg.is_none() {
                ratatui_style = ratatui_style.fg(CODE_LABEL);
            }
            Span::styled((*text).to_string(), ratatui_style)
        })
        .collect()
}

fn code_block_width(code: &str, label: &str, max_width: usize) -> usize {
    let longest_code_line = code
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let content_width = longest_code_line + 4;
    let label_width = format!("─ {label} ").chars().count() + 2;

    content_width.max(label_width).max(8).min(max_width.max(4))
}

fn code_block_label(label: &str, width: usize) -> String {
    let max_chars = width.saturating_sub(2);
    let label_text = format!("─ {label} ");
    if label_text.chars().count() <= max_chars {
        return label_text;
    }

    label_text.chars().take(max_chars).collect()
}

fn code_pane_line(content: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let content_width = width.saturating_sub(4).max(1);
    let content_len = spans_text_width(&content).min(content_width);
    let pad = content_width.saturating_sub(content_len);
    let pane_style = Style::default().bg(CODE_BG);

    let mut spans = vec![
        Span::styled("│", Style::default().fg(CODE_BORDER)),
        Span::styled(" ", pane_style),
    ];
    spans.extend(content);
    if pad > 0 {
        spans.push(Span::styled(" ".repeat(pad), pane_style));
    }
    spans.extend([
        Span::styled(" ", pane_style),
        Span::styled("│", Style::default().fg(CODE_BORDER)),
    ]);

    Line::from(spans)
}

fn wrap_code_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut out = Vec::new();
    let mut current = Vec::new();
    let mut current_width = 0usize;

    for span in spans {
        let style = span.style;
        for ch in span.content.chars() {
            if ch == '\n' {
                out.push(chars_to_spans(std::mem::take(&mut current)));
                current_width = 0;
                continue;
            }

            current.push((ch, style));
            current_width += 1;
            if current_width >= width {
                out.push(chars_to_spans(std::mem::take(&mut current)));
                current_width = 0;
            }
        }
    }

    if !current.is_empty() || out.is_empty() {
        out.push(chars_to_spans(current));
    }

    out
}

fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![Line::from(spans)];
    }

    let cells = spans
        .into_iter()
        .flat_map(|span| {
            let style = span.style;
            span.content
                .chars()
                .map(move |ch| (ch, style))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    if cells.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut current = Vec::new();
    let mut current_width = 0usize;
    let mut last_space: Option<usize> = None;

    for (ch, style) in cells {
        if ch == '\n' {
            lines.push(chars_to_line(std::mem::take(&mut current)));
            current_width = 0;
            last_space = None;
            continue;
        }

        current.push((ch, style));
        current_width += 1;
        if ch.is_whitespace() {
            last_space = Some(current.len() - 1);
        }

        if current_width > width {
            let split_at = last_space.unwrap_or_else(|| current.len().saturating_sub(1));
            let rest = current.split_off(split_at + usize::from(last_space.is_some()));
            let mut line_chars = std::mem::take(&mut current);
            trim_trailing_ws(&mut line_chars);
            lines.push(chars_to_line(line_chars));
            current = rest;
            trim_leading_ws(&mut current);
            current_width = current.len();
            last_space = current
                .iter()
                .enumerate()
                .rev()
                .find(|(_, (ch, _))| ch.is_whitespace())
                .map(|(idx, _)| idx);
        }
    }

    if !current.is_empty() {
        trim_trailing_ws(&mut current);
        lines.push(chars_to_line(current));
    }

    lines
}

fn wrap_code_line(line: &str, width: usize) -> Vec<String> {
    if line.is_empty() {
        return vec![String::new()];
    }

    let mut out = Vec::new();
    let mut current = String::new();
    for ch in line.chars() {
        current.push(ch);
        if current.chars().count() >= width {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn chars_to_line(chars: Vec<(char, Style)>) -> Line<'static> {
    Line::from(chars_to_spans(chars))
}

fn chars_to_spans(chars: Vec<(char, Style)>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (ch, style) in chars {
        if let Some(last) = spans.last_mut()
            && last.style == style
        {
            last.content.to_mut().push(ch);
            continue;
        }
        spans.push(Span::styled(ch.to_string(), style));
    }
    spans
}

fn trim_leading_ws(chars: &mut Vec<(char, Style)>) {
    let first_non_ws = chars
        .iter()
        .position(|(ch, _)| !ch.is_whitespace())
        .unwrap_or(chars.len());
    chars.drain(0..first_non_ws);
}

fn trim_trailing_ws(chars: &mut Vec<(char, Style)>) {
    while chars.last().is_some_and(|(ch, _)| ch.is_whitespace()) {
        chars.pop();
    }
}

fn quote_prefix(depth: usize) -> Vec<Span<'static>> {
    if depth == 0 {
        return Vec::new();
    }

    let mut spans = Vec::new();
    for _ in 0..depth {
        spans.push(Span::styled("┃ ", Style::default().fg(QUOTE_BAR)));
    }
    spans
}

fn prefix_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(|span| span.content.chars().count()).sum()
}

fn spans_text_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .flat_map(|span| span.content.chars())
        .filter(|ch| *ch != '\n')
        .count()
}

fn table_border(
    left: &str,
    mid: &str,
    right: &str,
    widths: &[usize],
    color: Color,
) -> Line<'static> {
    let mut text = String::from(left);
    for (idx, width) in widths.iter().enumerate() {
        text.push_str(&"─".repeat(*width + 2));
        if idx + 1 < widths.len() {
            text.push_str(mid);
        }
    }
    text.push_str(right);
    Line::from(Span::styled(text, Style::default().fg(color)))
}

fn fit_table_width(widths: &mut [usize], max_width: usize) {
    if widths.is_empty() || max_width == usize::MAX {
        return;
    }

    let border_width = 3 * widths.len() + 1;
    let current = widths.iter().sum::<usize>() + border_width;
    if current <= max_width {
        return;
    }

    let available = max_width.saturating_sub(border_width);
    let min_col = 3usize;
    if available < min_col * widths.len() {
        for width in widths {
            *width = min_col;
        }
        return;
    }

    let total = widths.iter().sum::<usize>().max(1);
    let mut assigned = 0usize;
    for width in widths.iter_mut() {
        *width = ((*width * available) / total).max(min_col);
        assigned += *width;
    }

    while assigned > available {
        if let Some(width) = widths.iter_mut().max() {
            if *width > min_col {
                *width -= 1;
                assigned -= 1;
            } else {
                break;
            }
        }
    }
    while assigned < available {
        if let Some(width) = widths.iter_mut().min() {
            *width += 1;
            assigned += 1;
        }
    }
}

fn heading_color(level: HeadingLevel) -> Color {
    match level {
        HeadingLevel::H1 => HEADING_1,
        HeadingLevel::H2 => HEADING_2,
        _ => HEADING_3,
    }
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    let mut tag = String::new();

    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                match tag.trim_matches('/').trim() {
                    "br" => out.push(' '),
                    "summary" => out.push_str("▶ "),
                    _ => {}
                }
            }
            _ if in_tag => tag.push(ch),
            _ => out.push(ch),
        }
    }

    collapse_ws(&out)
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn is_emoji(c: char) -> bool {
    matches!(
        c as u32,
        0x00A9 | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x200D
            | 0x20E3
            | 0xFE00..=0xFE0F
            | 0x1F000..=0x1F9FF
            | 0x1FA00..=0x1FAFF
            | 0x1FB00..=0x1FBFF
    )
}

fn strip_emojis(s: &str) -> String {
    s.chars().filter(|ch| !is_emoji(*ch)).collect()
}

fn trim_blank_edges(lines: &mut Vec<Line<'static>>) {
    while lines.first().is_some_and(|line| line.width() == 0) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.width() == 0) {
        lines.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(text: &str, width: usize) -> Vec<Line<'static>> {
        render_markdown(
            text,
            MarkdownRenderOptions {
                max_width: Some(width),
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
    fn renders_code_blocks_differently_for_streaming_and_final() {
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
        assert_eq!(plain(&streaming), plain(&final_lines));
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
        assert!(text.first().is_some_and(|line| line.starts_with('┌')));
        assert!(text.last().is_some_and(|line| line.starts_with('└')));
        assert!(text.iter().any(|line| line.ends_with('│')));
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
                .any(|line| line.starts_with('┌') && line.chars().count() == 9)
        );
        assert!(
            text.iter()
                .any(|line| line.starts_with('└') && line.chars().count() == 9)
        );
        assert!(
            text.iter()
                .any(|line| { line.chars().all(|ch| ch == '─') && line.chars().count() == 140 })
        );
    }

    #[test]
    fn renders_task_and_nested_lists() {
        let lines = render("- [x] done\n- [ ] todo\n  - child", 40);
        let text = plain(&lines).join("\n");
        assert!(text.contains("[x] done"));
        assert!(text.contains("[ ] todo"));
        assert!(text.contains("  ◦ child"));
    }

    #[test]
    fn renders_blockquotes_and_rules() {
        let lines = render("> quoted\n\n---", 24);
        let text = plain(&lines).join("\n");
        assert!(text.contains("┃ quoted"));
        assert!(text.contains("────────"));
        assert!(lines.iter().any(|line| line.spans.iter().any(|span| {
            span.content.contains('─') && span.style.fg == Some(RULE_FG) && span.style.bg.is_none()
        })));
    }

    #[test]
    fn renders_tables_at_wide_and_narrow_widths() {
        let table = "| Name | Notes |\n| --- | --- |\n| alpha | a long note with words |";
        let wide = render(table, 80);
        let narrow = render(table, 24);

        assert!(plain(&wide).join("\n").contains("Name"));
        assert!(plain(&narrow).iter().all(|line| line.chars().count() <= 24));
    }

    #[test]
    fn wraps_long_paragraphs() {
        let lines = render("alpha beta gamma delta epsilon", 12);
        assert!(lines.len() > 1);
        assert!(plain(&lines).iter().all(|line| line.chars().count() <= 12));
    }

    #[test]
    fn strips_html_tags() {
        let lines = render("a <span>hidden</span><br>b", 80);
        let text = plain(&lines).join(" ");
        assert!(!text.contains("<span>"));
        assert!(text.contains("a hidden b"));
    }
}
