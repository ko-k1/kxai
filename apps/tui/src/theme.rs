//! TUI theme state and persistence service.
//!
//! Kept outside `view` so rendering remains free of direct filesystem I/O.

use std::{
    cell::{Cell, RefCell},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use koteli_shared::config_dir;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, Clear},
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_THEME_NAME: &str = "default";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub background: Color,
    pub surface: Color,
    pub selected: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub muted_light: Color,
    pub accent: Color,
    pub accent_alt: Color,
    pub success: Color,
    pub warn: Color,
    pub error: Color,
    pub user_bg: Color,
    pub code_bg: Color,
    pub code_border: Color,
    pub code_label: Color,
    pub heading_1: Color,
    pub heading_2: Color,
    pub heading_3: Color,
    pub link: Color,
    pub quote: Color,
    pub quote_bar: Color,
    pub list_marker: Color,
    pub table_border: Color,
    pub rule: Color,
    pub inline_code_fg: Color,
    pub inline_code_bg: Color,
    pub diff_add_bg: Color,
    pub diff_remove_bg: Color,
    /// Background of selected transcript text.
    pub selection: Color,
    /// Background of a transcript search match.
    pub search_match: Color,
    /// Background of the current transcript search match.
    pub search_current: Color,
    /// Background of the transcript mode's cursor row.
    pub cursor_line: Color,
    pub logo_start: Color,
    pub logo_end: Color,
}

#[derive(Clone, Copy)]
struct BasePalette {
    background: Color,
    surface: Color,
    selected: Color,
    border: Color,
    text: Color,
    muted: Color,
    accent: Color,
    accent_alt: Color,
    success: Color,
    warn: Color,
    error: Color,
}

impl Theme {
    const fn from_palette(palette: BasePalette) -> Self {
        Self {
            background: palette.background,
            surface: palette.surface,
            selected: palette.selected,
            border: palette.border,
            text: palette.text,
            muted: palette.muted,
            muted_light: mix_colors(palette.muted, palette.text, 55),
            accent: palette.accent,
            accent_alt: palette.accent_alt,
            success: palette.success,
            warn: palette.warn,
            error: palette.error,
            user_bg: mix_colors(palette.surface, palette.selected, 45),
            code_bg: palette.selected,
            code_border: mix_colors(palette.border, palette.muted, 30),
            code_label: mix_colors(palette.muted, palette.text, 55),
            heading_1: palette.warn,
            heading_2: mix_colors(palette.warn, palette.text, 35),
            heading_3: mix_colors(palette.warn, palette.text, 60),
            link: palette.accent_alt,
            quote: mix_colors(palette.muted, palette.text, 40),
            quote_bar: palette.accent_alt,
            list_marker: mix_colors(palette.muted, palette.text, 55),
            table_border: mix_colors(palette.border, palette.muted, 40),
            rule: palette.border,
            inline_code_fg: palette.accent_alt,
            inline_code_bg: palette.selected,
            diff_add_bg: mix_colors(palette.background, palette.success, 20),
            diff_remove_bg: mix_colors(palette.background, palette.error, 20),
            selection: mix_colors(palette.selected, palette.accent, 35),
            search_match: mix_colors(palette.background, palette.warn, 30),
            search_current: mix_colors(palette.background, palette.warn, 65),
            cursor_line: mix_colors(palette.selected, palette.accent, 18),
            logo_start: palette.accent_alt,
            logo_end: palette.accent,
        }
    }
}

#[derive(Clone, Copy)]
struct NamedTheme {
    name: &'static str,
    colors: Theme,
}

const BUILTIN_THEMES: &[NamedTheme] = &[
    NamedTheme {
        name: DEFAULT_THEME_NAME,
        colors: Theme {
            background: Color::Reset,
            ..Theme::from_palette(rgb_palette([
                0x0d1117, 0x161b22, 0x21262d, 0x30363d, 0xe6edf3, 0x8b949e, 0x9c73d9, 0x819dd6,
                0x66d49d, 0xdea266, 0xd15e86,
            ]))
        },
    },
    NamedTheme {
        name: "terminal",
        colors: Theme {
            muted_light: Color::Gray,
            code_label: Color::Gray,
            heading_2: Color::Yellow,
            heading_3: Color::Gray,
            quote: Color::Gray,
            list_marker: Color::Gray,
            diff_add_bg: Color::Reset,
            diff_remove_bg: Color::Reset,
            ..Theme::from_palette(BasePalette {
                background: Color::Reset,
                surface: Color::Reset,
                selected: Color::DarkGray,
                border: Color::DarkGray,
                text: Color::Reset,
                muted: Color::DarkGray,
                accent: Color::Magenta,
                accent_alt: Color::Cyan,
                success: Color::Green,
                warn: Color::Yellow,
                error: Color::Red,
            })
        },
    },
    NamedTheme {
        name: "gruvbox",
        colors: Theme::from_palette(rgb_palette([
            0x282828, 0x32302f, 0x3c3836, 0x504945, 0xebdbb2, 0xa89984, 0xd79921, 0x83a598,
            0xb8bb26, 0xfe8019, 0xfb4934,
        ])),
    },
    NamedTheme {
        name: "aura",
        colors: Theme::from_palette(rgb_palette([
            0x15141b, 0x1a1826, 0x29263c, 0x3d375e, 0xedecee, 0x6d6d6d, 0xa277ff, 0x82e2ff,
            0x61ffca, 0xffca85, 0xff6767,
        ])),
    },
    NamedTheme {
        name: "catppuccin",
        colors: Theme::from_palette(rgb_palette([
            0x1e1e2e, 0x313244, 0x45475a, 0x585b70, 0xcdd6f4, 0x7f849c, 0xcba6f7, 0x89b4fa,
            0xa6e3a1, 0xf9e2af, 0xf38ba8,
        ])),
    },
    NamedTheme {
        name: "dracula",
        colors: Theme::from_palette(rgb_palette([
            0x282a36, 0x343746, 0x44475a, 0x6272a4, 0xf8f8f2, 0x6272a4, 0xbd93f9, 0x8be9fd,
            0x50fa7b, 0xffb86c, 0xff5555,
        ])),
    },
    NamedTheme {
        name: "monokai",
        colors: Theme::from_palette(rgb_palette([
            0x272822, 0x2f3029, 0x49483e, 0x75715e, 0xf8f8f2, 0x90908a, 0xae81ff, 0x66d9ef,
            0xa6e22e, 0xe6db74, 0xf92672,
        ])),
    },
    NamedTheme {
        name: "nord",
        colors: Theme::from_palette(rgb_palette([
            0x2e3440, 0x3b4252, 0x434c5e, 0x4c566a, 0xeceff4, 0x7f8ea3, 0x88c0d0, 0x81a1c1,
            0xa3be8c, 0xebcb8b, 0xbf616a,
        ])),
    },
    NamedTheme {
        name: "kanagawa",
        colors: Theme::from_palette(rgb_palette([
            0x1f1f28, 0x2a2a37, 0x363646, 0x54546d, 0xdcd7ba, 0x727169, 0x957fb8, 0x7e9cd8,
            0x98bb6c, 0xe6c384, 0xe46876,
        ])),
    },
    NamedTheme {
        name: "ayu",
        colors: Theme::from_palette(rgb_palette([
            0x0b0e14, 0x11151c, 0x1b2733, 0x273747, 0xbfbdb6, 0x565b66, 0xe6b450, 0x59c2ff,
            0xaad94c, 0xffb454, 0xf07178,
        ])),
    },
    NamedTheme {
        name: "tokyo-night",
        colors: Theme::from_palette(rgb_palette([
            0x1a1b26, 0x24283b, 0x292e42, 0x3b4261, 0xc0caf5, 0x565f89, 0x7aa2f7, 0x7dcfff,
            0x9ece6a, 0xe0af68, 0xf7768e,
        ])),
    },
    NamedTheme {
        name: "solarized-dark",
        colors: Theme::from_palette(rgb_palette([
            0x002b36, 0x073642, 0x0b3f49, 0x586e75, 0x93a1a1, 0x657b83, 0x268bd2, 0x2aa198,
            0x859900, 0xb58900, 0xdc322f,
        ])),
    },
    NamedTheme {
        name: "one-dark",
        colors: Theme::from_palette(rgb_palette([
            0x282c34, 0x2c313c, 0x3e4451, 0x4b5263, 0xabb2bf, 0x5c6370, 0xc678dd, 0x61afef,
            0x98c379, 0xe5c07b, 0xe06c75,
        ])),
    },
    NamedTheme {
        name: "rose-pine",
        colors: Theme::from_palette(rgb_palette([
            0x191724, 0x1f1d2e, 0x26233a, 0x403d52, 0xe0def4, 0x6e6a86, 0xc4a7e7, 0x9ccfd8,
            0x9ccfd8, 0xf6c177, 0xeb6f92,
        ])),
    },
    NamedTheme {
        name: "everforest",
        colors: Theme::from_palette(rgb_palette([
            0x2d353b, 0x343f44, 0x3d484d, 0x475258, 0xd3c6aa, 0x859289, 0xa7c080, 0x7fbbb3,
            0xa7c080, 0xdbbc7f, 0xe67e80,
        ])),
    },
];

const DEFAULT_THEME: Theme = BUILTIN_THEMES[0].colors;

// ponytail: the TUI renders on one thread; move this into App if rendering becomes multi-threaded.
thread_local! {
    static ACTIVE_THEME: Cell<Theme> = const { Cell::new(DEFAULT_THEME) };
    static ACTIVE_THEME_NAME: RefCell<String> = RefCell::new(DEFAULT_THEME_NAME.to_string());
    static THEME_REVISION: Cell<u64> = const { Cell::new(0) };
    static SHELL_THEME_COLORS: Cell<bool> = const { Cell::new(true) };
    static BACKDROP: Cell<Option<Color>> = const { Cell::new(None) };
}

/// The colour the terminal reported behind a cell with no background of its
/// own (OSC 11), or `None` when it did not say.
pub fn backdrop() -> Option<Color> {
    BACKDROP.get()
}

pub fn set_backdrop(color: Option<Color>) {
    BACKDROP.set(color);
}

/// The colour a cell left on the theme's background shows: that background
/// when the theme paints one, the terminal's own when the theme leaves it
/// transparent and the terminal said which, else `None`.
pub fn ground() -> Option<Color> {
    match theme().background {
        Color::Reset => backdrop(),
        background @ Color::Rgb(..) => Some(background),
        _ => None,
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    background: String,
    surface: String,
    selected: String,
    border: String,
    text: String,
    muted: String,
    accent: String,
    accent_alt: String,
    success: String,
    warning: String,
    error: String,
}

impl ThemeFile {
    fn into_theme(self) -> Result<Theme, String> {
        Ok(Theme::from_palette(BasePalette {
            background: parse_color("background", &self.background)?,
            surface: parse_color("surface", &self.surface)?,
            selected: parse_color("selected", &self.selected)?,
            border: parse_color("border", &self.border)?,
            text: parse_color("text", &self.text)?,
            muted: parse_color("muted", &self.muted)?,
            accent: parse_color("accent", &self.accent)?,
            accent_alt: parse_color("accent_alt", &self.accent_alt)?,
            success: parse_color("success", &self.success)?,
            warn: parse_color("warning", &self.warning)?,
            error: parse_color("error", &self.error)?,
        }))
    }
}

impl From<Theme> for ThemeFile {
    fn from(theme: Theme) -> Self {
        Self {
            background: color_value(theme.background),
            surface: color_value(theme.surface),
            selected: color_value(theme.selected),
            border: color_value(theme.border),
            text: color_value(theme.text),
            muted: color_value(theme.muted),
            accent: color_value(theme.accent),
            accent_alt: color_value(theme.accent_alt),
            success: color_value(theme.success),
            warning: color_value(theme.warn),
            error: color_value(theme.error),
        }
    }
}

#[inline]
pub fn theme() -> Theme {
    ACTIVE_THEME.get()
}

pub fn active_theme_name() -> String {
    ACTIVE_THEME_NAME.with(|name| name.borrow().clone())
}

pub fn theme_revision() -> u64 {
    THEME_REVISION.get()
}

pub(crate) fn shell_theme_colors() -> bool {
    SHELL_THEME_COLORS.get()
}

pub(crate) fn set_shell_theme_colors(enabled: bool) -> Result<(), String> {
    save_shell_theme_colors_to(&shell_theme_colors_path(), enabled)
}

#[cfg(test)]
pub(crate) fn set_shell_theme_colors_for_test(enabled: bool) {
    SHELL_THEME_COLORS.set(enabled);
}

pub fn builtin_theme_names() -> Vec<&'static str> {
    BUILTIN_THEMES.iter().map(|theme| theme.name).collect()
}

pub fn user_theme_names() -> Vec<String> {
    user_theme_names_in(&themes_dir())
}

pub fn preview_theme(name: &str) -> Option<Theme> {
    resolve_theme_from(&themes_dir(), name)
        .ok()
        .map(|(_, colors)| colors)
}

pub fn set_theme_preview(name: &str, colors: Theme) {
    ACTIVE_THEME.set(colors);
    ACTIVE_THEME_NAME.with(|active| *active.borrow_mut() = name.to_string());
    THEME_REVISION.set(THEME_REVISION.get().wrapping_add(1));
}

pub fn set_theme(name: &str) -> Result<String, String> {
    let name = apply_theme_from(&themes_dir(), name)?;
    let selection = selection_path();
    if let Some(parent) = selection.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!("theme changed to {name}, but could not create config directory: {error}")
        })?;
    }
    fs::write(&selection, &name).map_err(|error| {
        format!(
            "theme changed to {name}, but could not save {}: {error}",
            selection.display()
        )
    })?;
    Ok(name)
}

pub fn load_saved_theme() {
    load_shell_theme_colors_from(&shell_theme_colors_path());
    let Ok(name) = fs::read_to_string(selection_path()) else {
        return;
    };
    let _ = apply_theme_from(&themes_dir(), name.trim());
}

pub fn create_user_theme(name: &str) -> Result<PathBuf, String> {
    let name = normalize_name(name)?;
    if builtin(&name).is_some() {
        return Err(format!("'{name}' is a built-in theme name"));
    }

    let dir = themes_dir();
    fs::create_dir_all(&dir)
        .map_err(|error| format!("could not create {}: {error}", dir.display()))?;
    let path = dir.join(format!("{name}.toml"));
    let contents = toml::to_string_pretty(&ThemeFile::from(theme()))
        .map_err(|error| format!("could not serialize theme: {error}"))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    writeln!(
        file,
        "# KOTELI TUI theme. Colors use #RRGGBB or terminal color names.\n{contents}"
    )
    .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    Ok(path)
}

pub fn clear(f: &mut Frame, area: Rect) {
    f.render_widget(Clear, area);
    f.render_widget(
        Block::default().style(Style::default().fg(theme().text).bg(theme().background)),
        area,
    );
}

/// How far a hovered row's background shifts toward the foreground text.
const HOVER_LIFT_PERCENT: u32 = 12;

/// Background for a hoverable row while the pointer rests on it: `base` nudged
/// toward the text color, so the lift reads as hover without looking like a
/// selection. One helper keeps every hoverable surface lifting by the same
/// amount.
pub fn hover_bg(base: Color) -> Color {
    mix_colors(base, theme().text, HOVER_LIFT_PERCENT)
}

pub fn blend(start: Color, end: Color, amount: f64) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let (Color::Rgb(sr, sg, sb), Color::Rgb(er, eg, eb)) = (start, end) else {
        return if amount < 0.5 { start } else { end };
    };
    let channel =
        |start: u8, end: u8| (start as f64 + (end as f64 - start as f64) * amount).round() as u8;
    Color::Rgb(channel(sr, er), channel(sg, eg), channel(sb, eb))
}

pub fn state_color(state: &str) -> Color {
    let theme = theme();
    match koteli_protocol::TaskStateCategory::from_state(state) {
        koteli_protocol::TaskStateCategory::Active => theme.accent,
        koteli_protocol::TaskStateCategory::Succeeded => theme.success,
        koteli_protocol::TaskStateCategory::Failed => theme.error,
        koteli_protocol::TaskStateCategory::Waiting => theme.warn,
        koteli_protocol::TaskStateCategory::Cancelled => theme.muted,
        koteli_protocol::TaskStateCategory::Unknown => theme.text,
    }
}

fn apply_theme_from(dir: &Path, name: &str) -> Result<String, String> {
    let (name, colors) = resolve_theme_from(dir, name)?;
    set_theme_preview(&name, colors);
    Ok(name)
}

fn resolve_theme_from(dir: &Path, name: &str) -> Result<(String, Theme), String> {
    let name = normalize_name(name)?;
    let colors = match builtin(&name) {
        Some(theme) => theme,
        None => {
            let path = dir.join(format!("{name}.toml"));
            let contents = fs::read_to_string(&path)
                .map_err(|_| format!("theme '{name}' not found; run /theme to list themes"))?;
            toml::from_str::<ThemeFile>(&contents)
                .map_err(|error| format!("invalid theme {}: {error}", path.display()))?
                .into_theme()?
        }
    };
    Ok((name, colors))
}

fn builtin(name: &str) -> Option<Theme> {
    BUILTIN_THEMES
        .iter()
        .find(|theme| theme.name == name)
        .map(|theme| theme.colors)
}

fn user_theme_names_in(dir: &Path) -> Vec<String> {
    let mut names = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("toml"))
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
        })
        .filter(|name| normalize_name(name).as_deref() == Ok(name.as_str()))
        .filter(|name| builtin(name).is_none())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

fn normalize_name(name: &str) -> Result<String, String> {
    let name = name.trim().to_ascii_lowercase();
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err("theme names may contain only letters, numbers, '-' and '_'".to_string());
    }
    Ok(name)
}

fn themes_dir() -> PathBuf {
    config_root().join("themes")
}

fn selection_path() -> PathBuf {
    config_root().join("theme")
}

fn shell_theme_colors_path() -> PathBuf {
    config_root().join("shell-theme-colors")
}

fn load_shell_theme_colors_from(path: &Path) {
    let enabled = fs::read_to_string(path)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(true);
    SHELL_THEME_COLORS.set(enabled);
}

fn save_shell_theme_colors_to(path: &Path, enabled: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create config directory: {error}"))?;
    }
    fs::write(path, enabled.to_string())
        .map_err(|error| format!("could not save {}: {error}", path.display()))?;
    SHELL_THEME_COLORS.set(enabled);
    Ok(())
}

/// The directory holding the user's theme files: `~/.koteli`.
///
/// The same directory as every other user setting, on every platform, so a
/// theme travels with the rest of the configuration.
fn config_root() -> PathBuf {
    config_dir::home().unwrap_or_else(|| std::env::temp_dir().join(config_dir::DIR_NAME))
}

fn parse_color(field: &str, value: &str) -> Result<Color, String> {
    let value = value.trim().to_ascii_lowercase();
    let named = match value.as_str() {
        "reset" | "default" => Some(Color::Reset),
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "gray" | "grey" => Some(Color::Gray),
        "dark-gray" | "dark-grey" => Some(Color::DarkGray),
        "light-red" => Some(Color::LightRed),
        "light-green" => Some(Color::LightGreen),
        "light-yellow" => Some(Color::LightYellow),
        "light-blue" => Some(Color::LightBlue),
        "light-magenta" => Some(Color::LightMagenta),
        "light-cyan" => Some(Color::LightCyan),
        "white" => Some(Color::White),
        _ => None,
    };
    if let Some(color) = named {
        return Ok(color);
    }

    let hex = value.strip_prefix('#').unwrap_or(&value);
    if hex.len() == 6
        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        && let Ok(value) = u32::from_str_radix(hex, 16)
    {
        return Ok(rgb(value));
    }
    Err(format!("{field} must be #RRGGBB or a terminal color name"))
}

fn color_value(color: Color) -> String {
    match color {
        Color::Rgb(red, green, blue) => format!("#{red:02X}{green:02X}{blue:02X}"),
        Color::Reset => "reset".to_string(),
        Color::Black => "black".to_string(),
        Color::Red => "red".to_string(),
        Color::Green => "green".to_string(),
        Color::Yellow => "yellow".to_string(),
        Color::Blue => "blue".to_string(),
        Color::Magenta => "magenta".to_string(),
        Color::Cyan => "cyan".to_string(),
        Color::Gray => "gray".to_string(),
        Color::DarkGray => "dark-gray".to_string(),
        Color::LightRed => "light-red".to_string(),
        Color::LightGreen => "light-green".to_string(),
        Color::LightYellow => "light-yellow".to_string(),
        Color::LightBlue => "light-blue".to_string(),
        Color::LightMagenta => "light-magenta".to_string(),
        Color::LightCyan => "light-cyan".to_string(),
        Color::White => "white".to_string(),
        Color::Indexed(index) => format!("#{index:02X}{index:02X}{index:02X}"),
    }
}

const fn rgb(value: u32) -> Color {
    Color::Rgb(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    )
}

const fn rgb_palette(values: [u32; 11]) -> BasePalette {
    BasePalette {
        background: rgb(values[0]),
        surface: rgb(values[1]),
        selected: rgb(values[2]),
        border: rgb(values[3]),
        text: rgb(values[4]),
        muted: rgb(values[5]),
        accent: rgb(values[6]),
        accent_alt: rgb(values[7]),
        success: rgb(values[8]),
        warn: rgb(values[9]),
        error: rgb(values[10]),
    }
}

/// Blend `start` toward `end`, where `end_percent` is how much of `end` shows
/// through: `0` yields `start`, `100` yields `end`.
///
/// Named terminal colors carry no channels to interpolate, so any pair that is
/// not fully RGB collapses to `end` rather than approximating a blend.
pub(crate) const fn mix_colors(start: Color, end: Color, end_percent: u32) -> Color {
    match (start, end) {
        (Color::Rgb(sr, sg, sb), Color::Rgb(er, eg, eb)) => Color::Rgb(
            mix_channel(sr, er, end_percent),
            mix_channel(sg, eg, end_percent),
            mix_channel(sb, eb, end_percent),
        ),
        (_, end) => end,
    }
}

const fn mix_channel(start: u8, end: u8, end_percent: u32) -> u8 {
    ((start as u32 * (100 - end_percent) + end as u32 * end_percent) / 100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "koteli-{name}-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    #[test]
    fn builtins_and_custom_toml_switch_the_complete_palette() {
        for expected in [
            "terminal",
            "gruvbox",
            "aura",
            "catppuccin",
            "dracula",
            "monokai",
            "nord",
            "kanagawa",
            "ayu",
        ] {
            assert!(builtin_theme_names().contains(&expected));
        }

        let dir = temp_path("theme");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("custom.toml"),
            r##"background = "#010203"
surface = "#111213"
selected = "#212223"
border = "#313233"
text = "#F1F2F3"
muted = "#717273"
accent = "#A10203"
accent_alt = "#01A203"
success = "#01B203"
warning = "#B1B203"
error = "#B10203"
"##,
        )
        .unwrap();

        apply_theme_from(&dir, "terminal").unwrap();
        assert_eq!(theme().background, Color::Reset);
        assert_eq!(theme().success, Color::Green);

        apply_theme_from(&dir, "custom").unwrap();
        assert_eq!(active_theme_name(), "custom");
        assert_eq!(theme().background, Color::Rgb(1, 2, 3));
        assert_eq!(theme().accent, Color::Rgb(161, 2, 3));
        assert_ne!(theme().code_bg, DEFAULT_THEME.code_bg);
        assert_ne!(theme().diff_add_bg, DEFAULT_THEME.diff_add_bg);

        apply_theme_from(&dir, DEFAULT_THEME_NAME).unwrap();
        assert_eq!(theme().background, Color::Reset);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn shell_theme_color_preference_defaults_and_round_trips() {
        let dir = temp_path("shell-theme-colors");
        let path = dir.join("shell-theme-colors");

        set_shell_theme_colors_for_test(false);
        load_shell_theme_colors_from(&path);
        assert!(shell_theme_colors());

        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "invalid").unwrap();
        set_shell_theme_colors_for_test(false);
        load_shell_theme_colors_from(&path);
        assert!(shell_theme_colors());

        save_shell_theme_colors_to(&path, false).unwrap();
        assert!(!shell_theme_colors());
        assert_eq!(fs::read_to_string(&path).unwrap(), "false");
        set_shell_theme_colors_for_test(true);
        load_shell_theme_colors_from(&path);
        assert!(!shell_theme_colors());

        save_shell_theme_colors_to(&path, true).unwrap();
        assert!(shell_theme_colors());
        assert_eq!(fs::read_to_string(&path).unwrap(), "true");

        let not_a_dir = dir.join("file");
        fs::write(&not_a_dir, "").unwrap();
        assert!(save_shell_theme_colors_to(&not_a_dir.join("preference"), false).is_err());
        assert!(shell_theme_colors());

        let _ = fs::remove_dir_all(dir);
    }
}
