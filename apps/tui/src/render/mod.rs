//! Render Blocks (ADR-0011 spike): blocks laid out into ratatui lines whose
//! content columns map to the block's Text Projection, so selection, copy,
//! and search work on text instead of screen cells.

// WHY: the spike proves selection, copy, and search headless; their UI
// arrives in phases P2 and P3, so the binary does not call them yet.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

mod layout;
mod lines;
mod markdown;
mod overlay;
mod surface;
mod width;

#[cfg(test)]
mod tests;

pub use self::layout::{BlockLayout, MarkdownLayoutCache, markdown_projection, tool_output_layout};
pub use self::lines::{LineMeta, RenderedLine, Segment};
pub use self::overlay::{Anchor, columns, copy_text, find, paint};
pub use self::width::TerminalWidthProfile;
// Building blocks for entry kinds laid out in the view.
pub(crate) use self::lines::{Cell, push_grapheme};
pub(crate) use self::markdown::{wrap_graphemes, wrap_words};
pub(crate) use self::surface::Surface;
