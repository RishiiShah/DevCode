//! User theme JSON API.
//!
//! Put one `<name>.json` file in `<config-dir>/themes/`. Version 1 documents require every
//! semantic color below as `#RRGGBB`; unknown fields, invalid colors, and reserved names are
//! reported without hiding other valid theme files.
use serde::{Deserialize, Deserializer};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MAX_THEME_BYTES: u64 = 16 * 1024;
const BUILTIN_NAMES: &[&str] = &[
    "default", "dark", "codex", "claude", "opencode", "light", "violet", "mint",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeColors {
    #[serde(deserialize_with = "deserialize_hex")]
    pub canvas: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub user_surface: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub code_surface: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub modal_surface: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub accent: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub border: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub border_accent: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub border_warning: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub text: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub bright_text: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub muted_text: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub dim_text: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub inline_code: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub code_label: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub success: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub warning: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub error: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub diff_add_bg: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub diff_add_fg: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub diff_del_bg: Rgb,
    #[serde(deserialize_with = "deserialize_hex")]
    pub diff_del_fg: Rgb,
}

impl From<ThemeColors> for super::theme::ThemePalette {
    fn from(colors: ThemeColors) -> Self {
        let color = |rgb: Rgb| ratatui::style::Color::Rgb(rgb.red, rgb.green, rgb.blue);
        Self {
            canvas: color(colors.canvas),
            surface_user: color(colors.user_surface),
            surface_code: color(colors.code_surface),
            surface_modal: color(colors.modal_surface),
            border: color(colors.border),
            border_accent: color(colors.border_accent),
            border_warn: color(colors.border_warning),
            bright: color(colors.bright_text),
            muted: color(colors.muted_text),
            dim: color(colors.dim_text),
            prose: color(colors.text),
            inline_code: color(colors.inline_code),
            code_label: color(colors.code_label),
            accent: color(colors.accent),
            success: color(colors.success),
            warning: color(colors.warning),
            error: color(colors.error),
            diff_add_bg: color(colors.diff_add_bg),
            diff_add_fg: color(colors.diff_add_fg),
            diff_del_bg: color(colors.diff_del_bg),
            diff_del_fg: color(colors.diff_del_fg),
        }
    }
}

/// Stable custom-theme file shape: `{"version":1,"name":"rose-pine","colors":{...}}`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDefinition {
    pub version: u8,
    pub name: String,
    pub colors: ThemeColors,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeLoad {
    pub themes: Vec<ThemeDefinition>,
    pub diagnostics: Vec<ThemeDiagnostic>,
}

/// Loads user themes from the same config directory used by providers and credentials.
pub fn load_user_themes() -> ThemeLoad {
    match crate::credentials::config_dir() {
        Ok(dir) => load_user_themes_from(&dir),
        Err(error) => ThemeLoad {
            themes: Vec::new(),
            diagnostics: vec![ThemeDiagnostic {
                path: PathBuf::new(),
                message: format!("could not locate config directory: {error}"),
            }],
        },
    }
}

/// Loads valid `.json` files in `<config_dir>/themes`; bad files produce per-file diagnostics.
pub fn load_user_themes_from(config_dir: &Path) -> ThemeLoad {
    let dir = config_dir.join("themes");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return ThemeLoad::default(),
        Err(error) => {
            return ThemeLoad {
                themes: Vec::new(),
                diagnostics: vec![ThemeDiagnostic {
                    path: dir,
                    message: error.to_string(),
                }],
            }
        }
    };
    let mut paths = Vec::new();
    let mut diagnostics = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(error) => diagnostics.push(ThemeDiagnostic {
                path: dir.clone(),
                message: error.to_string(),
            }),
        }
    }
    paths.sort();

    let mut themes = Vec::new();
    let mut names = HashSet::new();
    for path in paths {
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let file_type = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata.file_type(),
            Err(error) => {
                diagnostics.push(ThemeDiagnostic {
                    path,
                    message: error.to_string(),
                });
                continue;
            }
        };
        if !file_type.is_file() {
            continue;
        }
        let bytes = match read_bounded(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                diagnostics.push(ThemeDiagnostic {
                    path,
                    message: error.to_string(),
                });
                continue;
            }
        };
        let parsed = std::str::from_utf8(&bytes)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                serde_json::from_str::<ThemeDefinition>(text).map_err(|e| e.to_string())
            })
            .and_then(validate);
        match parsed {
            Ok(theme) if names.insert(theme.name.clone()) => themes.push(theme),
            Ok(theme) => diagnostics.push(ThemeDiagnostic {
                path,
                message: format!("duplicate theme name '{}'; first file wins", theme.name),
            }),
            Err(message) => diagnostics.push(ThemeDiagnostic { path, message }),
        }
    }
    ThemeLoad {
        themes,
        diagnostics,
    }
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_THEME_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_THEME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("theme file exceeds {MAX_THEME_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

fn validate(theme: ThemeDefinition) -> Result<ThemeDefinition, String> {
    if theme.version != 1 {
        return Err(format!(
            "unsupported theme version {}; expected 1",
            theme.version
        ));
    }
    if theme.name.is_empty()
        || theme.name.len() > 32
        || !theme
            .name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
    {
        return Err("theme name must be 1–32 lowercase ASCII letters, digits, '_' or '-'".into());
    }
    if BUILTIN_NAMES.contains(&theme.name.as_str()) {
        return Err(format!("theme name '{}' is reserved", theme.name));
    }
    Ok(theme)
}

fn deserialize_hex<'de, D>(deserializer: D) -> Result<Rgb, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    let hex = value
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| serde::de::Error::custom("expected color in #RRGGBB form"))?;
    let channel = |start| u8::from_str_radix(&hex[start..start + 2], 16);
    Ok(Rgb {
        red: channel(0).map_err(serde::de::Error::custom)?,
        green: channel(2).map_err(serde::de::Error::custom)?,
        blue: channel(4).map_err(serde::de::Error::custom)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn theme(name: &str) -> serde_json::Value {
        json!({
            "version": 1,
            "name": name,
            "colors": {
                "canvas":"#1E1E1E", "user_surface":"#282828", "code_surface":"#202020",
                "modal_surface":"#242424", "accent":"#D4A373", "border":"#555555",
                "border_accent":"#D4A373", "border_warning":"#FFCA28",
                "text":"#CCCCCC", "bright_text":"#FFFFFF", "muted_text":"#AAAAAA",
                "dim_text":"#777777", "inline_code":"#A8DADC", "code_label":"#B0BEC5",
                "success":"#66BB6A", "warning":"#FFCA28", "error":"#EF5350",
                "diff_add_bg":"#193322", "diff_add_fg":"#81C784",
                "diff_del_bg":"#3A2020", "diff_del_fg":"#E57373"
            }
        })
    }

    #[test]
    fn loads_valid_theme_and_reports_bad_siblings_without_discarding_it() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("valid.json"), theme("rose-pine").to_string()).unwrap();
        fs::write(themes.join("invalid.json"), "{\"version\":1}").unwrap();
        let loaded = load_user_themes_from(dir.path());
        assert_eq!(loaded.themes.len(), 1);
        assert_eq!(loaded.themes[0].name, "rose-pine");
        assert_eq!(
            loaded.themes[0].colors.accent,
            Rgb {
                red: 212,
                green: 163,
                blue: 115
            }
        );
        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(loaded.diagnostics[0].path.ends_with("invalid.json"));
    }

    #[test]
    fn rejects_reserved_names_unknown_fields_and_invalid_hex() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("reserved.json"), theme("claude").to_string()).unwrap();
        let mut unknown = theme("my-theme");
        unknown["surprise"] = json!(true);
        fs::write(themes.join("unknown.json"), unknown.to_string()).unwrap();
        let mut color = theme("bad-color");
        color["colors"]["accent"] = json!("red");
        fs::write(themes.join("color.json"), color.to_string()).unwrap();
        let loaded = load_user_themes_from(dir.path());
        assert!(loaded.themes.is_empty());
        assert_eq!(loaded.diagnostics.len(), 3);
    }

    #[test]
    fn rejects_duplicate_names_and_non_ascii_hex_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("a.json"), theme("same").to_string()).unwrap();
        fs::write(themes.join("b.json"), theme("same").to_string()).unwrap();
        let mut invalid_hex = theme("unicode-hex");
        invalid_hex["colors"]["accent"] = json!("#é😀");
        fs::write(themes.join("c.json"), invalid_hex.to_string()).unwrap();
        let loaded = load_user_themes_from(dir.path());
        assert_eq!(loaded.themes.len(), 1);
        assert_eq!(loaded.diagnostics.len(), 2);
        assert!(loaded
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("duplicate")));
    }

    #[test]
    fn missing_theme_directory_is_empty_and_large_files_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_user_themes_from(dir.path()), ThemeLoad::default());
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(
            themes.join("large.json"),
            vec![b' '; MAX_THEME_BYTES as usize + 1],
        )
        .unwrap();
        let loaded = load_user_themes_from(dir.path());
        assert!(loaded.themes.is_empty());
        assert!(loaded.diagnostics[0].message.contains("exceeds"));
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlink_theme_files() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        fs::create_dir(&themes).unwrap();
        let target = dir.path().join("outside.json");
        fs::write(&target, theme("outside").to_string()).unwrap();
        std::os::unix::fs::symlink(target, themes.join("linked.json")).unwrap();
        assert_eq!(load_user_themes_from(dir.path()), ThemeLoad::default());
    }
}
