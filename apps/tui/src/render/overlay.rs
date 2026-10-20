//! Selection, copy, and search over Text Projections, and the highlights
//! painted for them.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use super::lines::{LineMeta, Segment};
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

/// The text between two anchors that the blocks show, in either order.
///
/// Each block is its projection and the text map of its laid-out lines.
/// Only bytes some line draws are copied, so text hidden by a collapsed
/// block stays out; a gap between drawn bytes is kept when it is whitespace
/// (a space dropped at a soft wrap, a newline) and becomes a newline when
/// it is hidden text. Blocks are joined as in [`copy_text`].
pub fn copy_shown(blocks: &[(&str, &[LineMeta])], a: Anchor, b: Anchor) -> String {
    let (from, to) = (a.min(b), a.max(b));
    let mut out = String::new();
    for (block, (text, lines)) in blocks
        .iter()
        .enumerate()
        .take(to.block.saturating_add(1))
        .skip(from.block)
    {
        let start = if block == from.block { from.offset } else { 0 };
        let end = if block == to.block {
            to.offset.min(text.len())
        } else {
            text.len()
        };
        let mut shown: Vec<Range<usize>> = lines
            .iter()
            .flat_map(|line| &line.segments)
            .map(|segment| segment.text.start.max(start)..segment.text.end.min(end))
            .filter(|range| range.start < range.end)
            .collect();
        shown.sort_by_key(|range| range.start);
        let mut piece = String::new();
        let mut at: Option<usize> = None;
        for range in shown {
            match at {
                Some(at) if range.start <= at => {}
                Some(at) => {
                    let gap = text.get(at..range.start).unwrap_or_default();
                    if gap.chars().all(char::is_whitespace) {
                        piece.push_str(gap);
                    } else {
                        piece.push('\n');
                    }
                }
                None => {}
            }
            let from = at.map_or(range.start, |at| at.max(range.start));
            if from < range.end {
                piece.push_str(text.get(from..range.end).unwrap_or_default());
            }
            at = Some(at.map_or(range.end, |at| at.max(range.end)));
        }
        if piece.is_empty() {
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&piece);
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

/// Columns of a line (its `segments`) that show bytes of `range` of the
/// block's projection.
pub fn columns(
    segments: &[Segment],
    projection: &str,
    range: &Range<usize>,
    profile: TerminalWidthProfile,
) -> Vec<Range<u16>> {
    let mut out: Vec<Range<u16>> = Vec::new();
    for segment in segments {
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

/// The projection bytes of the grapheme a line (its `segments`) shows at
/// `column`.
///
/// A column in chrome snaps to the nearest content edge: the start of the
/// next segment, or the end of the last one. `None` for a line with no
/// content.
pub fn offset_at(
    segments: &[Segment],
    projection: &str,
    column: u16,
    profile: TerminalWidthProfile,
) -> Option<Range<usize>> {
    let last = segments.last()?;
    let Some(segment) = segments.iter().find(|segment| column < segment.columns.end) else {
        return Some(last.text.end..last.text.end);
    };
    if column < segment.columns.start {
        return Some(segment.text.start..segment.text.start);
    }
    let mut at = segment.columns.start;
    let text = projection.get(segment.text.clone())?;
    for (offset, grapheme) in text.grapheme_indices(true) {
        let next = at + profile.width(grapheme) as u16;
        if column < next {
            let start = segment.text.start + offset;
            return Some(start..start + grapheme.len());
        }
        at = next;
    }
    Some(segment.text.end..segment.text.end)
}

/// The word, run of spaces, or single symbol around byte `offset`.
pub fn word_at(projection: &str, offset: usize) -> Range<usize> {
    let offset = floor_boundary(projection, offset);
    projection
        .split_word_bound_indices()
        .map(|(start, word)| start..start + word.len())
        .find(|range| range.contains(&offset))
        .unwrap_or(offset..offset)
}

/// The projection line around byte `offset`, without its newline.
pub fn line_at(projection: &str, offset: usize) -> Range<usize> {
    let offset = floor_boundary(projection, offset);
    let start = projection[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = projection[offset..]
        .find('\n')
        .map_or(projection.len(), |at| offset + at);
    start..end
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
