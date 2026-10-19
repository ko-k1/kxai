use gpui::Rgba;

pub const fn hex(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

const fn with_alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

// Slate dark palette; text tokens keep at least 4.5:1 against BG_BASE.
pub const BG_BASE: Rgba = hex(0x0f172a);
pub const BG_SIDEBAR: Rgba = hex(0x0b1220);
pub const BG_SURFACE: Rgba = hex(0x1b2336);
pub const BG_HOVER: Rgba = hex(0x232d44);
pub const BG_ACTIVE: Rgba = hex(0x2a3550);
pub const BG_CODE: Rgba = hex(0x0a0f1c);
pub const BG_USER: Rgba = hex(0x1e293b);

pub const TEXT_PRIMARY: Rgba = hex(0xf1f5f9);
pub const TEXT_SECONDARY: Rgba = hex(0x94a3b8);
pub const TEXT_MUTED: Rgba = hex(0x64748b);
pub const TEXT_ON_ACCENT: Rgba = hex(0x0f172a);

pub const ACCENT_BLUE: Rgba = hex(0x60a5fa);
pub const ACCENT_GREEN: Rgba = hex(0x22c55e);
pub const ACCENT_ORANGE: Rgba = hex(0xf59e0b);
pub const ACCENT_RED: Rgba = hex(0xef4444);

pub const BORDER: Rgba = hex(0x334155);
pub const BORDER_SUBTLE: Rgba = hex(0x1e293b);
pub const FOCUS_RING: Rgba = hex(0x60a5fa);
pub const SELECTION: Rgba = with_alpha(hex(0x60a5fa), 0.35);

pub const TINT_RED: Rgba = with_alpha(hex(0xef4444), 0.12);
pub const TINT_ORANGE: Rgba = with_alpha(hex(0xf59e0b), 0.12);
pub const TINT_BLUE: Rgba = with_alpha(hex(0x60a5fa), 0.12);

/// Font family for code, tool output, and identifiers.
///
/// WHY a concrete family: GPUI matches family names exactly and has no
/// generic `monospace`; a missing family falls back to its default stack.
#[cfg(target_os = "windows")]
pub const MONO_FONT: &str = "Consolas";
#[cfg(target_os = "macos")]
pub const MONO_FONT: &str = "Menlo";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const MONO_FONT: &str = "DejaVu Sans Mono";
