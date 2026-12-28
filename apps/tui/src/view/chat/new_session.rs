use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::theme::{blend, theme};

pub(super) const MAX_INPUT_WIDTH: u16 = 72;
const TIP_HEIGHT: u16 = 4;

pub(super) const LOGO: &[&str] = &[
    "██                    ██                ██",
    "██                    ██      ██████    ██    ██",
    "██  ▄█████████████  ██████  ██      ██  ██",
    "██▄██▀      ██    ██  ██    ████████    ██    ██",
    "███▀██▄     ██    ██  ██    ██          ██    ██",
    "██   ▀████  ▀███████  ▀█████ ▀██████████ ▀██████",
];
pub(super) const MINI_LOGO: &[&str] = &[
    "█          █   ▄▄▄  █  ▄",
    "█ ▄▀▀▀█▀▀▄▀█▀ █▄▄▄▀ █  ▄",
    "█▀ ▀▄ █▄▄█ ▀▄▄▀▄▄▄▄▄▀▄▄█",
];
pub(super) const TEXT_LOGO: &str = "Koteli";
const TEXT_LOGO_LINES: &[&str] = &[TEXT_LOGO];
/// The version label in the page's bottom-right corner.
pub(super) const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub(super) const TIPS: &[&str] = &[
    "Start with the outcome; mention files, commands, or constraints when they matter.",
    "Use /agent to switch Build, Plan, Ask, or Refactor before sending.",
    "Use /sessions to reopen earlier work, /new to start over, Ctrl+Q to leave.",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LogoVariant {
    Full,
    Mini,
    Text,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Layout {
    pub(super) input_area: Rect,
    pub(super) logo_area: Option<Rect>,
    pub(super) tips_area: Option<Rect>,
    pub(super) logo: Option<LogoVariant>,
}

pub(super) fn input_width(area: Rect) -> u16 {
    if area.width == 0 {
        return 0;
    }

    if area.width >= MAX_INPUT_WIDTH + 8 {
        MAX_INPUT_WIDTH
    } else if area.width >= 40 {
        area.width.saturating_sub(8)
    } else if area.width >= 24 {
        area.width.saturating_sub(4)
    } else {
        area.width
    }
}

pub(super) fn logo_lines(variant: LogoVariant) -> &'static [&'static str] {
    match variant {
        LogoVariant::Full => LOGO,
        LogoVariant::Mini => MINI_LOGO,
        LogoVariant::Text => TEXT_LOGO_LINES,
    }
}

pub(super) fn logo_width(variant: LogoVariant) -> u16 {
    logo_lines(variant)
        .iter()
        .map(|line| line.chars().count() as u16)
        .max()
        .unwrap_or(0)
}

fn logo_height(variant: LogoVariant) -> u16 {
    logo_lines(variant).len() as u16
}

pub(super) fn logo_line(variant: LogoVariant, line: &str) -> Line<'static> {
    let logo_width = logo_width(variant) as usize;
    let padding = logo_width.saturating_sub(line.chars().count());
    let mut text = String::with_capacity(line.len() + padding);
    text.push_str(line);
    text.push_str(&" ".repeat(padding));

    let last = logo_width.saturating_sub(1).max(1) as f64;
    Line::from(
        text.chars()
            .enumerate()
            .map(|(i, ch)| {
                let color = blend(theme().logo_start, theme().logo_end, i as f64 / last);
                Span::styled(
                    ch.to_string(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )
            })
            .collect::<Vec<_>>(),
    )
}

fn logo_that_fits(area: Rect, input_height: u16) -> Option<LogoVariant> {
    [LogoVariant::Full, LogoVariant::Mini, LogoVariant::Text]
        .into_iter()
        .find(|variant| {
            area.width >= logo_width(*variant)
                && area.height
                    >= input_height
                        .saturating_add(logo_height(*variant))
                        .saturating_add(1)
        })
}

pub(super) fn layout(area: Rect, input_height: u16) -> Layout {
    let input_width = input_width(area);
    let input_height = input_height.min(area.height);
    let input_x = area.x + area.width.saturating_sub(input_width) / 2;

    let logo = logo_that_fits(area, input_height);
    let logo_height = logo.map(logo_height).unwrap_or(0);

    let logo_gap = if logo_height > 0 { 1 } else { 0 };
    let can_show_tips = area.height
        >= input_height
            .saturating_add(logo_height)
            .saturating_add(logo_gap)
            .saturating_add(1)
            .saturating_add(TIP_HEIGHT);
    let tips_height = if can_show_tips { TIP_HEIGHT } else { 0 };
    let tips_gap = if tips_height > 0 { 1 } else { 0 };
    let stack_height = logo_height
        .saturating_add(logo_gap)
        .saturating_add(input_height)
        .saturating_add(tips_gap)
        .saturating_add(tips_height);
    let start_y = area.y + area.height.saturating_sub(stack_height) / 2;

    let logo_area = if logo_height > 0 {
        Some(Rect {
            x: area.x,
            y: start_y,
            width: area.width,
            height: logo_height,
        })
    } else {
        None
    };
    let input_y = start_y.saturating_add(logo_height).saturating_add(logo_gap);
    let input_area = Rect {
        x: input_x,
        y: input_y,
        width: input_width,
        height: input_height,
    };
    let tips_area = if tips_height > 0 {
        Some(Rect {
            x: area.x,
            y: input_y
                .saturating_add(input_height)
                .saturating_add(tips_gap),
            width: area.width,
            height: tips_height,
        })
    } else {
        None
    };

    Layout {
        input_area,
        logo_area,
        tips_area,
        logo,
    }
}

/// Where the version label sits: one row up from the page's bottom and two
/// columns in from its right edge, or `None` when it would touch the logo,
/// input, or tips.
pub(super) fn version_area(area: Rect, layout: &Layout) -> Option<Rect> {
    let width = VERSION_LABEL.chars().count() as u16;
    if area.height < 3 || area.width < width.saturating_add(3) {
        return None;
    }
    let label = Rect {
        x: area.x + area.width - width - 2,
        y: area.y + area.height - 2,
        width,
        height: 1,
    };
    let overlaps = [Some(layout.input_area), layout.logo_area, layout.tips_area]
        .into_iter()
        .flatten()
        .any(|taken| taken.intersects(label));
    (!overlaps).then_some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_render_lines_share_variant_width_and_gradient() {
        for variant in [LogoVariant::Full, LogoVariant::Mini, LogoVariant::Text] {
            let logo_width = logo_width(variant) as usize;

            for line in logo_lines(variant) {
                let rendered = logo_line(variant, line);
                let text = rendered
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>();
                assert_eq!(rendered.width(), logo_width);
                assert!(text.starts_with(line));
                assert_eq!(
                    rendered.spans.first().unwrap().style.fg,
                    Some(theme().logo_start)
                );
                assert_eq!(
                    rendered.spans.last().unwrap().style.fg,
                    Some(theme().logo_end)
                );
            }
        }
    }

    #[test]
    fn layout_centers_input_between_logo_and_tips() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 30,
        };

        let layout = layout(area, 3);

        assert_eq!(layout.input_area.width, MAX_INPUT_WIDTH);
        assert_eq!(layout.input_area.x, 14);
        assert_eq!(layout.logo, Some(LogoVariant::Full));
        assert!(layout.logo_area.is_some());
        assert!(layout.tips_area.is_some());
        assert!(layout.logo_area.unwrap().y < layout.input_area.y);
        assert!(layout.tips_area.unwrap().y > layout.input_area.y);
    }

    #[test]
    fn layout_falls_back_to_mini_logo_when_full_logo_is_too_wide() {
        assert!(logo_width(LogoVariant::Mini) < logo_width(LogoVariant::Full));
        let area = Rect {
            x: 0,
            y: 0,
            width: logo_width(LogoVariant::Mini),
            height: 3 + logo_height(LogoVariant::Mini) + 1,
        };

        let layout = layout(area, 3);

        assert_eq!(layout.logo, Some(LogoVariant::Mini));
        assert_eq!(
            layout.logo_area.map(|area| area.height),
            Some(logo_height(LogoVariant::Mini))
        );
    }

    #[test]
    fn layout_falls_back_to_text_logo_when_mini_logo_is_too_wide() {
        assert!(logo_width(LogoVariant::Text) < logo_width(LogoVariant::Mini));
        let area = Rect {
            x: 0,
            y: 0,
            width: logo_width(LogoVariant::Text),
            height: 3 + logo_height(LogoVariant::Text) + 1,
        };

        let layout = layout(area, 3);

        assert_eq!(layout.logo, Some(LogoVariant::Text));
        assert_eq!(
            layout.logo_area.map(|area| area.height),
            Some(logo_height(LogoVariant::Text))
        );
    }

    #[test]
    fn layout_hides_logo_when_text_logo_is_too_wide() {
        let area = Rect {
            x: 0,
            y: 0,
            width: logo_width(LogoVariant::Text).saturating_sub(1),
            height: 12,
        };

        let layout = layout(area, 3);

        assert_eq!(layout.logo, None);
        assert!(layout.logo_area.is_none());
    }

    #[test]
    fn layout_hides_logo_without_room_for_logo_gap() {
        let area = Rect {
            x: 0,
            y: 0,
            width: logo_width(LogoVariant::Full),
            height: 3 + logo_height(LogoVariant::Text),
        };

        let layout = layout(area, 3);

        assert_eq!(layout.logo, None);
        assert!(layout.logo_area.is_none());
        assert_eq!(layout.input_area.height, 3);
    }

    #[test]
    fn layout_keeps_centered_input_on_small_terminals() {
        let area = Rect {
            x: 4,
            y: 2,
            width: 28,
            height: 6,
        };

        let layout = layout(area, 3);

        assert_eq!(layout.input_area.x, 6);
        assert_eq!(layout.input_area.width, 24);
        assert_eq!(layout.input_area.height, 3);
        assert!(layout.input_area.y >= area.y);
        assert!(
            layout.input_area.y.saturating_add(layout.input_area.height)
                <= area.y.saturating_add(area.height)
        );
        assert_eq!(layout.logo, Some(LogoVariant::Text));
        assert!(layout.tips_area.is_none());
    }

    #[test]
    fn layout_clamps_input_height_to_available_area() {
        let area = Rect {
            x: 2,
            y: 3,
            width: 20,
            height: 2,
        };

        let layout = layout(area, 6);

        assert_eq!(layout.input_area.height, area.height);
        assert_eq!(layout.input_area.y, area.y);
        assert_eq!(layout.logo, None);
        assert!(layout.logo_area.is_none());
        assert!(layout.tips_area.is_none());
    }

    #[test]
    fn version_area_sits_in_the_bottom_right_corner_when_there_is_room() {
        let area = Rect {
            x: 2,
            y: 1,
            width: 100,
            height: 30,
        };
        let layout = layout(area, 3);

        let label = version_area(area, &layout).expect("room for the version");

        assert_eq!(label.width, VERSION_LABEL.chars().count() as u16);
        assert_eq!(label.y, area.y + area.height - 2);
        assert_eq!(label.x + label.width, area.x + area.width - 2);
    }

    #[test]
    fn version_area_hides_when_it_would_touch_the_page_content() {
        // The input fills the whole pane height.
        let area = Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 3,
        };
        assert_eq!(version_area(area, &layout(area, 3)), None);

        // Too narrow for the label and its margin.
        let area = Rect {
            x: 0,
            y: 0,
            width: VERSION_LABEL.chars().count() as u16 + 2,
            height: 12,
        };
        assert_eq!(version_area(area, &layout(area, 3)), None);
    }

    #[test]
    fn version_area_never_overlaps_the_layout() {
        for width in 10..120 {
            for height in 1..40 {
                let area = Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                };
                let layout = layout(area, 3);
                if let Some(label) = version_area(area, &layout) {
                    assert!(!label.intersects(layout.input_area));
                    assert!(layout.logo_area.is_none_or(|logo| !logo.intersects(label)));
                    assert!(layout.tips_area.is_none_or(|tips| !tips.intersects(label)));
                }
            }
        }
    }
}
