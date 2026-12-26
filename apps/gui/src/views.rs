//! Rendering for the app shell: sidebar, thread transcript, composer, tasks.

use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use koteli_graph::GraphScope;
use koteli_gui::model::{
    ConfirmState, DaemonModel, Nav, NoticeTone, TextBlock, Thread, ThreadStatus, ToolState,
    TranscriptItem, TurnPhase, centered_window_start, session_scope, split_text_blocks,
};
use koteli_protocol::{ChatConfirmationAction, TaskStateCategory, TaskSummary};
use koteli_shared::event::{EventLineTone, event_line_tone};
use koteli_shared::id::TaskId;

use crate::app::App;
use crate::theme;

const CONTENT_MAX_WIDTH: Pixels = px(820.);
/// Command rows the composer lists before it scrolls to the selection.
const SLASH_VISIBLE_ROWS: usize = 8;
/// Lines of tool output shown when a call is expanded.
const TOOL_PREVIEW_LINES: usize = 60;

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.model.is_connected();
        let content: AnyElement = if !connected && self.model.is_connecting() {
            render_connecting().into_any_element()
        } else if !connected && self.model.showing_manual_dialog {
            self.render_manual_dialog(cx).into_any_element()
        } else if !connected && self.model.threads.is_empty() {
            self.render_disconnected(cx).into_any_element()
        } else {
            match self.model.nav.clone() {
                Nav::Chat(_) => self.render_chat(window, cx).into_any_element(),
                Nav::TaskList => self.render_task_list(cx).into_any_element(),
                Nav::TaskDetail(task_id) => self.render_task_detail(task_id, cx).into_any_element(),
                Nav::Graph(scope) => self.render_graph(scope, window, cx).into_any_element(),
            }
        };

        let banner = self
            .model
            .connection_error
            .clone()
            .or_else(|| self.model.operation_error.clone());

        div()
            .id("koteli-root")
            .key_context("Koteli")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_new_thread))
            .on_action(cx.listener(Self::on_show_tasks))
            .on_action(cx.listener(Self::on_focus_composer))
            .on_action(cx.listener(Self::on_previous_conversation))
            .on_action(cx.listener(Self::on_next_conversation))
            .on_action(cx.listener(Self::on_open_graph))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_answer1))
            .on_action(cx.listener(Self::on_answer2))
            .on_action(cx.listener(Self::on_answer3))
            .on_action(cx.listener(Self::on_answer4))
            .flex()
            .flex_row()
            .size_full()
            .bg(theme::BG_BASE)
            .text_color(theme::TEXT_PRIMARY)
            .text_size(px(14.))
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .when_some(banner, |main, message| {
                        main.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .px(px(16.))
                                .py(px(8.))
                                .bg(theme::TINT_RED)
                                .border_b_1()
                                .border_color(theme::ACCENT_RED)
                                .text_size(px(13.))
                                .child(div().text_color(theme::ACCENT_RED).child("Error"))
                                .child(div().flex_1().min_w(px(0.)).child(message)),
                        )
                    })
                    .child(content),
            )
    }
}

impl App {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.model.is_connected();
        let current = match &self.model.nav {
            Nav::Chat(id) => id.clone(),
            _ => None,
        };
        let on_tasks = matches!(self.model.nav, Nav::TaskList | Nav::TaskDetail(_));
        let on_graph = self.model.nav == Nav::Graph(GraphScope::All);
        let project = self
            .model
            .project_root()
            .map(project_name)
            .unwrap_or_else(|| "No project".into());
        let endpoint = self
            .model
            .active_endpoint
            .as_ref()
            .map(|endpoint| format!("{}:{}", endpoint.host, endpoint.port));

        let threads = self.model.threads.iter().map(|thread| {
            let active = current.as_deref() == Some(thread.id.as_str());
            let id = thread.id.clone();
            div()
                .id(SharedString::from(format!("thread-{}", thread.id)))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |row| row.bg(theme::BG_ACTIVE))
                .hover(|style| style.bg(theme::BG_HOVER))
                .child(status_dot(thread.status()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(13.))
                        .text_color(if active {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_SECONDARY
                        })
                        .child(thread.title.clone()),
                )
                // WHY text, not only the dot's colour: a colour alone says
                // nothing to some readers, and the TUI and CLI say it in words
                // (I-049 G8); otherwise the time tells same-titled rows apart
                // (G9).
                .child(match &thread.awaiting {
                    Some(_) => div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(theme::ACCENT_ORANGE)
                        .child("awaiting you"),
                    None => div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(theme::TEXT_MUTED)
                        .child(
                            thread
                                .updated_at
                                .as_deref()
                                .and_then(koteli_gui::model::short_time)
                                .unwrap_or_default(),
                        ),
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.navigate_to(Nav::Chat(Some(id.clone())), window, cx);
                }))
        });

        div()
            .flex()
            .flex_col()
            .w(px(260.))
            .flex_shrink_0()
            .h_full()
            .bg(theme::BG_SIDEBAR)
            .border_r_1()
            .border_color(theme::BORDER_SUBTLE)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::BOLD)
                            .child("koteli"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::TEXT_SECONDARY)
                            .truncate()
                            .child(project),
                    ),
            )
            .child(
                div().px(px(10.)).pb(px(8.)).child(
                    div()
                        .id("new-thread")
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme::BORDER)
                        .cursor_pointer()
                        .when(current.is_none() && !on_tasks, |button| {
                            button.bg(theme::BG_ACTIVE)
                        })
                        .hover(|style| style.bg(theme::BG_HOVER))
                        .child(div().text_size(px(13.)).child("+  New session"))
                        .child(shortcut_hint("Ctrl N"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.navigate_to(Nav::Chat(None), window, cx);
                        })),
                ),
            )
            .child(section_label("Sessions"))
            .child(
                div()
                    .id("thread-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(1.))
                    .px(px(8.))
                    .overflow_y_scroll()
                    .when(self.model.threads.is_empty(), |list| {
                        list.child(
                            div()
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(12.))
                                .text_color(theme::TEXT_MUTED)
                                .child("No sessions yet"),
                        )
                    })
                    .children(threads),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(8.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(theme::BORDER_SUBTLE)
                    .child(
                        div()
                            .id("nav-tasks")
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(on_tasks, |row| row.bg(theme::BG_ACTIVE))
                            .hover(|style| style.bg(theme::BG_HOVER))
                            .child(div().text_size(px(13.)).child("Background tasks"))
                            .child(count_badge(self.model.tasks.len()))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.navigate_to(Nav::TaskList, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("nav-graph")
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(on_graph, |row| row.bg(theme::BG_ACTIVE))
                            .hover(|style| style.bg(theme::BG_HOVER))
                            .child(div().text_size(px(13.)).child("Agent graph"))
                            .child(count_badge(self.model.graph.nodes.len()))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.navigate_to(Nav::Graph(GraphScope::All), window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("connection-status")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .when(!connected, |row| {
                                row.cursor_pointer()
                                    .hover(|style| style.bg(theme::BG_HOVER))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.connect(cx);
                                    }))
                            })
                            .child(div().size(px(8.)).rounded_full().bg(if connected {
                                theme::ACCENT_GREEN
                            } else if self.model.is_connecting() {
                                theme::ACCENT_ORANGE
                            } else {
                                theme::ACCENT_RED
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme::TEXT_SECONDARY)
                                    .child(match (connected, endpoint) {
                                        // WHY the name: a remote is chosen by name
                                        // (`--daemon`), so the status says which one.
                                        (true, Some(endpoint)) => match &self.model.remote {
                                            Some(name) => {
                                                format!("Connected · {name} ({endpoint})")
                                            }
                                            None => format!("Connected · {endpoint}"),
                                        },
                                        (true, None) => "Connected".into(),
                                        _ if self.model.is_connecting() => "Connecting…".into(),
                                        _ => "Not connected · click to retry".into(),
                                    }),
                            ),
                    )
                    .when_some(
                        (!connected && !self.model.is_connecting())
                            .then(|| self.model.disconnect_reason.clone())
                            .flatten(),
                        |column, reason| {
                            column.child(
                                div()
                                    .id("disconnect-reason")
                                    .px(px(10.))
                                    .pb(px(6.))
                                    .text_size(px(11.))
                                    .text_color(theme::TEXT_MUTED)
                                    // WHY clamped: a discovery report names every
                                    // endpoint it tried; the advice ends it.
                                    .line_clamp(4)
                                    .child(reason),
                            )
                        },
                    )
                    // I-088 S2: what new turns run on, or, with no model set
                    // up, the daemon's line saying how to set one up.
                    .when_some(
                        connected
                            .then(|| self.model.shown_model())
                            .and_then(|shown| match shown {
                                DaemonModel::Named(name) => {
                                    Some((format!("Model · {name}"), theme::TEXT_MUTED))
                                }
                                DaemonModel::NotSetUp(line) => Some((line, theme::ACCENT_ORANGE)),
                                DaemonModel::Unknown => None,
                            }),
                        |column, (text, color)| {
                            column.child(
                                div()
                                    .id("model-status")
                                    .px(px(10.))
                                    .pb(px(6.))
                                    .text_size(px(11.))
                                    .text_color(color)
                                    .child(text),
                            )
                        },
                    ),
            )
    }

    fn render_chat(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let thread = self.model.current_thread();
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(48.))
            .flex_shrink_0()
            .px(px(20.))
            .border_b_1()
            .border_color(theme::BORDER_SUBTLE)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(thread.map_or_else(|| "New session".to_string(), |t| t.title.clone())),
            )
            .when_some(thread, |header, thread| {
                header.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .when_some(thread.context_percent, |row, percent| {
                            row.child(
                                div()
                                    .text_color(theme::ACCENT_ORANGE)
                                    .child(format!("Context {percent}% full")),
                            )
                        })
                        .when(thread.tokens > 0, |row| {
                            row.child(format!("{} tokens", compact_count(thread.tokens)))
                        })
                        .child(status_chip(thread.status()))
                        .child(agent_chip(thread.profile.as_deref()))
                        .when_some(session_scope(&thread.id), |row, scope| {
                            row.child(
                                button("thread-graph", "Graph", ButtonKind::Secondary).on_click(
                                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.navigate_to(Nav::Graph(scope), window, cx);
                                    }),
                                ),
                            )
                        }),
                )
            });

        let body: AnyElement = match thread {
            Some(thread) => self.render_transcript(thread, cx).into_any_element(),
            None => self.render_empty_thread().into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(body)
            .child(self.render_composer(thread, window, cx))
    }

    fn render_empty_thread(&self) -> impl IntoElement {
        let hints = [
            ("Enter", "send"),
            ("Shift Enter", "new line"),
            ("Esc", "stop a running turn"),
            ("Ctrl N", "new session"),
            ("Ctrl T", "background tasks"),
            ("/agent", "switch the agent profile"),
            ("/model", "choose the model (provider/model)"),
            ("/help", "show slash commands"),
        ];
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .px(px(24.))
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("What should koteli do?"),
            )
            .child(
                div()
                    .max_w(px(480.))
                    .text_center()
                    .text_color(theme::TEXT_SECONDARY)
                    .child(
                        "The agent runs in the daemon against this project. It reads and edits \
                         files and asks before anything destructive.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(8.))
                    .children(hints.into_iter().map(|(keys, label)| {
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .w(px(96.))
                                    .flex()
                                    .justify_end()
                                    .child(shortcut_hint(keys)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::TEXT_SECONDARY)
                                    .child(label),
                            )
                    })),
            )
    }

    fn render_transcript(&self, thread: &Thread, cx: &mut Context<Self>) -> impl IntoElement {
        let last = thread.items.len().saturating_sub(1);
        let items = thread
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                self.render_item(index, item, index == last && thread.can_retry(), cx)
            })
            .collect::<Vec<_>>();
        let working = match &thread.turn {
            TurnPhase::Idle => None,
            TurnPhase::Starting => Some("Starting…"),
            TurnPhase::Running { .. } => Some("Working…"),
            TurnPhase::Stopping { .. } => Some("Stopping…"),
        };

        div()
            .id("transcript")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.transcript_scroll)
            .child(
                div().flex().flex_row().justify_center().px(px(24.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(CONTENT_MAX_WIDTH)
                        .gap(px(14.))
                        .py(px(20.))
                        .children(items)
                        .when_some(working, |column, label| {
                            column.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::TEXT_SECONDARY)
                                    .child(label)
                                    .with_animation(
                                        "working",
                                        Animation::new(Duration::from_millis(1400))
                                            .repeat()
                                            .with_easing(pulsating_between(0.35, 1.0)),
                                        |label, delta| label.opacity(delta),
                                    ),
                            )
                        }),
                ),
            )
    }

    fn render_item(
        &self,
        index: usize,
        item: &TranscriptItem,
        offer_retry: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            TranscriptItem::User { text, from } => div()
                .flex()
                .flex_row()
                .justify_end()
                .child(
                    div()
                        .max_w(relative(0.85))
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(12.))
                        .bg(theme::BG_USER)
                        .line_height(px(22.))
                        .child(koteli_gui::model::user_bubble_text(text, from.as_deref())),
                )
                .into_any_element(),
            TranscriptItem::Assistant { text } => {
                let copy = text.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(
                        split_text_blocks(text).into_iter().enumerate().map(
                            |(block_index, block)| render_block(index, block_index, block, cx),
                        ),
                    )
                    .child(div().flex().flex_row().child(
                        text_button(SharedString::from(format!("copy-{index}")), "Copy").on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.copy_text(copy.clone(), cx);
                            }),
                        ),
                    ))
                    .into_any_element()
            }
            TranscriptItem::Reasoning {
                text,
                duration_ms,
                expanded,
            } => {
                let label = match duration_ms {
                    None => "Thinking…".to_string(),
                    Some(0) => "Thought".to_string(),
                    Some(ms) => format!("Thought for {:.1}s", *ms as f64 / 1000.0),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("reasoning-{index}")))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(theme::TEXT_SECONDARY)
                            .hover(|style| style.text_color(theme::TEXT_PRIMARY))
                            .child(if *expanded { "▾" } else { "▸" })
                            .child(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.toggle_item(index, cx);
                            })),
                    )
                    .when(*expanded, |block| {
                        block.child(
                            div()
                                .pl(px(12.))
                                .border_l_2()
                                .border_color(theme::BORDER)
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(theme::TEXT_SECONDARY)
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }
            TranscriptItem::Tool { .. } => render_tool(index, item, cx),
            TranscriptItem::Confirm {
                id,
                name,
                details,
                state,
                answers,
                accepts_text,
            } => render_confirm(id, name, details, state, answers, *accepts_text, cx),
            TranscriptItem::Notice { tone, text } => {
                let (color, tint) = match tone {
                    NoticeTone::Info => (theme::TEXT_SECONDARY, theme::BG_SURFACE),
                    NoticeTone::Warning => (theme::ACCENT_ORANGE, theme::TINT_ORANGE),
                    NoticeTone::Error => (theme::ACCENT_RED, theme::TINT_RED),
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(tint)
                    .text_size(px(13.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_color(color)
                            .child(text.clone()),
                    )
                    .when(offer_retry, |row| {
                        row.child(
                            button("retry-turn", "Retry", ButtonKind::Secondary).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.retry_turn(cx)),
                            ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_composer(
        &self,
        thread: Option<&Thread>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.composer.focus_handle(cx).is_focused(window);
        let busy = thread.is_some_and(Thread::is_busy);
        // WHY Send while busy: an open question takes its answer from here.
        let answering = thread.and_then(Thread::open_text_prompt).is_some();
        let can_send = self.model.is_connected() && !self.composer.read(cx).is_empty();
        let action = if busy && !answering {
            button("composer-stop", "Stop", ButtonKind::Danger)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_turn(cx)))
        } else {
            button(
                "composer-send",
                "Send",
                if can_send {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Disabled
                },
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send_prompt(window, cx)))
        };
        let agent = self.model.active_profile(thread);
        let suggestions = self.command_suggestions.clone();
        let selected = self
            .command_selection
            .min(suggestions.len().saturating_sub(1));
        let list_start = centered_window_start(suggestions.len(), selected, SLASH_VISIBLE_ROWS);
        let suggestion_count = suggestions.len();
        let hidden_rows = suggestion_count > SLASH_VISIBLE_ROWS;
        let hint = if let Some(hint) = self.model.disconnected_hint() {
            hint
        } else if busy {
            "Esc stops the turn".to_string()
        } else if !suggestions.is_empty() {
            "↑↓ select · Tab complete · Enter run".to_string()
        } else {
            let unattended = self.model.unattended_label(thread);
            format!(
                "Agent: {agent} · Unattended: {unattended} · Enter to send · Shift Enter for a new line"
            )
        };
        let notice = self.model.composer_notice.clone();

        div()
            .flex()
            .flex_row()
            .justify_center()
            .flex_shrink_0()
            .px(px(24.))
            .pb(px(18.))
            .pt(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .w_full()
                    .max_w(CONTENT_MAX_WIDTH)
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .bg(theme::BG_SURFACE)
                    .border_1()
                    .border_color(if focused {
                        theme::FOCUS_RING
                    } else {
                        theme::BORDER
                    })
                    .when(!suggestions.is_empty(), |column| {
                        column.child(
                            div()
                                .id("slash-suggestions")
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme::BORDER_SUBTLE)
                                .bg(theme::BG_SIDEBAR)
                                .overflow_hidden()
                                .children(
                                    suggestions
                                        .into_iter()
                                        .enumerate()
                                        .skip(list_start)
                                        .take(SLASH_VISIBLE_ROWS)
                                        .map(|(index, suggestion)| {
                                            let selected = index == selected;
                                            let input = suggestion.input.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "slash-{}",
                                                    suggestion.input
                                                )))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(12.))
                                                .px(px(10.))
                                                .py(px(6.))
                                                .cursor_pointer()
                                                .when(selected, |row| row.bg(theme::BG_ACTIVE))
                                                .hover(|style| style.bg(theme::BG_HOVER))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font_family(theme::MONO_FONT)
                                                        .text_size(px(12.))
                                                        .text_color(if selected {
                                                            theme::ACCENT_BLUE
                                                        } else {
                                                            theme::TEXT_PRIMARY
                                                        })
                                                        .child(suggestion.input),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w(px(0.))
                                                        .truncate()
                                                        .text_size(px(12.))
                                                        .text_color(theme::TEXT_MUTED)
                                                        .child(suggestion.description),
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _: &ClickEvent, window, cx| {
                                                        this.complete_command(
                                                            input.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                        }),
                                )
                                .when(hidden_rows, |list| {
                                    list.child(
                                        div()
                                            .px(px(10.))
                                            .py(px(3.))
                                            .text_size(px(11.))
                                            .text_color(theme::TEXT_MUTED)
                                            .child(format!(
                                                "{} of {} · scroll with ↑↓",
                                                selected + 1,
                                                suggestion_count
                                            )),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("composer-input")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(self.composer.clone()),
                    )
                    .when_some(notice, |column, notice| {
                        column.child(render_composer_notice(&notice))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                // WHY bounded: a hint that says what to do is
                                // a sentence, which wraps in a narrow window
                                // instead of pushing the button out.
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .text_color(theme::TEXT_MUTED)
                                    .child(hint),
                            )
                            .child(div().flex_shrink_0().child(action)),
                    ),
            )
    }

    fn render_task_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Child tasks follow their parent, indented (ADR-0012).
        let rows = koteli_protocol::task_tree(&self.model.tasks)
            .into_iter()
            .map(|(depth, task)| render_task_row(task, depth, cx))
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(page_header(
                "Background tasks",
                Some(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.))
                        .child(button("refresh-tasks", "Refresh", ButtonKind::Secondary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.refresh_tasks(cx)),
                        ))
                        .into_any_element(),
                ),
            ))
            .child(
                div()
                    .id("task-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .when(self.model.tasks.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(24.))
                                .text_color(theme::TEXT_SECONDARY)
                                .child("No tasks yet. Tasks are created by agents: ask for the work in a session, and its agent delegates it here."),
                        )
                    })
                    .children(rows),
            )
    }

    fn render_task_detail(&self, task_id: TaskId, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.model.current_task().cloned();
        let events = self.model.recent_events(50);
        let thinking = self.model.is_thinking();

        let back = button("task-back", "← Tasks", ButtonKind::Secondary).on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| this.navigate_to(Nav::TaskList, window, cx),
        ));
        let Some(task) = task else {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(div().p(px(16.)).child(back))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme::TEXT_SECONDARY)
                        .child("Task not found"),
                );
        };

        let log: AnyElement = if self.model.show_terminal {
            div()
                .id("event-log")
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .gap(px(4.))
                .px(px(20.))
                .py(px(12.))
                .overflow_y_scroll()
                .font_family(theme::MONO_FONT)
                .text_size(px(12.))
                .when(thinking, |log| {
                    log.child(
                        div()
                            .text_color(theme::ACCENT_ORANGE)
                            .child("Agent thinking…"),
                    )
                })
                .children(
                    events
                        .into_iter()
                        .map(|line| div().text_color(event_color(&line)).child(line)),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(13.))
                .child("Run koteli-gui with --verbose (-v) to show the event log")
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .px(px(20.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(theme::BORDER_SUBTLE)
                    .child(back)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(task.description.clone()),
                    )
                    .child(state_badge(&task.state))
                    .child(
                        button("task-graph", "Graph", ButtonKind::Secondary).on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.navigate_to(Nav::Graph(GraphScope::Task(task_id)), window, cx);
                            },
                        )),
                    )
                    .child(
                        button("task-retry", "Retry", ButtonKind::Secondary).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.retry_task(task_id, cx),
                        )),
                    )
                    .child(
                        button("task-cancel", "Cancel", ButtonKind::Danger).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.cancel_task(task_id, cx),
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(24.))
                    .px(px(20.))
                    .py(px(8.))
                    .bg(theme::BG_SIDEBAR)
                    .text_size(px(12.))
                    .text_color(theme::TEXT_SECONDARY)
                    .child(format!("Kind: {}", task.kind))
                    .child(format!("Created: {}", task.created_at))
                    .child(format!("Risk: {}", task.risk_label()))
                    .child(format!("Verification: {}", task.verification_line()))
                    .child(div().font_family(theme::MONO_FONT).child(task.id.clone())),
            )
            // WHY: the system's decision, the complexity score tier routing
            // picks the model by, and any cheaper model its budget routed it
            // to, as `koteli-cli task status` shows them (ADR-0013, AO2,
            // model router, I-040).
            .when_some(task.plan.as_ref(), |detail, plan| {
                detail.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(20.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(theme::BORDER_SUBTLE)
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .children(
                            koteli_gui::model::plan_rows(plan)
                                .into_iter()
                                .map(|row| div().truncate().child(row)),
                        ),
                )
            })
            // WHY: the system's evidence, as `koteli-cli task status` shows
            // it (ADR-0013, AO5).
            .when(!task.checks.is_empty(), |detail| {
                detail.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(20.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(theme::BORDER_SUBTLE)
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .children(task.checks.iter().map(|check| {
                            div()
                                .truncate()
                                .child(format!("{}: {}", check.name, check.line()))
                        })),
                )
            })
            // WHY: where the task's time went, as `koteli-cli task status`
            // shows it (ADR-0014, S1).
            .when_some(task.timing.as_ref(), |detail, timing| {
                detail.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(20.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(theme::BORDER_SUBTLE)
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .children(timing.rows().into_iter().map(|(field, value)| {
                            div().truncate().child(format!("{field}: {value}"))
                        })),
                )
            })
            .child(log)
    }

    fn render_disconnected(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let card = card()
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("The koteli daemon is not running"),
            )
            .child(
                div()
                    .text_color(theme::TEXT_SECONDARY)
                    .child("Start it in your project, then retry:"),
            )
            .child(code_line("kotelid"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(
                        button("retry-connect", "Retry", ButtonKind::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.connect(cx))),
                    )
                    .child(
                        button("manual-connect", "Connect manually", ButtonKind::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_manual_dialog(window, cx);
                            })),
                    ),
            );
        centered(card)
    }

    fn render_manual_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let card = card()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Connect manually"),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::TEXT_SECONDARY)
                    .child("Enter a daemon port, or the path to its endpoint file. Tab switches fields; Esc goes back."),
            )
            .child(input_box("Port", &self.manual_port))
            .child(input_box("Endpoint file", &self.manual_path))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .child(button("manual-back", "Back", ButtonKind::Secondary).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_manual_dialog(cx)),
                    ))
                    .child(button("manual-go", "Connect", ButtonKind::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.connect_manual(cx)),
                    )),
            );
        centered(card)
    }
}

fn render_tool(index: usize, item: &TranscriptItem, cx: &mut Context<App>) -> AnyElement {
    let TranscriptItem::Tool {
        name,
        summary,
        state,
        output,
        progress,
        expanded,
        ..
    } = item
    else {
        return div().into_any_element();
    };
    let (state, expanded) = (*state, *expanded);
    let (glyph, color) = match state {
        ToolState::Running => ("●", theme::ACCENT_BLUE),
        ToolState::Succeeded => ("✓", theme::ACCENT_GREEN),
        ToolState::Failed => ("✕", theme::ACCENT_RED),
    };
    let preview: String = output
        .lines()
        .take(TOOL_PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let hidden = output.lines().count().saturating_sub(TOOL_PREVIEW_LINES);
    let has_body = !output.is_empty();

    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(if state == ToolState::Failed {
            theme::ACCENT_RED
        } else {
            theme::BORDER_SUBTLE
        })
        .bg(theme::BG_SIDEBAR)
        .overflow_hidden()
        .child(
            div()
                .id(SharedString::from(format!("tool-{index}")))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .when(has_body, |row| {
                    row.cursor_pointer()
                        .hover(|style| style.bg(theme::BG_HOVER))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.toggle_item(index, cx);
                        }))
                })
                .child(div().w(px(14.)).text_color(color).child(glyph))
                .child(
                    div()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .child(summary.to_string()),
                )
                .when(has_body, |row| {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::TEXT_MUTED)
                            .child(if expanded { "Hide" } else { "Show" }),
                    )
                }),
        )
        .when(
            state == ToolState::Running && !progress.is_empty(),
            |card| {
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .px(px(34.))
                        .pb(px(8.))
                        .text_size(px(12.))
                        .text_color(theme::TEXT_SECONDARY)
                        .children(
                            progress
                                .iter()
                                .rev()
                                .take(3)
                                .rev()
                                .map(|line| div().truncate().child(line.clone())),
                        ),
                )
            },
        )
        .when(expanded && has_body, |card| {
            card.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .bg(theme::BG_CODE)
                    .border_t_1()
                    .border_color(theme::BORDER_SUBTLE)
                    .font_family(theme::MONO_FONT)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(if state == ToolState::Failed {
                        theme::ACCENT_RED
                    } else {
                        theme::TEXT_SECONDARY
                    })
                    .child(preview)
                    .when(hidden > 0, |body| {
                        body.child(
                            div()
                                .pt(px(6.))
                                .text_color(theme::TEXT_MUTED)
                                .child(format!("… {hidden} more lines")),
                        )
                    }),
            )
        })
        .into_any_element()
}

fn render_confirm(
    id: &str,
    name: &str,
    details: &str,
    state: &ConfirmState,
    answers: &[koteli_protocol::PromptAnswer],
    accepts_text: bool,
    cx: &mut Context<App>,
) -> AnyElement {
    let footer: AnyElement = match state {
        ConfirmState::Pending => {
            let buttons = answers.iter().enumerate().fold(
                div().flex().flex_row().flex_wrap().gap(px(8.)),
                |row, (index, answer)| {
                    let kind = match answer {
                        koteli_protocol::PromptAnswer::Deny => ButtonKind::Danger,
                        _ if index == 0 => ButtonKind::Primary,
                        _ => ButtonKind::Secondary,
                    };
                    // WHY the key in the label: `Alt+1`… answers without a
                    // mouse, and the card says which key is which (I-049 G7).
                    let label = match index {
                        0..=3 => format!(
                            "{}  Alt+{}",
                            koteli_gui::model::answer_label(*answer),
                            index + 1
                        ),
                        _ => koteli_gui::model::answer_label(*answer).to_owned(),
                    };
                    row.child(confirm_button(id, label, kind, answer.action(), cx))
                },
            );
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(buttons)
                .when(accepts_text, |footer| {
                    footer.child(status_text(
                        koteli_gui::model::TEXT_ANSWER_HINT.into(),
                        theme::TEXT_SECONDARY,
                    ))
                })
                .into_any_element()
        }
        ConfirmState::Sending(label) => status_text(format!("{label}…"), theme::TEXT_SECONDARY),
        ConfirmState::Answered(label) => status_text(label.clone(), theme::ACCENT_GREEN),
        ConfirmState::Expired => {
            status_text("No longer waiting for an answer".into(), theme::TEXT_MUTED)
        }
    };
    let pending = matches!(state, ConfirmState::Pending);

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(if pending {
            theme::ACCENT_ORANGE
        } else {
            theme::BORDER_SUBTLE
        })
        .bg(if pending {
            theme::TINT_ORANGE
        } else {
            theme::BG_SIDEBAR
        })
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(6.))
                .text_size(px(13.))
                .child(
                    div()
                        .text_color(theme::ACCENT_ORANGE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Approval needed"),
                )
                .child(div().font_family(theme::MONO_FONT).child(name.to_string())),
        )
        .when(!details.is_empty(), |card| {
            card.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(theme::BG_CODE)
                    .font_family(theme::MONO_FONT)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(details.to_string()),
            )
        })
        .child(footer)
        .into_any_element()
}

fn confirm_button(
    id: &str,
    label: String,
    kind: ButtonKind,
    action: ChatConfirmationAction,
    cx: &mut Context<App>,
) -> Stateful<Div> {
    let confirmation_id = id.to_string();
    button(
        SharedString::from(format!("confirm-{id}-{label}")),
        label,
        kind,
    )
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.answer_confirmation(confirmation_id.clone(), action.clone(), cx);
    }))
}

fn render_block(
    item_index: usize,
    block_index: usize,
    block: TextBlock,
    cx: &mut Context<App>,
) -> AnyElement {
    match block {
        TextBlock::Prose(text) => div().line_height(px(23.)).child(text).into_any_element(),
        TextBlock::Code { lang, code } => {
            let copy = code.clone();
            div()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::BORDER_SUBTLE)
                .bg(theme::BG_CODE)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .px(px(12.))
                        .py(px(4.))
                        .border_b_1()
                        .border_color(theme::BORDER_SUBTLE)
                        .text_size(px(12.))
                        .text_color(theme::TEXT_MUTED)
                        .child(if lang.is_empty() {
                            "code".to_string()
                        } else {
                            lang
                        })
                        .child(
                            text_button(
                                SharedString::from(format!("code-{item_index}-{block_index}")),
                                "Copy",
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.copy_text(copy.clone(), cx);
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .font_family(theme::MONO_FONT)
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .child(code),
                )
                .into_any_element()
        }
    }
}

fn render_task_row(task: &TaskSummary, depth: usize, cx: &mut Context<App>) -> Stateful<Div> {
    let task_id = task.id.clone();
    let description = if depth == 0 {
        task.description.clone()
    } else {
        format!("└ {}", task.description)
    };
    div()
        .id(SharedString::from(format!("task-{}", task.id)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .pl(px(20. + 20. * depth as f32))
        .pr(px(20.))
        .py(px(10.))
        .border_b_1()
        .border_color(theme::BORDER_SUBTLE)
        .cursor_pointer()
        .hover(|style| style.bg(theme::BG_HOVER))
        .child(div().flex_shrink_0().child(state_badge(&task.state)))
        // WHY a floor: the fixed columns used to leave the description a few
        // characters at a normal window width (I-049 G3).
        .child(div().flex_1().min_w(px(140.)).truncate().child(description))
        .child(
            div()
                .w(px(70.))
                .flex_shrink_0()
                .text_size(px(12.))
                .text_color(theme::TEXT_MUTED)
                .child(task.session_label()),
        )
        .child(
            div()
                .w(px(76.))
                .flex_shrink_0()
                .truncate()
                .text_size(px(12.))
                .text_color(theme::TEXT_SECONDARY)
                .child(task.kind.clone()),
        )
        .child(
            div()
                .w(px(76.))
                .flex_shrink_0()
                .truncate()
                .text_size(px(12.))
                .text_color(theme::TEXT_SECONDARY)
                .child(task.verification_label().to_owned()),
        )
        // WHY short and labelled: the raw RFC 3339 value ran off the row
        // (I-049 G4); the daemon writes UTC.
        .child(
            div()
                .w(px(108.))
                .flex_shrink_0()
                .text_size(px(12.))
                .text_color(theme::TEXT_MUTED)
                .child(
                    koteli_gui::model::short_time(&task.created_at)
                        .map(|time| format!("{time} UTC"))
                        .unwrap_or_else(|| task.created_at.clone()),
                ),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            if let Ok(id) = task_id.parse::<TaskId>() {
                this.navigate_to(Nav::TaskDetail(id), window, cx);
            }
        }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    Primary,
    Secondary,
    Danger,
    Disabled,
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(14.))
        .py(px(6.))
        .min_w(px(64.))
        .rounded(px(7.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into());
    match kind {
        ButtonKind::Primary => base
            .bg(theme::ACCENT_BLUE)
            .text_color(theme::TEXT_ON_ACCENT)
            .cursor_pointer()
            .hover(|style| style.opacity(0.85)),
        ButtonKind::Secondary => base
            .border_1()
            .border_color(theme::BORDER)
            .cursor_pointer()
            .hover(|style| style.bg(theme::BG_HOVER)),
        ButtonKind::Danger => base
            .border_1()
            .border_color(theme::ACCENT_RED)
            .text_color(theme::ACCENT_RED)
            .cursor_pointer()
            .hover(|style| style.bg(theme::TINT_RED)),
        ButtonKind::Disabled => base.bg(theme::BG_ACTIVE).text_color(theme::TEXT_MUTED),
    }
}

pub(crate) fn text_button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(4.))
        .rounded(px(4.))
        .text_size(px(12.))
        .text_color(theme::TEXT_MUTED)
        .cursor_pointer()
        .hover(|style| style.text_color(theme::TEXT_PRIMARY))
        .child(label)
}

fn status_text(text: String, color: Rgba) -> AnyElement {
    div()
        .text_size(px(13.))
        .text_color(color)
        .child(text)
        .into_any_element()
}

fn agent_chip(profile: Option<&str>) -> impl IntoElement {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(theme::BG_ACTIVE)
        .text_color(theme::TEXT_SECONDARY)
        .child(format!("Agent · {}", profile.unwrap_or("default")))
}

fn render_composer_notice(text: &str) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(theme::BG_CODE)
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(theme::TEXT_SECONDARY)
        .children(text.lines().map(|line| div().child(line.to_string())))
}

fn status_dot(status: ThreadStatus) -> impl IntoElement {
    let color = match status {
        ThreadStatus::Idle => theme::TEXT_MUTED,
        ThreadStatus::Running => theme::ACCENT_BLUE,
        ThreadStatus::NeedsApproval => theme::ACCENT_ORANGE,
        ThreadStatus::Failed => theme::ACCENT_RED,
    };
    div().flex_shrink_0().size(px(7.)).rounded_full().bg(color)
}

pub(crate) fn status_chip(status: ThreadStatus) -> impl IntoElement {
    let (label, color) = match status {
        ThreadStatus::Idle => ("Idle", theme::TEXT_MUTED),
        ThreadStatus::Running => ("Running", theme::ACCENT_BLUE),
        ThreadStatus::NeedsApproval => ("Needs approval", theme::ACCENT_ORANGE),
        ThreadStatus::Failed => ("Failed", theme::ACCENT_RED),
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(status_dot(status))
        .child(div().text_color(color).child(label))
}

fn state_badge(state: &str) -> impl IntoElement {
    let color = match TaskStateCategory::from_state(state) {
        TaskStateCategory::Active => theme::ACCENT_BLUE,
        TaskStateCategory::Succeeded => theme::ACCENT_GREEN,
        TaskStateCategory::Failed => theme::ACCENT_RED,
        TaskStateCategory::Waiting => theme::ACCENT_ORANGE,
        TaskStateCategory::Cancelled | TaskStateCategory::Unknown => theme::TEXT_SECONDARY,
    };
    div().flex_shrink_0().w(px(96.)).child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(color)
            .child(div().size(px(7.)).rounded_full().bg(color))
            .child(state.to_string()),
    )
}

fn count_badge(count: usize) -> impl IntoElement {
    div()
        .px(px(7.))
        .rounded_full()
        .bg(theme::BG_ACTIVE)
        .text_size(px(11.))
        .text_color(theme::TEXT_SECONDARY)
        .child(count.to_string())
}

fn shortcut_hint(keys: &'static str) -> impl IntoElement {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::BORDER)
        .text_size(px(11.))
        .text_color(theme::TEXT_MUTED)
        .child(keys)
}

fn section_label(label: &'static str) -> impl IntoElement {
    div()
        .px(px(18.))
        .pt(px(6.))
        .pb(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::TEXT_MUTED)
        .child(label.to_uppercase())
}

fn page_header(title: &'static str, actions: Option<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .h(px(48.))
        .flex_shrink_0()
        .px(px(20.))
        .border_b_1()
        .border_color(theme::BORDER_SUBTLE)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(actions)
}

fn input_box(label: &'static str, input: &Entity<crate::input::TextInput>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme::TEXT_SECONDARY)
                .child(label),
        )
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(theme::BG_BASE)
                .border_1()
                .border_color(theme::BORDER)
                .child(input.clone()),
        )
}

fn centered(content: impl IntoElement) -> Div {
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .px(px(24.))
        .child(content)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .w(px(440.))
        .max_w_full()
        .px(px(28.))
        .py(px(24.))
        .rounded(px(12.))
        .bg(theme::BG_SURFACE)
        .border_1()
        .border_color(theme::BORDER)
}

fn code_line(text: &'static str) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .bg(theme::BG_CODE)
        .font_family(theme::MONO_FONT)
        .text_size(px(13.))
        .child(text)
}

fn render_connecting() -> impl IntoElement {
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(theme::TEXT_SECONDARY)
        .child("Connecting to the daemon…")
}

fn event_color(event: &str) -> Rgba {
    match event_line_tone(event) {
        EventLineTone::Success => theme::ACCENT_GREEN,
        EventLineTone::Failure => theme::ACCENT_RED,
        EventLineTone::Thinking | EventLineTone::Attention => theme::ACCENT_ORANGE,
        EventLineTone::Progress => theme::ACCENT_BLUE,
        EventLineTone::Neutral => theme::TEXT_SECONDARY,
    }
}

fn project_name(root: &str) -> String {
    root.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(root)
        .to_string()
}

fn compact_count(value: u64) -> String {
    match value {
        0..=999 => value.to_string(),
        1_000..=999_999 => format!("{:.1}k", value as f64 / 1_000.0),
        _ => format!("{:.1}M", value as f64 / 1_000_000.0),
    }
}
