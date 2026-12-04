//! Narrow library surface used by the Phase 0/12 performance harness.
//!
//! The interactive application remains binary-owned. These modules are
//! exported only when the explicit benchmark feature is enabled so normal
//! builds do not create a second public application API.

#![cfg(feature = "phase0-bench")]

/// Compaction moved to `koteli-application` (ADR-0015 S4a); re-exported so the
/// benchmark keeps its path.
pub use koteli_application::compaction;
pub mod markdown;
pub mod render;
pub mod session;
pub mod theme;

/// Keep binary-only helpers linked when their parent modules are compiled as
/// the deliberately smaller benchmark library.
#[doc(hidden)]
pub fn phase0_benchmark_linkage() {
    let _ = markdown::ellipsize;
    let _ = markdown::pad_to_width;
    let _ = markdown::highlight_code_line_spans;
    let _ = markdown::deferred_highlight_lines;
    let _ = markdown::prewarm_highlighting;
    let _ = || markdown::with_highlight_deadline(std::time::Instant::now(), || ());
    let _ = || markdown::without_highlighting(|| ());
    let _ = theme::shell_theme_colors;
    let _ = theme::set_shell_theme_colors;
}
