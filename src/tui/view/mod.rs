//! Claude Code / Codex style TUI renderer: native canvas, minimal intro card, hairline composer.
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
    let column = centered_column(area, u16::MAX);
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

pub(super) fn centered_column(area: Rect, max_width: u16) -> Rect {
    let min_inset = if area.width >= 100 {
        2
    } else if area.width >= 20 {
        1
    } else {
        0
    };
    let base = inset_horizontal(area, min_inset);
    if max_width == 0 || base.width <= max_width {
        return base;
    }
    let pad = (base.width - max_width) / 2;
    Rect::new(base.x + pad, base.y, max_width, base.height)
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

/// Abbreviate a raw model identifier into a compact user-facing model name.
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
    // Match `-YYYY-MM-DD` (11 bytes) or `-YYYYMMDD` (9 bytes).
    if s.len() > 11 {
        let (head, tail) = s.split_at(s.len() - 11);
        let b = tail.as_bytes();
        if b[0] == b'-'
            && b[5] == b'-'
            && b[8] == b'-'
            && b[1..5].iter().all(u8::is_ascii_digit)
            && b[6..8].iter().all(u8::is_ascii_digit)
            && b[9..11].iter().all(u8::is_ascii_digit)
        {
            return Some(head);
        }
    }
    if s.len() > 9 {
        let (head, tail) = s.split_at(s.len() - 9);
        let b = tail.as_bytes();
        if b[0] == b'-' && b[1..].iter().all(u8::is_ascii_digit) {
            return Some(head);
        }
    }
    None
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
mod tests {
    use super::modals::diff_lines;
    use super::*;
    use crate::tui::app::{Item, PickKind};
    use crate::tui::worker::Ev;
    use crate::Profile;
    use ratatui::{
        backend::TestBackend,
        style::{Color, Modifier, Style},
        Terminal,
    };

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render_buffer(app: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn long_approve_diff(body_lines: usize) -> String {
        let mut text = String::from("--- a/big.rs\n+++ b/big.rs\n");
        for i in 0..body_lines {
            text.push_str(&format!("+line-{i:04}\n"));
        }
        text.push_str("Approve edit to 'big.rs'? [y]es / [a]lways / [n]o: ");
        text
    }

    fn footer_row(screen: &str) -> &str {
        screen.lines().last().expect("screen has rows")
    }

    #[test]
    fn native_canvas_and_codex_user_shading_apply() {
        let mut app = App::new(Profile::Build, "nim · model-x".into(), None);
        app.items.push(Item::User("hello".into()));
        let buf = render_buffer(&mut app, 90, 24);
        assert_eq!(buf[(1, 0)].bg, theme::surface_canvas());
        // Shaded user prompt card inside transcript.
        let user_y = (0..20)
            .find(|&y| buf[(1, y)].bg == theme::surface_user())
            .expect("user prompt has shaded surface");
        assert!(user_y > 0);
        // Composer keeps native canvas with hairline borders.
        assert_eq!(buf[(10, 21)].bg, theme::surface_canvas());
    }

    #[test]
    fn connect_modal_fits_and_keeps_long_key_mask_inside_panel() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.modal = Some(Modal::Secret {
            name: Some("nim".into()),
            input: "x".repeat(200),
        });
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("Connect"), "{screen}");
        assert!(screen.contains("Paste or type API key"), "{screen}");
        let key_row = screen.lines().find(|line| line.contains("key  ")).unwrap();
        assert!(key_row.matches('•').count() <= 65, "{key_row}");
    }

    #[test]
    fn footer_rows_fit_narrow_terminals_and_keep_right_hint_visible() {
        let line = split_row(
            vec![Span::raw("a very long model and workspace path")],
            vec![Span::styled(
                "Ctrl-C to cancel",
                Style::new().fg(Color::Gray),
            )],
            24,
        );
        assert!(line.width() <= 24, "{line:?}");
        assert!(line.to_string().ends_with("Ctrl-C to cancel"), "{line:?}");

        let line = split_row(
            vec![Span::raw("ready")],
            vec![Span::raw("a branch name far wider than the terminal")],
            12,
        );
        assert!(line.width() <= 12, "{line:?}");
        assert!(line.to_string().ends_with('…'), "{line:?}");
    }

    #[test]
    fn status_strip_idle_shows_session_tokens() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.total_in = 12_345;
        app.total_out = 678;
        let left = footer_status_left(&app);
        assert!(left.contains("ready"));
        assert!(left.contains("session"));
        assert!(left.contains("12345"));
        assert!(left.contains("678"));
        assert!(!left.contains("step"));
        assert!(!left.contains("blocked"));
        let screen = render(&mut app, 80, 20);
        assert!(
            footer_row(&screen).contains("12.3k in · 678 out"),
            "{screen}"
        );
    }

    #[test]
    fn status_strip_working_shows_step_and_run_tokens() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.status = Status::Working { step: 4 };
        app.run_in = 100;
        app.run_out = 50;
        app.tick = 0;
        let left = footer_status_left(&app);
        assert!(left.contains("step 4"));
        assert!(left.contains("100 in"));
        assert!(left.contains("50 out"));
        assert!(left.contains(theme::SPINNER[0]));
        assert!(!left.contains("ready"));
        assert!(!left.contains("blocked"));
    }

    #[test]
    fn status_strip_blocked_when_modal_open_even_if_working() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.status = Status::Working { step: 2 };
        app.run_in = 999;
        app.modal = Some(Modal::Approve {
            text: "Approve?".into(),
            scroll: 0,
        });
        let left = footer_status_left(&app);
        assert!(left.contains("blocked"));
        assert!(left.contains("awaiting approval"));
        assert!(!left.contains("step 2"));
        assert!(!left.contains("999"));
    }

    #[test]
    fn status_strip_labels_differ_across_idle_working_blocked() {
        let idle = footer_status_left(&App::new(Profile::Build, "p".into(), None));
        let mut working = App::new(Profile::Build, "p".into(), None);
        working.status = Status::Working { step: 1 };
        working.tick = 0;
        let working = footer_status_left(&working);
        let mut blocked = App::new(Profile::Build, "p".into(), None);
        blocked.modal = Some(Modal::Confirm {
            text: "ok?".into(),
            scroll: 0,
        });
        let blocked = footer_status_left(&blocked);
        assert_ne!(idle, working);
        assert_ne!(working, blocked);
        assert_ne!(idle, blocked);
        assert!(idle.contains("ready"));
        assert!(working.contains("step"));
        assert!(blocked.contains("blocked"));
    }

    #[test]
    fn idle_screen_shows_workspace_context_and_prompt() {
        let mut app = App::new(Profile::Build, "nim · org/model-x-20250514".into(), None);
        let screen = render(&mut app, 90, 24);
        assert!(screen.contains(">_ DevCode"), "{screen}");
        assert!(screen.contains("build mode"), "{screen}");
        assert!(screen.contains("model-x"), "{screen}");
        assert!(!screen.contains("nim/"), "{screen}");
        assert!(screen.contains("directory:"), "{screen}");
        assert!(screen.contains("model:"), "{screen}");
        assert!(
            screen.contains("› Ask anything · / for commands"),
            "{screen}"
        );
    }

    #[test]
    fn welcome_hero_hides_checkpoint_banner_and_shows_abbreviated_model() {
        let mut app = App::new(
            Profile::Build,
            "nim · nvidia/nemotron-3.5-super-vl-120b-a12b".into(),
            None,
        );
        let wide = render(&mut app, 90, 24);
        assert!(!wide.contains("checkpoint → change & verify"), "{wide}");
        assert!(!wide.contains("┌────────────┐"), "{wide}");
        assert!(wide.contains("nemotron-3.5-super-vl-120b"), "{wide}");
        assert!(wide.contains("▸ build mode"), "{wide}");
        assert!(!wide.contains("nim/"), "{wide}");
        assert_eq!(short_model_name("openai", "gpt-4o-2024-11-20"), "gpt-4o");
        assert_eq!(
            short_model_name("anthropic", "claude-sonnet-4-20250514"),
            "claude-sonnet-4"
        );
        assert_eq!(
            short_model_name("openrouter", "qwen/qwen3-coder-480b-a35b-instruct:free"),
            "qwen3-coder-480b"
        );
        assert_eq!(
            short_model_name("gemini", "gemini-3-flash-preview"),
            "gemini-3-flash"
        );
    }

    #[test]
    fn transcript_gives_speakers_clear_visual_identity() {
        let mut app = App::new(Profile::Build, "nim · model-x".into(), None);
        app.items.push(Item::User("Fix the parser".into()));
        app.items.push(Item::Assistant("Done.".into()));
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("› Fix the parser"), "{screen}");
        assert!(screen.contains("• Done."), "{screen}");
    }

    #[test]
    fn user_prompt_padding_counts_wide_characters_by_terminal_columns() {
        let mut app = App::new(Profile::Build, "test".into(), None);
        app.items.push(Item::User("界".into()));
        let rows = transcript::transcript_lines(&app, 24);
        let user_rows: Vec<_> = rows
            .iter()
            .filter(|line| line.style.bg == Some(theme::surface_user()))
            .collect();
        assert!(!user_rows.is_empty());
        assert!(user_rows.iter().all(|line| line.width() == 24));
    }

    #[test]
    fn rust_highlighting_survives_wrap_and_diff_gutters() {
        let mut app = App::new(Profile::Build, "test".into(), None);
        app.items = vec![Item::Assistant(
            "```rust\nfn demo() { let value = 42; }\n```".into(),
        )];
        let lines = transcript::transcript_lines(&app, 24);
        let colors = |lines: &[Line]| {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .filter(|s| s.content.chars().any(char::is_alphanumeric))
                .filter_map(|s| s.style.fg)
                .collect::<std::collections::HashSet<_>>()
        };
        assert!(colors(&lines).len() >= 3);
        let (diff, added, removed) = modals::numbered_diff(
            "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-fn old() {}\n+fn new() {}",
        );
        assert_eq!((added, removed), (1, 1));
        assert!(colors(&diff).len() >= 2);
        assert_eq!(diff[1].style.bg, Some(theme::diff_add_bg()));
    }

    #[test]
    fn diff_lines_keep_distinct_hunk_styles() {
        let lines = diff_lines("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-removed\n+added\n context");
        let style = |i: usize| ratatui::style::Styled::style(&lines[i]);
        assert!(style(0).add_modifier.contains(Modifier::BOLD));
        assert!(style(1).add_modifier.contains(Modifier::BOLD));
        assert_eq!(style(2).fg, Some(theme::accent()));
        assert_eq!(style(3).fg, Some(theme::diff_del_fg()));
        assert_eq!(style(4).fg, Some(theme::diff_add_fg()));
        assert_eq!(style(5).fg, None);
    }

    #[test]
    fn approve_modal_long_diff_viewports() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.modal = Some(Modal::Approve {
            text: long_approve_diff(80),
            scroll: 0,
        });
        let top = render(&mut app, 80, 24);
        assert!(top.contains("line-0000"));
        assert!(!top.contains("line-0079"));

        if let Some(Modal::Approve { scroll: s, .. }) = &app.modal {
            assert_eq!(*s, 0);
        } else {
            panic!("expected approve modal");
        }

        app.modal = Some(Modal::Approve {
            text: long_approve_diff(80),
            scroll: 60,
        });
        let mid = render(&mut app, 80, 24);
        assert!(!mid.contains("line-0000"));
        assert!(
            mid.contains("line-0060") || mid.contains("line-0059") || mid.contains("line-0061")
        );
    }

    #[test]
    fn approve_modal_scroll_keys_shift_visible_lines() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.on_event(Ev::PromptText(long_approve_diff(80)));
        app.on_event(Ev::NeedInput);
        let before = render(&mut app, 80, 24);
        assert!(before.contains("line-0000"));
        app.on_key(KeyEvent::new_with_kind(
            KeyCode::PageDown,
            KeyModifiers::NONE,
            KeyEventKind::Press,
        ));
        let after = render(&mut app, 80, 24);
        assert!(!after.contains("line-0000"));
        assert!(after.contains("line-00"));
    }

    #[test]
    fn approve_modal_scroll_clamped_on_draw() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.modal = Some(Modal::Approve {
            text: long_approve_diff(80),
            scroll: u16::MAX,
        });
        render(&mut app, 80, 24);
        let Modal::Approve { scroll, .. } = app.modal.clone().expect("modal") else {
            panic!("expected approve modal");
        };
        assert!(scroll < u16::MAX);
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("line-0079"), "{screen}");
    }

    #[test]
    fn diff_scroll_stops_at_last_row_and_wheel_reverses_without_moving_chat() {
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = App::new(Profile::Build, "p".into(), None);
        let text = (0..80).map(|i| format!("diff-row-{i:02}\n")).collect();
        app.modal = Some(Modal::Diff {
            text,
            scroll: u16::MAX,
        });
        let bottom = render(&mut app, 80, 24);
        assert!(bottom.contains("diff-row-79"));
        app.on_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            row: 8,
            column: 6,
            modifiers: KeyModifiers::NONE,
        });
        let up = render(&mut app, 80, 24);
        assert!(up.contains("diff-row-78") && !up.contains("diff-row-79"));
        assert_eq!(app.scroll, 0);
        app.on_mouse_scroll(false);
        assert_eq!(render(&mut app, 80, 24), bottom);
        let resized = render(&mut app, 80, 100);
        assert!(resized.contains("diff-row-00") && resized.contains("diff-row-79"));
    }

    #[test]
    fn approval_wheel_scrolls_detail_without_changing_choice() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.modal = Some(Modal::Approve {
            text: "line\n".repeat(50),
            scroll: 0,
        });
        let before = app.approval_choice;
        app.on_mouse_scroll(false);
        assert!(matches!(app.modal, Some(Modal::Approve { scroll: 1, .. })));
        assert_eq!(before, app.approval_choice);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn approve_modal_shows_diff() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.on_event(Ev::PromptText(
            "--- a/calc.py\n+++ b/calc.py\n-return a - b\n+return a + b\nApprove edit to 'calc.py'? [y]es / [a]lways / [n]o: ".into(),
        ));
        app.on_event(Ev::NeedInput);
        let screen = render(&mut app, 100, 30);
        assert!(screen.contains("Edit calc.py  +1 −1"), "{screen}");
        assert!(screen.contains("+ return a + b"), "{screen}");
        assert!(!screen.contains("[y]es"), "{screen}");
        assert!(screen.contains("› 1. Yes, apply this edit (y)"), "{screen}");
        assert!(screen.contains("4. No, and tell DevCode what to do instead (esc)"));
        assert!(screen.contains("esc reject"), "{screen}");
    }

    #[test]
    fn secret_modal_never_renders_the_key() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.modal = Some(Modal::Secret {
            name: Some("gemini".into()),
            input: "AIzaSECRETKEY".into(),
        });
        let screen = render(&mut app, 100, 30);
        assert!(screen.contains("gemini"));
        assert!(!screen.contains("AIzaSECRETKEY"));
        assert!(screen.contains("•••••••••••••"));
    }

    #[test]
    fn model_picker_renders_list_and_selection() {
        let mut app = App::new(Profile::Build, "gemini · m".into(), None);
        let modal = Modal::Picker {
            kind: PickKind::Model,
            items: (0..40).map(|i| format!("model-{i}")).collect(),
            filter: "model-3".into(),
            selected: 2,
            loading: false,
        };
        let total = modal.visible().len();
        app.modal = Some(modal);
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("Select model"));
        assert!(screen.contains("model-3"));
        assert!(screen.contains(&format!("3/{total} · ↑↓ move")), "{screen}");
        assert!(!screen.contains("model-4 "));
    }

    #[test]
    fn model_picker_opens_on_the_current_model_and_ticks_it() {
        let mut app = App::new(Profile::Build, "nim · b/two · effort high".into(), None);
        app.modal = Some(Modal::Picker {
            kind: PickKind::Model,
            items: vec!["a/one".into(), "b/two".into(), "c/three".into()],
            filter: String::new(),
            selected: 0,
            loading: false,
        });
        assert_eq!(app.picker_current().as_deref(), Some("b/two"));
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("current: b/two"), "{screen}");
        assert!(screen.contains("b/two  ✓ current"), "{screen}");
        assert!(screen.contains("› Type to filter models"), "{screen}");
        assert!(screen.contains("2. b/two"), "{screen}");
    }

    #[test]
    fn help_reaches_last_shortcut_in_short_terminal() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = "/help".into();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.on_key(key(KeyCode::Enter));
        assert!(render(&mut app, 90, 17).contains("MODES & SESSION"));
        for _ in 0..6 {
            app.on_key(key(KeyCode::PageDown));
            render(&mut app, 90, 17);
        }
        assert!(render(&mut app, 90, 17).contains("Mouse drag"));
        app.on_mouse_scroll(true);
        assert!(!render(&mut app, 90, 17).contains("Mouse drag"));
        app.on_key(key(KeyCode::Esc));
        assert!(app.modal.is_none());
    }

    #[test]
    fn tiny_terminals_do_not_panic() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = "héllo 世界 wide".into();
        app.cursor = app.input.chars().count();
        for (w, h) in [(1, 1), (2, 2), (5, 3), (20, 6), (40, 8)] {
            render(&mut app, w, h);
            app.modal = Some(Modal::Help { scroll: 0 });
            render(&mut app, w, h);
            app.modal = None;
        }
    }

    fn sample_tool_items() -> Vec<Item> {
        vec![
            Item::Tool {
                name: "read_file".into(),
                summary: "src/main.rs".into(),
            },
            Item::ToolResult {
                ok: true,
                preview: "line-one-visible\nline-two-hidden\nline-three-hidden".into(),
                diff: None,
            },
        ]
    }

    #[test]
    fn tool_card_collapsed_hides_extra_preview_lines() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.extend(sample_tool_items());
        app.expanded_tool = None;
        let screen = render(&mut app, 80, 20);
        assert!(screen.contains("• Explored 1 file (main.rs)"), "{screen}");
        assert!(!screen.contains("line-one-visible"));
        assert!(!screen.contains("line-two-hidden"));
        assert!(!screen.contains("line-three-hidden"));
    }

    #[test]
    fn tool_card_expanded_shows_multiline_preview() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.extend(sample_tool_items());
        app.expanded_tool = Some(1);
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("line-one-visible"));
        assert!(screen.contains("line-two-hidden"));
        assert!(screen.contains("line-three-hidden"));
    }

    #[test]
    fn theme_changes_user_surface_without_leaking_to_another_app() {
        let mut app = App::new(Profile::Build, "test".into(), None);
        app.items.push(Item::User("sample".into()));
        let original = render_buffer(&mut app, 80, 24);
        let mut other = App::new(Profile::Build, "test".into(), None);
        other.items.push(Item::User("sample".into()));
        app.theme = "mint".into();
        let mint = render_buffer(&mut app, 80, 24);
        let pos = original
            .content
            .iter()
            .position(|c| c.bg == theme::surface_user())
            .unwrap();
        assert_ne!(mint.content[pos].bg, original.content[pos].bg);
        assert!(mint
            .content
            .iter()
            .any(|cell| cell.fg == theme::palette("mint").accent));
        assert_eq!(
            render_buffer(&mut other, 80, 24).content[pos].bg,
            original.content[pos].bg
        );
    }

    #[test]
    fn wheel_moves_one_wrapped_row_and_reverses_at_both_ends() {
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items = vec![Item::Assistant("long sentence ".repeat(200))];
        render(&mut app, 60, 18);
        let bottom = app.transcript_top;
        assert!(bottom > 20);
        let wheel = |app: &mut App, kind| {
            app.on_mouse(MouseEvent {
                kind,
                row: 6,
                column: 10,
                modifiers: KeyModifiers::NONE,
            });
            render(app, 60, 18);
            app.transcript_top
        };
        assert_eq!(wheel(&mut app, MouseEventKind::ScrollUp), bottom - 1);
        assert_eq!(wheel(&mut app, MouseEventKind::ScrollUp), bottom - 2);
        assert_eq!(wheel(&mut app, MouseEventKind::ScrollDown), bottom - 1);
        app.scroll_transcript(10000);
        render(&mut app, 60, 18);
        assert_eq!(wheel(&mut app, MouseEventKind::ScrollUp), 0);
        assert_eq!(wheel(&mut app, MouseEventKind::ScrollDown), 1);
    }

    #[test]
    fn reading_position_survives_output_and_composer_growth() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items = (0..80)
            .map(|i| Item::Info(format!("message {i}")))
            .collect();
        render(&mut app, 80, 20);
        app.scroll_transcript(15);
        render(&mut app, 80, 20);
        let pinned = app.transcript_top;
        app.items.push(Item::Assistant("new text ".repeat(200)));
        render(&mut app, 80, 20);
        assert_eq!(app.transcript_top, pinned);
        app.input = "draft ".repeat(30);
        render(&mut app, 80, 20);
        assert_eq!(app.transcript_top, pinned);
        app.scroll_transcript(-1);
        render(&mut app, 80, 20);
        assert_eq!(app.transcript_top, pinned + 1);
        app.scroll_transcript(-10000);
        app.items.push(Item::Info("follow latest".into()));
        assert!(render(&mut app, 80, 20).contains("follow latest"));
    }

    #[test]
    fn long_transcript_follows_bottom_and_scrolls() {
        let mut app = App::new(Profile::Ask, "p".into(), None);
        for i in 0..100 {
            app.items.push(Item::Info(format!("line number {i}")));
        }
        let bottom = render(&mut app, 80, 20);
        assert!(bottom.contains("line number 99"));
        assert!(bottom.contains('┃'));
        app.scroll = 30;
        let up = render(&mut app, 80, 20);
        assert!(!up.contains("line number 99"));
        assert!(up.contains("line number 6"));
    }

    #[test]
    fn multiline_paste_is_compact_until_same_paste_expands_it() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = "review  end".into();
        app.cursor = 7;
        app.on_paste("αβ\r\nsecond\r\nthird");
        let preview = render(&mut app, 80, 20);
        assert!(
            preview.contains("review [Pasted content · 3 lines] end"),
            "{preview}"
        );
        assert!(preview.contains("Paste again to expand"));
        assert!(!preview.contains("second"));
        app.on_paste("αβ\nsecond\nthird");
        let expanded = render(&mut app, 80, 20);
        assert!(expanded.contains("review αβ") && expanded.contains("third end"));
        assert!(!expanded.contains("Paste again to expand"));
        assert_eq!(app.input, "review αβ\nsecond\nthird end");
        assert_eq!(app.cursor, app.input.chars().count() - 4);
    }

    #[test]
    fn short_pastes_stay_inline_and_long_lines_collapse() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.on_paste("short ");
        assert!(render(&mut app, 80, 20).contains("› short "));
        app.on_paste(&"a".repeat(500));
        assert!(render(&mut app, 80, 20).contains("short [Pasted content · 1 line]"));
    }

    #[test]
    fn input_area_height_grows_with_line_count() {
        let w = 80;
        assert_eq!(input_area_height("", w), 3);
        assert_eq!(input_area_height("one", w), 3);
        assert_eq!(input_area_height("a\nb", w), 4);
        assert_eq!(input_area_height("a\nb\nc", w), 5);
    }

    #[test]
    fn long_single_line_expands_input_height_when_wrapped() {
        let long = "a".repeat(200);
        assert!(input_area_height(&long, 80) > 3);
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = long;
        app.cursor = 200;
        render(&mut app, 80, 24);
    }

    #[test]
    fn exact_width_input_stays_visible() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = "abcdefgh".into();
        app.cursor = 8;
        assert_eq!(layout_input(&app.input, app.cursor, 8).1, (1, 0));
        assert!(render(&mut app, 14, 10).contains("› abcdefgh"));
    }

    #[test]
    fn composer_keeps_first_row_and_caret_across_inset_thresholds() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        for width in [80, 99, 100, 104, 120] {
            let columns = centered_column(Rect::new(0, 0, width, 24), u16::MAX).width - 6;
            for extra in 0..=2 {
                app.input = "x".repeat(columns as usize) + &"a".repeat(extra);
                app.cursor = app.input.len();
                let screen = render(&mut app, width, 24);
                assert!(screen.contains("› xxxxx"), "{width} {extra}: {screen}");
                assert!(screen.contains(&"x".repeat(columns as usize)));
            }
        }
        assert_eq!(layout_input("ab世界", 4, 6).1, (1, 0));
        assert_eq!(input_area_height(&"\n".repeat(65535), 80), 8);
    }

    #[test]
    fn input_area_height_capped_at_eight_rows() {
        let many = (0..12)
            .map(|i| format!("line{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(input_area_height(&many, 80), 8);
    }

    #[test]
    fn multiline_input_renders_without_panic() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.input = (0..6)
            .map(|i| format!("row{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.cursor = app.input.chars().count();
        render(&mut app, 80, 24);
    }

    #[test]
    fn reasoning_item_renders_distinct_prefix() {
        let mut app = App::new(Profile::Ask, "p".into(), None);
        app.items.push(Item::Reasoning("thinking line".into()));
        assert!(!render(&mut app, 80, 20).contains("thinking line"));
        app.show_thinking = true;
        let screen = render(&mut app, 80, 20);
        assert!(screen.contains("• thinking line"), "{screen}");
    }

    #[test]
    fn input_layout_counts_wide_characters_as_two_columns() {
        let (rows, pos) = layout_input("日本語x", 4, 4);
        assert_eq!(rows, vec!["日本".to_string(), "語x".to_string()]);
        assert_eq!(pos, (1, 3));
        let (_, mid) = layout_input("日本語x", 1, 4);
        assert_eq!(mid, (0, 2));
        assert_eq!(wrapped_input_line_count("日本語x", 10), 2);
    }

    #[test]
    fn footer_shows_thinking_label_while_reasoning_is_hidden() {
        let mut app = App::new(Profile::Ask, "p".into(), None);
        app.status = Status::Working { step: 2 };
        app.thinking_since = Some(std::time::Instant::now());
        assert!(footer_status_left(&app).contains("thinking 0s · step 2"));
        app.show_thinking = true;
        assert!(!footer_status_left(&app).contains("thinking"));
    }

    #[test]
    fn mouse_drag_selects_and_copies_drawn_text() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = App::new(Profile::Ask, "p".into(), None);
        app.items.clear();
        app.items.push(Item::Assistant("hello 世界 world".into()));
        let screen = render(&mut app, 40, 12);
        let (row, line) = screen
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains("hello"))
            .unwrap();
        let byte_idx = line.find("hello").unwrap();
        let col = line[..byte_idx].width() as u16;
        let row = row as u16;
        let mouse = |kind, column| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), col));
        app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), col + 13));
        app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), col + 13));
        render(&mut app, 40, 12);
        assert_eq!(app.copied.as_deref(), Some("hello 世界 wor"));
        app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), col));
        app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), col));
        assert!(app.selection.is_none());
    }

    #[test]
    fn long_model_name_is_cut_before_the_right_side() {
        let mut app = App::new(
            Profile::Build,
            "nim · nvidia/nemotron-3.5-super-vl-120b-a12b · effort high".into(),
            None,
        );
        app.items.push(Item::User("hi".into()));
        app.total_in = 129_417;
        app.total_out = 2_140;
        let screen = render(&mut app, 60, 12);
        let info = footer_row(&screen);
        assert!(info.contains("129.4k in · 2.1k out"), "{info}");
        assert!(info.contains('…'), "{info}");
        assert_eq!(info.width(), 60, "{info}");
    }

    #[test]
    fn edit_card_shows_numbered_diff_with_counts() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.push(Item::Tool {
            name: "edit_file".into(),
            summary: "calc.py".into(),
        });
        app.items.push(Item::ToolResult {
            ok: true,
            preview: "Updated calc.py".into(),
            diff: Some("--- a/calc.py\n+++ b/calc.py\n@@ -3,3 +3,3 @@\n def add(a, b):\n-    return a - b\n+    return a + b\n \n".into()),
        });
        let collapsed = render(&mut app, 80, 24);
        assert!(
            collapsed.contains("• Edited 1 file (calc.py)  +1 −1"),
            "{collapsed}"
        );
        assert!(!collapsed.contains("return a - b"), "diff waits for Ctrl-T");
        app.expanded_tool = Some(1);
        let screen = render(&mut app, 80, 24);
        assert!(
            screen.contains("  └ Updated calc.py with 1 addition and 1 removal"),
            "{screen}"
        );
        assert!(screen.contains("4 -     return a - b"), "{screen}");
        assert!(screen.contains("4 +     return a + b"), "{screen}");
        assert!(!screen.contains("+++"), "{screen}");
    }

    #[test]
    fn repeated_clicks_copy_word_then_line() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = App::new(Profile::Ask, "test".into(), None);
        app.items = vec![Item::Assistant("alpha beta gamma".into())];
        let buffer = render_buffer(&mut app, 50, 16);
        let pos = buffer
            .content
            .windows(4)
            .position(|cells| cells.iter().map(|c| c.symbol()).collect::<String>() == "beta")
            .unwrap();
        for expected in [None, Some("beta"), Some("• alpha beta gamma")] {
            for kind in [
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left),
            ] {
                app.on_mouse(MouseEvent {
                    kind,
                    column: (pos % 50) as u16,
                    row: (pos / 50) as u16,
                    modifiers: KeyModifiers::NONE,
                });
            }
            render_buffer(&mut app, 50, 16);
            assert_eq!(app.copied.take().as_deref().map(str::trim), expected);
        }
    }

    #[test]
    fn drag_past_the_top_edge_scrolls_and_copies_rows_off_screen() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = App::new(Profile::Ask, "p".into(), None);
        app.items.clear();
        let text: Vec<String> = (0..40).map(|i| format!("row-{i:02}")).collect();
        app.items.push(Item::Assistant(text.join("\n\n")));
        let screen = render(&mut app, 40, 14);
        let (row, line) = screen
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains("row-"))
            .last()
            .unwrap();
        let last_visible = line.trim_end_matches('┃').trim().to_string();
        let col = line.find("row-").unwrap() as u16 + 6;
        let mouse = |kind, row| MouseEvent {
            kind,
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        };
        app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), row as u16));
        app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 0));
        for _ in 0..6 {
            app.on_tick();
            render(&mut app, 40, 14);
        }
        assert!(app.scroll > 0, "the transcript scrolled up");
        app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 0));
        render(&mut app, 40, 14);
        let copied = app.copied.clone().expect("copied");
        assert!(!copied.contains('┃'));
        assert!(copied.ends_with(&last_visible), "{copied}");
        assert!(
            copied.lines().count() > 12,
            "rows that scrolled away are copied: {copied}"
        );
    }

    #[test]
    fn info_row_shows_context_and_branch_and_respects_statusline() {
        let mut app = App::new(Profile::Build, "nim · m".into(), None);
        app.context_window = Some(100_000);
        app.context_used = 25_000;
        app.branch = Some("feat/tui".into());
        let info = footer_row(&render(&mut app, 120, 12)).to_string();
        assert!(info.contains("75% context left"), "{info}");
        assert!(info.contains("feat/tui"), "{info}");
        app.statusline.retain(|s| s != "branch");
        let info = footer_row(&render(&mut app, 120, 12)).to_string();
        assert!(!info.contains("feat/tui"), "{info}");
    }

    #[test]
    fn slash_command_output_nests_under_the_command() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.clear();
        app.items.push(Item::Command("/connections".into()));
        app.items.push(Item::Info("● nim  stored  · active".into()));
        app.items.push(Item::Info("○ gemini  stored".into()));
        app.items.push(Item::Info("edit approved".into()));
        app.items.insert(3, Item::Note("x".into()));
        let screen = render(&mut app, 60, 12);
        assert!(screen.contains("› /connections"), "{screen}");
        assert!(screen.contains("  └ ● nim  stored  · active"), "{screen}");
        assert!(screen.contains("    ○ gemini  stored"), "{screen}");
        assert!(screen.contains("  · edit approved"), "{screen}");
    }

    #[test]
    fn masked_command_status_is_visible_even_when_collapsed() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        for summary in [
            "python3 -c 'import pygame' || true",
            "python3 check.py 2>&1 | tail",
        ] {
            app.items = vec![
                Item::Tool {
                    name: "run_command".into(),
                    summary: summary.into(),
                },
                Item::ToolResult {
                    ok: true,
                    preview: String::new(),
                    diff: None,
                },
            ];
            assert!(render(&mut app, 100, 16).contains("exit may be masked"));
        }
    }

    #[test]
    fn consecutive_reads_and_commands_collapse_into_summary_lines() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.clear();
        let call = |name: &str, summary: &str| Item::Tool {
            name: name.into(),
            summary: summary.into(),
        };
        let done = |ok| Item::ToolResult {
            ok,
            preview: "x".into(),
            diff: None,
        };
        app.items.extend([
            call("read_file", "src/tui/app.rs"),
            done(true),
            call("grep", "fn draw"),
            done(true),
            call("read_file", "src/tui/view/mod.rs"),
            done(true),
            call("run_command", "ls -la docs"),
            done(true),
            call("run_command", "git status"),
            done(false),
            call("read_file", "TODO.md"),
        ]);
        let screen = render(&mut app, 100, 20);
        assert!(
            screen.contains("• Explored 2 files, 1 search (app.rs, fn draw, mod.rs)"),
            "{screen}"
        );
        assert!(
            screen.contains("• Ran 2 commands (ls -la docs · git status)  1 failed"),
            "{screen}"
        );
        assert!(screen.contains("• Exploring 1 file (TODO.md)"), "{screen}");
        app.expanded_tool = Some(6);
        let open = render(&mut app, 100, 30);
        assert!(open.contains("run_command  ls -la docs"), "{open}");
    }

    #[test]
    fn unified_column_alignment_holds_across_terminal_sizes() {
        for (w, h) in [(60, 24), (100, 24), (140, 30)] {
            let mut app = App::new(Profile::Build, "nim · model-x".into(), None);
            app.items.push(Item::User("hello prompt".into()));
            app.items.push(Item::Assistant("reply text".into()));
            app.status = Status::Working { step: 1 };
            app.input = "draft text".into();
            let screen = render(&mut app, w, h);
            let col_of = |needle: &str| -> usize {
                let line = screen
                    .lines()
                    .find(|l| l.contains(needle))
                    .unwrap_or_else(|| panic!("missing {needle} at {w}x{h}:\n{screen}"));
                let byte = line.find(needle).unwrap();
                line[..byte].width()
            };
            let hdr_x = col_of(">_ DevCode");
            let user_x = col_of("› hello prompt");
            let asst_x = col_of("• reply text");
            let input_x = col_of("› draft text");
            let mode_x = col_of("▸ build mode");
            assert_eq!(hdr_x, user_x, "header vs user at {w}x{h}:\n{screen}");
            assert_eq!(user_x, asst_x, "user vs assistant at {w}x{h}:\n{screen}");
            assert_eq!(
                asst_x, input_x,
                "assistant vs composer at {w}x{h}:\n{screen}"
            );
            assert_eq!(input_x, mode_x, "composer vs info at {w}x{h}:\n{screen}");
        }
    }

    #[test]
    fn empty_tool_summary_omitted_in_group_line() {
        let mut app = App::new(Profile::Build, "p".into(), None);
        app.items.clear();
        app.items.push(Item::Tool {
            name: "list_processes".into(),
            summary: String::new(),
        });
        app.items.push(Item::ToolResult {
            ok: true,
            preview: "none".into(),
            diff: None,
        });
        app.items.push(Item::Tool {
            name: "glob".into(),
            summary: "**/*".into(),
        });
        app.items.push(Item::ToolResult {
            ok: true,
            preview: "Cargo.toml".into(),
            diff: None,
        });
        let screen = render(&mut app, 100, 20);
        assert!(
            screen.contains("• Explored 1 search, 1 check (**/*)"),
            "{screen}"
        );
        assert!(!screen.contains("(, "), "{screen}");
    }

    #[test]
    fn transcript_separates_code_from_prose_and_keeps_diff_rows_together() {
        let mut app = App::new(Profile::Build, "test".into(), None);
        app.items = vec![Item::Assistant("### Changes\n`src/lib.rs` uses `split_whitespace()`\n```diff\n-old\n+new\n```\nVerified.".into())];
        let rows = transcript::transcript_lines(&app, 92);
        let at = |s: &str| rows.iter().position(|l| l.to_string().contains(s)).unwrap();
        let start = at("diff");
        assert!(rows[start - 1].to_string().trim().is_empty());
        assert_eq!(at("-old"), start + 1);
        assert_eq!(at("+new"), start + 2);
        assert_eq!(at("Verified."), start + 4);
        for (i, bg) in [(1, theme::diff_del_bg()), (2, theme::diff_add_bg())] {
            let line = &rows[start + i];
            assert_eq!(line.width(), rows[start].width());
            assert_eq!(line.spans.last().unwrap().style.bg, Some(bg));
        }
        let title = &rows[at("Changes")].spans[1].style;
        assert_eq!(title.fg, Some(theme::fg_bright()));
        assert!(!title.add_modifier.contains(Modifier::DIM));
        let refs = &rows[at("src/lib.rs")].spans;
        let fg = |s: &str| {
            refs.iter()
                .find(|span| span.content.contains(s))
                .unwrap()
                .style
                .fg
        };
        assert_eq!(fg("src/lib.rs"), Some(theme::accent()));
        assert_ne!(fg("src/lib.rs"), fg("split_whitespace"));
    }

    #[test]
    fn streaming_fences_keep_the_first_marker_with_code_and_no_empty_header() {
        let mut app = App::new(Profile::Build, "test".into(), None);
        app.items = vec![Item::Assistant("```\n  let x = 1;".into())];
        let lines = transcript::transcript_lines(&app, 80);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].to_string().contains("•     let x = 1;"));
    }

    #[test]
    fn wrapped_assistant_prose_and_code_blocks_stay_aligned() {
        let mut app = App::new(Profile::Build, "nim · model-x".into(), None);
        app.items.push(Item::Assistant(
            "This is a long summary paragraph about `devcode-dogfood` that wraps neatly across multiple lines without dropping back to column zero.\n\n```rust\npub fn short() -> usize { 1 }\n```".into(),
        ));
        let buf = render_buffer(&mut app, 60, 24);
        let screen = (0..24)
            .map(|y| {
                (0..60)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let first_y = screen
            .lines()
            .position(|l| l.contains("• This is a long"))
            .unwrap();
        let line0 = screen.lines().nth(first_y).unwrap();
        let line1 = screen.lines().nth(first_y + 1).unwrap();
        let bullet_col = line0[..line0.find("• This").unwrap()].width();
        let text_col = line0[..line0.find("This is").unwrap()].width();
        let wrap_col = line1.find(|c: char| !c.is_whitespace()).unwrap();
        assert_eq!(text_col, bullet_col + 2);
        assert_eq!(
            wrap_col, text_col,
            "wrapped assistant line must align at col+4:\n{screen}"
        );

        let code_rows: Vec<u16> = (0..24)
            .filter(|&y| (0..60).any(|x| buf[(x, y)].bg == theme::surface_code()))
            .collect();
        assert_eq!(
            code_rows.len(),
            2,
            "code header + body without dangling stub:\n{screen}"
        );
        for y in code_rows {
            let shaded: Vec<u16> = (0..60)
                .filter(|&x| buf[(x, y)].bg == theme::surface_code())
                .collect();
            assert_eq!(
                shaded.first().copied(),
                Some(text_col as u16),
                "code block left edge at col+4:\n{screen}"
            );
            assert_eq!(
                shaded.last().copied(),
                Some(text_col as u16 + "pub fn short() -> usize { 1 }".len() as u16 + 3),
                "code block hugs longest line with two columns of padding per side:\n{screen}"
            );
        }
    }

    #[test]
    fn wide_terminal_uses_proper_width_and_statusline_toggles() {
        let mut app = App::new(
            Profile::Build,
            "nim · nvidia/nemotron-3.5-super-vl-120b-a12b".into(),
            None,
        );
        app.items.push(Item::User("hello".into()));
        let buf = render_buffer(&mut app, 160, 24);
        // On a 160-col screen, shaded user row spans 2..158 (proper width, not clamped to 100).
        let user_y = (0..20)
            .find(|&y| buf[(4, y)].bg == theme::surface_user())
            .expect("user prompt shaded");
        assert_eq!(buf[(1, user_y)].bg, theme::surface_canvas());
        assert_eq!(buf[(2, user_y)].bg, theme::surface_user());
        assert_eq!(buf[(157, user_y)].bg, theme::surface_user());
        assert_eq!(buf[(158, user_y)].bg, theme::surface_canvas());

        // Hiding "model" removes the model name while keeping mode visible.
        app.statusline.retain(|s| s != "model");
        let hidden_model = render(&mut app, 160, 24);
        let row = footer_row(&hidden_model);
        assert!(row.contains("▸ build mode"), "{row}");
        assert!(!row.contains("nemotron"), "{row}");

        // Statusline interactive modal renders checkmarks.
        app.modal = Some(Modal::Picker {
            kind: PickKind::Statusline,
            items: super::super::app::STATUSLINE_ITEMS
                .iter()
                .map(|(n, _)| n.to_string())
                .collect(),
            filter: String::new(),
            selected: 0,
            loading: false,
        });
        let modal_screen = render(&mut app, 120, 24);
        assert!(modal_screen.contains("Status line"), "{modal_screen}");
        assert!(modal_screen.contains("[ ] model"), "{modal_screen}");
        assert!(modal_screen.contains("[✓] context"), "{modal_screen}");
    }

    #[test]
    fn transcript_collects_visible_osc8_links_and_clears_when_modal_open() {
        let mut app = App::new(Profile::Ask, "nim · m".into(), None);
        app.items.push(Item::Assistant(
            "See [docs](https://example.org/a_b), [src](src/lib.rs), and https://example.org/bare."
                .into(),
        ));
        let buf = render_buffer(&mut app, 120, 24);
        assert!(
            app.visible_links
                .iter()
                .any(|l| l.url == "https://example.org/a_b"),
            "{:?}",
            app.visible_links
        );
        assert!(
            app.visible_links
                .iter()
                .any(|l| l.url.starts_with("file://") && l.url.ends_with("/src/lib.rs")),
            "{:?}",
            app.visible_links
        );
        assert!(
            app.visible_links
                .iter()
                .any(|l| l.url == "https://example.org/bare"),
            "{:?}",
            app.visible_links
        );
        let mut raw = Vec::new();
        super::super::osc::write_osc8_links(&mut raw, &buf, &app.visible_links).unwrap();
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("\x1b]8;id="), "{text:?}");
        assert!(text.contains(";https://example.org/a_b\x07"), "{text:?}");
        assert!(text.contains("\x1b]8;;\x07"), "{text:?}");

        app.modal = Some(Modal::Help { scroll: 0 });
        let _ = render_buffer(&mut app, 120, 24);
        assert!(app.visible_links.is_empty());
    }

    #[test]
    fn wrapped_bare_url_preserves_full_destination_across_rows() {
        let mut app = App::new(Profile::Ask, "nim · m".into(), None);
        let url = "https://example.com/very/long/path/that/wraps/cleanly/across/rows";
        app.items.push(Item::Assistant(format!("Open {url}.")));
        let _ = render_buffer(&mut app, 44, 24);
        let matching: Vec<_> = app.visible_links.iter().filter(|l| l.url == url).collect();
        assert!(
            matching.len() >= 2,
            "expected wrapped URL across >= 2 rows, got: {:?}",
            app.visible_links
        );
        assert!(matching.windows(2).all(|w| w[0].id == w[1].id));
        assert!(
            !app.visible_links.iter().any(|l| l.url != url),
            "should not emit truncated URL fragment: {:?}",
            app.visible_links
        );
    }

    #[test]
    fn url_ending_near_margin_or_with_punctuation_does_not_absorb_next_line() {
        let mut app = App::new(Profile::Ask, "nim · m".into(), None);
        // At width 44 (`body_width` 38 at area.width 42): "  • Visit " (10) + 32-char URL = col 42 (exact wrap margin).
        let url_exact_nl = "https://example.com/1234567890ab";
        let url_exact_sp = "https://example.com/1234567890cd";
        let url_punct = "https://example.com/12345678901";
        app.items.push(Item::Assistant(format!(
            "Visit {url_exact_nl}\nnextword\nVisit {url_exact_sp} spaceword\nVisit {url_punct}.\nNext"
        )));
        let _ = render_buffer(&mut app, 44, 24);
        for expected in [url_exact_nl, url_exact_sp, url_punct] {
            assert!(
                app.visible_links.iter().any(|l| l.url == expected),
                "expected {expected}, got {:?}",
                app.visible_links
            );
        }
        assert!(
            !app.visible_links.iter().any(|l| l.url.contains("nextword")
                || l.url.contains("spaceword")
                || l.url.contains("Next")),
            "unrelated next-line word absorbed into URL: {:?}",
            app.visible_links
        );
    }

    #[test]
    fn composer_renders_pending_image_attachment_badges() {
        let mut app = App::new(Profile::Ask, "nim · m".into(), None);
        app.attach_image(crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "AQID".into(),
            label: Some("Image #1 (PNG · 3 B)".into()),
        })
        .unwrap();
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("[Image #1 (PNG · 3 B)]"), "{screen}");
    }
}
