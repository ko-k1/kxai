//! Selection, copy, and search over Text Projections, and the highlights
//! painted for them.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use super::lines::RenderedLine;
use super::width::TerminalWidthProfile;

/// A transcript position: a block and a byte offset into its projection.
///
/// WHY: anchored in text, a selection end survives scrolling, streaming,
/// re-wrapping, and its block leaving the virtual window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Anchor {
    pub block: usize,
    pub offset: usize,
}

fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// The text between two anchors, in either order: projection slices joined
/// by a newline where a block does not end with one. An anchor past the last
/// block or its text is clamped.
pub fn copy_text(blocks: &[&str], a: Anchor, b: Anchor) -> String {
    let Some(last) = blocks.len().checked_sub(1) else {
        return String::new();
    };
    let clamp = |anchor: Anchor| {
        let block = anchor.block.min(last);
        Anchor {
            block,
            offset: floor_boundary(blocks[block], anchor.offset),
        }
    };
    let (from, to) = (clamp(a.min(b)), clamp(a.max(b)));
    let mut out = String::new();
    for (block, text) in blocks
        .iter()
        .enumerate()
        .take(to.block + 1)
        .skip(from.block)
    {
        let start = if block == from.block { from.offset } else { 0 };
        let end = if block == to.block {
            to.offset
        } else {
            text.len()
        };
        if block > from.block && !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&text[start..end.max(start)]);
    }
    out
}

/// Non-overlapping matches of `query`; smart-case: case-insensitive unless
/// the query has an uppercase letter.
pub fn find(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if query.chars().any(char::is_uppercase) {
        return text
            .match_indices(query)
            .map(|(start, found)| start..start + found.len())
            .collect();
    }
    if query.is_ascii() {
        // WHY: an ASCII query only matches ASCII bytes, so a byte scan never
        // starts or ends inside a multi-byte character.
        let (haystack, needle) = (text.as_bytes(), query.as_bytes());
        let mut matches = Vec::new();
        let mut start = 0;
        while start + needle.len() <= haystack.len() {
            if haystack[start..start + needle.len()].eq_ignore_ascii_case(needle) {
                matches.push(start..start + needle.len());
                start += needle.len();
            } else {
                start += 1;
            }
        }
        return matches;
    }
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut matches = Vec::new();
    let mut resume = 0;
    for (start, _) in text.char_indices() {
        if start < resume {
            continue;
        }
        let mut rest = needle.as_slice();
        let mut end = start;
        for (offset, ch) in text[start..].char_indices() {
            if rest.is_empty() {
                break;
            }
            let lower: Vec<char> = ch.to_lowercase().collect();
            if !rest.starts_with(&lower) {
                break;
            }
            rest = &rest[lower.len()..];
            end = start + offset + ch.len_utf8();
        }
        if rest.is_empty() {
            matches.push(start..end);
            resume = end;
        }
    }
    matches
}

/// Columns of `line` that show bytes of `range` of the block's projection.
pub fn columns(
    line: &RenderedLine,
    projection: &str,
    range: &Range<usize>,
    profile: TerminalWidthProfile,
) -> Vec<Range<u16>> {
    let mut out: Vec<Range<u16>> = Vec::new();
    for segment in &line.segments {
        if segment.text.end <= range.start || segment.text.start >= range.end {
            continue;
        }
        // A fully covered segment needs no walk; most rows of a selection are.
        if range.start <= segment.text.start && segment.text.end <= range.end {
            match out.last_mut() {
                Some(last) if last.end == segment.columns.start => last.end = segment.columns.end,
                _ => out.push(segment.columns.clone()),
            }
            continue;
        }
        let mut column = segment.columns.start;
        for (offset, grapheme) in projection[segment.text.clone()].grapheme_indices(true) {
            let byte = segment.text.start + offset;
            let next = column + profile.width(grapheme) as u16;
            if range.contains(&byte) {
                match out.last_mut() {
                    Some(last) if last.end == column => last.end = next,
                    _ => out.push(column..next),
                }
            }
            column = next;
        }
    }
    out
}

/// Restyle `columns` of the row at `y`, starting at `x`, leaving its text.
pub fn paint(buffer: &mut Buffer, x: u16, y: u16, columns: &[Range<u16>], style: Style) {
    for range in columns {
        let area = Rect::new(x.saturating_add(range.start), y, range.end - range.start, 1)
            .intersection(buffer.area);
        if !area.is_empty() {
            buffer.set_style(area, style);
        }
    }
}
