use ratatui::text::Line;

pub struct ChatEntry {
    pub kind: ChatEntryKind,
    pub text: String,
    pub render_key: Option<u64>,
    pub cached_lines: Vec<Line<'static>>,
    pub cached_width: u16,
}

#[derive(PartialEq)]
pub enum ChatEntryKind {
    UserMessage,
    AssistantToken,
    ToolCall,
    ToolSuccess,
    ToolError,
    ResponseFooter,
    Separator,
}
