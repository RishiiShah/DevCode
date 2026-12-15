# TUI themes

`/theme` switches the current TUI session among `default`, `dark`, `codex`, `claude`, `opencode`, `light`, `violet`, and `mint`. Each preset defines the full semantic palette: canvas and surfaces, text, accents, borders, status colors, and diff colors.

## User themes

Create `<config-dir>/themes/<file>.json`. The config directory defaults to `$XDG_CONFIG_HOME/devcode` or `~/.config/devcode`; `DEVCODE_CONFIG_DIR` overrides it. Files use version 1, a lowercase theme id, and all 21 color roles as `#RRGGBB`:

```json
{
  "version": 1,
  "name": "rose-pine",
  "colors": {
    "canvas": "#191724",
    "user_surface": "#26233A",
    "code_surface": "#1F1D2E",
    "modal_surface": "#26233A",
    "accent": "#C4A7E7",
    "border": "#524F67",
    "border_accent": "#C4A7E7",
    "border_warning": "#F6C177",
    "text": "#E0DEF4",
    "bright_text": "#E0DEF4",
    "muted_text": "#908CAA",
    "dim_text": "#6E6A86",
    "inline_code": "#9CCFD8",
    "code_label": "#908CAA",
    "success": "#9CCFD8",
    "warning": "#F6C177",
    "error": "#EB6F92",
    "diff_add_bg": "#1F3A34",
    "diff_add_fg": "#9CCFD8",
    "diff_del_bg": "#432A3A",
    "diff_del_fg": "#EB6F92"
  }
}
```

Run `/theme` and select `rose-pine`. Invalid files produce a TUI diagnostic; valid sibling themes remain available. Reads are limited to 16 KiB per file, symlinks are skipped, and built-in names are reserved.

Rust consumers can use `devcode::tui::theme_config::{load_user_themes, load_user_themes_from}` and register palettes through `devcode::tui::theme::register_custom_themes`.
