use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::*;
use kxai_client::{DaemonClient, EventStream};
use kxai_shared::event::Event;
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{EventFrame, SubscribeFilter, TaskSummary};
use tokio::sync::Mutex;
use tracing::error;

use crate::theme;
use crate::views;

#[derive(Clone, Copy, PartialEq)]
pub enum ManualField {
    Port,
    FilePath,
}

#[derive(Clone, Copy, PartialEq)]
pub enum FormField {
    Description,
    Targets,
}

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
    pub show_terminal: bool,
    pub description: SharedString,
    pub targets: SharedString,
    pub focus_field: FormField,
    pub submitting: bool,
    pub submit_message: Option<(bool, SharedString)>,
    pub thinking_buffer: Option<String>,
    pub think_event_index: Option<usize>,
    pub showing_manual_dialog: bool,
    pub manual_port: SharedString,
    pub manual_path: SharedString,
    pub manual_focus: ManualField,
}

impl App {
    pub fn new(show_terminal: bool) -> Self {
        Self {
            nav: Nav::TaskList,
            daemon: DaemonState::Disconnected,
            tasks: Vec::new(),
            events: Vec::new(),
            show_terminal,
            description: SharedString::default(),
            targets: SharedString::default(),
            focus_field: FormField::Description,
            submitting: false,
            submit_message: None,
            thinking_buffer: None,
            think_event_index: None,
            showing_manual_dialog: false,
            manual_port: SharedString::default(),
            manual_path: SharedString::default(),
            manual_focus: ManualField::Port,
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.daemon, DaemonState::Connected { .. })
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.daemon, DaemonState::Connecting)
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.daemon = DaemonState::Connecting;
        cx.notify();

        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                Self::connect_and_update(this, cx, Path::new(".")).await;
            },
        )
        .detach();
    }

    pub fn retry_connect(&mut self, cx: &mut Context<Self>) {
        self.daemon = DaemonState::Connecting;
        cx.notify();

        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                Self::connect_and_update(this, cx, Path::new(".")).await;
            },
        )
        .detach();
    }

    pub fn connect_with_port(&mut self, port: u16, cx: &mut Context<Self>) {
        self.daemon = DaemonState::Connecting;
        cx.notify();

        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                Self::connect_to_and_update(this, cx, port).await;
            },
        )
        .detach();
    }

    pub fn connect_with_path(&mut self, path: &str, cx: &mut Context<Self>) {
        self.daemon = DaemonState::Connecting;
        cx.notify();

        let path = path.to_string();
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                Self::connect_path_and_update(this, cx, &path).await;
            },
        )
        .detach();
    }

    async fn connect_and_update(
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        start_dir: &Path,
    ) {
        let client = match DaemonClient::connect(start_dir).await {
            Ok(c) => c,
            Err(e) => {
                error!("connect failed: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.daemon = DaemonState::Disconnected;
                    cx.notify();
                });
                return;
            }
        };
        Self::finalize_connect(this, cx, client).await;
    }

    async fn connect_to_and_update(
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        port: u16,
    ) {
        let client = match DaemonClient::connect_to("127.0.0.1", port).await {
            Ok(c) => c,
            Err(e) => {
                error!("connect failed: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.daemon = DaemonState::Disconnected;
                    cx.notify();
                });
                return;
            }
        };
        Self::finalize_connect(this, cx, client).await;
    }

    async fn connect_path_and_update(
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        path: &str,
    ) {
        let info = match kxai_client::discovery::read_port_file(Path::new(path)) {
            Ok(i) => i,
            Err(e) => {
                error!("read port file failed: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.daemon = DaemonState::Disconnected;
                    cx.notify();
                });
                return;
            }
        };
        let client = match DaemonClient::connect_to("127.0.0.1", info.port).await {
            Ok(c) => c,
            Err(e) => {
                error!("connect failed: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.daemon = DaemonState::Disconnected;
                    cx.notify();
                });
                return;
            }
        };
        Self::finalize_connect(this, cx, client).await;
    }

    async fn finalize_connect(
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        client: DaemonClient,
    ) {
        let port = client.port();
        let client = Arc::new(Mutex::new(client));

        let sub = match Self::subscribe(port).await {
            Ok(s) => s,
            Err(e) => {
                error!("subscribe failed: {e}");
                let _ = this.update(cx, |this, cx| {
                    this.daemon = DaemonState::Disconnected;
                    cx.notify();
                });
                return;
            }
        };

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let client_clone = client.clone();

        tokio::spawn(async move {
            Self::forward_events(sub, tx).await;
        });

        let tasks = {
            let mut c = client_clone.lock().await;
            c.list_tasks().await.ok().unwrap_or_default()
        };

        let _ = this.update(cx, |this, cx| {
            this.daemon = DaemonState::Connected {
                client: client_clone,
                event_rx: rx,
            };
            this.tasks = tasks;
            this.showing_manual_dialog = false;
            cx.notify();
        });
    }

    pub fn reset_form(&mut self, cx: &mut Context<Self>) {
        self.description = SharedString::default();
        self.targets = SharedString::default();
        self.focus_field = FormField::Description;
        self.submitting = false;
        self.submit_message = None;
        cx.notify();
    }

    pub fn cycle_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_field = match self.focus_field {
            FormField::Description => FormField::Targets,
            FormField::Targets => FormField::Description,
        };
        cx.notify();
    }

    pub fn do_submit(&mut self, cx: &mut Context<Self>) {
        if self.description.is_empty() || self.submitting {
            return;
        }
        self.submitting = true;
        self.submit_message = None;
        cx.notify();

        let desc = self.description.clone();
        let targets_str = self.targets.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let targets: Vec<&str> = targets_str
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect();
            match Self::do_submit_inner(desc.as_ref(), &targets).await {
                Ok(_) => {
                    this.update(cx, |this, cx| {
                        this.submitting = false;
                        this.submit_message = Some((false, "Task submitted successfully".into()));
                        this.reset_form(cx);
                        this.refresh_tasks(cx);
                    })
                    .ok();
                }
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.submitting = false;
                        this.submit_message = Some((true, format!("Submit failed: {e}").into()));
                        cx.notify();
                    })
                    .ok();
                }
            }
            // Auto-clear message after 3s
            tokio::time::sleep(Duration::from_secs(3)).await;
            this.update(cx, |this, cx| {
                this.submit_message = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    async fn do_submit_inner(description: &str, targets: &[&str]) -> Result<(), String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let info = kxai_client::discovery::find_daemon(&cwd)
            .unwrap_or_else(kxai_client::discovery::default_daemon_info);
        let mut client = DaemonClient::connect_to("127.0.0.1", info.port)
            .await
            .map_err(|e| e.to_string())?;
        client
            .submit_task(description, targets, "auto", None, None, None, None)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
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
        let hidden = !self.show_terminal;
        if let DaemonState::Connected { event_rx, .. } = &mut self.daemon {
            while let Ok(frame) = event_rx.try_recv() {
                if hidden {
                    continue;
                }
                match &frame.event.event {
                    Event::AIThinkStarted { .. } => {
                        self.thinking_buffer = Some(String::new());
                        self.events.push("🧠 Agent thinking...".into());
                        self.think_event_index = Some(self.events.len() - 1);
                    }
                    Event::AIThinkToken { token, .. } => {
                        if let Some(buf) = &mut self.thinking_buffer {
                            buf.push_str(token);
                            let display = format!("🧠 {}", Self::truncate(buf, 600));
                            if let Some(idx) = self.think_event_index
                                && idx < self.events.len()
                            {
                                self.events[idx] = display;
                            }
                        }
                    }
                    Event::AIThinkCompleted { .. } => {
                        let reasoning = frame.event.reasoning.as_deref().unwrap_or("").to_string();
                        let final_text = if !reasoning.is_empty() {
                            Self::truncate(&reasoning, 800).to_string()
                        } else if let Some(buf) = &self.thinking_buffer {
                            let text = buf.trim();
                            if text.is_empty() {
                                "Agent finished thinking".into()
                            } else {
                                Self::truncate(text, 800).to_string()
                            }
                        } else {
                            "Agent finished thinking".into()
                        };
                        let display = format!("🧠 {final_text}");
                        if let Some(idx) = self.think_event_index
                            && idx < self.events.len()
                        {
                            self.events[idx] = display;
                        } else {
                            self.events.push(display);
                        }
                        self.thinking_buffer = None;
                        self.think_event_index = None;
                    }
                    _ => {
                        let s = frame.event.event.format_readable_with_reasoning(
                            frame.event.reasoning.as_deref(),
                        );
                        if !s.is_empty() && !self.events.contains(&s) {
                            self.events.push(s);
                        }
                    }
                }
            }
        }
    }

    pub fn truncate(s: &str, max: usize) -> String {
        let total_chars = s.chars().count();
        if total_chars <= max {
            s.to_string()
        } else {
            let prefix: String = s.chars().take(max).collect();
            let remaining = total_chars - max;
            format!("{prefix}... [{remaining} more chars]")
        }
    }

    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let tasks = {
                    let mut c = client.lock().await;
                    c.list_tasks().await.ok().unwrap_or_default()
                };
                this.update(cx, |this, _cx| {
                    this.tasks = tasks;
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn cancel_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let mut c = client.lock().await;
                let _ = c.cancel_task(&task_id).await;
                this.update(cx, |this, cx| {
                    this.nav = Nav::TaskList;
                    this.refresh_tasks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn retry_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        if let DaemonState::Connected { client, .. } = &self.daemon {
            let client = client.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let mut c = client.lock().await;
                let _ = c.retry_task(&task_id).await;
                this.update(cx, |this, cx| {
                    this.nav = Nav::TaskList;
                    this.refresh_tasks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn select_task(&mut self, id: TaskId, cx: &mut Context<Self>) {
        self.nav = Nav::TaskDetail(id);
        cx.notify();
    }

    pub fn navigate_to(&mut self, target: Nav, cx: &mut Context<Self>) {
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

    pub fn is_thinking(&self) -> bool {
        self.thinking_buffer.is_some()
    }
}

impl Render for App {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_events();
        let weak_app = cx.weak_entity();
        let connected = self.is_connected();
        let connecting = self.is_connecting();

        let content: AnyElement = if connecting && !connected {
            views::render_connecting().into_any_element()
        } else if !connected && !self.showing_manual_dialog {
            views::render_disconnected(&weak_app).into_any_element()
        } else if !connected && self.showing_manual_dialog {
            views::render_manual_dialog(&weak_app).into_any_element()
        } else {
            match self.nav.clone() {
                Nav::TaskList => views::render_task_list(&self.tasks, &weak_app).into_any_element(),
                Nav::TaskDetail(task_id) => {
                    let task = self.current_task().cloned();
                    let events: Vec<String> = self.events.iter().rev().take(50).cloned().collect();
                    views::render_task_detail(
                        task,
                        &events,
                        task_id,
                        self.is_thinking(),
                        self.show_terminal,
                        &weak_app,
                    )
                    .into_any_element()
                }
                Nav::SubmitTask => views::render_submit_form(
                    self.description.as_ref(),
                    self.targets.as_ref(),
                    self.focus_field,
                    self.submitting,
                    self.submit_message.clone(),
                    &weak_app,
                )
                .into_any_element(),
            }
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(theme::BG_BASE)
            .child(render_sidebar(&self.nav, connected, &weak_app))
            .child(content)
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
                    .child("kxai"),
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
