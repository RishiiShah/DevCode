//! Adaptive terminal palette matching Claude Code / Codex restraint across displays.
use crate::Profile;
use ratatui::style::{Color, Modifier, Style};
#[cfg(not(test))]
use std::sync::OnceLock;

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

// Canonical RGB reference tokens (also returned verbatim under truecolor & tests).
pub const SURFACE_CANVAS: Color = Color::Reset;
pub const SURFACE_USER: Color = Color::Rgb(38, 40, 46);
pub const SURFACE_CODE: Color = Color::Rgb(26, 28, 33);
pub const SURFACE_MODAL: Color = Color::Rgb(28, 30, 35);

// Hairlines & borders.
pub const BORDER_SUBTLE: Color = Color::DarkGray;
pub const BORDER_ACCENT: Color = Color::Rgb(99, 168, 248);
pub const BORDER_WARN: Color = Color::Yellow;

// Foregrounds.
pub const FG_BRIGHT: Color = Color::Rgb(240, 242, 245);
pub const FG_MUTED: Color = Color::Gray;
pub const FG_DIM: Color = Color::DarkGray;

// Single crisp accent (#63A8F8) + clean semantic colors.
pub const ACCENT: Color = Color::Rgb(99, 168, 248);
pub const SUCCESS: Color = Color::Green;
pub const WARNING: Color = Color::Yellow;
pub const ERROR: Color = Color::Red;

// Diff rows.
pub const DIFF_ADD_BG: Color = Color::Rgb(18, 46, 30);
pub const DIFF_ADD_FG: Color = Color::Green;
pub const DIFF_DEL_BG: Color = Color::Rgb(60, 22, 24);
pub const DIFF_DEL_FG: Color = Color::Red;

#[cfg_attr(test, allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorLevel {
    TrueColor,
    Ansi256,
    Ansi16,
}

fn color_level() -> ColorLevel {
    #[cfg(test)]
    {
        ColorLevel::TrueColor
    }
    #[cfg(not(test))]
    {
        static LEVEL: OnceLock<ColorLevel> = OnceLock::new();
        *LEVEL.get_or_init(detect_color_level)
    }
}

#[cfg(not(test))]
fn detect_color_level() -> ColorLevel {
    if let Ok(ct) = std::env::var("COLORTERM") {
        let lower = ct.to_ascii_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return ColorLevel::TrueColor;
        }
    }
    if std::env::var_os("KITTY_WINDOW_ID").is_some() {
        return ColorLevel::TrueColor;
    }
    if let Ok(prog) = std::env::var("TERM_PROGRAM") {
        if matches!(
            prog.as_str(),
            "iTerm.app" | "WezTerm" | "ghostty" | "Alacritty" | "vscode" | "WarpTerminal" | "rio"
        ) {
            return ColorLevel::TrueColor;
        }
    }
    if std::env::var("TERM")
        .map(|t| t.contains("256color"))
        .unwrap_or(false)
    {
        return ColorLevel::Ansi256;
    }
    ColorLevel::Ansi16
}

fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
    // Prefer the 24-step grayscale ramp (232..=255) for near-neutral grays.
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max - min <= 10 {
        let avg = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8;
        if avg < 4 {
            return 16;
        }
        if avg > 243 {
            return 231;
        }
        let step = ((u16::from(avg).saturating_sub(8) * 23 + 119) / 238) as u8;
        return 232 + step.min(23);
    }
    let to_cube = |v: u8| -> u8 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        LEVELS
            .iter()
            .enumerate()
            .min_by_key(|(_, lv)| v.abs_diff(**lv))
            .map_or(0, |(i, _)| i as u8)
    };
    16 + 36 * to_cube(r) + 6 * to_cube(g) + to_cube(b)
}

pub fn adaptive_rgb(r: u8, g: u8, b: u8, ansi16: Color) -> Color {
    match color_level() {
        ColorLevel::TrueColor => Color::Rgb(r, g, b),
        ColorLevel::Ansi256 => Color::Indexed(rgb_to_xterm256(r, g, b)),
        ColorLevel::Ansi16 => ansi16,
    }
}

pub fn surface_user() -> Color {
    adaptive_rgb(38, 40, 46, Color::DarkGray)
}

pub fn surface_code() -> Color {
    adaptive_rgb(26, 28, 33, Color::Black)
}

pub fn surface_modal() -> Color {
    adaptive_rgb(28, 30, 35, Color::Black)
}

pub fn border_subtle() -> Color {
    adaptive_rgb(76, 80, 90, Color::Gray)
}

pub fn accent() -> Color {
    adaptive_rgb(99, 168, 248, Color::Blue)
}

pub fn fg_bright() -> Color {
    adaptive_rgb(240, 242, 245, Color::White)
}

pub fn diff_add_bg() -> Color {
    adaptive_rgb(18, 46, 30, Color::Reset)
}

pub fn diff_del_bg() -> Color {
    adaptive_rgb(60, 22, 24, Color::Reset)
}

pub fn profile_color(profile: Profile) -> Color {
    match profile {
        Profile::Ask => Color::Green,
        Profile::Plan => Color::Yellow,
        Profile::Build => accent(),
    }
}

pub fn dim_style() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn muted_style() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}
