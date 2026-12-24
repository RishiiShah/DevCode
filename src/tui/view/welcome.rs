use super::super::app::App;
use super::super::theme;
use super::{label_parts, short_model_name};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

fn clip(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut cut: String = s.chars().take(max_chars - 1).collect();
    cut.push('…');
    cut
}

pub(super) fn welcome_card(app: &App, width: u16) -> Vec<Line<'static>> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let folder = match home {
        Some(h) if cwd.starts_with(&h) => {
            format!("~/{}", cwd.strip_prefix(&h).unwrap_or(&cwd).display())
        }
        _ => cwd.display().to_string(),
    };
    let (provider, model, effort) = label_parts(&app.provider);
    let short_model = short_model_name(provider, model);
    let model_text = effort.map_or(short_model.clone(), |e| format!("{short_model} ({e})"));
    let dim = theme::dim_style();
    let box_width = (width as usize).max(1);
    let border = Style::new().fg(theme::border_subtle());
    if box_width < 8 {
        return vec![Line::styled("DevCode", Style::new().bold())];
    }

    let inner = box_width.saturating_sub(4);
    let pad_box = |spans: Vec<Span<'static>>| -> Line<'static> {
        let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let fill = inner.saturating_sub(used);
        let mut out = vec![Span::styled("│ ", border)];
        out.extend(spans);
        out.push(Span::raw(" ".repeat(fill)));
        out.push(Span::styled(" │", border));
        Line::from(out)
    };

    let field_max = inner.saturating_sub(12);
    let rule_w = box_width.saturating_sub(2);
    let top = Line::styled(format!("╭{}╮", "─".repeat(rule_w)), border);
    let bottom = Line::styled(format!("╰{}╯", "─".repeat(rule_w)), border);
    let blank = pad_box(Vec::new());

    let mut lines = vec![
        Line::raw(""),
        top,
        pad_box(vec![
            Span::styled(">_ ", Style::new().fg(theme::accent()).bold()),
            Span::styled("DevCode", Style::new().bold()),
            Span::styled(format!(" (v{})", env!("CARGO_PKG_VERSION")), dim),
        ]),
        blank,
        pad_box(vec![
            Span::styled("model:      ", dim),
            Span::raw(clip(&model_text, field_max)),
        ]),
        pad_box(vec![
            Span::styled("directory:  ", dim),
            Span::raw(clip(&folder, field_max)),
        ]),
        bottom,
        Line::raw(""),
        Line::from(vec![
            Span::styled("  /help", Style::new().fg(theme::accent())),
            Span::styled(" commands  ·  ", dim),
            Span::styled("/model", Style::new().fg(theme::accent())),
            Span::styled(" model  ·  ", dim),
            Span::styled("Ctrl-K", Style::new().fg(theme::accent())),
            Span::styled(" palette", dim),
        ]),
        Line::from(vec![
            Span::styled("  /connect", Style::new().fg(theme::accent())),
            Span::styled(" provider  ·  ", dim),
            Span::styled("/init", Style::new().fg(theme::accent())),
            Span::styled(" project verification", dim),
        ]),
    ];
    if let Some(branch) = &app.branch {
        lines.insert(
            6,
            pad_box(vec![
                Span::styled("branch:     ", dim),
                Span::raw(clip(branch, field_max)),
            ]),
        );
    }
    lines
}
