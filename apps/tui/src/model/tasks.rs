use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use kxai_shared::id::TaskId;
use kxai_shared::protocol::TaskSummary;

use super::graph::GraphData;

pub struct TaskListModel {
    pub tasks: Vec<TaskSummary>,
    pub events: Vec<String>,
    pub selected: usize,
    pub thinking_buffer: Option<String>,
    pub think_event_index: Option<usize>,
    pub thinking_animation: Option<ThinkingAnimation>,
    pub thinking_display: Option<String>,
    pub think_tick: u64,
    pub graph: GraphData,
}

impl TaskListModel {
    pub fn new() -> Self {
        Self {
            tasks: Vec::new(),
            events: Vec::new(),
            selected: 0,
            thinking_buffer: None,
            think_event_index: None,
            thinking_animation: None,
            thinking_display: None,
            think_tick: 0,
            graph: GraphData::new(),
        }
    }

    pub fn select_next(&mut self) {
        let len = self.tasks.len();
        if len > 0 {
            self.selected = (self.selected + 1).min(len - 1);
        }
    }

    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn selected_task(&self) -> Option<&TaskSummary> {
        self.tasks.get(self.selected)
    }

    pub fn detail_task(&self, id: &TaskId) -> Option<TaskSummary> {
        let id_str = id.to_string();
        self.tasks.iter().find(|t| t.id == id_str).cloned()
    }

    pub fn is_thinking(&self) -> bool {
        self.thinking_buffer.is_some()
    }

    pub fn advance_thinking(&mut self) {
        if let Some(ref mut anim) = self.thinking_animation {
            self.think_tick += 1;
            let spinner = anim.advance();
            let text = self
                .thinking_display
                .as_deref()
                .unwrap_or("Agent thinking...");
            let display = format!("{spinner} {text}");
            if let Some(idx) = self.think_event_index
                && idx < self.events.len()
            {
                self.events[idx] = display;
            }
        }
    }

    pub fn start_thinking(&mut self) {
        self.thinking_buffer = Some(String::new());
        self.thinking_animation = Some(ThinkingAnimation::new(ThinkingPattern::Spinner));
        self.thinking_display = Some("Agent thinking...".into());
        self.think_tick = 0;
        let spinner = self.thinking_animation.as_mut().unwrap().advance();
        let display = format!("{spinner} Agent thinking...");
        self.events.push(display);
        self.think_event_index = Some(self.events.len() - 1);
    }

    pub fn add_think_token(&mut self, token: &str) {
        if let Some(buf) = &mut self.thinking_buffer {
            buf.push_str(token);
            let truncated = truncate(buf, 600);
            self.thinking_display = Some(truncated.clone());
            let spinner = self.thinking_animation.as_ref().map_or("", |a| a.current());
            let display = format!("{spinner} {truncated}");
            if let Some(idx) = self.think_event_index
                && idx < self.events.len()
            {
                self.events[idx] = display;
            }
        }
    }

    pub fn finish_thinking(&mut self, reason: String) {
        let final_text = if !reason.is_empty() {
            truncate(&reason, 800).to_string()
        } else if let Some(buf) = &self.thinking_buffer {
            let text = buf.trim();
            if text.is_empty() {
                "Agent finished thinking".into()
            } else {
                truncate(text, 800).to_string()
            }
        } else {
            "Agent finished thinking".into()
        };
        if let Some(idx) = self.think_event_index
            && idx < self.events.len()
        {
            self.events[idx] = final_text;
        } else {
            self.events.push(final_text);
        }
        self.thinking_buffer = None;
        self.think_event_index = None;
        self.thinking_animation = None;
        self.thinking_display = None;
    }

    pub fn push_event(&mut self, text: &str) {
        if !text.is_empty() && !self.events.contains(&text.to_string()) {
            self.events.push(text.to_string());
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!(
            "{}...\n   [truncated, {} more chars]",
            &s[..max],
            s.len() - max
        )
    }
}
