//! Claude Code / Codex style hairline composer, subtle suggestions list, and quiet footer.
use super::super::app::App;
use super::super::theme;
use super::{
    flash, footer_status_left, label_parts, layout_input, short_model_name, short_path, split_row,
    PROMPT_WIDTH,
};
use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Padding, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

pub(super) fn draw_status(frame: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let dim = theme::dim_style();
    let working = app.is_working();
    let left_text = if working || app.modal.is_some() {
        footer_status_left(app).trim_start().to_string()
    } else {
        String::new()
    };
    let left_color = if app.modal.is_some() {
        theme::warning()
    } else if working {
        theme::accent()
    } else {
        theme::fg_dim()
    };
    let left = vec![Span::styled(left_text, Style::new().fg(left_color))];
    let right = match flash(app) {
        Some(text) => vec![Span::styled(
            format!("✓ {text}"),
            Style::new().fg(theme::success()),
        )],
        None if app.modal.is_some() => Vec::new(),
        None => vec![Span::styled("esc or ctrl-c to interrupt", dim)],
    };
    let inner = super::inset_horizontal(area, 2);
    if inner.is_empty() {
        return;
    }
    let mut line = split_row(left, right, inner.width);
    if !working && app.modal.is_none() {
        line = line.style(dim);
    }
    frame.render_widget(Paragraph::new(line), inner);
}

pub(super) fn draw_suggestions(frame: &mut Frame, body: Rect, app: &App) {
    let list = app.suggestions();
    if list.is_empty() || body.height < 3 {
        return;
    }
    const SHOWN: usize = 8;
    let selected = app.suggest.min(list.len() - 1);
    let rows = list
        .len()
        .min(SHOWN)
        .min(body.height.saturating_sub(1) as usize);
    let first = selected.saturating_sub(rows - 1);
    let rows = rows as u16;
    let height = (rows + 1).min(body.height);
    let area = Rect::new(body.x, body.bottom() - height, body.width, height);
    frame.render_widget(Clear, area);

    let panel = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(theme::border_subtle()))
        .padding(Padding::horizontal(2));
    let inner = panel.inner(area);
    frame.render_widget(panel, area);
    if inner.is_empty() {
        return;
    }

    let dim = theme::dim_style();
    let name_width = list.iter().map(|(n, _)| n.width()).max().unwrap_or(0) + 3;
    let lines: Vec<Line> = list
        .iter()
        .enumerate()
        .skip(first)
        .take(inner.height as usize)
        .map(|(i, (name, about))| {
            let chosen = i == selected;
            let name_style = if chosen {
                Style::new().fg(theme::accent()).bold()
            } else {
                Style::new()
            };
            let prefix = if chosen { "› " } else { "  " };
            Line::from(vec![
                Span::styled(prefix, name_style),
                Span::styled(format!("{name:<name_width$}"), name_style),
                Span::styled(about.to_string(), dim),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Hairline-framed composer (Claude Code / Codex signature): top rule, `› ` input, bottom rule.
pub(super) fn draw_input(frame: &mut Frame, area: Rect, app: &App, (draft, cursor): (&str, usize)) {
    if area.is_empty() {
        return;
    }
    let busy = app.is_working();
    let rule_color = if busy {
        theme::border_warn()
    } else {
        theme::border_subtle()
    };
    let mut block = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(Style::new().fg(rule_color))
        .padding(Padding::horizontal(2));
    if !app.pending_images.is_empty() && app.modal.is_none() {
        let labels: Vec<String> = app
            .pending_images
            .iter()
            .enumerate()
            .map(|(i, img)| {
                let tag = img
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("Image #{}", i + 1));
                format!("[{tag}]")
            })
            .collect();
        block = block.title_top(
            Line::styled(
                format!(" {} ", labels.join(" ")),
                Style::new().fg(theme::accent()),
            )
            .left_aligned(),
        );
    }
    if app.modal.is_none() {
        let mut bottom_notes: Vec<Span<'static>> = Vec::new();
        if app.vim_mode {
            let (tag, color) = if app.vim_insert {
                ("[INSERT]", theme::fg_dim())
            } else {
                ("[NORMAL]", theme::warning())
            };
            bottom_notes.push(Span::styled(tag, Style::new().fg(color).bold()));
        }
        if app.can_expand_paste() {
            if !bottom_notes.is_empty() {
                bottom_notes.push(Span::raw(" · "));
            }
            bottom_notes.push(Span::styled(
                "Paste again to expand",
                Style::new().fg(theme::accent()),
            ));
        }
        if !bottom_notes.is_empty() {
            let mut spans = vec![Span::raw(" ")];
            spans.extend(bottom_notes);
            spans.push(Span::raw(" "));
            block = block.title_bottom(Line::from(spans).right_aligned());
        }
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    let text_width = inner.width.saturating_sub(PROMPT_WIDTH).max(1) as usize;
    let inner_height = inner.height as usize;
    let (display_lines, (cursor_line, cursor_col)) = layout_input(draft, cursor, text_width);
    let scroll_line = cursor_line.saturating_sub(inner_height.saturating_sub(1));
    let prompt_style = Style::new()
        .fg(if busy {
            theme::warning()
        } else {
            theme::accent()
        })
        .bold();
    let dim = theme::dim_style();

    let visible: Vec<Line> = if draft.is_empty() {
        let hint = if busy {
            "Type to steer the run · Esc takes back the last message"
        } else {
            "Ask anything · / for commands · Shift+Tab switches profile"
        };
        vec![Line::from(vec![
            Span::styled("› ", prompt_style),
            Span::styled(hint, dim),
        ])]
    } else {
        display_lines
            .iter()
            .enumerate()
            .skip(scroll_line)
            .take(inner_height)
            .map(|(i, s)| {
                let lead = if i == 0 { "› " } else { "  " };
                Line::from(vec![Span::styled(lead, prompt_style), Span::raw(s.clone())])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(visible), inner);
    if app.modal.is_none() {
        let y = inner.y + cursor_line.saturating_sub(scroll_line) as u16;
        let x = (cursor_col as u16 + PROMPT_WIDTH).min(inner.width.saturating_sub(1));
        frame.set_cursor_position(Position::new(inner.x + x, y));
    }
}

fn context_meter(left: u64) -> Vec<Span<'static>> {
    let style = match left {
        25.. => theme::dim_style(),
        10..25 => Style::new().fg(theme::warning()),
        _ => Style::new().fg(theme::error()),
    };
    vec![Span::styled(format!("{left}% context left"), style)]
}

pub(super) fn draw_info(frame: &mut Frame, area: Rect, app: &App) {
    if area.is_empty() {
        return;
    }
    let inner = super::inset_horizontal(area, 2);
    if inner.is_empty() {
        return;
    }
    let dim = theme::dim_style();
    let mut left = vec![Span::styled(
        format!("▸ {} mode", app.profile.name()),
        Style::new().fg(theme::profile_color(app.profile)).bold(),
    )];
    if !app.show_statusline_details {
        let row = split_row(
            left,
            vec![Span::styled("Ctrl-B show status", dim)],
            inner.width,
        );
        frame.render_widget(Paragraph::new(row), inner);
        return;
    }

    if app.statusline.iter().any(|s| s == "model") {
        let (provider, model, effort) = label_parts(&app.provider);
        let short_model = short_model_name(provider, model);
        left.push(Span::styled(" · ", dim));
        left.push(Span::styled(short_model, dim));
        if let Some(level) = effort {
            left.push(Span::styled(format!(" ({level})"), dim));
        }
    }

    let mut right: Vec<Vec<Span<'static>>> = Vec::new();
    for item in &app.statusline {
        let spans = match item.as_str() {
            "processes" if app.bg_processes > 0 => {
                vec![Span::styled(
                    format!("{} background", app.bg_processes),
                    dim,
                )]
            }
            "context" => match app.context_left() {
                Some(left) => context_meter(left),
                None => continue,
            },
            "tokens" if app.total_in + app.total_out > 0 => vec![Span::styled(
                format!(
                    "{} in · {} out",
                    super::super::app::tokens(app.total_in),
                    super::super::app::tokens(app.total_out)
                ),
                dim,
            )],
            "branch" => match &app.branch {
                Some(branch) => vec![Span::styled(branch.clone(), dim)],
                None => continue,
            },
            "folder" => vec![Span::styled(
                short_path(&std::env::current_dir().unwrap_or_default()),
                dim,
            )],
            _ => continue,
        };
        right.push(spans);
    }

    let width_of = |spans: &[Span]| spans.iter().map(|s| s.content.width()).sum::<usize>();
    let joined = |right: &[Vec<Span<'static>>]| -> Vec<Span<'static>> {
        let mut out = Vec::new();
        for (i, item) in right.iter().enumerate() {
            if i > 0 {
                out.push(Span::styled(" · ", dim));
            }
            out.extend(item.iter().cloned());
        }
        out
    };

    let left_w = width_of(&left);
    while right.len() > 1 && left_w + width_of(&joined(&right)) + 3 > inner.width as usize {
        right.pop();
    }
    let row = split_row(left, joined(&right), inner.width);
    frame.render_widget(Paragraph::new(row), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Profile;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn selected_suggestion_stays_visible_in_short_terminal() {
        let mut app = App::new(Profile::Ask, "test".into(), None);
        app.input = "/".into();
        app.suggest = 10;
        let selected = app.suggestions()[app.suggest].0;
        let mut terminal = Terminal::new(TestBackend::new(80, 3)).unwrap();
        terminal
            .draw(|frame| draw_suggestions(frame, frame.area(), &app))
            .unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            screen.contains(selected),
            "selected command {selected:?} missing from {screen:?}"
        );
    }
}
