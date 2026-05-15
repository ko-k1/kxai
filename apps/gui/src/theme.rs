use gpui::Rgba;

pub const fn hex(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

pub const BG_BASE: Rgba = hex(0x0d1117);
pub const BG_SURFACE: Rgba = hex(0x161b22);
pub const BG_HOVER: Rgba = hex(0x1c2128);
pub const BG_ACTIVE: Rgba = hex(0x21262d);

pub const TEXT_PRIMARY: Rgba = hex(0xe6edf3);
pub const TEXT_SECONDARY: Rgba = hex(0x8b949e);
pub const TEXT_MUTED: Rgba = hex(0x484f58);

pub const ACCENT_BLUE: Rgba = hex(0x58a6ff);
pub const ACCENT_GREEN: Rgba = hex(0x3fb950);
pub const ACCENT_ORANGE: Rgba = hex(0xd29922);
pub const ACCENT_RED: Rgba = hex(0xf85149);
pub const BORDER: Rgba = hex(0x30363d);
