use std::sync::Arc;

use kxai_core::chat::{ChatBackend, ChatConfig, ChatEvent, ConversationalAgent};
use kxai_core::tool::{ChatMessage, Tool};
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use tokio::sync::mpsc;

pub struct ChatEntry {
    pub kind: ChatEntryKind,
    pub text: String,
}

pub enum ChatEntryKind {
    UserMessage,
    AssistantToken,
    ToolCall,
    ToolSuccess,
    ToolError,
    System,
}

pub struct ChatUi {
    pub input: String,
    pub entries: Vec<ChatEntry>,
    pub scroll: usize,
    pub agent_busy: bool,
    pub should_exit: bool,
    pub thinking_anim: Option<ThinkingAnimation>,

    messages: Vec<ChatMessage>,
    backend: Arc<dyn ChatBackend>,
    tools: Vec<Arc<dyn Tool>>,
    config: ChatConfig,

    event_rx: mpsc::UnboundedReceiver<ChatEvent>,
    result_rx: tokio::sync::oneshot::Receiver<Vec<ChatMessage>>,
    pending_input: Option<String>,
}

impl ChatUi {
    pub fn with_config(
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn Tool>>,
        config: ChatConfig,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (_done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<ChatMessage>>();

        let entries = vec![ChatEntry {
            kind: ChatEntryKind::System,
            text: "kxai chat — type a message and press Enter".into(),
        }];

        let _ = tx; // keep alive

        Self {
            input: String::new(),
            entries,
            scroll: 0,
            agent_busy: false,
            should_exit: false,
            thinking_anim: None,
            messages: Vec::new(),
            backend,
            tools,
            config,
            event_rx: rx,
            result_rx: done_rx,
            pending_input: None,
        }
    }

    pub fn send(&mut self) {
        let input = self.input.trim().to_string();
        if input.is_empty() || self.agent_busy {
            return;
        }

        match input.as_str() {
            "/help" => {
                self.entries.push(ChatEntry {
                    kind: ChatEntryKind::System,
                    text: "/exit  Quit\n/help  Show this\n/clear  Clear conversation".into(),
                });
                self.input.clear();
                return;
            }
            "/clear" => {
                self.entries.clear();
                self.messages.clear();
                self.input.clear();
                return;
            }
            "/exit" | "/quit" => {
                self.should_exit = true;
                return;
            }
            _ => {}
        }

        self.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: input.clone(),
        });
        self.input.clear();

        self.pending_input = Some(input);
    }

    pub fn poll_events(&mut self) {
        if self.pending_input.is_some() && !self.agent_busy {
            self.start_processing();
        }

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                ChatEvent::Token(text) => {
                    if let Some(last) = self.entries.last_mut()
                        && matches!(last.kind, ChatEntryKind::AssistantToken)
                    {
                        last.text.push_str(&text);
                        continue;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::AssistantToken,
                        text,
                    });
                }
                ChatEvent::ToolCallMade { name, args, .. } => {
                    let args_str = serde_json::to_string_pretty(&args).unwrap_or_default();
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolCall,
                        text: format!("[{name}] {args_str}"),
                    });
                }
                ChatEvent::ToolSuccess { summary, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolSuccess,
                        text: summary,
                    });
                }
                ChatEvent::ToolError { name, error, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolError,
                        text: format!("{name}: {error}"),
                    });
                }
                ChatEvent::ConfirmRequest { details, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::System,
                        text: format!("[confirmation needed] {details}"),
                    });
                }
                ChatEvent::Done => {
                    self.agent_busy = false;
                    self.thinking_anim = None;
                    self.pending_input = None;
                    if let Ok(updated) = self.result_rx.try_recv() {
                        self.messages = updated;
                    }
                    self.scroll_to_end();
                }
            }
        }
    }

    fn start_processing(&mut self) {
        let input = match self.pending_input.take() {
            Some(s) => s,
            None => return,
        };

        let messages = self.messages.clone();
        let backend = self.backend.clone();
        let tools = self.tools.clone();
        let config = self.config.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<ChatMessage>>();

        self.event_rx = rx;
        self.result_rx = done_rx;
        self.agent_busy = true;
        self.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));

        tokio::spawn(async move {
            let mut agent = ConversationalAgent::new(backend, tools, config);
            agent.conversation.messages = messages;
            let _ = agent.process_turn(input, tx).await;
            let _ = done_tx.send(agent.conversation.messages);
        });
    }

    pub fn advance_thinking(&mut self) {
        if let Some(ref mut anim) = self.thinking_anim {
            anim.next();
        }
    }

    pub fn scroll_up(&mut self) {
        if self.scroll > 0 {
            self.scroll -= 1;
        }
    }

    pub fn scroll_down(&mut self) {
        let max = self.entries.len().saturating_sub(1);
        if self.scroll < max {
            self.scroll += 1;
        }
    }

    fn scroll_to_end(&mut self) {
        self.scroll = self.entries.len().saturating_sub(1);
    }
}
