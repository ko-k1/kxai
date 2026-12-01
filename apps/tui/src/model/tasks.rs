use koteli_protocol::TaskSummary;
use koteli_shared::id::TaskId;

use super::graph::GraphData;
use super::thinking::{ThinkingAnimation, ThinkingPattern};

const MAX_TASK_EVENTS: usize = 500;
/// Characters of streamed reasoning kept while an agent thinks; the
/// display never shows more, so tokens past it are dropped.
///
/// WHY bounded: every token re-renders the buffer, so an unbounded buffer
/// grew memory and render cost with the length of the reasoning stream.
const THINKING_BUFFER_CAPACITY: usize = 800;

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
    /// The events of the task the detail view shows, or `None` outside it.
    pub detail_events: Option<TaskEvents>,
}

/// One task's events, by cursor: its kept history from the daemon, merged
/// with the live events that name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEvents {
    pub task_id: TaskId,
    pub by_cursor: std::collections::BTreeMap<u64, String>,
    /// Whether the daemon's kept history has arrived.
    pub loaded: bool,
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
            detail_events: None,
        }
    }

    /// Start collecting `task_id`'s events for its detail view.
    pub fn open_detail(&mut self, task_id: TaskId) {
        self.detail_events = Some(TaskEvents {
            task_id,
            by_cursor: std::collections::BTreeMap::new(),
            loaded: false,
        });
    }

    /// Keep a live event that names `task_id`, when its detail is open.
    pub fn record_task_event(&mut self, task_id: TaskId, cursor: u64, text: String) {
        if let Some(events) = self.detail_events.as_mut().filter(|e| e.task_id == task_id) {
            events.insert(cursor, text);
        }
    }

    /// Merge the daemon's kept history of `task_id`, when its detail is
    /// still open.
    pub fn load_task_events(&mut self, task_id: TaskId, history: Vec<(u64, String)>) {
        if let Some(events) = self.detail_events.as_mut().filter(|e| e.task_id == task_id) {
            for (cursor, text) in history {
                events.insert(cursor, text);
            }
            events.loaded = true;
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

    pub fn advance_thinking(&mut self, elapsed: std::time::Duration) -> bool {
        if let Some(ref mut anim) = self.thinking_animation {
            if !anim.advance_elapsed(elapsed) {
                return false;
            }
            self.think_tick += 1;
            let spinner = anim.current();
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
            return true;
        }
        false
    }

    pub fn start_thinking(&mut self) {
        self.thinking_buffer = Some(String::new());
        self.thinking_animation = Some(ThinkingAnimation::new(ThinkingPattern::Spinner));
        self.thinking_display = Some("Agent thinking...".into());
        self.think_tick = 0;
        let spinner = self.thinking_animation.as_mut().unwrap().advance();
        let display = format!("{spinner} Agent thinking...");
        self.push_bounded_event(display);
        self.think_event_index = Some(self.events.len() - 1);
    }

    pub fn add_think_token(&mut self, token: &str) {
        if let Some(buf) = &mut self.thinking_buffer {
            let remaining = THINKING_BUFFER_CAPACITY.saturating_sub(buf.chars().count());
            buf.extend(token.chars().take(remaining));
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
            self.push_bounded_event(final_text);
        }
        self.thinking_buffer = None;
        self.think_event_index = None;
        self.thinking_animation = None;
        self.thinking_display = None;
    }

    pub fn push_event(&mut self, text: &str) {
        if !text.is_empty() && !self.events.iter().any(|event| event == text) {
            self.push_bounded_event(text.to_string());
        }
    }

    fn push_bounded_event(&mut self, event: String) {
        if self.events.len() == MAX_TASK_EVENTS {
            self.events.remove(0);
            self.think_event_index = self
                .think_event_index
                .and_then(|index| index.checked_sub(1));
        }
        self.events.push(event);
    }
}

impl TaskEvents {
    // INVARIANT: at most MAX_TASK_EVENTS, the oldest dropped first.
    fn insert(&mut self, cursor: u64, text: String) {
        self.by_cursor.insert(cursor, text);
        while self.by_cursor.len() > MAX_TASK_EVENTS {
            self.by_cursor.pop_first();
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    let character_count = s.chars().count();
    if character_count <= max {
        s.to_string()
    } else {
        let prefix = s.chars().take(max).collect::<String>();
        format!(
            "{}...\n   [truncated, {} more chars]",
            prefix,
            character_count - max
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F5: the open task keeps its own live events and its history, merged
    /// by cursor; another task's events and a closed detail keep nothing.
    #[test]
    fn the_open_detail_keeps_only_its_tasks_events_by_cursor() {
        let mut tasks = TaskListModel::new();
        let open = TaskId::new();
        let other = TaskId::new();
        tasks.record_task_event(open, 1, "before the detail opened".into());
        assert_eq!(tasks.detail_events, None);

        tasks.open_detail(open);
        tasks.record_task_event(open, 7, "live".into());
        tasks.record_task_event(other, 8, "another task".into());
        tasks.load_task_events(other, vec![(1, "another history".into())]);
        tasks.load_task_events(open, vec![(2, "created".into()), (3, "started".into())]);

        let events = tasks.detail_events.as_ref().unwrap();
        assert!(events.loaded);
        assert_eq!(
            events.by_cursor.values().collect::<Vec<_>>(),
            ["created", "started", "live"]
        );
    }

    #[test]
    fn event_history_is_bounded_and_preserves_newest_entries() {
        let mut tasks = TaskListModel::new();
        for index in 0..MAX_TASK_EVENTS + 20 {
            tasks.push_event(&format!("event-{index}"));
        }

        assert_eq!(tasks.events.len(), MAX_TASK_EVENTS);
        assert_eq!(tasks.events.first().unwrap(), "event-20");
        assert_eq!(
            tasks.events.last().unwrap(),
            &format!("event-{}", MAX_TASK_EVENTS + 19)
        );
    }

    #[test]
    fn thinking_truncation_is_utf8_safe() {
        let input = "界".repeat(801);

        let output = truncate(&input, 800);

        assert!(output.starts_with(&"界".repeat(800)));
        assert!(output.contains("1 more chars"));
    }

    #[test]
    fn thinking_buffer_stops_growing_at_its_capacity() {
        let mut tasks = TaskListModel::new();
        tasks.start_thinking();
        for _ in 0..10_000 {
            tasks.add_think_token("界界界");
        }

        let buffered = tasks.thinking_buffer.as_ref().unwrap().chars().count();
        assert_eq!(buffered, THINKING_BUFFER_CAPACITY);
    }

    #[test]
    fn short_reasoning_is_kept_whole() {
        let mut tasks = TaskListModel::new();
        tasks.start_thinking();
        tasks.add_think_token("plan the change");

        assert_eq!(tasks.thinking_buffer.as_deref(), Some("plan the change"));
    }
}
