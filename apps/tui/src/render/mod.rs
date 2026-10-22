//! Render Blocks (ADR-0011): blocks laid out into ratatui lines whose
//! content columns map to the block's Text Projection, so selection, copy,
//! and search work on text instead of screen cells.

// WHY: selection, copy, and search have no UI until phases P2 and P3, and
// the benchmark library leaves out the view that uses the building blocks.
#![cfg_attr(
    any(not(test), feature = "phase0-bench"),
    allow(dead_code, unused_imports)
)]

mod layout;
mod lines;
mod markdown;
mod overlay;
mod surface;
mod width;

#[cfg(test)]
mod markdown_tests;
#[cfg(test)]
mod tests;

pub use self::layout::{
    BlockLayout, MarkdownLayoutCache, markdown_projection, tool_code_layout, tool_output_layout,
};
pub use self::lines::{LineMeta, RenderedLine, Segment};
pub use self::overlay::{
    Anchor, columns, copy_shown, copy_text, find, line_at, offset_at, paint, word_at,
};
pub(crate) use self::width::PROBE_GRAPHEME;
pub use self::width::{TerminalWidthProfile, active_profile, set_active_profile};
// Building blocks for entry kinds laid out in the view.
pub(crate) use self::lines::{Cell, push_grapheme};
pub(crate) use self::markdown::{wrap_graphemes, wrap_words};
pub(crate) use self::surface::Surface;
