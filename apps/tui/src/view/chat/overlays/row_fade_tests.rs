//! Each picker fades its rows around the chosen one and nothing else.

use std::sync::Arc;

use ratatui::{Frame, Terminal, backend::TestBackend, buffer::Buffer, layout::Rect};

use super::pickers::{
    render_agent_picker, render_login_pane, render_model_picker, render_theme_picker,
};
use super::session_picker::render_session_picker;
use super::suggestions::{
    chosen_row_style, render_history_search_pane, render_mention_pane, render_slash_pane,
};
use super::tests::NoopBackend;
use crate::app::{SessionCatalogView, SessionListItem};
use crate::model::chat::ChatModel;
use crate::view::row_fade::{assert_faded_around, without_row_fade};
use koteli_core::chat::ChatConfig;

/// The picker `draw` draws, without and with the row fade.
fn both(width: u16, height: u16, mut draw: impl FnMut(&mut Frame)) -> (Buffer, Buffer) {
    let mut once = || {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(&mut draw).unwrap().buffer.clone()
    };
    let plain = without_row_fade(&mut once);
    (plain, once())
}

fn chat() -> ChatModel {
    ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
}

fn session(title: &str) -> SessionListItem {
    SessionListItem {
        id: uuid::Uuid::now_v7(),
        title: title.into(),
        updated_at: chrono::Utc::now(),
        token_usage: 0,
        message_count: 3,
        agent: "Ask".into(),
        model: String::new(),
        awaiting: None,
        running: false,
    }
}

#[test]
fn the_session_picker_fades_its_list_around_the_choice() {
    let names = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
    let catalog = SessionCatalogView {
        sessions: names.into_iter().map(session).collect(),
        current_id: None,
    };
    let mut chat = chat();
    chat.show_session_picker = true;
    chat.session_picker_selection = 2;
    let mut draw = |width| {
        both(width, 24, |f| {
            render_session_picker(f, &mut chat, &mut Default::default(), &catalog, f.area())
        })
    };
    let (plain, shown) = draw(140);
    // The chosen session sits on the selection's background.
    let chosen = names
        .into_iter()
        .find(|name| {
            (0..24).any(|y| {
                let row: String = (0..140).map(|x| plain[(x, y)].symbol()).collect();
                row.contains(name)
                    && (0..140).any(|x| plain[(x, y)].bg == crate::theme::theme().selected)
            })
        })
        .expect("a chosen session");
    let listed = names
        .into_iter()
        .filter(|name| {
            (0..24).any(|y| {
                let row: String = (0..140).map(|x| plain[(x, y)].symbol()).collect();
                row.contains(name)
            })
        })
        .count();
    let receded = assert_faded_around(&plain, &shown, chosen, &["Select Session", "ID: "]);
    assert!(listed > 2, "a list to fade: {listed}");
    assert_eq!(receded, listed - 1, "every other session shown");

    // Too narrow, its rows wrap and cannot be found: they are left as drawn.
    let (plain, shown) = draw(80);
    assert!(plain == shown, "a wrapped list is not faded");
}

#[test]
fn the_theme_picker_fades_its_list_around_the_choice() {
    let mut chat = chat();
    for name in ["ayu", "nord", "dracula", "monokai", "gruvbox"] {
        let colors = crate::theme::preview_theme(name).unwrap();
        chat.theme_picker_items.push((name.into(), colors));
    }
    chat.theme_picker_selection = 1;
    let (plain, shown) = both(100, 30, |f| render_theme_picker(f, &chat, f.area()));
    let receded = assert_faded_around(&plain, &shown, "nord", &["Select Theme", "Apply theme"]);
    assert_eq!(receded, 4, "every other theme");
}

#[test]
fn the_agent_picker_fades_its_list_around_the_choice() {
    use crate::model::chat::AgentType;
    let mut chat = chat();
    chat.show_agent_picker = true;
    chat.agent_picker_selection = 1;
    let chosen = AgentType::list()[1].name().to_string();
    let (plain, shown) = both(80, 24, |f| {
        render_agent_picker(f, &mut chat, &mut Default::default(), f.area())
    });
    let receded = assert_faded_around(&plain, &shown, &chosen, &["Select Agent", "Enter confirm"]);
    assert_eq!(receded, AgentType::list().len() - 1, "every other agent");
}

#[test]
fn the_login_list_fades_around_the_choice() {
    use crate::model::chat::{LoginChoice, LoginPane};
    let choice = |name: &str| LoginChoice {
        name: name.into(),
        needs_key: true,
        default_base_url: None,
        logged_in: false,
    };
    let mut pane = LoginPane::login(vec![choice("groq"), choice("openai"), choice("xai")]);
    pane.selection = 1;
    let (plain, shown) = both(80, 20, |f| render_login_pane(f, &pane, f.area()));
    let receded = assert_faded_around(&plain, &shown, "openai", &["Log in", "Provider:"]);
    assert!(receded >= 2, "the providers above and below: {receded}");
}

#[test]
fn the_model_picker_fades_its_list_around_the_choice() {
    use crate::model::chat::{ModelChoice, ModelPicker, picker_rows};
    use koteli_protocol::{ModelListOrigin, ModelListResult, ProviderModels, ProviderSource};

    let current = ModelChoice::named("groq/llama-70b", None);
    let rows = picker_rows("ask", "small", &Default::default(), &[]);
    let mut picker = ModelPicker::new(rows, &current, true);
    let providers = vec![ProviderModels {
        provider: "groq".into(),
        source: ProviderSource::Login,
        default: false,
        models: ["gemma-9b", "llama-70b", "mixtral", "qwen-32b"]
            .map(String::from)
            .to_vec(),
        origin: ModelListOrigin::Provider,
        error: None,
    }];
    picker.add_catalog(&ModelListResult { providers }, &current);
    let (plain, shown) = both(80, 24, |f| {
        render_model_picker(f, &picker, &current, f.area())
    });
    let receded = assert_faded_around(
        &plain,
        &shown,
        "■ groq/llama-70b",
        &["Select Model", "Esc cancel"],
    );
    assert!(receded >= 3, "the other models: {receded}");
}

/// The text of the row a suggestion list tints as chosen.
fn tinted_row(buffer: &Buffer) -> String {
    let area = buffer.area;
    let tint = chosen_row_style().bg.unwrap();
    let y = (area.top()..area.bottom())
        .find(|y| (area.left()..area.right()).any(|x| buffer[(x, *y)].bg == tint))
        .expect("a chosen row");
    (area.left()..area.right())
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
        .trim()
        .to_string()
}

#[test]
fn the_slash_list_fades_around_a_choice_further_down_and_keeps_its_thumb() {
    let mut chat = chat();
    chat.insert_at_cursor('/');
    chat.slash_selection = 2;
    let input = Rect::new(0, 21, 80, 3);
    let (plain, shown) = both(80, 24, |f| render_slash_pane(f, &chat, 0.0, input));
    let receded = assert_faded_around(&plain, &shown, &tinted_row(&plain), &[]);
    assert!(receded >= 4, "rows above and below the choice: {receded}");
    let thumb: Vec<_> = (0..24)
        .map(|y| &shown[(79, y)])
        .filter(|cell| cell.symbol() == "▐")
        .collect();
    assert!(!thumb.is_empty(), "a scroll thumb");
    assert!(
        thumb
            .iter()
            .all(|cell| cell.fg == crate::theme::theme().muted),
        "the thumb is not faded: {thumb:?}"
    );
}

#[test]
fn the_mention_list_fades_around_a_choice_further_down() {
    use crate::model::chat::{MentionCandidate, MentionKind};
    let mut chat = chat();
    chat.insert_at_cursor('@');
    chat.set_mention_candidates(
        [
            "src/alpha.rs",
            "src/beta.rs",
            "src/gamma.rs",
            "src/delta.rs",
        ]
        .into_iter()
        .map(|target| MentionCandidate {
            kind: MentionKind::File,
            target: target.into(),
            description: String::new(),
        })
        .collect(),
    );
    chat.mention_selection = 2;
    let input = Rect::new(0, 20, 40, 4);
    let (plain, shown) = both(40, 24, |f| render_mention_pane(f, &chat, 0.0, input));
    let receded = assert_faded_around(&plain, &shown, &tinted_row(&plain), &[]);
    assert_eq!(receded, 3, "every other mention");
}

#[test]
fn the_history_list_fades_from_its_newest_match_at_the_bottom() {
    let mut chat = chat();
    chat.input_history = vec![
        "cargo check".into(),
        "cargo test".into(),
        "Cargo build".into(),
    ];
    chat.history_search_step();
    for ch in "cargo".chars() {
        chat.history_search_push(ch);
    }
    let input = Rect::new(0, 16, 40, 4);
    let (plain, shown) = both(40, 20, |f| render_history_search_pane(f, &chat, input));
    let chosen = tinted_row(&plain);
    assert!(chosen.contains("Cargo build"), "the newest match: {chosen}");
    let receded = assert_faded_around(&plain, &shown, &chosen, &[]);
    assert_eq!(receded, 2, "the older matches above it");
}
