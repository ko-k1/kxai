use gpui::*;
use kxai_shared::protocol::TaskSummary;
use kxai_shared::id::TaskId;

use crate::app::{App, Nav};
use crate::theme;

pub fn render_task_list(
    tasks: &[TaskSummary],
    app_view: &WeakEntity<App>,
) -> impl IntoElement {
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

fn render_header(
    title: &'static str,
    app_view: &WeakEntity<App>,
) -> impl IntoElement {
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

    div()
        .w(px(80.))
        .child(
            div()
                .px(px(6.))
                .py(px(2.))
                .bg(color)
                .rounded(px(4.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::TEXT_PRIMARY)
                        .font_weight(FontWeight::MEDIUM)
                        .child(state.to_string()),
                ),
        )
}

pub fn render_task_detail(
    task: Option<TaskSummary>,
    events: &[String],
    task_id: TaskId,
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
                        app_back.update(cx, |app, cx| {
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
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .px(px(16.))
                        .py(px(8.))
                        .gap(px(4.))
                        .children(events.iter().map(|event| {
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(4.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme::TEXT_SECONDARY)
                                        .child(event.clone()),
                                )
                        }))
                        .id("event-list-scroll")
                        .overflow_y_scroll(),
                )
        }
        None => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(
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

pub fn render_submit_form(app_view: &WeakEntity<App>) -> impl IntoElement {
    let app_back = app_view.clone();
    let app_cancel = app_view.clone();
    let app_submit = app_view.clone();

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
                                .text_color(theme::TEXT_SECONDARY)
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
                                .border_color(theme::BORDER)
                                .child(
                                    div()
                                        .text_color(theme::TEXT_MUTED)
                                        .text_size(px(14.))
                                        .child("Describe what you want to accomplish..."),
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
                                .text_color(theme::TEXT_SECONDARY)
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
                                .border_color(theme::BORDER)
                                .child(
                                    div()
                                        .text_color(theme::TEXT_MUTED)
                                        .text_size(px(14.))
                                        .child("file1.rs\nfile2.rs\n..."),
                                ),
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
                                        .child("Cancel"),
                                )
                                .id("submit-cancel-btn")
                                .on_click(
                                    move |_event: &ClickEvent,
                                          _window: &mut Window,
                                          cx: &mut gpui::App| {
                                        app_cancel.update(cx, |app, cx| {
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
                                .bg(theme::ACCENT_BLUE)
                                .rounded(px(6.))
                                .cursor_pointer()
                                .font_weight(FontWeight::MEDIUM)
                                .hover(|style| StyleRefinement {
                                    background: Some(theme::BG_HOVER.into()),
                                    ..style
                                })
                                .child(
                                    div()
                                        .text_color(theme::TEXT_PRIMARY)
                                        .text_size(px(14.))
                                        .child("Submit Task"),
                                )
                                .id("submit-task-btn")
                                .on_click(
                                    move |_event: &ClickEvent,
                                          _window: &mut Window,
                                          cx: &mut gpui::App| {
                                        app_submit.update(cx, |app, cx| {
                                            app.submit_task("task".into(), vec![], cx);
                                        })
                                        .ok();
                                    },
                                ),
                        ),
                ),
        )
}

pub fn render_disconnected() -> impl IntoElement {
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
                .text_size(px(14.))
                .text_color(theme::TEXT_SECONDARY)
                .child("Then relaunch this application."),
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
