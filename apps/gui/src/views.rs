use gpui::*;
use kxai_shared::id::TaskId;
use kxai_shared::protocol::TaskSummary;

use crate::app::{App, FormField, ManualField, Nav};
use crate::theme;

fn is_printable(key: &str) -> bool {
    key.len() == 1 && !key.is_empty()
}

pub fn render_task_list(tasks: &[TaskSummary], app_view: &WeakEntity<App>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(render_header("Tasks", app_view))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(render_table_header())
                .children(tasks.iter().map(|task| render_task_row(task, app_view)))
                .id("task-list-scroll")
                .overflow_y_scroll(),
        )
}

fn render_header(title: &'static str, app_view: &WeakEntity<App>) -> impl IntoElement {
    let app = app_view.clone();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(16.))
        .py(px(12.))
        .child(
            div()
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::TEXT_PRIMARY)
                .child(title),
        )
        .child(
            div()
                .px(px(12.))
                .py(px(6.))
                .bg(theme::ACCENT_BLUE)
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| StyleRefinement {
                    background: Some(theme::BG_HOVER.into()),
                    ..style
                })
                .child(
                    div()
                        .text_color(theme::TEXT_PRIMARY)
                        .text_size(px(13.))
                        .child("+ New Task"),
                )
                .id("new-task-btn")
                .on_click(
                    move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                        app.update(cx, |app, cx| {
                            app.navigate_to(Nav::SubmitTask, cx);
                        })
                        .ok();
                    },
                ),
        )
}

fn render_table_header() -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .px(px(16.))
        .py(px(8.))
        .bg(theme::BG_SURFACE)
        .border_b_1()
        .border_color(theme::BORDER)
        .gap(px(16.))
        .child(
            div()
                .w(px(120.))
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child("ID"),
        )
        .child(
            div()
                .flex_1()
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child("Description"),
        )
        .child(
            div()
                .w(px(80.))
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child("Kind"),
        )
        .child(
            div()
                .w(px(80.))
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child("State"),
        )
        .child(
            div()
                .w(px(140.))
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child("Created"),
        )
}

fn render_task_row(task: &TaskSummary, app_view: &WeakEntity<App>) -> impl IntoElement {
    let app = app_view.clone();
    let task_id_str = task.id.clone();
    let desc = task.description.clone();
    let kind = task.kind.clone();
    let state = task.state.clone();
    let created = task.created_at.clone();

    div()
        .flex()
        .flex_row()
        .items_center()
        .px(px(16.))
        .py(px(10.))
        .bg(theme::BG_BASE)
        .hover(|style| StyleRefinement {
            background: Some(theme::BG_HOVER.into()),
            ..style
        })
        .cursor_pointer()
        .border_b_1()
        .border_color(theme::BORDER)
        .gap(px(16.))
        .child(
            div()
                .w(px(120.))
                .text_color(theme::TEXT_MUTED)
                .text_size(px(12.))
                .child(task_id_str.clone()),
        )
        .child(
            div()
                .flex_1()
                .text_color(theme::TEXT_PRIMARY)
                .text_size(px(13.))
                .child(desc),
        )
        .child(
            div()
                .w(px(80.))
                .text_color(theme::TEXT_SECONDARY)
                .text_size(px(12.))
                .child(kind),
        )
        .child(render_state_badge(&state))
        .child(
            div()
                .w(px(140.))
                .text_color(theme::TEXT_MUTED)
                .text_size(px(12.))
                .child(created),
        )
        .id(SharedString::from(task_id_str.clone()))
        .on_click(
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                if let Ok(tid) = task_id_str.parse::<TaskId>() {
                    app.update(cx, |app, cx| {
                        app.select_task(tid, cx);
                    })
                    .ok();
                }
            },
        )
}

pub fn render_state_badge(state: &str) -> impl IntoElement {
    let color = match state {
        "running" | "in_progress" => theme::ACCENT_BLUE,
        "completed" | "success" => theme::ACCENT_GREEN,
        "failed" => theme::ACCENT_RED,
        "queued" | "pending" => theme::ACCENT_ORANGE,
        "cancelled" => theme::TEXT_MUTED,
        _ => theme::TEXT_SECONDARY,
    };

    div().w(px(80.)).child(
        div().px(px(6.)).py(px(2.)).bg(color).rounded(px(4.)).child(
            div()
                .text_size(px(11.))
                .text_color(theme::TEXT_PRIMARY)
                .font_weight(FontWeight::MEDIUM)
                .child(state.to_string()),
        ),
    )
}

fn event_color(event: &str) -> gpui::Rgba {
    if event.starts_with('✅') || event.starts_with('✔') {
        theme::ACCENT_GREEN
    } else if event.starts_with('❌') || event.starts_with('✘') {
        theme::ACCENT_RED
    } else if event.starts_with('🧠') {
        theme::ACCENT_ORANGE
    } else if event.starts_with('▶') || event.starts_with('📋') || event.starts_with('🤖') || event.starts_with('🔨') {
        theme::ACCENT_BLUE
    } else if event.starts_with('⚠') || event.starts_with('📝') || event.starts_with('⏳') {
        theme::ACCENT_ORANGE
    } else {
        theme::TEXT_SECONDARY
    }
}

fn event_bg(_event: &str) -> gpui::Rgba {
    theme::BG_SURFACE
}

pub fn render_task_detail(
    task: Option<TaskSummary>,
    events: &[String],
    task_id: TaskId,
    thinking: bool,
    show_terminal: bool,
    app_view: &WeakEntity<App>,
) -> impl IntoElement {
    let app_back = app_view.clone();
    let app_cancel = app_view.clone();
    let app_retry = app_view.clone();

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .px(px(16.))
        .py(px(12.))
        .gap(px(12.))
        .child(
            div()
                .px(px(10.))
                .py(px(5.))
                .bg(theme::BG_SURFACE)
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| StyleRefinement {
                    background: Some(theme::BG_HOVER.into()),
                    ..style
                })
                .child(
                    div()
                        .text_color(theme::TEXT_PRIMARY)
                        .text_size(px(13.))
                        .child("← Back"),
                )
                .id("back-btn")
                .on_click(
                    move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                        app_back
                            .update(cx, |app, cx| {
                                app.navigate_to(Nav::TaskList, cx);
                            })
                            .ok();
                    },
                ),
        );

    let body = match task {
        Some(task) => {
            let desc = task.description.clone();
            let kind = task.kind.clone();
            let id_str = task.id.clone();
            let created = task.created_at.clone();
            let state_badge = render_state_badge(&task.state);

            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::TEXT_PRIMARY)
                                .child(desc),
                        )
                        .child(state_badge)
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .px(px(10.))
                                        .py(px(5.))
                                        .bg(theme::ACCENT_RED)
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|style| StyleRefinement {
                                            background: Some(theme::BG_HOVER.into()),
                                            ..style
                                        })
                                        .child(
                                            div()
                                                .text_color(theme::TEXT_PRIMARY)
                                                .text_size(px(13.))
                                                .child("Cancel"),
                                        )
                                        .id("cancel-btn")
                                        .on_click(
                                            move |_event: &ClickEvent,
                                                  _window: &mut Window,
                                                  cx: &mut gpui::App| {
                                                app_cancel.update(cx, |app, cx| {
                                                    app.cancel_task(task_id, cx);
                                                })
                                                .ok();
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(10.))
                                        .py(px(5.))
                                        .bg(theme::ACCENT_ORANGE)
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|style| StyleRefinement {
                                            background: Some(theme::BG_HOVER.into()),
                                            ..style
                                        })
                                        .child(
                                            div()
                                                .text_color(theme::TEXT_PRIMARY)
                                                .text_size(px(13.))
                                                .child("Retry"),
                                        )
                                        .id("retry-btn")
                                        .on_click(
                                            move |_event: &ClickEvent,
                                                  _window: &mut Window,
                                                  cx: &mut gpui::App| {
                                                app_retry.update(cx, |app, cx| {
                                                    app.retry_task(task_id, cx);
                                                })
                                                .ok();
                                            },
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .px(px(16.))
                        .py(px(8.))
                        .bg(theme::BG_SURFACE)
                        .gap(px(32.))
                        .child(
                            div()
                                .text_color(theme::TEXT_SECONDARY)
                                .text_size(px(12.))
                                .child(format!("Kind: {kind}")),
                        )
                        .child(
                            div()
                                .text_color(theme::TEXT_SECONDARY)
                                .text_size(px(12.))
                                .child(format!("ID: {id_str}")),
                        )
                        .child(
                            div()
                                .text_color(theme::TEXT_SECONDARY)
                                .text_size(px(12.))
                                .child(format!("Created: {created}")),
                        ),
                )
                .child(if show_terminal {
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .px(px(16.))
                        .py(px(8.))
                        .gap(px(4.))
                        .children({
                            let mut event_children: Vec<gpui::AnyElement> = Vec::new();
                            if thinking {
                                event_children.push(
                                    div()
                                        .px(px(8.))
                                        .py(px(4.))
                                        .bg(theme::ACCENT_ORANGE)
                                        .rounded(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme::TEXT_PRIMARY)
                                                .child("🧠 Agent thinking..."),
                                        )
                                        .into_any_element(),
                                );
                            }
                            for event in events.iter() {
                                let color = event_color(event);
                                let bg = event_bg(event);
                                event_children.push(
                                    div()
                                        .px(px(8.))
                                        .py(px(4.))
                                        .bg(bg)
                                        .rounded(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(color)
                                                .child(event.clone()),
                                        )
                                        .into_any_element(),
                                );
                            }
                            event_children
                        })
                        .id("event-list-scroll")
                        .overflow_y_scroll()
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_color(theme::TEXT_SECONDARY)
                                .text_size(px(13.))
                                .child("Run with --verbose (-v) to show event log"),
                        )
                        .into_any_element()
                })
        }
        None => div().flex_1().flex().items_center().justify_center().child(
            div()
                .text_color(theme::TEXT_SECONDARY)
                .child("Task not found"),
        ),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(header)
        .child(body)
}

pub fn render_submit_form(
    description: &str,
    targets: &str,
    focus_field: FormField,
    submitting: bool,
    submit_message: Option<(bool, SharedString)>,
    app_view: &WeakEntity<App>,
) -> impl IntoElement {
    let app_back = app_view.clone();
    let app_cancel = app_view.clone();
    let app_submit = app_view.clone();

    let desc = SharedString::from(description.to_string());
    let targets = SharedString::from(targets.to_string());

    let desc_focused = focus_field == FormField::Description;
    let targets_focused = focus_field == FormField::Targets;

    let desc_border_color = if desc_focused {
        theme::ACCENT_BLUE
    } else {
        theme::BORDER
    };
    let targets_border_color = if targets_focused {
        theme::ACCENT_BLUE
    } else {
        theme::BORDER
    };

    let desc_content = if desc.is_empty() && !desc_focused {
        SharedString::from("Describe what you want to accomplish...")
    } else {
        desc.clone()
    };

    let targets_content = if targets.is_empty() && !targets_focused {
        SharedString::from("file1.rs\nfile2.rs\n...")
    } else {
        targets.clone()
    };

    let desc_text_color = if desc.is_empty() && !desc_focused {
        theme::TEXT_MUTED
    } else {
        theme::TEXT_PRIMARY
    };

    let targets_text_color = if targets.is_empty() && !targets_focused {
        theme::TEXT_MUTED
    } else {
        theme::TEXT_PRIMARY
    };

    let submit_disabled = submitting || desc.is_empty();
    let submit_bg = if submit_disabled {
        theme::BG_SURFACE
    } else {
        theme::ACCENT_BLUE
    };
    let submit_text_color = if submit_disabled {
        theme::TEXT_MUTED
    } else {
        theme::TEXT_PRIMARY
    };

    let app_key = app_view.clone();

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .px(px(16.))
                .py(px(12.))
                .gap(px(12.))
                .child(
                    div()
                        .px(px(10.))
                        .py(px(5.))
                        .bg(theme::BG_SURFACE)
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| StyleRefinement {
                            background: Some(theme::BG_HOVER.into()),
                            ..style
                        })
                        .child(
                            div()
                                .text_color(theme::TEXT_PRIMARY)
                                .text_size(px(13.))
                                .child("← Back"),
                        )
                        .id("submit-back-btn")
                        .on_click(
                            move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                                app_back.update(cx, |app, cx| {
                                    app.reset_form(cx);
                                    app.navigate_to(Nav::TaskList, cx);
                                })
                                .ok();
                            },
                        ),
                )
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::TEXT_PRIMARY)
                        .child("New Task"),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .px(px(32.))
                .py(px(24.))
                .gap(px(16.))
                .max_w(px(600.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_color(if desc_focused { theme::ACCENT_BLUE } else { theme::TEXT_SECONDARY })
                                .text_size(px(12.))
                                .child("Description"),
                        )
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(6.))
                                .border_1()
                                .border_color(desc_border_color)
                                .child(
                                    div()
                                        .text_color(desc_text_color)
                                        .text_size(px(14.))
                                        .child(desc_content),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_color(if targets_focused { theme::ACCENT_BLUE } else { theme::TEXT_SECONDARY })
                                .text_size(px(12.))
                                .child("Targets (one per line)"),
                        )
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(6.))
                                .border_1()
                                .border_color(targets_border_color)
                                .child(
                                    div()
                                        .text_color(targets_text_color)
                                        .text_size(px(14.))
                                        .child(targets_content),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .px(px(16.))
                                        .py(px(8.))
                                        .bg(theme::BG_SURFACE)
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|style| StyleRefinement {
                                            background: Some(theme::BG_HOVER.into()),
                                            ..style
                                        })
                                        .child(
                                            div()
                                                .text_color(theme::TEXT_PRIMARY)
                                                .text_size(px(14.))
                                                .child("Cancel"),
                                        )
                                        .id("submit-cancel-btn")
                                        .on_click(
                                            move |_event: &ClickEvent,
                                                  _window: &mut Window,
                                                  cx: &mut gpui::App| {
                                                app_cancel.update(cx, |app, cx| {
                                                    app.reset_form(cx);
                                                    app.navigate_to(Nav::TaskList, cx);
                                                })
                                                .ok();
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(16.))
                                        .py(px(8.))
                                        .bg(submit_bg)
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .font_weight(FontWeight::MEDIUM)
                                        .hover(|style| StyleRefinement {
                                            background: Some(theme::BG_HOVER.into()),
                                            ..style
                                        })
                                        .child(
                                            div()
                                                .text_color(submit_text_color)
                                                .text_size(px(14.))
                                                .child(if submitting {
                                                    SharedString::from("Submitting...")
                                                } else {
                                                    SharedString::from("Submit Task")
                                                }),
                                        )
                                        .id("submit-task-btn")
                                        .on_click(
                                            move |_event: &ClickEvent,
                                                  _window: &mut Window,
                                                  cx: &mut gpui::App| {
                                                app_submit.update(cx, |app, cx| {
                                                    app.do_submit(cx);
                                                })
                                                .ok();
                                            },
                                        ),
                                ),
                        )
                        .children(submit_message.map(|(is_err, msg)| {
                            let color = if is_err { theme::ACCENT_RED } else { theme::ACCENT_GREEN };
                            div()
                                .px(px(12.))
                                .py(px(6.))
                                .bg(color)
                                .rounded(px(4.))
                                .child(
                                    div()
                                        .text_color(theme::TEXT_PRIMARY)
                                        .text_size(px(12.))
                                        .child(msg.clone()),
                                )
                        })),
                ),
        )
        .id("submit-form-root")
        .capture_key_down(move |event: &KeyDownEvent, _window: &mut Window, cx: &mut gpui::App| {
            app_key.update(cx, |app, cx| {
                match event.keystroke.key.as_str() {
                    "backspace" => {
                        match app.focus_field {
                            FormField::Description => {
                                let mut s = app.description.to_string();
                                s.pop();
                                app.description = s.into();
                            }
                            FormField::Targets => {
                                let mut s = app.targets.to_string();
                                s.pop();
                                app.targets = s.into();
                            }
                        }
                        cx.notify();
                    }
                    "tab" => {
                        app.cycle_focus(cx);
                    }
                    "enter" => {
                        app.do_submit(cx);
                    }
                    "escape" => {
                        app.reset_form(cx);
                        app.navigate_to(Nav::TaskList, cx);
                    }
                    other => {
                        if !event.keystroke.modifiers.control
                            && !event.keystroke.modifiers.platform
                            && !event.keystroke.modifiers.alt
                        {
                            if let Some(ref kc) = event.keystroke.key_char {
                                if kc.len() == 1 {
                                    let c = kc.chars().next().unwrap();
                                    match app.focus_field {
                                        FormField::Description => {
                                            let mut s = app.description.to_string();
                                            s.push(c);
                                            app.description = s.into();
                                        }
                                        FormField::Targets => {
                                            let mut s = app.targets.to_string();
                                            s.push(c);
                                            app.targets = s.into();
                                        }
                                    }
                                    cx.notify();
                                }
                            } else if is_printable(other) {
                                let c = other.chars().next().unwrap();
                                match app.focus_field {
                                    FormField::Description => {
                                        let mut s = app.description.to_string();
                                        s.push(c);
                                        app.description = s.into();
                                    }
                                    FormField::Targets => {
                                        let mut s = app.targets.to_string();
                                        s.push(c);
                                        app.targets = s.into();
                                    }
                                }
                                cx.notify();
                            }
                        }
                    }
                }
            }).ok();
        })
}

pub fn render_disconnected(app_view: &WeakEntity<App>) -> impl IntoElement {
    let app_retry = app_view.clone();
    let app_manual = app_view.clone();

    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .size_full()
        .gap(px(12.))
        .child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::ACCENT_ORANGE)
                .child("kxai Daemon Not Running"),
        )
        .child(
            div()
                .text_size(px(14.))
                .text_color(theme::TEXT_SECONDARY)
                .child("Start the daemon with: kxaid"),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(12.))
                .child(
                    div()
                        .px(px(16.))
                        .py(px(8.))
                        .bg(theme::ACCENT_BLUE)
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| StyleRefinement {
                            background: Some(theme::BG_HOVER.into()),
                            ..style
                        })
                        .child(
                            div()
                                .text_color(theme::TEXT_PRIMARY)
                                .text_size(px(14.))
                                .child("Retry (default)"),
                        )
                        .id("retry-btn")
                        .on_click(
                            move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                                app_retry
                                    .update(cx, |app, cx| {
                                        app.retry_connect(cx);
                                    })
                                    .ok();
                            },
                        ),
                )
                .child(
                    div()
                        .px(px(16.))
                        .py(px(8.))
                        .bg(theme::BG_SURFACE)
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| StyleRefinement {
                            background: Some(theme::BG_HOVER.into()),
                            ..style
                        })
                        .child(
                            div()
                                .text_color(theme::TEXT_PRIMARY)
                                .text_size(px(14.))
                                .child("Manual Connect"),
                        )
                        .id("manual-btn")
                        .on_click(
                            move |_event: &ClickEvent,
                                  _window: &mut Window,
                                  cx: &mut gpui::App| {
                                app_manual
                                    .update(cx, |app, cx| {
                                        app.showing_manual_dialog = true;
                                        cx.notify();
                                    })
                                    .ok();
                            },
                        ),
                ),
        )
}

pub fn render_manual_dialog(app_view: &WeakEntity<App>) -> impl IntoElement {
    let app_connect = app_view.clone();
    let app_back = app_view.clone();
    let app_key = app_view.clone();

    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .size_full()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .px(px(32.))
                .py(px(24.))
                .bg(theme::BG_SURFACE)
                .rounded(px(8.))
                .border_1()
                .border_color(theme::BORDER)
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::TEXT_PRIMARY)
                        .child("Manual Connect"),
                )
                .child(
                    div()
                        .text_color(theme::TEXT_SECONDARY)
                        .text_size(px(12.))
                        .child("Enter a port number or path to daemon.json:"),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme::BG_BASE)
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::BORDER)
                        .child(
                            div()
                                .text_color(theme::TEXT_PRIMARY)
                                .text_size(px(14.))
                                .child("Port:"),
                        ),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme::BG_BASE)
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::BORDER)
                        .child(
                            div()
                                .text_color(theme::TEXT_PRIMARY)
                                .text_size(px(14.))
                                .child("Path:"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.))
                        .child(
                            div()
                                .px(px(16.))
                                .py(px(8.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| StyleRefinement {
                                    background: Some(theme::BG_HOVER.into()),
                                    ..style
                                })
                                .child(
                                    div()
                                        .text_color(theme::TEXT_PRIMARY)
                                        .text_size(px(14.))
                                        .child("Back"),
                                )
                                .id("manual-back-btn")
                                .on_click(
                                    move |_event: &ClickEvent,
                                          _window: &mut Window,
                                          cx: &mut gpui::App| {
                                        app_back
                                            .update(cx, |app, cx| {
                                                app.showing_manual_dialog = false;
                                                cx.notify();
                                            })
                                            .ok();
                                    },
                                ),
                        )
                        .child(
                            div()
                                .px(px(16.))
                                .py(px(8.))
                                .bg(theme::ACCENT_BLUE)
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|style| StyleRefinement {
                                    background: Some(theme::BG_HOVER.into()),
                                    ..style
                                })
                                .child(
                                    div()
                                        .text_color(theme::TEXT_PRIMARY)
                                        .text_size(px(14.))
                                        .child("Connect"),
                                )
                                .id("manual-connect-btn")
                                .on_click(
                                    move |_event: &ClickEvent,
                                          _window: &mut Window,
                                          cx: &mut gpui::App| {
                                        app_connect
                                            .update(cx, |app, cx| {
                                                let port_str = app.manual_port.trim().to_string();
                                                let path_str = app.manual_path.trim().to_string();
                                                if !port_str.is_empty() {
                                                    if let Ok(port) = port_str.parse::<u16>() {
                                                        app.connect_with_port(port, cx);
                                                        return;
                                                    }
                                                }
                                                if !path_str.is_empty() {
                                                    app.connect_with_path(&path_str, cx);
                                                }
                                            })
                                            .ok();
                                    },
                                ),
                        ),
                )
                .id("manual-dialog-root")
                .capture_key_down(
                    move |event: &KeyDownEvent, _window: &mut Window, cx: &mut gpui::App| {
                        app_key
                            .update(cx, |app, cx| {
                                match event.keystroke.key.as_str() {
                                    "escape" => {
                                        app.showing_manual_dialog = false;
                                        cx.notify();
                                    }
                                    "tab" => {
                                        app.manual_focus = match app.manual_focus {
                                            ManualField::Port => ManualField::FilePath,
                                            ManualField::FilePath => ManualField::Port,
                                        };
                                        cx.notify();
                                    }
                                    "backspace" => {
                                        match app.manual_focus {
                                            ManualField::Port => {
                                                let mut s = app.manual_port.to_string();
                                                s.pop();
                                                app.manual_port = s.into();
                                            }
                                            ManualField::FilePath => {
                                                let mut s = app.manual_path.to_string();
                                                s.pop();
                                                app.manual_path = s.into();
                                            }
                                        }
                                        cx.notify();
                                    }
                                    "enter" => {
                                        let port_str = app.manual_port.trim().to_string();
                                        let path_str = app.manual_path.trim().to_string();
                                        if !port_str.is_empty() {
                                            if let Ok(port) = port_str.parse::<u16>() {
                                                app.connect_with_port(port, cx);
                                                return;
                                            }
                                        }
                                        if !path_str.is_empty() {
                                            app.connect_with_path(&path_str, cx);
                                        }
                                    }
                                    _other => {
                                        if !event.keystroke.modifiers.control
                                            && !event.keystroke.modifiers.platform
                                            && !event.keystroke.modifiers.alt
                                        {
                                            if let Some(kc) = &event.keystroke.key_char {
                                                if kc.len() == 1 {
                                                    let c = kc.chars().next().unwrap();
                                                    match app.manual_focus {
                                                        ManualField::Port => {
                                                            let mut s = app.manual_port.to_string();
                                                            s.push(c);
                                                            app.manual_port = s.into();
                                                        }
                                                        ManualField::FilePath => {
                                                            let mut s = app.manual_path.to_string();
                                                            s.push(c);
                                                            app.manual_path = s.into();
                                                        }
                                                    }
                                                    cx.notify();
                                                }
                                            }
                                        }
                                    }
                                }
                            })
                            .ok();
                    },
                ),
        )
}

pub fn render_connecting() -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .size_full()
        .child(
            div()
                .text_size(px(18.))
                .text_color(theme::TEXT_SECONDARY)
                .child("Connecting to daemon..."),
        )
}
