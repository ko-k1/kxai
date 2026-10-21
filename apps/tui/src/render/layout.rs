//! Block layouts and their per-width cache.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use pulldown_cmark::{Event, Parser};
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::markdown::{
    MarkdownRenderMode, deferred_highlight_lines, parser_options, prepare_source,
    strip_terminal_controls,
};
use crate::theme::{theme, theme_revision};

use super::lines::{RenderedLine, push_grapheme};
use super::markdown::{Walker, wrap_words};
use super::surface::Surface;
use super::width::TerminalWidthProfile;

/// A block laid out at one width, and its Text Projection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockLayout {
    pub lines: Vec<RenderedLine>,
    pub text: String,
}

impl BlockLayout {
    /// Lines of chrome only, with no selectable text.
    pub fn chrome(lines: Vec<ratatui::text::Line<'static>>) -> Self {
        Self {
            lines: lines.into_iter().map(RenderedLine::chrome).collect(),
            text: String::new(),
        }
    }

    /// Drawn rows whose visible text is all content: each row's text up to
    /// its trailing spaces is one segment and one projection line.
    ///
    /// WHY: tool output renderers already lay out command, search, tree, and
    /// diff rows; reading their text back keeps them selectable without a
    /// second layout of each. A row wrapped from one source line copies with
    /// a newline at the wrap.
    pub fn text_lines(lines: Vec<ratatui::text::Line<'static>>) -> Self {
        let mut text = String::new();
        let lines = lines
            .into_iter()
            .map(|line| {
                let shown: String = line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                let content = shown.trim_end();
                let start = text.len();
                text.push_str(content);
                let segments = if content.is_empty() {
                    Vec::new()
                } else {
                    vec![super::lines::Segment {
                        columns: 0..crate::markdown::str_display_width(content) as u16,
                        text: start..text.len(),
                    }]
                };
                text.push('\n');
                RenderedLine {
                    line,
                    segments,
                    fill: None,
                    copy: None,
                }
            })
            .collect();
        Self { lines, text }
    }

    /// Add `other` below, its segments moved past this projection.
    pub fn append(&mut self, other: BlockLayout) {
        let offset = self.text.len();
        self.text.push_str(&other.text);
        self.lines
            .extend(other.lines.into_iter().map(|line| line.offset_text(offset)));
    }

    /// A layout from rows of cells whose text ranges point into `text`.
    pub(crate) fn from_rows(rows: &[Vec<super::lines::Cell>], text: String) -> Self {
        Self {
            lines: rows
                .iter()
                .map(|row| RenderedLine::from_cells(row))
                .collect(),
            text,
        }
    }

    /// Prefix each line with the chrome `prefix(row)` returns.
    pub(crate) fn prefixed(
        mut self,
        prefix: impl Fn(usize) -> ratatui::text::Span<'static>,
    ) -> Self {
        self.lines = self
            .lines
            .into_iter()
            .enumerate()
            .map(|(row, line)| line.prefixed(prefix(row)))
            .collect();
        self
    }
}

#[derive(Clone, Debug)]
struct Part {
    lines: Vec<RenderedLine>,
    text: String,
}

/// Layouts of each top-level markdown part from the previous call.
///
/// WHY: a streaming answer changes only in its last part or two, so only
/// changed parts are laid out again; the document is still parsed whole for
/// part boundaries and link references, as `MarkdownBlockCache` does.
#[derive(Debug, Default)]
pub struct MarkdownLayoutCache {
    parts: HashMap<u64, Part>,
    /// Parts laid out so far, for tests and benches.
    laid_out: usize,
}

impl MarkdownLayoutCache {
    pub fn layout(
        &mut self,
        text: &str,
        width: usize,
        mode: MarkdownRenderMode,
        profile: TerminalWidthProfile,
    ) -> BlockLayout {
        let Some(source) = prepare_source(text, mode) else {
            self.parts.clear();
            return BlockLayout::default();
        };
        let parser = Parser::new_ext(&source, parser_options()).into_offset_iter();
        let document_key = {
            let mut labels: Vec<&str> = parser
                .reference_definitions()
                .iter()
                .map(|(label, _)| label)
                .collect();
            labels.sort_unstable();
            let mut hasher = DefaultHasher::new();
            theme_revision().hash(&mut hasher);
            width.hash(&mut hasher);
            profile.hash(&mut hasher);
            labels.hash(&mut hasher);
            hasher.finish()
        };

        let mut parts = PartLayout {
            previous: std::mem::take(&mut self.parts),
            current: HashMap::new(),
            out: BlockLayout::default(),
            document_key,
            width,
            profile,
            laid_out: 0,
        };
        let mut events = Vec::new();
        let mut part_start = 0;
        let mut depth = 0usize;
        for (event, range) in parser {
            if depth == 0 {
                part_start = range.start;
            }
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
            events.push(event);
            if depth == 0 {
                parts.part(&source[part_start..range.end], events.drain(..));
            }
        }
        if !events.is_empty() {
            parts.part(&source[part_start..], events.drain(..));
        }
        self.laid_out += parts.laid_out;
        self.parts = parts.current;
        let mut out = parts.out;
        trim_blank_edges(&mut out.lines);
        out
    }

    /// Parts laid out since the cache was created; a cache hit adds nothing.
    pub fn laid_out(&self) -> usize {
        self.laid_out
    }
}

struct PartLayout {
    previous: HashMap<u64, Part>,
    current: HashMap<u64, Part>,
    out: BlockLayout,
    document_key: u64,
    width: usize,
    profile: TerminalWidthProfile,
    laid_out: usize,
}

impl PartLayout {
    fn part<'e>(&mut self, source: &str, events: impl Iterator<Item = Event<'e>>) {
        let preceded = !self.out.lines.is_empty();
        let mut hasher = DefaultHasher::new();
        self.document_key.hash(&mut hasher);
        preceded.hash(&mut hasher);
        source.hash(&mut hasher);
        let key = hasher.finish();

        // A repeated part (two identical rules) finds its twin in `current`.
        if let Some(part) = self
            .previous
            .remove(&key)
            .or_else(|| self.current.get(&key).cloned())
        {
            append(&mut self.out, &part);
            self.current.insert(key, part);
            return;
        }

        self.laid_out += 1;
        let deferred_before = deferred_highlight_lines();
        let mut walker = Walker::new(Some(self.width), self.profile, preceded);
        for event in events {
            walker.event(event);
        }
        walker.finish();
        let part = Part {
            lines: walker
                .rows
                .iter()
                .map(|row| RenderedLine::from_cells(row))
                .collect(),
            text: walker.text,
        };
        append(&mut self.out, &part);
        // A part with code left plain past the highlight deadline is laid out
        // again next time.
        if deferred_highlight_lines() == deferred_before {
            self.current.insert(key, part);
        }
    }
}

/// Add a part below `out`. A blank row where they meet is kept once: a
/// part laid out after others may open with one, and an inset block ends
/// with one.
fn append(out: &mut BlockLayout, part: &Part) {
    let offset = out.text.len();
    out.text.push_str(&part.text);
    let skip = usize::from(
        out.lines.last().is_some_and(|line| line.width() == 0)
            && part.lines.first().is_some_and(|line| line.width() == 0),
    );
    out.lines.extend(
        part.lines
            .iter()
            .skip(skip)
            .cloned()
            .map(|line| line.offset_text(offset)),
    );
}

fn trim_blank_edges(lines: &mut Vec<RenderedLine>) {
    let leading = lines.iter().take_while(|line| line.width() == 0).count();
    lines.drain(..leading);
    while lines.last().is_some_and(|line| line.width() == 0) {
        lines.pop();
    }
}

/// The Text Projection of a markdown answer, without laying it out.
pub fn markdown_projection(text: &str, mode: MarkdownRenderMode) -> String {
    let Some(source) = prepare_source(text, mode) else {
        return String::new();
    };
    let mut walker = Walker::new(None, TerminalWidthProfile::PerCluster, false);
    walker.render(&source);
    walker.text
}

/// A tool's code pane, such as its arguments: markdown whose code blocks
/// span the whole width, where an answer's code block fits its content.
pub fn tool_code_layout(text: &str, width: usize, profile: TerminalWidthProfile) -> BlockLayout {
    let Some(source) = prepare_source(text, MarkdownRenderMode::Final) else {
        return BlockLayout::default();
    };
    let mut walker = Walker::new(Some(width), profile, false).full_width_code();
    walker.render(&source);
    let mut out = BlockLayout {
        lines: walker
            .rows
            .iter()
            .map(|row| RenderedLine::from_cells(row))
            .collect(),
        text: walker.text,
    };
    trim_blank_edges(&mut out.lines);
    out
}

/// Tool output on a tool Surface whose accent shows success or failure.
pub fn tool_output_layout(
    text: &str,
    succeeded: bool,
    width: usize,
    profile: TerminalWidthProfile,
) -> BlockLayout {
    let theme = theme();
    let surface = Surface {
        bg: theme.surface,
        accent: Some(if succeeded {
            theme.success
        } else {
            theme.error
        }),
        header: None,
        header_fg: theme.muted,
    };
    let content_width = surface.content_width(width);
    let style = Style::default().fg(theme.text);
    let mut projection = String::new();
    let mut rows = Vec::new();
    for line in strip_terminal_controls(text).split('\n') {
        let mut cells = Vec::new();
        for grapheme in line.graphemes(true) {
            let start = projection.len();
            projection.push_str(grapheme);
            push_grapheme(
                &mut cells,
                grapheme,
                style,
                start..projection.len(),
                profile,
            );
        }
        projection.push('\n');
        let wrapped = wrap_words(cells, content_width);
        if wrapped.is_empty() {
            rows.push(Vec::new());
        } else {
            rows.extend(wrapped);
        }
    }
    BlockLayout {
        lines: surface
            .frame(rows, width)
            .iter()
            .map(|row| RenderedLine::from_cells(row))
            .collect(),
        text: projection,
    }
}
