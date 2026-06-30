use pulldown_cmark::{CodeBlockKind, Event, Options, Tag, TagEnd};
use ratatui::prelude::Stylize;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

const CODE_BG: Color = Color::Rgb(33, 37, 45);
const HEADING: Color = Color::Rgb(210, 153, 34);
const LINK_COLOR: Color = Color::Rgb(88, 166, 255);
const TEXT: Color = Color::Rgb(230, 237, 243);
const QUOTE: Color = Color::Rgb(139, 148, 158);
const LIST_MARKER: Color = Color::Rgb(139, 148, 158);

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
    lang.and_then(|l| ss.find_syntax_by_token(l))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

fn syntect_style_to_ratatui(s: &syntect::highlighting::Style) -> Style {
    let mut style = Style::default();
    if s.foreground.a != 0 {
        style = style.fg(Color::Rgb(s.foreground.r, s.foreground.g, s.foreground.b));
    }
    if s.background.a != 0 {
        style = style.bg(Color::Rgb(s.background.r, s.background.g, s.background.b));
    }
    if s.font_style.contains(FontStyle::BOLD) {
        style = style.add_modifier(Modifier::BOLD);
    }
    if s.font_style.contains(FontStyle::ITALIC) {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if s.font_style.contains(FontStyle::UNDERLINE) {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    style
}

fn highlight_code_into<'a>(lines: &mut Vec<Line<'a>>, code: &str, lang: Option<&str>) {
    let ss = syntax_set();
    let syntax = find_syntax(lang);
    let theme = theme();
    let mut highlighter = HighlightLines::new(syntax, theme);
    for line in code.lines() {
        match highlighter.highlight_line(line, ss) {
            Ok(ranges) => {
                let spans: Vec<Span<'_>> = ranges
                    .iter()
                    .map(|(s, t)| Span::styled(t.to_string(), syntect_style_to_ratatui(s)))
                    .collect();
                lines.push(Line::from(spans).style(Style::default().bg(CODE_BG)));
            }
            Err(_) => {
                lines.push(
                    Line::from(Span::raw(line.to_string())).style(Style::default().bg(CODE_BG)),
                );
            }
        }
    }
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    let mut tag_chars: Vec<char> = Vec::new();

    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag_chars.clear();
            }
            '>' => {
                in_tag = false;
                let tag_str: String = tag_chars.iter().collect();
                let cleaned = tag_str.trim_matches('/').trim();
                match cleaned {
                    "summary" => out.push_str("▶ "),
                    "br" => {
                        if !out.is_empty() && !out.ends_with(' ') {
                            out.push(' ');
                        }
                    }
                    _ => {}
                }
            }
            _ if in_tag => {
                tag_chars.push(c);
            }
            _ => {
                out.push(c);
            }
        }
    }

    let mut result = String::with_capacity(out.len());
    let mut prev_space = false;
    for c in out.chars() {
        if c == '\n' || c == '\r' || c == '\t' {
            if !prev_space {
                result.push(' ');
                prev_space = true;
            }
        } else if c == ' ' {
            if !prev_space {
                result.push(' ');
                prev_space = true;
            }
        } else {
            result.push(c);
            prev_space = false;
        }
    }

    result.trim().to_string()
}

fn is_emoji(c: char) -> bool {
    matches!(
        c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139
            | 0x2194..=0x2199 | 0x21A9..=0x21AA
            | 0x231A..=0x231B | 0x2328 | 0x23CF
            | 0x23E9..=0x23F3 | 0x23F8..=0x23FA | 0x24C2
            | 0x25AA..=0x25AB | 0x25B6 | 0x25C0 | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935 | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55
            | 0x3030 | 0x303D | 0x3297 | 0x3299
            | 0x200D | 0x20E3
            | 0xFE00..=0xFE0F
            | 0x1F000..=0x1F9FF
            | 0x1FA00..=0x1FAFF
            | 0x1FB00..=0x1FBFF
    )
}

fn strip_emojis(s: &str) -> String {
    s.chars().filter(|c| !is_emoji(*c)).collect()
}

fn make_style(strong: u32, emphasis: u32, heading: u32, in_quote: bool, in_link: bool) -> Style {
    let mut s = Style::default().fg(TEXT);
    if strong > 0 {
        s = s.add_modifier(Modifier::BOLD);
    }
    if emphasis > 0 {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if heading > 0 {
        s = s.fg(HEADING).add_modifier(Modifier::BOLD);
    }
    if in_quote {
        s = s.fg(QUOTE);
    }
    if in_link {
        s = s.fg(LINK_COLOR).add_modifier(Modifier::UNDERLINED);
    }
    s
}

fn push_line<'a>(lines: &mut Vec<Line<'a>>, spans: &mut Vec<Span<'a>>, in_quote: bool) {
    if !spans.is_empty() {
        if in_quote {
            spans.insert(0, Span::styled("┃ ", Style::default().fg(QUOTE)));
        }
        lines.push(Line::from(std::mem::take(spans)));
    }
}

fn make_border<'a>(left: &str, mid: &str, right: &str, widths: &[usize], style: Style) -> Line<'a> {
    let mut s = String::from(left);
    for (i, w) in widths.iter().enumerate() {
        s.push_str(&"─".repeat(*w + 2));
        if i < widths.len() - 1 {
            s.push_str(mid);
        }
    }
    s.push_str(right);
    Line::from(Span::styled(s, style))
}

fn split_cell_lines<'a>(cell: &[Span<'a>]) -> Vec<Vec<Span<'a>>> {
    let mut lines = vec![Vec::new()];
    for span in cell {
        if span.content.as_ref() == "\n" {
            lines.push(Vec::new());
        } else {
            lines.last_mut().unwrap().push(span.clone());
        }
    }
    lines
}

fn render_table_box<'a>(
    lines: &mut Vec<Line<'a>>,
    rows: &[Vec<Vec<Span<'a>>>],
    is_head: &[bool],
    max_width: Option<usize>,
) {
    let num_cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if num_cols == 0 {
        return;
    }

    let mut row_line_counts: Vec<usize> = Vec::new();
    let mut col_widths = vec![0usize; num_cols];
    for row in rows {
        let mut max_lines = 0usize;
        for (i, cell) in row.iter().enumerate() {
            let cell_lines = split_cell_lines(cell);
            if cell_lines.len() > max_lines {
                max_lines = cell_lines.len();
            }
            for cl in &cell_lines {
                let w: usize = cl.iter().map(|s| s.content.chars().count()).sum();
                if w > col_widths[i] {
                    col_widths[i] = w;
                }
            }
        }
        row_line_counts.push(max_lines.max(1));
    }

    if let Some(max_w) = max_width {
        let border_chars = 3 * num_cols + 1;
        let total = col_widths.iter().sum::<usize>() + border_chars;
        if total > max_w {
            let available = max_w.saturating_sub(border_chars);
            let content_sum: usize = col_widths.iter().sum();
            let min_col = 3usize;
            if available >= min_col * num_cols && content_sum > 0 {
                let mut new_widths: Vec<usize> = col_widths
                    .iter()
                    .map(|w| {
                        ((*w as f64 * available as f64 / content_sum as f64).floor() as usize)
                            .max(min_col)
                    })
                    .collect();
                let sum: usize = new_widths.iter().sum();
                let remaining = available.saturating_sub(sum);
                for w in new_widths.iter_mut().take(remaining) {
                    *w += 1;
                }
                col_widths = new_widths;
            }
        }
    }

    let border_style = Style::default().fg(Color::Rgb(100, 100, 100));

    lines.push(make_border("┌", "┬", "┐", &col_widths, border_style));

    for (row_idx, row) in rows.iter().enumerate() {
        let is_h = is_head.get(row_idx).copied().unwrap_or(false);
        let cell_lines_list: Vec<Vec<Vec<Span<'_>>>> =
            row.iter().map(|c| split_cell_lines(c)).collect();
        let nlines = row_line_counts[row_idx];

        for line_idx in 0..nlines {
            let mut row_spans: Vec<Span<'a>> = Vec::new();
            row_spans.push(Span::styled("│ ", border_style));

            for (col_idx, cell_lines) in cell_lines_list.iter().enumerate() {
                let col_width = col_widths[col_idx];
                let spans: &[Span<'_>] = cell_lines
                    .get(line_idx)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                let content_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();

                for span in spans {
                    let styled = if is_h {
                        span.clone().add_modifier(Modifier::BOLD)
                    } else {
                        span.clone()
                    };
                    row_spans.push(styled);
                }

                let padding = col_width.saturating_sub(content_w);
                if padding > 0 {
                    row_spans.push(Span::raw(" ".repeat(padding)));
                }

                if col_idx < num_cols - 1 {
                    row_spans.push(Span::styled(" │ ", border_style));
                } else {
                    row_spans.push(Span::styled(" │", border_style));
                }
            }

            lines.push(Line::from(row_spans));
        }

        if row_idx < rows.len() - 1 {
            lines.push(make_border("├", "┼", "┤", &col_widths, border_style));
        }
    }

    lines.push(make_border("└", "┴", "┘", &col_widths, border_style));
}

pub fn render_markdown_into<'a>(lines: &mut Vec<Line<'a>>, text: &str, max_width: Option<usize>) {
    let text = strip_emojis(text);
    if text.trim().is_empty() {
        return;
    }

    let parser = pulldown_cmark::Parser::new_ext(
        &text,
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_GFM,
    );
    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut strong: u32 = 0;
    let mut emphasis: u32 = 0;
    let mut heading: u32 = 0;
    let mut in_code = false;
    let mut code_lang: Option<String> = None;
    let mut code_buf = String::new();
    let mut in_quote = false;
    let mut in_link = false;

    let mut in_table_cell = false;
    let mut in_table_head = false;
    let mut cell_spans: Vec<Span<'_>> = Vec::new();
    let mut row_cells: Vec<Vec<Span<'_>>> = Vec::new();
    let mut table_rows: Vec<Vec<Vec<Span<'_>>>> = Vec::new();
    let mut table_rows_is_head: Vec<bool> = Vec::new();
    let mut saved_emphasis: u32 = 0;
    let mut saved_strong: u32 = 0;
    let mut saved_heading: u32 = 0;
    let mut saved_in_quote = false;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Table(_) => {
                    table_rows.clear();
                    table_rows_is_head.clear();
                }
                Tag::Heading { level, .. } => {
                    heading = level as u32;
                }
                Tag::BlockQuote(_) => {
                    in_quote = true;
                }
                Tag::CodeBlock(kind) => {
                    if in_table_cell {
                        cell_spans.push(Span::raw("<code>"));
                        continue;
                    }
                    push_line(lines, &mut spans, in_quote);
                    in_code = true;
                    code_buf.clear();
                    code_lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            let s = info.trim().to_string();
                            if s.is_empty() { None } else { Some(s) }
                        }
                        CodeBlockKind::Indented => None,
                    };
                }
                Tag::Emphasis => {
                    emphasis += 1;
                }
                Tag::Strong => {
                    strong += 1;
                }
                Tag::Link { .. } => {
                    in_link = true;
                }
                Tag::Item => {
                    if in_table_cell {
                        cell_spans.push(Span::styled(
                            "- ",
                            make_style(strong, emphasis, heading, in_quote, in_link),
                        ));
                    } else {
                        push_line(lines, &mut spans, in_quote);
                        spans.push(Span::styled("• ", Style::default().fg(LIST_MARKER)));
                    }
                }
                Tag::TableHead => {
                    in_table_head = true;
                }
                Tag::TableRow => {
                    row_cells.clear();
                }
                Tag::TableCell => {
                    cell_spans.clear();
                    in_table_cell = true;
                    saved_emphasis = emphasis;
                    saved_strong = strong;
                    saved_heading = heading;
                    saved_in_quote = in_quote;
                    emphasis = 0;
                    strong = 0;
                    heading = 0;
                    in_quote = false;
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    push_line(lines, &mut spans, in_quote);
                }
                TagEnd::Heading(_) => {
                    push_line(lines, &mut spans, in_quote);
                    heading = 0;
                }
                TagEnd::BlockQuote(_) => {
                    push_line(lines, &mut spans, in_quote);
                    in_quote = false;
                }
                TagEnd::CodeBlock => {
                    let code = std::mem::take(&mut code_buf);
                    if !code.is_empty() {
                        highlight_code_into(lines, &code, code_lang.as_deref());
                    }
                    in_code = false;
                    code_lang = None;
                }
                TagEnd::Emphasis => {
                    emphasis = emphasis.saturating_sub(1);
                }
                TagEnd::Strong => {
                    strong = strong.saturating_sub(1);
                }
                TagEnd::Link => {
                    in_link = false;
                }
                TagEnd::Item => {
                    if !in_table_cell {
                        push_line(lines, &mut spans, in_quote);
                    }
                }
                TagEnd::List(_) => {}
                TagEnd::TableHead => {
                    in_table_head = false;
                }
                TagEnd::TableCell => {
                    row_cells.push(std::mem::take(&mut cell_spans));
                    in_table_cell = false;
                    emphasis = saved_emphasis;
                    strong = saved_strong;
                    heading = saved_heading;
                    in_quote = saved_in_quote;
                }
                TagEnd::TableRow => {
                    let is_head = in_table_head;
                    let row = std::mem::take(&mut row_cells);
                    table_rows_is_head.push(is_head);
                    table_rows.push(row);
                }
                TagEnd::Table => {
                    push_line(lines, &mut spans, in_quote);
                    if !table_rows.is_empty() {
                        render_table_box(lines, &table_rows, &table_rows_is_head, max_width);
                    }
                    table_rows.clear();
                    table_rows_is_head.clear();
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_code {
                    code_buf.push_str(&text);
                } else if in_table_cell {
                    cell_spans.push(Span::styled(
                        text.to_string(),
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                } else {
                    spans.push(Span::styled(
                        text.to_string(),
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                }
            }
            Event::Code(text) => {
                let target = if in_table_cell {
                    &mut cell_spans
                } else {
                    &mut spans
                };
                target.push(Span::styled(
                    text.to_string(),
                    Style::default()
                        .fg(Color::Rgb(88, 166, 255))
                        .bg(Color::Rgb(40, 44, 52)),
                ));
            }
            Event::SoftBreak => {
                if in_table_cell {
                    cell_spans.push(Span::styled(
                        "\n",
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                } else {
                    spans.push(Span::styled(
                        " ",
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                }
            }
            Event::HardBreak => {
                if in_table_cell {
                    cell_spans.push(Span::styled(
                        "\n",
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                } else {
                    push_line(lines, &mut spans, in_quote);
                }
            }
            Event::Html(html) => {
                if in_code {
                    code_buf.push_str(&html);
                } else {
                    push_line(lines, &mut spans, in_quote);
                    let cleaned = strip_html_tags(&html);
                    if !cleaned.is_empty() {
                        let target = if in_table_cell {
                            &mut cell_spans
                        } else {
                            &mut spans
                        };
                        target.push(Span::styled(
                            cleaned,
                            make_style(strong, emphasis, heading, in_quote, in_link),
                        ));
                        push_line(lines, &mut spans, in_quote);
                    }
                }
            }
            Event::InlineHtml(html) => {
                let cleaned = strip_html_tags(&html);
                if !cleaned.is_empty() {
                    let target = if in_table_cell {
                        &mut cell_spans
                    } else {
                        &mut spans
                    };
                    target.push(Span::styled(
                        cleaned,
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                }
            }
            Event::TaskListMarker(checked) => {
                let target = if in_table_cell {
                    &mut cell_spans
                } else {
                    &mut spans
                };
                target.push(Span::styled(
                    if checked { "[x]" } else { "[ ]" },
                    Style::default().fg(LIST_MARKER),
                ));
            }
            Event::Rule => {
                if in_table_cell {
                    cell_spans.push(Span::styled(
                        "---",
                        make_style(strong, emphasis, heading, in_quote, in_link),
                    ));
                }
            }
            _ => {}
        }
    }

    push_line(lines, &mut spans, in_quote);

    if in_code && !code_buf.is_empty() {
        highlight_code_into(lines, &code_buf, code_lang.as_deref());
    }
}
