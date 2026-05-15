use std::path::Path;
use std::sync::Arc;

use gpui::*;
use kxai_client::{DaemonClient, EventStream};
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{EventFrame, SubscribeFilter, TaskSummary};
use tokio::sync::Mutex;
use tracing::error;

use crate::theme;
use crate::views;

#[derive(Clone, PartialEq)]
pub enum Nav {
    TaskList,
    TaskDetail(TaskId),
    SubmitTask,
}

enum DaemonState {
    Disconnected,
    Connecting,
    Connected {
        client: Arc<Mutex<DaemonClient>>,
        event_rx: tokio::sync::mpsc::UnboundedReceiver<EventFrame>,
    },
}

pub struct App {
    pub nav: Nav,
    daemon: DaemonState,
    pub tasks: Vec<TaskSummary>,
    pub events: Vec<String>,
}

impl App {
    pub fn new() -> Self {
        Self {
            nav: Nav::TaskList,
            daemon: DaemonState::Disconnected,
            tasks: Vec::new(),
            events: Vec::new(),
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.daemon, DaemonState::Connected { .. })
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.daemon, DaemonState::Connecting)
    }

    pub fn connect(&mut self, cx: &mut ViewContext<Self>) {
        self.daemon = DaemonState::Connecting;
        cx.notify();

        let this = cx.view().downgrade();
        cx.spawn(|_| async move {
            match DaemonClient::connect(Path::new(".")).await {
                Ok(client) => {
                    let port = client.port();
                    let client = Arc::new(Mutex::new(client));

                    match Self::subscribe(port).await {
                        Ok(sub) => {
                            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                            let client_clone = client.clone();

                            tokio::spawn(async move {
                                Self::forward_events(sub, tx).await;
                            });

                            let tasks = {
                                let mut c = client_clone.lock().await;
                                c.list_tasks().await.ok().unwrap_or_default()
                            };

                            this.update(&mut |this: &mut App, cx| {
                                this.daemon = DaemonState::Connected {
                                    client: client_clone,
                                    event_rx: rx,
                                };
                                this.tasks = tasks;
                                cx.notify();
                            })
                            .ok();
                        }
                        Err(e) => {
                            error!("subscribe failed: {e}");
                            this.update(&mut |this: &mut App, cx| {
                                this.daemon = DaemonState::Disconnected;
                                cx.notify();
                            })
                            .ok();
                        }
                    }
                }
                Err(e) => {
                    error!("connect failed: {e}");
                    this.update(&mut |this: &mut App, cx| {
                        this.daemon = DaemonState::Disconnected;
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    async fn subscribe(port: u16) -> Result<EventStream, kxai_client::ClientError> {
        let client = DaemonClient::connect_to("127.0.0.1", port).await?;
        client.subscribe_events(SubscribeFilter::all()).await
    }

    async fn forward_events(
        mut sub: EventStream,
        tx: tokio::sync::mpsc::UnboundedSender<EventFrame>,
    ) {
        loop {
            match sub.recv().await {
                Ok(Some(frame)) => {
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    error!("event stream error: {e}");
                    break;
                }
            }
        }
    }

    pub fn poll_events(&mut self) {
        if let DaemonState::Connected { event_rx, .. } = &mut self.daemon {
            while let Ok(frame) = event_rx.try_recv() {
                let s = format!("{frame:?}");
                if !self.events.contains(&s) {
                    self.events.push(s);
                }
            }
        }
    }

    pub fn refresh_tasks(&mut self, cx: &mut ViewContext<Self>) {
        let this = cx.view().downgrade();
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(|_| async move {
                let tasks = {
                    let mut c = client.lock().await;
                    c.list_tasks().await.ok().unwrap_or_default()
                };
                this.update(&mut |this: &mut App, _cx| {
                    this.tasks = tasks;
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn cancel_task(&mut self, task_id: TaskId, cx: &mut ViewContext<Self>) {
        let this = cx.view().downgrade();
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(|_| async move {
                let mut c = client.lock().await;
                let _ = c.cancel_task(&task_id).await;
                this.update(&mut |this: &mut App, cx| {
                    this.nav = Nav::TaskList;
                    this.refresh_tasks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn retry_task(&mut self, task_id: TaskId, cx: &mut ViewContext<Self>) {
        let this = cx.view().downgrade();
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(|_| async move {
                let mut c = client.lock().await;
                let _ = c.retry_task(&task_id).await;
                this.update(&mut |this: &mut App, cx| {
                    this.nav = Nav::TaskList;
                    this.refresh_tasks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn submit_task(
        &mut self,
        description: String,
        targets: Vec<String>,
        cx: &mut ViewContext<Self>,
    ) {
        let this = cx.view().downgrade();
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(|_| async move {
                let mut c = client.lock().await;
                let target_refs: Vec<&str> = targets.iter().map(|s| s.as_str()).collect();
                let _ = c.submit_task(&description, &target_refs, "auto", None).await;
                this.update(&mut |this: &mut App, cx| {
                    this.nav = Nav::TaskList;
                    this.refresh_tasks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn select_task(&mut self, id: TaskId, cx: &mut ViewContext<Self>) {
        self.nav = Nav::TaskDetail(id);
        cx.notify();
    }

    pub fn navigate_to(&mut self, target: Nav, cx: &mut ViewContext<Self>) {
        self.nav = target;
        cx.notify();
    }

    pub fn current_task(&self) -> Option<&TaskSummary> {
        match &self.nav {
            Nav::TaskDetail(task_id) => {
                let id_str = task_id.to_string();
                self.tasks.iter().find(|t| t.id == id_str)
            }
            _ => None,
        }
    }
}

impl Render for App {
    fn render(&mut self, cx: &mut ViewContext<Self>) -> impl IntoElement {
        self.poll_events();
        let app_view = cx.view().downgrade();
        let connected = self.is_connected();
        let connecting = self.is_connecting();

        let content: AnyElement = if connecting && !connected {
            views::render_connecting().into_any_element()
        } else if !connected {
            views::render_disconnected().into_any_element()
        } else {
            match self.nav.clone() {
                Nav::TaskList => views::render_task_list(
                    &self.tasks,
                    None,
                    &app_view,
                    cx,
                )
                .into_any_element(),
                Nav::TaskDetail(task_id) => {
                    let task = self.current_task().cloned();
                    let events: Vec<String> = self.events.iter().rev().take(50).cloned().collect();
                    views::render_task_detail(task, &events, task_id, &app_view, cx)
                        .into_any_element()
                }
                Nav::SubmitTask => views::render_submit_form(&app_view, cx).into_any_element(),
            }
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(theme::BG_BASE)
            .child(render_sidebar(&self.nav, connected, &app_view, cx))
            .child(content)
    }
}

fn render_sidebar(
    nav: &Nav,
    connected: bool,
    app_view: &WeakView<App>,
    cx: &mut WindowContext,
) -> impl IntoElement {
    let is_task_list = matches!(nav, Nav::TaskList { .. } | Nav::TaskDetail { .. });
    let is_submit = matches!(nav, Nav::SubmitTask);

    div()
        .flex()
        .flex_col()
        .w(px(200.))
        .bg(theme::BG_SURFACE)
        .border_r(1., theme::BORDER)
        .child(
            div()
                .px(px(16.))
                .py(px(16.))
                .child(
                    label("kxai")
                        .size(px(20.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::ACCENT_BLUE),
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
                    cx,
                ))
                .child(sidebar_item(
                    "+",
                    "New Task",
                    is_submit,
                    app_view,
                    Nav::SubmitTask,
                    cx,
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
                .child(
                    div()
                        .size(px(8.))
                        .rounded(px(4.))
                        .bg(if connected {
                            theme::ACCENT_GREEN
                        } else {
                            theme::ACCENT_RED
                        }),
                )
                .child(
                    label(if connected {
                        "Connected"
                    } else {
                        "Disconnected"
                    })
                    .text_color(theme::TEXT_SECONDARY)
                    .size(px(12.)),
                ),
        )
}

fn sidebar_item(
    icon: &str,
    label_text: &str,
    active: bool,
    app_view: &WeakView<App>,
    target: Nav,
    _cx: &mut WindowContext,
) -> impl IntoElement {
    let app = app_view.clone();
    let label_owned = label_text.to_string();
    let icon_owned = icon.to_string();

    div()
        .flex()
        .flex_row()
        .items_center()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(if active { theme::BG_ACTIVE } else { theme::BG_SURFACE })
        .hover(|style| style.bg(theme::BG_HOVER))
        .cursor_pointer()
        .gap(px(8.))
        .on_click(move |_event: &ClickEvent, cx: &mut WindowContext| {
            app.update(cx, |app, cx| {
                app.navigate_to(target.clone(), cx);
            })
            .ok();
        })
        .child(label(icon_owned).size(px(16.)).text_color(theme::TEXT_SECONDARY))
        .child(label(label_owned).text_color(theme::TEXT_PRIMARY).size(px(14.)))
}
