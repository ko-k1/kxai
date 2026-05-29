use ratatui::style::Color;

pub const ACCENT: Color = Color::Rgb(95, 62, 251);
pub const SUCCESS: Color = Color::Rgb(63, 185, 80);
pub const WARN: Color = Color::Rgb(210, 153, 34);
pub const ERROR: Color = Color::Rgb(248, 81, 73);
pub const MUTED: Color = Color::Rgb(139, 148, 158);
pub const MUTED_LIGHT: Color = Color::Rgb(160, 170, 180);
pub const SURFACE: Color = Color::Rgb(22, 27, 34);
pub const BORDER: Color = Color::Rgb(48, 54, 61);
pub const SELECTED: Color = Color::Rgb(33, 38, 45);
pub const TEXT: Color = Color::Rgb(230, 237, 243);

pub fn state_color(state: &str) -> Color {
    match state {
        "running" | "in_progress" => ACCENT,
        "completed" | "success" => SUCCESS,
        "failed" => ERROR,
        "queued" | "pending" => WARN,
        "cancelled" => MUTED,
        _ => TEXT,
    }
}
