use gpui::*;
use kxai_shared::protocol::TaskSummary;
use kxai_shared::id::TaskId;

use crate::app::{App, Nav};
use crate::theme;

pub fn render_task_list(
    tasks: &[TaskSummary],
    _selected: Option<&TaskId>,
    app_view: &WeakView<App>,
    cx: &mut WindowContext,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(render_header("Tasks", app_view, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .overflow_y_scroll()
                .child(render_table_header())
                .children(tasks.iter().map(|task| render_task_row(task, app_view))),
        )
}

fn render_header(
    title: &str,
    app_view: &WeakView<App>,
    _cx: &mut WindowContext,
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
            label(title)
                .size(px(18.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::TEXT_PRIMARY),
        )
        .child(
            div()
                .px(px(12.))
                .py(px(6.))
                .bg(theme::ACCENT_BLUE)
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(theme::BG_HOVER))
                .on_click(move |_event: &ClickEvent, cx: &mut WindowContext| {
                    app.update(cx, |app, cx| {
                        app.navigate_to(Nav::SubmitTask, cx);
                    })
                    .ok();
                })
                .child(label("+ New Task").text_color(theme::TEXT_PRIMARY).size(px(13.))),
        )
}

fn render_table_header() -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .px(px(16.))
        .py(px(8.))
        .bg(theme::BG_SURFACE)
        .border_b(1., theme::BORDER)
        .gap(px(16.))
        .child(label("ID").w(px(120.)).text_color(theme::TEXT_SECONDARY).size(px(12.)))
        .child(label("Description").flex_1().text_color(theme::TEXT_SECONDARY).size(px(12.)))
        .child(label("Kind").w(px(80.)).text_color(theme::TEXT_SECONDARY).size(px(12.)))
        .child(label("State").w(px(80.)).text_color(theme::TEXT_SECONDARY).size(px(12.)))
        .child(label("Created").w(px(140.)).text_color(theme::TEXT_SECONDARY).size(px(12.)))
}

fn render_task_row(task: &TaskSummary, app_view: &WeakView<App>) -> impl IntoElement {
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
        .hover(|style| style.bg(theme::BG_HOVER))
        .cursor_pointer()
        .border_b(1., theme::BORDER)
        .gap(px(16.))
        .on_click(move |_event: &ClickEvent, cx: &mut WindowContext| {
            if let Ok(tid) = task_id_str.parse::<TaskId>() {
                app.update(cx, |app, cx| {
                    app.select_task(tid, cx);
                })
                .ok();
            }
        })
        .child(label(task_id_str).w(px(120.)).text_color(theme::TEXT_MUTED).size(px(12.)))
        .child(label(desc).flex_1().text_color(theme::TEXT_PRIMARY).size(px(13.)))
        .child(label(kind).w(px(80.)).text_color(theme::TEXT_SECONDARY).size(px(12.)))
        .child(render_state_badge(&state))
        .child(label(created).w(px(140.)).text_color(theme::TEXT_MUTED).size(px(12.)))
}

pub fn render_state_badge(state: &str) -> impl IntoElement {
    let (color, label_text) = match state {
        "running" | "in_progress" => (theme::ACCENT_BLUE, state),
        "completed" | "success" => (theme::ACCENT_GREEN, state),
        "failed" => (theme::ACCENT_RED, state),
        "queued" | "pending" => (theme::ACCENT_ORANGE, state),
        "cancelled" => (theme::TEXT_MUTED, state),
        _ => (theme::TEXT_SECONDARY, state),
    };
    div()
        .w(px(80.))
        .child(
            div()
                .inline()
                .px(px(6.))
                .py(px(2.))
                .bg(color)
                .rounded(px(4.))
                .child(
                    label(label_text)
                        .size(px(11.))
                        .text_color(theme::TEXT_PRIMARY)
                        .font_weight(FontWeight::MEDIUM),
                ),
        )
}

pub fn render_task_detail(
    task: Option<TaskSummary>,
    events: &[String],
    task_id: TaskId,
    app_view: &WeakView<App>,
    _cx: &mut WindowContext,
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
                .hover(|style| style.bg(theme::BG_HOVER))
                .on_click(move |_event: &ClickEvent, cx: &mut WindowContext| {
                    app_back.update(cx, |app, cx| {
                        app.navigate_to(Nav::TaskList, cx);
                    })
                    .ok();
                })
                .child(label("← Back").text_color(theme::TEXT_PRIMARY).size(px(13.))),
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
                            label(desc)
                                .size(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::TEXT_PRIMARY),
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
                                        .hover(|style| style.bg(theme::BG_HOVER))
                                        .on_click({
                                            let app = app_cancel.clone();
                                            move |_event: &ClickEvent, cx: &mut WindowContext| {
                                                app.update(cx, |app, cx| {
                                                    app.cancel_task(task_id, cx);
                                                })
                                                .ok();
                                            }
                                        })
                                        .child(label("Cancel").text_color(theme::TEXT_PRIMARY).size(px(13.))),
                                )
                                .child(
                                    div()
                                        .px(px(10.))
                                        .py(px(5.))
                                        .bg(theme::ACCENT_ORANGE)
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::BG_HOVER))
                                        .on_click(
                                            move |_event: &ClickEvent, cx: &mut WindowContext| {
                                                app_retry.update(cx, |app, cx| {
                                                    app.retry_task(task_id, cx);
                                                })
                                                .ok();
                                            },
                                        )
                                        .child(label("Retry").text_color(theme::TEXT_PRIMARY).size(px(13.))),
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
                            label(format!("Kind: {kind}"))
                                .text_color(theme::TEXT_SECONDARY)
                                .size(px(12.)),
                        )
                        .child(
                            label(format!("ID: {id_str}"))
                                .text_color(theme::TEXT_SECONDARY)
                                .size(px(12.)),
                        )
                        .child(
                            label(format!("Created: {created}"))
                                .text_color(theme::TEXT_SECONDARY)
                                .size(px(12.)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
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
                                    label(event.clone())
                                        .size(px(12.))
                                        .text_color(theme::TEXT_SECONDARY),
                                )
                        })),
                )
        }
        None => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(label("Task not found").text_color(theme::TEXT_SECONDARY)),
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(header)
        .child(body)
}

pub fn render_submit_form(
    app_view: &WeakView<App>,
    _cx: &mut WindowContext,
) -> impl IntoElement {
    let app_back = app_view.clone();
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
                        .hover(|style| style.bg(theme::BG_HOVER))
                        .on_click(move |_event: &ClickEvent, cx: &mut WindowContext| {
                            app_back.update(cx, |app, cx| {
                                app.navigate_to(Nav::TaskList, cx);
                            })
                            .ok();
                        })
                        .child(label("← Back").text_color(theme::TEXT_PRIMARY).size(px(13.))),
                )
                .child(
                    label("New Task")
                        .size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::TEXT_PRIMARY),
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
                            label("Description")
                                .text_color(theme::TEXT_SECONDARY)
                                .size(px(12.)),
                        )
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(6.))
                                .border(1., theme::BORDER)
                                .child(
                                    label("Describe what you want to accomplish...")
                                        .text_color(theme::TEXT_MUTED)
                                        .size(px(14.)),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            label("Targets (one per line)")
                                .text_color(theme::TEXT_SECONDARY)
                                .size(px(12.)),
                        )
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(8.))
                                .bg(theme::BG_SURFACE)
                                .rounded(px(6.))
                                .border(1., theme::BORDER)
                                .child(
                                    label("file1.rs\nfile2.rs\n...")
                                        .text_color(theme::TEXT_MUTED)
                                        .size(px(14.)),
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
                                .hover(|style| style.bg(theme::BG_HOVER))
                                .on_click({
                                    let app = app_view.clone();
                                    move |_event: &ClickEvent, cx: &mut WindowContext| {
                                        app.update(cx, |app, cx| {
                                            app.navigate_to(Nav::TaskList, cx);
                                        })
                                        .ok();
                                    }
                                })
                                .child(
                                    label("Cancel")
                                        .text_color(theme::TEXT_PRIMARY)
                                        .size(px(14.)),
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
                                .hover(|style| style.bg(theme::BG_HOVER))
                                .on_click(
                                    move |_event: &ClickEvent, cx: &mut WindowContext| {
                                        app_submit.update(cx, |app, cx| {
                                            app.submit_task("task".into(), vec![], cx);
                                        })
                                        .ok();
                                    },
                                )
                                .child(
                                    label("Submit Task")
                                        .text_color(theme::TEXT_PRIMARY)
                                        .size(px(14.)),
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
            label("kxai Daemon Not Running")
                .size(px(24.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::ACCENT_ORANGE),
        )
        .child(
            label("Start the daemon with: kxaid")
                .size(px(14.))
                .text_color(theme::TEXT_SECONDARY),
        )
        .child(
            label("Then relaunch this application.")
                .size(px(14.))
                .text_color(theme::TEXT_SECONDARY),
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
            label("Connecting to daemon...")
                .size(px(18.))
                .text_color(theme::TEXT_SECONDARY),
        )
}
