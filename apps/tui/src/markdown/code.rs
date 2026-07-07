use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use super::wrap::{spans_text_width, wrap_code_spans};
use super::{CODE_BG, CODE_BORDER, CODE_LABEL};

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

pub(super) fn highlight_code_lines(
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

pub(super) fn code_block_width(code: &str, label: &str, max_width: usize) -> usize {
    let longest_code_line = code
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let content_width = longest_code_line + 4;
    let label_width = format!("─ {label} ").chars().count() + 2;

    content_width.max(label_width).max(8).min(max_width.max(4))
}

pub(super) fn code_block_label(label: &str, width: usize) -> String {
    let max_chars = width.saturating_sub(2);
    let label_text = format!("─ {label} ");
    if label_text.chars().count() <= max_chars {
        return label_text;
    }

    label_text.chars().take(max_chars).collect()
}

pub(super) fn code_pane_line(content: Vec<Span<'static>>, width: usize) -> Line<'static> {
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
