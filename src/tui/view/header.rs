//! Quiet single-line session header over active transcripts.
use super::super::app::App;
use super::super::theme;
use super::{label_parts, short_model_name, short_path, split_row};
use ratatui::{
    layout::Rect,
    style::Style,
    text::Span,
    widgets::{Block, Borders, Padding, Paragraph},
    Frame,
};

pub(super) fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    if area.is_empty() {
        return;
    }
    let dim = theme::dim_style();
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut left = vec![
        Span::styled(">_ ", Style::new().fg(theme::accent()).bold()),
        Span::styled("DevCode", Style::new().bold()),
        Span::styled(format!("  {}", short_path(&cwd)), dim),
    ];
    if let Some(branch) = &app.branch {
        left.push(Span::styled(format!(" ({branch})"), dim));
    }

    let (provider, model, effort) = label_parts(&app.provider);
    let short_model = short_model_name(provider, model);
    let max_model = (area.width as usize).saturating_sub(36).max(12);
    let model_shown = if short_model.chars().count() > max_model {
        let mut cut: String = short_model.chars().take(max_model - 1).collect();
        cut.push('…');
        cut
    } else {
        short_model
    };
    let mut right = vec![Span::styled(model_shown, dim)];
    if let Some(level) = effort {
        right.push(Span::styled(format!(" ({level})"), dim));
    }

    if area.height >= 2 {
        let block = Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::new().fg(theme::border_subtle()))
            .padding(Padding::horizontal(2));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if !inner.is_empty() {
            frame.render_widget(Paragraph::new(split_row(left, right, inner.width)), inner);
        }
    } else {
        let inner = super::inset_horizontal(area, 2);
        if !inner.is_empty() {
            frame.render_widget(Paragraph::new(split_row(left, right, inner.width)), inner);
        }
    }
}
