//! The busy shimmer: a bright band sweeping left to right over dim text, on
//! the composer's busy line, a streaming thought's "Thinking" heading, and
//! the agent tab of an agent at work.

use ratatui::{
    style::{Color, Style},
    text::Span,
};

use crate::theme::*;

/// Half-width, in columns, of the shimmer's bright band.
const SHIMMER_BAND: f64 = 4.0;

/// Columns the band travels past each end of the run, so a sweep ends in a
/// short all-dim pause before the next one starts.
const SHIMMER_PAD: f64 = SHIMMER_BAND + 3.0;

/// The two ends of a shimmer's gradient: the colour away from the band, and
/// the colour at its centre.
#[derive(Clone, Copy)]
pub(super) struct WaveColors {
    pub(super) dim: Color,
    pub(super) bright: Color,
}

/// Colour of column `column` in a `run_len`-column run while the shimmer band
/// is `phase / TAU` of the way through its sweep: `dim`, rising on a cosine
/// to `bright` at the band's centre.
fn wave_color(phase: f64, column: usize, run_len: usize, colors: WaveColors) -> Color {
    let progress = phase.rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
    let centre = progress * (run_len as f64 + 2.0 * SHIMMER_PAD) - SHIMMER_PAD;
    let distance = (column as f64 - centre).abs();
    let weight = if distance < SHIMMER_BAND {
        0.5 * (1.0 + (std::f64::consts::PI * distance / SHIMMER_BAND).cos())
    } else {
        0.0
    };
    blend(colors.dim, colors.bright, weight)
}

/// The busy shimmer's colours: muted text lit to full text colour.
pub(super) fn thinking_colors() -> WaveColors {
    WaveColors {
        dim: theme().muted,
        bright: theme().text,
    }
}

#[cfg(test)]
fn thinking_color(phase: f64, column: usize, run_len: usize) -> Color {
    wave_color(phase, column, run_len, thinking_colors())
}

/// `text` as one span per character under a shimmer from `colors.dim` to
/// `colors.bright`, on `base`. `offset` is the column the text starts at
/// within a `run_len`-column run, so adjacent texts share one sweep.
pub(super) fn wave_spans(
    text: &str,
    phase: f64,
    (offset, run_len): (usize, usize),
    colors: WaveColors,
    base: Style,
) -> Vec<Span<'static>> {
    text.chars()
        .enumerate()
        .map(|(index, character)| {
            Span::styled(
                character.to_string(),
                base.fg(wave_color(phase, offset + index, run_len, colors)),
            )
        })
        .collect()
}

/// `text` as one span per character under the busy shimmer, a bright band
/// sweeping left to right over dim text. `offset` is the column the text starts
/// at within a `run_len`-column run, so adjacent texts share one sweep.
pub(super) fn thinking_wave_spans(
    text: &str,
    phase: f64,
    offset: usize,
    run_len: usize,
) -> Vec<Span<'static>> {
    wave_spans(
        text,
        phase,
        (offset, run_len),
        thinking_colors(),
        Style::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shimmer_lights_one_band_and_leaves_the_rest_dim() {
        let run_len = 10;
        let span = run_len as f64 + 2.0 * SHIMMER_PAD;
        // Phase that puts the band centre on column 5.
        let phase = (5.0 + SHIMMER_PAD) / span * std::f64::consts::TAU;
        assert_eq!(thinking_color(phase, 5, run_len), theme().text);
        assert_eq!(thinking_color(phase, 0, run_len), theme().muted);
        assert_eq!(thinking_color(phase, 9, run_len), theme().muted);
        let near = thinking_color(phase, 4, run_len);
        assert_ne!(near, theme().text);
        assert_ne!(near, theme().muted);
        // At the start of a sweep the band sits off the left edge: all dim.
        assert!((0..run_len).all(|column| thinking_color(0.0, column, run_len) == theme().muted));
    }
}
