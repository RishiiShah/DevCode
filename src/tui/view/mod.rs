mod composer;
mod header;
mod modals;
mod selection;
mod transcript;
mod welcome;

use super::app::{App, Modal, Status};
use super::theme;
use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const INPUT_MIN_HEIGHT: u16 = 3;
const INPUT_MAX_HEIGHT: u16 = 8;
pub(super) const PROMPT_WIDTH: u16 = 2;

pub(crate) fn wrapped_input_line_count(input: &str, area_width: u16) -> usize {
    let inner = area_width.saturating_sub(4 + PROMPT_WIDTH).max(1) as usize;
    layout_input(input, 0, inner).0.len()
}

pub(crate) fn input_area_height(input: &str, area_width: u16) -> u16 {
    let lines = wrapped_input_line_count(input, area_width);
    (lines + 2).clamp(INPUT_MIN_HEIGHT as usize, INPUT_MAX_HEIGHT as usize) as u16
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let theme_name = app.theme.clone();
    theme::with_theme(&theme_name, || draw_with_theme(frame, app, &theme_name));
}

fn draw_with_theme(frame: &mut Frame, app: &mut App, theme_name: &str) {
    let area = frame.area();
    let status_rows = u16::from(app.is_working() || app.modal.is_some() || flash(app).is_some());
    let has_transcript =
        app.items.len() > 1 || !matches!(app.items.first(), Some(super::app::Item::Welcome));
    let header_rows = if !has_transcript {
        0
    } else if area.height >= 12 {
        2
    } else {
        1
    };
    let column = centered_column(area);
    let preview = app.paste_preview();
    let [hdr, body, status, input, info] = Layout::vertical([
        Constraint::Length(header_rows),
        Constraint::Min(1),
        Constraint::Length(status_rows),
        Constraint::Length(input_area_height(
            preview.as_ref().map_or(&app.input, |(text, _)| text),
            column.width,
        )),
        Constraint::Length(1),
    ])
    .areas(area);

    if has_transcript {
        header::draw_header(
            frame,
            Rect::new(column.x, hdr.y, column.width, hdr.height),
            app,
        );
    }
    transcript::draw_transcript(
        frame,
        Rect::new(column.x, body.y, column.width, body.height),
        app,
    );
    composer::draw_status(
        frame,
        Rect::new(column.x, status.y, column.width, status.height),
        app,
    );
    composer::draw_input(
        frame,
        Rect::new(column.x, input.y, column.width, input.height),
        app,
        preview
            .as_ref()
            .map_or((&app.input, app.cursor), |(text, cursor)| (text, *cursor)),
    );
    composer::draw_info(
        frame,
        Rect::new(column.x, info.y, column.width, info.height),
        app,
    );
    composer::draw_suggestions(
        frame,
        Rect::new(column.x, body.y, column.width, body.height),
        app,
    );
    if app.modal.is_some() {
        modals::draw_modal(frame, area, app);
    }
    theme::apply(theme_name, frame.buffer_mut());
    if app.modal.is_none() {
        let root = std::env::current_dir().ok();
        app.visible_links = super::osc::collect_transcript_links(
            frame.buffer_mut(),
            app.transcript_area,
            theme::accent(),
            root.as_deref(),
            &app.transcript_token_wraps,
        );
    } else {
        app.visible_links.clear();
    }
}

pub(super) fn centered_column(area: Rect) -> Rect {
    let min_inset = if area.width >= 100 {
        2
    } else if area.width >= 20 {
        1
    } else {
        0
    };
    inset_horizontal(area, min_inset)
}

pub(super) fn inset_horizontal(area: Rect, margin: u16) -> Rect {
    let inset = margin.min(area.width / 2);
    Rect::new(
        area.x + inset,
        area.y,
        area.width.saturating_sub(inset * 2),
        area.height,
    )
}

pub(super) fn short_path(path: &std::path::Path) -> String {
    let shown = match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if path.starts_with(&home) => {
            format!("~/{}", path.strip_prefix(&home).unwrap_or(path).display())
        }
        _ => path.display().to_string(),
    };
    let parts: Vec<&str> = shown.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() > 3 {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    } else {
        shown
    }
}

pub(super) fn label_parts(label: &str) -> (&str, &str, Option<&str>) {
    let mut parts = label.split(" · ");
    let provider = parts.next().unwrap_or(label);
    let model = parts.next().unwrap_or("");
    let effort = parts.find_map(|p| p.strip_prefix("effort "));
    (provider, model, effort)
}

pub(super) fn short_model_name(provider: &str, model: &str) -> String {
    let raw = if model.is_empty() { provider } else { model };
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let without_tag = match base.rsplit_once(':') {
        Some((head, tag)) if !tag.starts_with(|c: char| c.is_ascii_digit()) => head,
        _ => base,
    };
    let mut out = without_tag;
    // Strip trailing YYYY-MM-DD (e.g. gpt-4o-2024-11-20) or YYYYMMDD (e.g. claude-sonnet-4-20250514).
    if let Some(stem) = strip_date_suffix(out) {
        out = stem;
    }
    loop {
        let trimmed = strip_noise_suffix(out);
        if trimmed == out {
            break;
        }
        out = trimmed;
    }
    if out.is_empty() {
        base.to_owned()
    } else {
        out.to_owned()
    }
}

fn strip_date_suffix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() > 11 {
        let split = bytes.len() - 11;
        let b = &bytes[split..];
        if b[0] == b'-'
            && b[5] == b'-'
            && b[8] == b'-'
            && b[1..5].iter().all(u8::is_ascii_digit)
            && b[6..8].iter().all(u8::is_ascii_digit)
            && b[9..11].iter().all(u8::is_ascii_digit)
        {
            return s.get(..split);
        }
    }
    if bytes.len() > 9 {
        let split = bytes.len() - 9;
        let b = &bytes[split..];
        if b[0] == b'-' && b[1..].iter().all(u8::is_ascii_digit) {
            return s.get(..split);
        }
    }
    None
}

#[cfg(test)]
mod strip_date_suffix_tests {
    use super::strip_date_suffix;

    #[test]
    fn strip_date_suffix_handles_non_ascii_without_panicking() {
        assert_eq!(strip_date_suffix("é12345678901"), None);
        assert_eq!(strip_date_suffix("modél-2026-01-01"), Some("modél"));
        assert_eq!(strip_date_suffix("modél-20260101"), Some("modél"));
        assert_eq!(strip_date_suffix("éééééé"), None);
    }
}

fn strip_noise_suffix(s: &str) -> &str {
    for suffix in ["-instruct", "-latest", "-preview", "-chat"] {
        if let Some(head) = s.strip_suffix(suffix) {
            if !head.is_empty() {
                return head;
            }
        }
    }
    // Strip trailing MoE active-parameter tag like `-a12b` or `-a35b` when a size (`-120b`) precedes it.
    if let Some((head, tail)) = s.rsplit_once('-') {
        let tb = tail.as_bytes();
        if tb.len() >= 3
            && tb[0] == b'a'
            && matches!(tb.last(), Some(b'b' | b'B'))
            && tb[1..tb.len() - 1].iter().all(u8::is_ascii_digit)
            && head.rsplit_once('-').is_some_and(|(_, prev)| {
                let pb = prev.as_bytes();
                pb.len() >= 2
                    && matches!(pb.last(), Some(b'b' | b'B'))
                    && pb[..pb.len() - 1].iter().all(u8::is_ascii_digit)
            })
        {
            return head;
        }
    }
    s
}

pub(super) fn flash(app: &App) -> Option<&str> {
    app.flash
        .as_ref()
        .filter(|(_, at)| at.elapsed() < std::time::Duration::from_secs(2))
        .map(|(text, _)| text.as_str())
}

fn modal_blocked_label(modal: &Modal) -> &'static str {
    match modal {
        Modal::Approve { .. } => "awaiting approval",
        Modal::Confirm { .. } => "awaiting confirmation",
        Modal::Text { .. } => "awaiting input",
        Modal::Secret { .. } => "awaiting secret",
        Modal::ConfirmRollback { .. } => "awaiting confirmation",
        Modal::Diff { .. } => "modal · diff",
        Modal::Picker { .. } => "modal · picker",
        Modal::Help { .. } => "modal · help",
    }
}

pub(crate) fn footer_status_left(app: &App) -> String {
    if let Some(modal) = &app.modal {
        return format!(" blocked · {}", modal_blocked_label(modal));
    }
    match app.status {
        Status::Working { step } if app.tool_since.is_some() => {
            let (name, since) = app
                .tool_since
                .as_ref()
                .map_or(("tool", 0), |(n, s)| (n.as_str(), s.elapsed().as_secs()));
            format!(
                " {} {name} {since}s · step {} · {} in / {} out",
                theme::SPINNER[app.tick % theme::SPINNER.len()],
                step.max(1),
                app.run_in,
                app.run_out
            )
        }
        Status::Working { step } if !app.show_thinking && app.thinking_since.is_some() => {
            let secs = app.thinking_since.map_or(0, |s| s.elapsed().as_secs());
            format!(
                " {} thinking {}s · step {} · {} in / {} out",
                theme::SPINNER[app.tick % theme::SPINNER.len()],
                secs,
                step.max(1),
                app.run_in,
                app.run_out
            )
        }
        Status::Working { step } => {
            let secs = app.started.map_or(0, |s| s.elapsed().as_secs());
            format!(
                " {} step {} · {}s · {} in / {} out",
                theme::SPINNER[app.tick % theme::SPINNER.len()],
                step.max(1),
                secs,
                app.run_in,
                app.run_out
            )
        }
        Status::Idle => format!(
            " ready · session {} in / {} out",
            app.total_in, app.total_out
        ),
    }
}

pub(super) fn split_row(
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: u16,
) -> Line<'static> {
    let right = fit_spans(right, width as usize);
    let right_width: usize = right.iter().map(|s| s.content.width()).sum();
    let room = (width as usize).saturating_sub(right_width + 1);
    let mut used = 0usize;
    let mut spans = Vec::new();
    for span in left {
        let w = span.content.width();
        if used + w <= room {
            used += w;
            spans.push(span);
            continue;
        }
        if room == used {
            break;
        }
        let mut cut = String::new();
        for c in span.content.chars() {
            let cw = c.width().unwrap_or(0);
            if used + cw + 1 > room {
                break;
            }
            used += cw;
            cut.push(c);
        }
        cut.push('…');
        used += 1;
        spans.push(Span::styled(cut, span.style));
        break;
    }
    spans.push(Span::raw(
        " ".repeat((width as usize).saturating_sub(used + right_width)),
    ));
    spans.extend(right);
    Line::from(spans)
}

fn fit_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|span| span.content.width()).sum();
    if total <= width {
        return spans;
    }
    if width == 0 {
        return Vec::new();
    }
    let mut fitted = Vec::new();
    let mut used = 0;
    for span in spans {
        let mut text = String::new();
        for ch in span.content.chars() {
            let char_width = ch.width().unwrap_or(0);
            if used + char_width > width.saturating_sub(1) {
                fitted.push(Span::styled(text, span.style));
                fitted.push(Span::styled("…", span.style));
                return fitted;
            }
            text.push(ch);
            used += char_width;
        }
        fitted.push(Span::styled(text, span.style));
    }
    fitted
}

pub(super) fn layout_input(
    input: &str,
    cursor: usize,
    width: usize,
) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut col = 0usize;
    let mut pos = None;
    for (index, c) in input.chars().enumerate() {
        if c == '\n' {
            if index == cursor {
                pos = Some((rows.len() - 1, col));
            }
            rows.push(String::new());
            col = 0;
            continue;
        }
        let w = if c == '\t' { 4 } else { c.width().unwrap_or(0) };
        if col > 0 && col + w > width {
            rows.push(String::new());
            col = 0;
        }
        if index == cursor {
            pos = Some((rows.len() - 1, col));
        }
        if let Some(row) = rows.last_mut() {
            if c == '\t' {
                row.push_str("    ");
            } else {
                row.push(c);
            }
        }
        col += w;
    }
    // Reserve a cell after a full final row instead of covering its last glyph.
    if col >= width {
        rows.push(String::new());
        col = 0;
    }
    let (row, col) = pos.unwrap_or((rows.len() - 1, col));
    (rows, (row, col.min(width - 1)))
}

#[cfg(test)]
mod tests;
