use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use koteli_shared::id::TaskId;
use tokio::sync::{mpsc, watch};
use tracing::error;

use crate::{theme, views};
use koteli_gui::gateway::{
    ClientDaemonGateway, DaemonGateway, EVENT_FORWARD_CAPACITY, GatewayEvent, forward_events,
};
use koteli_gui::model::{Action, ConnectionTarget, Effect, GuiModel, Nav, TextEdit, reduce};

pub struct App {
    pub model: GuiModel,
    gateway: Option<Arc<dyn DaemonGateway>>,
    connection_cancel: Option<watch::Sender<()>>,
    connection_generation: u64,
}

impl App {
    pub fn new(show_terminal: bool) -> Self {
        Self {
            model: GuiModel::new(show_terminal),
            gateway: None,
            connection_cancel: None,
            connection_generation: 0,
        }
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let start_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        self.dispatch(
            Action::RequestConnect(ConnectionTarget::DiscoverFrom(start_dir)),
            cx,
        );
    }

    pub fn retry_connect(&mut self, cx: &mut Context<Self>) {
        self.connect(cx);
    }

    pub fn open_manual_dialog(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::OpenManualDialog, cx);
    }

    pub fn close_manual_dialog(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::CloseManualDialog, cx);
    }

    pub fn cycle_manual_focus(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::CycleManualFocus, cx);
    }

    pub fn edit_manual(&mut self, edit: TextEdit, cx: &mut Context<Self>) {
        self.dispatch(Action::EditManual(edit), cx);
    }

    pub fn connect_manual(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestManualConnect, cx);
    }

    pub fn reset_form(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::ResetForm, cx);
    }

    pub fn cycle_focus(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::CycleFormFocus, cx);
    }

    pub fn edit_form(&mut self, edit: TextEdit, cx: &mut Context<Self>) {
        self.dispatch(Action::EditForm(edit), cx);
    }

    pub fn do_submit(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestSubmit, cx);
    }

    pub fn cancel_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestCancel(task_id), cx);
    }

    pub fn retry_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestRetry(task_id), cx);
    }

    pub fn select_task(&mut self, id: TaskId, cx: &mut Context<Self>) {
        self.dispatch(Action::Navigate(Nav::TaskDetail(id)), cx);
    }

    pub fn navigate_to(&mut self, target: Nav, cx: &mut Context<Self>) {
        self.dispatch(Action::Navigate(target), cx);
    }

    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        let disconnected = matches!(
            action,
            Action::ConnectionFailed(_) | Action::EventStreamClosed(_)
        );
        let effects = reduce(&mut self.model, action);
        if disconnected {
            self.gateway = None;
            self.connection_cancel = None;
        }
        for effect in effects {
            self.execute(effect, cx);
        }
        cx.notify();
    }

    fn execute(&mut self, effect: Effect, cx: &mut Context<Self>) {
        match effect {
            Effect::Connect(target) => self.start_connection(target, cx),
            Effect::RefreshTasks => {
                let Some(gateway) = self.gateway.clone() else {
                    self.dispatch(
                        Action::EventStreamClosed("Active daemon connection was lost.".into()),
                        cx,
                    );
                    return;
                };
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .list_tasks()
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::TasksLoaded(result), cx);
                    });
                })
                .detach();
            }
            Effect::SubmitTask {
                description,
                targets,
            } => {
                let Some(gateway) = self.gateway.clone() else {
                    self.dispatch(
                        Action::SubmitFinished(Err("active daemon connection was lost".into())),
                        cx,
                    );
                    return;
                };
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .submit_task(&description, &targets)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::SubmitFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::CancelTask(task_id) => {
                let Some(gateway) = self.gateway.clone() else {
                    self.dispatch(
                        Action::CancelFinished(Err("active daemon connection was lost".into())),
                        cx,
                    );
                    return;
                };
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .cancel_task(&task_id)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::CancelFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::RetryTask(task_id) => {
                let Some(gateway) = self.gateway.clone() else {
                    self.dispatch(
                        Action::RetryFinished(Err("active daemon connection was lost".into())),
                        cx,
                    );
                    return;
                };
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .retry_task(&task_id)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::RetryFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::ScheduleSubmitNoticeClear => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::ClearSubmitNotice, cx);
                    });
                })
                .detach();
            }
        }
    }

    fn start_connection(&mut self, target: ConnectionTarget, cx: &mut Context<Self>) {
        if let Some(cancel) = self.connection_cancel.take() {
            let _ = cancel.send(());
        }
        self.gateway = None;
        self.connection_generation = self.connection_generation.wrapping_add(1);
        let generation = self.connection_generation;
        let (cancel_tx, cancel_rx) = watch::channel(());
        self.connection_cancel = Some(cancel_tx);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let gateway = match ClientDaemonGateway::connect(&target).await {
                Ok(gateway) => gateway,
                Err(error) => {
                    error!("GUI daemon connect failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
                        }
                    });
                    return;
                }
            };
            let stream = match gateway.subscribe_events().await {
                Ok(stream) => stream,
                Err(error) => {
                    error!("GUI event subscription failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
                        }
                    });
                    return;
                }
            };
            let tasks = match gateway.list_tasks().await {
                Ok(tasks) => tasks,
                Err(error) => {
                    error!("GUI initial task refresh failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
                        }
                    });
                    return;
                }
            };

            let endpoint = gateway.endpoint().clone();
            let (event_tx, mut event_rx) = mpsc::channel(EVENT_FORWARD_CAPACITY);
            tokio::spawn(forward_events(stream, event_tx, cancel_rx));

            let connected = this.update(cx, |this, cx| {
                if this.connection_generation != generation {
                    return false;
                }
                this.gateway = Some(gateway);
                this.dispatch(Action::Connected { endpoint, tasks }, cx);
                true
            });
            if !matches!(connected, Ok(true)) {
                return;
            }

            while let Some(event) = event_rx.recv().await {
                let keep_running = this.update(cx, |this, cx| {
                    if this.connection_generation != generation {
                        return false;
                    }
                    match event {
                        GatewayEvent::Frame(frame) => {
                            this.dispatch(Action::EventReceived(*frame), cx);
                            true
                        }
                        GatewayEvent::Closed(error) => {
                            this.dispatch(Action::EventStreamClosed(error), cx);
                            false
                        }
                    }
                });
                if !matches!(keep_running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Render for App {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_app = cx.weak_entity();
        let connected = self.model.is_connected();
        let connecting = self.model.is_connecting();

        let content: AnyElement = if connecting && !connected {
            views::render_connecting().into_any_element()
        } else if !connected && !self.model.showing_manual_dialog {
            views::render_disconnected(&weak_app).into_any_element()
        } else if !connected {
            views::render_manual_dialog(
                &self.model.manual_port,
                &self.model.manual_path,
                self.model.manual_focus,
                &weak_app,
            )
            .into_any_element()
        } else {
            match self.model.nav.clone() {
                Nav::TaskList => {
                    views::render_task_list(&self.model.tasks, &weak_app).into_any_element()
                }
                Nav::TaskDetail(task_id) => views::render_task_detail(
                    self.model.current_task().cloned(),
                    &self.model.recent_events(50),
                    task_id,
                    self.model.is_thinking(),
                    self.model.show_terminal,
                    &weak_app,
                )
                .into_any_element(),
                Nav::SubmitTask => views::render_submit_form(
                    &self.model.description,
                    &self.model.targets,
                    self.model.focus_field,
                    self.model.submitting,
                    self.model.submit_notice.as_ref().map(|notice| {
                        (notice.is_error, SharedString::from(notice.message.clone()))
                    }),
                    &weak_app,
                )
                .into_any_element(),
            }
        };

        let visible_error = self
            .model
            .connection_error
            .as_deref()
            .or(self.model.operation_error.as_deref());
        let mut main = div().flex().flex_col().flex_1().size_full();
        if let Some(message) = visible_error {
            main = main.child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(theme::ACCENT_RED)
                    .text_color(theme::TEXT_PRIMARY)
                    .text_size(px(12.))
                    .child(message.to_owned()),
            );
        }
        main = main.child(content);

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(theme::BG_BASE)
            .child(render_sidebar(&self.model.nav, connected, &weak_app))
            .child(main)
    }
}

fn render_sidebar(nav: &Nav, connected: bool, app_view: &WeakEntity<App>) -> impl IntoElement {
    let is_task_list = matches!(nav, Nav::TaskList | Nav::TaskDetail { .. });
    let is_submit = matches!(nav, Nav::SubmitTask);

    div()
        .flex()
        .flex_col()
        .w(px(200.))
        .bg(theme::BG_SURFACE)
        .border_r_1()
        .border_color(theme::BORDER)
        .child(
            div().px(px(16.)).py(px(16.)).child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::ACCENT_BLUE)
                    .child("koteli"),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .px(px(8.))
                .py(px(8.))
                .gap(px(2.))
                .child(sidebar_item(
                    "\u{2261}",
                    "Tasks",
                    is_task_list,
                    app_view,
                    Nav::TaskList,
                ))
                .child(sidebar_item(
                    "+",
                    "New Task",
                    is_submit,
                    app_view,
                    Nav::SubmitTask,
                )),
        )
        .flex_1()
        .child(
            div()
                .px(px(12.))
                .py(px(12.))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded(px(4.)).bg(if connected {
                    theme::ACCENT_GREEN
                } else {
                    theme::ACCENT_RED
                }))
                .child(
                    div()
                        .text_color(theme::TEXT_SECONDARY)
                        .text_size(px(12.))
                        .child(if connected {
                            SharedString::from("Connected")
                        } else {
                            SharedString::from("Disconnected")
                        }),
                ),
        )
}

fn sidebar_item(
    icon: &str,
    label_text: &str,
    active: bool,
    app_view: &WeakEntity<App>,
    target: Nav,
) -> impl IntoElement {
    let app = app_view.clone();
    let label_owned = label_text.to_string();
    let icon_owned = icon.to_string();
    let id = format!("sidebar-{label_text}");

    div()
        .flex()
        .flex_row()
        .items_center()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(if active {
            theme::BG_ACTIVE
        } else {
            theme::BG_SURFACE
        })
        .hover(|style| StyleRefinement {
            background: Some(theme::BG_HOVER.into()),
            ..style
        })
        .cursor_pointer()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(16.))
                .text_color(theme::TEXT_SECONDARY)
                .child(icon_owned),
        )
        .child(
            div()
                .text_color(theme::TEXT_PRIMARY)
                .text_size(px(14.))
                .child(label_owned),
        )
        .id(SharedString::from(id))
        .on_click(
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                app.update(cx, |app, cx| {
                    app.navigate_to(target.clone(), cx);
                })
                .ok();
            },
        )
}
