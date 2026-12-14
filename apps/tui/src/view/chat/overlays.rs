mod composer;
mod help;
mod pickers;
mod session_picker;
mod suggestions;

use ratatui::{Frame, layout::Rect, style::Style};

use crate::app::{ChatPaneRenderState, SessionCatalogView};
use crate::model::chat::ChatModel;
use crate::theme::*;

pub(super) use self::composer::{
    BarMotion, COMPOSER_TEXT_INDENT, render_input_with_focus, render_search_bar,
    render_transcript_mode_bar,
};
use self::help::{render_about_overlay, render_help_overlay};
use self::pickers::{
    render_agent_picker, render_login_pane, render_model_picker, render_theme_picker,
};
use self::session_picker::render_session_picker;
pub(super) use self::suggestions::{
    chosen_tint, render_history_search_pane, render_mention_pane, render_slash_pane,
    should_show_mention_pane, should_show_slash_pane,
};

pub(super) fn render_chat_overlays(
    f: &mut Frame,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    sessions: &SessionCatalogView,
    area: Rect,
) {
    if chat.show_help {
        render_help_overlay(f, chat, &mut pane_render.help_area, area);
    }

    if chat.show_about {
        render_about_overlay(f, area);
    }

    if chat.show_agent_picker {
        render_agent_picker(f, chat, &mut pane_render.agent_picker_area, area);
    }

    if let Some(picker) = &chat.model_picker {
        render_model_picker(f, picker, &chat.model_choice, area);
    }

    if let Some(pane) = &chat.login_pane {
        render_login_pane(f, pane, area);
    }

    if chat.show_theme_picker {
        render_theme_picker(f, chat, area);
    }

    if chat.show_session_picker {
        render_session_picker(
            f,
            chat,
            &mut pane_render.session_picker_area,
            sessions,
            area,
        );
    }
}

/// The surface of the composer and its suggestion lists: the colour of a
/// sent prompt, so a draft looks the same before and after it is sent.
fn panel_style() -> Style {
    Style::default().fg(theme().text).bg(theme().user_bg)
}

fn centered_window_start(total: usize, selected: usize, visible_rows: usize) -> usize {
    selected
        .saturating_sub(visible_rows / 2)
        .min(total.saturating_sub(visible_rows))
}

#[cfg(test)]
mod tests;
