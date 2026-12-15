//! Semantic TUI palettes with adaptive terminal color depth.
use crate::Profile;
use ratatui::{
    buffer::Buffer,
    style::{Color, Modifier, Style},
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{OnceLock, RwLock},
};

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Complete semantic color roles. Custom theme files provide these same tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub canvas: Color,
    pub surface_user: Color,
    pub surface_code: Color,
    pub surface_modal: Color,
    pub border: Color,
    pub border_accent: Color,
    pub border_warn: Color,
    pub bright: Color,
    pub muted: Color,
    pub dim: Color,
    pub prose: Color,
    pub inline_code: Color,
    pub code_label: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub diff_add_bg: Color,
    pub diff_add_fg: Color,
    pub diff_del_bg: Color,
    pub diff_del_fg: Color,
}

const DEFAULT: ThemePalette = ThemePalette {
    canvas: Color::Reset,
    surface_user: Color::Rgb(38, 40, 46),
    surface_code: Color::Rgb(26, 28, 33),
    surface_modal: Color::Rgb(28, 30, 35),
    border: Color::Rgb(76, 80, 90),
    border_accent: Color::Rgb(99, 168, 248),
    border_warn: Color::Yellow,
    bright: Color::Rgb(240, 242, 245),
    muted: Color::Gray,
    dim: Color::DarkGray,
    prose: Color::Rgb(215, 220, 228),
    inline_code: Color::Rgb(151, 210, 216),
    code_label: Color::Rgb(161, 173, 189),
    accent: Color::Rgb(99, 168, 248),
    success: Color::Green,
    warning: Color::Yellow,
    error: Color::Red,
    diff_add_bg: Color::Rgb(18, 46, 30),
    diff_add_fg: Color::Green,
    diff_del_bg: Color::Rgb(60, 22, 24),
    diff_del_fg: Color::Red,
};

const BUILTINS: &[&str] = &[
    "default", "dark", "codex", "claude", "opencode", "light", "violet", "mint",
];

thread_local! {
    static ACTIVE: Cell<ThemePalette> = const { Cell::new(DEFAULT) };
    static ACTIVE_LIGHT: Cell<bool> = const { Cell::new(false) };
}

static CUSTOM: OnceLock<RwLock<BTreeMap<String, ThemePalette>>> = OnceLock::new();

pub const SURFACE_CANVAS: Color = DEFAULT.canvas;
pub const SURFACE_USER: Color = DEFAULT.surface_user;
pub const SURFACE_CODE: Color = DEFAULT.surface_code;
pub const SURFACE_MODAL: Color = DEFAULT.surface_modal;
pub const BORDER_SUBTLE: Color = DEFAULT.border;
pub const BORDER_ACCENT: Color = DEFAULT.border_accent;
pub const BORDER_WARN: Color = DEFAULT.border_warn;
pub const FG_BRIGHT: Color = DEFAULT.bright;
pub const FG_MUTED: Color = DEFAULT.muted;
pub const FG_DIM: Color = DEFAULT.dim;
pub const ACCENT: Color = DEFAULT.accent;
pub const SUCCESS: Color = DEFAULT.success;
pub const WARNING: Color = DEFAULT.warning;
pub const ERROR: Color = DEFAULT.error;
pub const DIFF_ADD_BG: Color = DEFAULT.diff_add_bg;
pub const DIFF_ADD_FG: Color = DEFAULT.diff_add_fg;
pub const DIFF_DEL_BG: Color = DEFAULT.diff_del_bg;
pub const DIFF_DEL_FG: Color = DEFAULT.diff_del_fg;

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
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max - min <= 10 {
        let avg = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8;
        if avg < 4 {
            return 16;
        }
        if avg > 246 {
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

fn adapt(color: Color, fallback: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => adaptive_rgb(r, g, b, fallback),
        other => other,
    }
}

fn adapt_palette(p: ThemePalette) -> ThemePalette {
    ThemePalette {
        canvas: adapt(p.canvas, Color::Reset),
        surface_user: adapt(p.surface_user, Color::DarkGray),
        surface_code: adapt(p.surface_code, Color::Black),
        surface_modal: adapt(p.surface_modal, Color::Black),
        border: adapt(p.border, Color::Gray),
        border_accent: adapt(p.border_accent, Color::Blue),
        border_warn: adapt(p.border_warn, Color::Yellow),
        bright: adapt(p.bright, Color::White),
        muted: adapt(p.muted, Color::Gray),
        dim: adapt(p.dim, Color::DarkGray),
        prose: adapt(p.prose, Color::Gray),
        inline_code: adapt(p.inline_code, Color::Cyan),
        code_label: adapt(p.code_label, Color::Gray),
        accent: adapt(p.accent, Color::Blue),
        success: adapt(p.success, Color::Green),
        warning: adapt(p.warning, Color::Yellow),
        error: adapt(p.error, Color::Red),
        diff_add_bg: adapt(p.diff_add_bg, Color::Reset),
        diff_add_fg: adapt(p.diff_add_fg, Color::Green),
        diff_del_bg: adapt(p.diff_del_bg, Color::Reset),
        diff_del_fg: adapt(p.diff_del_fg, Color::Red),
    }
}

/// Resolve a built-in or registered custom theme; unknown names use the default palette.
pub fn palette(name: &str) -> ThemePalette {
    let p = match name {
        "codex" => ThemePalette {
            accent: Color::Rgb(126, 165, 255),
            border_accent: Color::Rgb(126, 165, 255),
            surface_user: Color::Rgb(31, 40, 59),
            surface_code: Color::Rgb(20, 25, 35),
            surface_modal: Color::Rgb(25, 31, 43),
            prose: Color::Rgb(222, 228, 240),
            inline_code: Color::Rgb(157, 203, 225),
            code_label: Color::Rgb(165, 184, 215),
            ..DEFAULT
        },
        "claude" => ThemePalette {
            surface_user: Color::Rgb(52, 43, 34),
            surface_code: Color::Rgb(33, 30, 27),
            surface_modal: Color::Rgb(40, 35, 30),
            border: Color::Rgb(92, 78, 66),
            border_accent: Color::Rgb(224, 139, 102),
            accent: Color::Rgb(224, 139, 102),
            bright: Color::Rgb(246, 238, 226),
            muted: Color::Rgb(174, 161, 145),
            dim: Color::Rgb(120, 108, 96),
            prose: Color::Rgb(223, 213, 198),
            inline_code: Color::Rgb(241, 177, 119),
            code_label: Color::Rgb(191, 169, 146),
            success: Color::Rgb(120, 190, 139),
            warning: Color::Rgb(232, 183, 101),
            error: Color::Rgb(230, 119, 112),
            diff_add_bg: Color::Rgb(29, 48, 34),
            diff_add_fg: Color::Rgb(120, 190, 139),
            diff_del_bg: Color::Rgb(57, 34, 32),
            diff_del_fg: Color::Rgb(230, 119, 112),
            ..DEFAULT
        },
        "opencode" => ThemePalette {
            surface_user: Color::Rgb(39, 35, 50),
            surface_code: Color::Rgb(23, 21, 30),
            surface_modal: Color::Rgb(30, 27, 38),
            border: Color::Rgb(80, 69, 101),
            border_accent: Color::Rgb(192, 144, 255),
            accent: Color::Rgb(192, 144, 255),
            bright: Color::Rgb(244, 238, 252),
            muted: Color::Rgb(173, 161, 190),
            dim: Color::Rgb(111, 101, 127),
            prose: Color::Rgb(221, 214, 234),
            inline_code: Color::Rgb(134, 218, 207),
            code_label: Color::Rgb(178, 164, 202),
            success: Color::Rgb(103, 207, 158),
            warning: Color::Rgb(238, 195, 105),
            error: Color::Rgb(245, 113, 137),
            diff_add_bg: Color::Rgb(22, 49, 40),
            diff_add_fg: Color::Rgb(103, 207, 158),
            diff_del_bg: Color::Rgb(58, 31, 43),
            diff_del_fg: Color::Rgb(245, 113, 137),
            ..DEFAULT
        },
        "violet" => ThemePalette {
            surface_user: Color::Rgb(46, 36, 60),
            surface_code: Color::Rgb(30, 25, 40),
            surface_modal: Color::Rgb(38, 31, 50),
            border: Color::Rgb(86, 69, 108),
            border_accent: Color::Rgb(198, 162, 255),
            accent: Color::Rgb(198, 162, 255),
            prose: Color::Rgb(218, 211, 231),
            inline_code: Color::Rgb(197, 172, 232),
            ..DEFAULT
        },
        "mint" => ThemePalette {
            surface_user: Color::Rgb(24, 47, 46),
            surface_code: Color::Rgb(20, 32, 32),
            surface_modal: Color::Rgb(23, 40, 39),
            border: Color::Rgb(60, 100, 93),
            border_accent: Color::Rgb(99, 219, 186),
            accent: Color::Rgb(99, 219, 186),
            prose: Color::Rgb(210, 229, 221),
            inline_code: Color::Rgb(121, 220, 197),
            ..DEFAULT
        },
        "light" => ThemePalette {
            canvas: Color::Rgb(250, 249, 247),
            surface_user: Color::Rgb(235, 232, 227),
            surface_code: Color::Rgb(241, 239, 235),
            surface_modal: Color::Rgb(246, 244, 240),
            border: Color::Rgb(191, 186, 179),
            border_accent: Color::Rgb(30, 95, 170),
            border_warn: Color::Rgb(153, 91, 0),
            bright: Color::Rgb(35, 34, 32),
            muted: Color::Rgb(91, 88, 83),
            dim: Color::Rgb(126, 122, 116),
            prose: Color::Rgb(52, 50, 46),
            inline_code: Color::Rgb(0, 107, 112),
            code_label: Color::Rgb(87, 83, 76),
            accent: Color::Rgb(30, 95, 170),
            success: Color::Rgb(30, 120, 68),
            warning: Color::Rgb(153, 91, 0),
            error: Color::Rgb(177, 46, 50),
            diff_add_bg: Color::Rgb(220, 241, 224),
            diff_add_fg: Color::Rgb(24, 110, 57),
            diff_del_bg: Color::Rgb(249, 225, 222),
            diff_del_fg: Color::Rgb(177, 46, 50),
        },
        "default" | "dark" => DEFAULT,
        _ => CUSTOM
            .get()
            .and_then(|themes| themes.read().ok())
            .and_then(|themes| themes.get(name).copied())
            .unwrap_or(DEFAULT),
    };
    adapt_palette(p)
}

/// Theme names shown by `/theme`, with custom entries sorted after built-ins.
pub fn theme_names() -> Vec<String> {
    let mut names: Vec<String> = BUILTINS.iter().map(|name| (*name).to_owned()).collect();
    if let Some(custom) = CUSTOM.get().and_then(|themes| themes.read().ok()) {
        names.extend(custom.keys().cloned());
    }
    names
}

/// Register custom palettes atomically. Names are lowercase ASCII words with `-` or `_`.
pub fn register_custom_themes(
    themes: impl IntoIterator<Item = (String, ThemePalette)>,
) -> Result<(), String> {
    let mut pending = BTreeMap::new();
    for (name, palette) in themes {
        if name.is_empty()
            || name.len() > 40
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            || BUILTINS.contains(&name.as_str())
            || pending.insert(name.clone(), palette).is_some()
        {
            return Err(format!("invalid or duplicate theme name '{name}'"));
        }
    }
    let custom = CUSTOM.get_or_init(|| RwLock::new(BTreeMap::new()));
    let mut current = custom
        .write()
        .map_err(|_| "custom theme registry is unavailable".to_owned())?;
    if pending.keys().any(|name| current.contains_key(name)) {
        return Err("custom theme name is already registered".into());
    }
    current.extend(pending);
    Ok(())
}

fn color_is_light(color: Color) -> Option<bool> {
    match color {
        Color::Rgb(r, g, b) => {
            let weighted = 2126u32 * u32::from(r) + 7152u32 * u32::from(g) + 722u32 * u32::from(b);
            Some(weighted >= 1_275_000)
        }
        _ => None,
    }
}

pub fn is_light() -> bool {
    ACTIVE_LIGHT.with(Cell::get)
}

pub fn initial_theme_for(bg: Option<super::osc::TerminalBackground>) -> &'static str {
    match bg {
        Some(super::osc::TerminalBackground::Light) => "light",
        Some(super::osc::TerminalBackground::Dark) | None => "default",
    }
}

/// Apply a palette for one synchronous draw, restoring the previous palette on panic.
pub fn with_palette<R>(palette: ThemePalette, draw: impl FnOnce() -> R) -> R {
    struct Restore(ThemePalette, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|active| active.set(self.0));
            ACTIVE_LIGHT.with(|light| light.set(self.1));
        }
    }
    let light = color_is_light(palette.canvas)
        .or_else(|| color_is_light(palette.surface_code))
        .unwrap_or(false);
    let previous = ACTIVE.with(|active| active.replace(adapt_palette(palette)));
    let prev_light = ACTIVE_LIGHT.with(|flag| flag.replace(light));
    let _restore = Restore(previous, prev_light);
    draw()
}

pub fn with_theme<R>(name: &str, draw: impl FnOnce() -> R) -> R {
    with_palette(palette(name), draw)
}

fn active() -> ThemePalette {
    ACTIVE.with(Cell::get)
}

pub fn canvas() -> Color {
    active().canvas
}

pub fn surface_canvas() -> Color {
    canvas()
}

pub fn surface_user() -> Color {
    active().surface_user
}
pub fn surface_code() -> Color {
    active().surface_code
}
pub fn surface_modal() -> Color {
    active().surface_modal
}
pub fn border_subtle() -> Color {
    active().border
}
pub fn border_accent() -> Color {
    active().border_accent
}
pub fn border_warn() -> Color {
    active().border_warn
}
pub fn fg_bright() -> Color {
    active().bright
}
pub fn fg_muted() -> Color {
    active().muted
}
pub fn fg_dim() -> Color {
    active().dim
}
pub fn accent() -> Color {
    active().accent
}
pub fn success() -> Color {
    active().success
}
pub fn warning() -> Color {
    active().warning
}
pub fn error() -> Color {
    active().error
}
pub fn prose() -> Color {
    active().prose
}
pub fn inline_code() -> Color {
    active().inline_code
}
pub fn code_label() -> Color {
    active().code_label
}
pub fn diff_add_bg() -> Color {
    active().diff_add_bg
}
pub fn diff_add_fg() -> Color {
    active().diff_add_fg
}
pub fn diff_del_bg() -> Color {
    active().diff_del_bg
}
pub fn diff_del_fg() -> Color {
    active().diff_del_fg
}

pub(super) fn apply(name: &str, buffer: &mut Buffer) {
    let canvas = palette(name).canvas;
    if canvas != Color::Reset {
        for cell in &mut buffer.content {
            if cell.bg == Color::Reset {
                cell.bg = canvas;
            }
        }
    }
}

pub fn profile_color(profile: Profile) -> Color {
    match profile {
        Profile::Ask => success(),
        Profile::Plan => warning(),
        Profile::Build => accent(),
    }
}

pub fn dim_style() -> Style {
    Style::new().fg(fg_dim()).add_modifier(Modifier::DIM)
}

pub fn muted_style() -> Style {
    Style::new().fg(fg_muted()).add_modifier(Modifier::DIM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_uses_nearest_white_palette_entry() {
        assert_eq!(rgb_to_xterm256(244, 244, 244), 255);
        assert_eq!(rgb_to_xterm256(247, 247, 247), 231);
    }

    #[test]
    fn built_in_themes_change_the_full_semantic_palette() {
        assert!(theme_names().contains(&"dark".to_owned()));
        let codex = palette("codex");
        let claude = palette("claude");
        let opencode = palette("opencode");
        let light = palette("light");
        assert_ne!(codex.accent, claude.accent);
        assert_ne!(claude.surface_code, opencode.surface_code);
        assert_ne!(opencode.diff_add_bg, codex.diff_add_bg);
        assert_ne!(light.canvas, Color::Reset);
        assert_ne!(light.prose, light.bright);
    }

    #[test]
    fn with_theme_restores_outer_palette_after_nested_draw() {
        let base = accent();
        with_theme("claude", || {
            assert_eq!(accent(), palette("claude").accent);
            with_theme("opencode", || {
                assert_eq!(accent(), palette("opencode").accent)
            });
            assert_eq!(accent(), palette("claude").accent);
        });
        assert_eq!(accent(), base);
    }

    #[test]
    fn custom_theme_registration_is_atomic_and_blocks_builtin_names() {
        let before = theme_names();
        let palette = palette("default");
        assert!(register_custom_themes([
            ("test-theme".into(), palette),
            ("claude".into(), palette),
        ])
        .is_err());
        assert_eq!(theme_names(), before);
    }

    #[test]
    fn light_theme_reports_is_light_and_initial_theme_matches_background() {
        assert!(!with_theme("dark", is_light));
        assert!(!with_theme("codex", is_light));
        assert!(with_theme("light", is_light));
        assert_eq!(
            initial_theme_for(Some(super::super::osc::TerminalBackground::Light)),
            "light"
        );
        assert_eq!(
            initial_theme_for(Some(super::super::osc::TerminalBackground::Dark)),
            "default"
        );
        assert_eq!(initial_theme_for(None), "default");
    }
}
