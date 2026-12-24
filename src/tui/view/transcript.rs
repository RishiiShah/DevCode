use super::super::app::{App, Item};
use super::super::theme;
use super::layout_input;
use super::modals::numbered_diff;
use super::selection::draw_selection;
use super::welcome::welcome_card;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolGroup {
    Explore,
    Run,
    Edit,
}

fn tool_group(name: &str) -> Option<ToolGroup> {
    match name {
        "read_file" | "glob" | "grep" | "list_processes" | "process_status" => {
            Some(ToolGroup::Explore)
        }
        "run_command" => Some(ToolGroup::Run),
        "edit_file" | "write_file" => Some(ToolGroup::Edit),
        _ => None,
    }
}

struct ToolRun<'a> {
    kind: ToolGroup,
    calls: Vec<usize>,
    end: usize,
    entries: Vec<(&'a str, &'a str, Option<bool>)>,
    added: usize,
    removed: usize,
}

fn tool_run(items: &[Item], start: usize) -> ToolRun<'_> {
    let Item::Tool { name, .. } = &items[start] else {
        unreachable!("tool_run starts on a Tool item")
    };
    let kind = tool_group(name).expect("grouped tool");
    let mut run = ToolRun {
        kind,
        calls: Vec::new(),
        end: start,
        entries: Vec::new(),
        added: 0,
        removed: 0,
    };
    let mut j = start;
    while let Some(Item::Tool { name, summary }) = items.get(j) {
        if tool_group(name) != Some(kind) {
            break;
        }
        let result = match items.get(j + 1) {
            Some(Item::ToolResult { ok, diff, .. }) => {
                if let Some(diff) = diff {
                    let (_, added, removed) = numbered_diff(diff);
                    run.added += added;
                    run.removed += removed;
                }
                Some(*ok)
            }
            _ => None,
        };
        run.calls.push(j);
        run.entries.push((name.as_str(), summary.as_str(), result));
        j += if result.is_some() { 2 } else { 1 };
    }
    run.end = j;
    run
}

fn plural_word(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn group_line(run: &ToolRun) -> Line<'static> {
    let running = run.entries.iter().any(|(.., r)| r.is_none());
    let failed = run
        .entries
        .iter()
        .filter(|(.., r)| *r == Some(false))
        .count();
    let masked = run.kind == ToolGroup::Run
        && !running
        && failed == 0
        && run
            .entries
            .iter()
            .any(|(_, cmd, _)| crate::approval::lexical::may_mask_exit(cmd));
    let dot_color = if running || masked {
        theme::warning()
    } else if failed > 0 {
        theme::error()
    } else {
        theme::success()
    };
    let count = |pred: &dyn Fn(&str) -> bool| run.entries.iter().filter(|(n, ..)| pred(n)).count();
    let (verb, counts, detail) = match run.kind {
        ToolGroup::Explore => {
            let files = count(&|n| n == "read_file");
            let searches = count(&|n| n == "glob" || n == "grep");
            let other = run.entries.len() - files - searches;
            let mut parts = Vec::new();
            if files > 0 {
                parts.push(plural_word(files, "file", "files"));
            }
            if searches > 0 {
                parts.push(plural_word(searches, "search", "searches"));
            }
            if other > 0 {
                parts.push(plural_word(other, "check", "checks"));
            }
            let mut names: Vec<String> = Vec::new();
            for (n, s, _) in &run.entries {
                let raw = if *n == "read_file" {
                    s.rsplit('/').next().unwrap_or(s)
                } else {
                    s
                };
                let label = raw.trim();
                if !label.is_empty() && !names.iter().any(|existing| existing == label) {
                    names.push(label.to_string());
                }
            }
            let verb = if running { "Exploring" } else { "Explored" };
            (verb, parts.join(", "), names.join(", "))
        }
        ToolGroup::Edit => {
            let mut files: Vec<&str> = Vec::new();
            for (_, s, _) in &run.entries {
                let name = s.rsplit('/').next().unwrap_or(s).trim();
                if !name.is_empty() && !files.contains(&name) {
                    files.push(name);
                }
            }
            let verb = if running { "Editing" } else { "Edited" };
            (
                verb,
                plural_word(files.len(), "file", "files"),
                files.join(", "),
            )
        }
        ToolGroup::Run => {
            let n = run.entries.len();
            let verb = if running { "Running" } else { "Ran" };
            let cmds: Vec<String> = run
                .entries
                .iter()
                .map(|(_, s, _)| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            (
                verb,
                plural_word(n, "command", "commands"),
                cmds.join(" · "),
            )
        }
    };

    let mut detail = detail;
    if detail.chars().count() > 60 {
        detail = detail.chars().take(59).collect::<String>() + "…";
    }
    let dim = theme::dim_style();
    let mut spans = vec![
        Span::styled("  • ", Style::new().fg(dot_color)),
        Span::styled(format!("{verb} "), Style::new().bold()),
        Span::raw(counts),
    ];
    if masked {
        spans.push(Span::styled(
            " · exit may be masked",
            Style::new().fg(theme::warning()),
        ));
    }
    if !detail.is_empty() {
        spans.push(Span::styled(format!(" ({detail})"), dim));
    }
    if run.added + run.removed > 0 {
        spans.push(Span::styled(
            format!("  +{}", run.added),
            Style::new().fg(theme::diff_add_fg()),
        ));
        spans.push(Span::styled(
            format!(" −{}", run.removed),
            Style::new().fg(theme::diff_del_fg()),
        ));
    }
    if failed > 0 {
        spans.push(Span::styled(
            format!("  {failed} failed"),
            Style::new().fg(theme::error()),
        ));
    }
    Line::from(spans)
}

fn push_tool_card(
    lines: &mut Vec<Line<'static>>,
    items: &[Item],
    i: usize,
    name: &str,
    summary: &str,
    expanded: bool,
) {
    let result = match items.get(i + 1) {
        Some(Item::ToolResult { ok, preview, diff }) => Some((*ok, preview, diff)),
        _ => None,
    };
    let dot = match result {
        None => theme::warning(),
        Some((true, ..)) => theme::success(),
        Some((false, ..)) => theme::error(),
    };
    lines.push(Line::from(vec![
        Span::styled("  • ", Style::new().fg(dot)),
        Span::styled(name.to_string(), Style::new().bold()),
        Span::styled(format!("  {summary}"), theme::dim_style()),
    ]));
    match result {
        Some((true, preview, Some(diff))) => push_diff_lines(lines, preview, diff, expanded),
        Some((ok, preview, _)) => push_tool_result_lines(lines, ok, preview, expanded),
        None => lines.push(Line::styled("    └ running…", theme::dim_style())),
    }
}

fn push_diff_lines(lines: &mut Vec<Line<'static>>, preview: &str, diff: &str, expanded: bool) {
    const COLLAPSED: usize = 16;
    let dim = theme::dim_style();
    let (body, added, removed) = numbered_diff(diff);
    let what = preview.lines().next().unwrap_or("Updated").trim();
    lines.push(Line::from(vec![
        Span::styled("    └ ", dim),
        Span::raw(format!(
            "{what} with {} and {}",
            plural_word(added, "addition", "additions"),
            plural_word(removed, "removal", "removals")
        )),
    ]));
    let shown = if expanded {
        body.len()
    } else {
        body.len().min(COLLAPSED)
    };
    let hidden = body.len() - shown;
    for line in body.into_iter().take(shown) {
        let mut spans = vec![Span::raw("      ")];
        spans.extend(line.spans);
        lines.push(Line::from(spans).style(line.style));
    }
    if hidden > 0 {
        lines.push(Line::styled(
            format!("      … +{hidden} lines (Ctrl-T to expand)"),
            dim,
        ));
    }
}

fn push_tool_result_lines(lines: &mut Vec<Line<'static>>, ok: bool, preview: &str, expanded: bool) {
    let dim = theme::dim_style();
    let preview_lines: Vec<&str> = preview.lines().collect();
    let style = if ok {
        dim
    } else {
        Style::new().fg(theme::error())
    };
    let Some(first) = preview_lines.first() else {
        lines.push(Line::from(vec![
            Span::styled("    └ ", dim),
            Span::styled(if ok { "done" } else { "failed" }, style),
        ]));
        return;
    };
    if expanded {
        for (j, text) in preview_lines.iter().enumerate() {
            let lead = if j == 0 { "    └ " } else { "      " };
            let shown = if j == 0 { text.trim_start() } else { text };
            lines.push(Line::from(vec![
                Span::styled(lead, dim),
                Span::styled(shown.to_string(), style),
            ]));
        }
        return;
    }
    let more = preview_lines.len() - 1;
    let suffix = match more {
        0 => String::new(),
        1 => "  (+1 line)".to_string(),
        n => format!("  (+{n} lines)"),
    };
    lines.push(Line::from(vec![
        Span::styled("    └ ", dim),
        Span::styled(first.trim_start().to_string(), style),
        Span::styled(suffix, dim),
    ]));
}

#[test]
fn wrapped_tasks_align_under_text() {
    for line in super::super::markdown::render("  - [x] one two\n  - [ ] one two") {
        let rows = wrap_styled_spans(&line.spans, 8, markdown_hanging_indent(&line));
        assert_eq!(Line::from(rows[1].0.clone()).to_string(), "    two");
    }
}

#[test]
fn exact_width_user_prompt_does_not_render_cursor_reservation_row() {
    let mut app = App::new(crate::Profile::Build, "test".into(), None);
    app.items.push(Item::User("abcdefghijkl".into()));
    let rows = transcript_lines(&app, 18);
    let highlighted = rows
        .iter()
        .filter(|line| line.style.bg == Some(theme::surface_user()))
        .count();
    assert_eq!(
        highlighted, 3,
        "top padding, prompt, and bottom padding only"
    );
}

fn markdown_hanging_indent(line: &Line<'_>) -> usize {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let lead_spaces = text.chars().take_while(|c| *c == ' ').count();
    let rest = text.trim_start_matches(' ');
    if ["• ", "│ ", "☐ ", "☑ "]
        .iter()
        .any(|prefix| rest.starts_with(prefix))
    {
        lead_spaces + 2
    } else {
        0
    }
}

/// Returns `(row_spans, token_wrapped)`; token_wrapped is true only when one token was split.
fn wrap_styled_spans(
    spans: &[Span<'static>],
    max_width: usize,
    hang: usize,
) -> Vec<(Vec<Span<'static>>, bool)> {
    let max_width = max_width.max(1);
    let cont_hang = hang.min(max_width.saturating_sub(1));

    let mut tokens: Vec<(String, Style, bool)> = Vec::new();
    for sp in spans {
        let mut cur = String::new();
        let mut cur_ws: Option<bool> = None;
        for ch in sp.content.chars() {
            let is_ws = ch == ' ' || ch == '\t';
            if cur_ws == Some(is_ws) {
                cur.push(ch);
            } else {
                if let Some(ws) = cur_ws {
                    tokens.push((std::mem::take(&mut cur), sp.style, ws));
                }
                cur.push(ch);
                cur_ws = Some(is_ws);
            }
        }
        if let Some(ws) = cur_ws {
            tokens.push((cur, sp.style, ws));
        }
    }

    if tokens.is_empty() {
        return vec![(Vec::new(), false)];
    }

    let push_span = |row: &mut Vec<Span<'static>>, text: String, style: Style| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = row.last_mut().filter(|s| s.style == style) {
            last.content.to_mut().push_str(&text);
        } else {
            row.push(Span::styled(text, style));
        }
    };

    let mut rows: Vec<(Vec<Span<'static>>, bool)> = vec![(Vec::new(), false)];
    let mut row_w = 0usize;
    let mut prev_ws = true;

    for (tok, style, is_ws) in tokens {
        let tok_w = tok.width();
        if is_ws {
            prev_ws = true;
            if row_w == 0 && rows.len() > 1 {
                continue;
            }
            if row_w + tok_w <= max_width {
                push_span(&mut rows.last_mut().unwrap().0, tok, style);
                row_w += tok_w;
            } else {
                rows.push((Vec::new(), false));
                row_w = cont_hang;
                if cont_hang > 0 {
                    push_span(
                        &mut rows.last_mut().unwrap().0,
                        " ".repeat(cont_hang),
                        Style::new(),
                    );
                }
            }
            continue;
        }

        if row_w + tok_w <= max_width {
            push_span(&mut rows.last_mut().unwrap().0, tok, style);
            row_w += tok_w;
            prev_ws = false;
            continue;
        }

        let min_start = if rows.len() == 1 { 0 } else { cont_hang };
        if row_w > min_start {
            if let Some(last) = rows.last_mut().and_then(|r| r.0.last_mut()) {
                let trimmed = last.content.trim_end_matches(' ').to_string();
                last.content = trimmed.into();
            }
            rows.push((Vec::new(), !prev_ws));
            row_w = cont_hang;
            if cont_hang > 0 {
                push_span(
                    &mut rows.last_mut().unwrap().0,
                    " ".repeat(cont_hang),
                    Style::new(),
                );
            }
        }

        if row_w + tok_w <= max_width {
            push_span(&mut rows.last_mut().unwrap().0, tok, style);
            row_w += tok_w;
        } else {
            let mut chunk = String::new();
            for ch in tok.chars() {
                let cw = ch.width().unwrap_or(0);
                if row_w > min_start && row_w + cw > max_width {
                    push_span(
                        &mut rows.last_mut().unwrap().0,
                        std::mem::take(&mut chunk),
                        style,
                    );
                    rows.push((Vec::new(), true));
                    row_w = cont_hang;
                    if cont_hang > 0 {
                        push_span(
                            &mut rows.last_mut().unwrap().0,
                            " ".repeat(cont_hang),
                            Style::new(),
                        );
                    }
                }
                chunk.push(ch);
                row_w += cw;
            }
            push_span(&mut rows.last_mut().unwrap().0, chunk, style);
        }
        prev_ws = false;
    }

    rows
}

fn push_code_block_lines(
    out: &mut Vec<Line<'static>>,
    block: &[Line<'static>],
    body_width: usize,
    mut bullet: bool,
) {
    // Markdown already includes two columns of left padding.
    let box_width = (block.iter().map(Line::width).max().unwrap_or(0) + 2)
        .min(body_width)
        .max(6);
    let inner_width = box_width - 4;
    for line in block {
        let pad = line.style;
        let mut start = || {
            let lead = if std::mem::take(&mut bullet) {
                Span::styled("  • ", Style::new().fg(theme::accent()))
            } else {
                Span::raw("    ")
            };
            vec![lead, Span::styled("  ", pad)]
        };
        let mut row = start();
        let mut width = 0;
        for span in line.spans.iter().skip(1) {
            let mut from = 0;
            for (at, ch) in span.content.char_indices() {
                let w = ch.width().unwrap_or(0);
                if width > 0 && width + w > inner_width {
                    row.push(Span::styled(span.content[from..at].to_string(), span.style));
                    row.push(Span::styled(" ".repeat(box_width - 2 - width), pad));
                    out.push(Line::from(row));
                    row = start();
                    width = 0;
                    from = at;
                }
                width += w;
            }
            row.push(Span::styled(span.content[from..].to_string(), span.style));
        }
        row.push(Span::styled(" ".repeat(box_width - 2 - width), pad));
        out.push(Line::from(row));
    }
}

#[cfg(test)]
pub(super) fn transcript_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    transcript_lines_with_wraps(app, width).0
}

fn transcript_lines_with_wraps(app: &App, width: u16) -> (Vec<Line<'static>>, Vec<bool>) {
    let (items, expanded_tool, show_thinking) =
        (&app.items[..], app.expanded_tool, app.show_thinking);
    let dim = theme::dim_style();
    let body_width = (width as usize).saturating_sub(6).max(1);
    let prose = Style::new().fg(theme::prose());
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut token_wraps: Vec<bool> = Vec::new();
    let push_line = |lines: &mut Vec<Line<'static>>,
                     wraps: &mut Vec<bool>,
                     line: Line<'static>,
                     wrapped: bool| {
        lines.push(line);
        wraps.push(wrapped);
    };
    let mut i = 0;
    while i < items.len() {
        match &items[i] {
            Item::Welcome => {
                for l in welcome_card(app, width) {
                    push_line(&mut lines, &mut token_wraps, l, false);
                }
            }
            Item::User(text) => {
                push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                let user_bg = theme::surface_user();
                let prompt_mark = Style::new().fg(theme::accent()).bg(user_bg).bold();
                let body_style = Style::new().fg(theme::fg_bright()).bg(user_bg);
                let pad_to = width as usize;
                let text_width = pad_to.saturating_sub(6).max(1);
                let pad_line = |spans: Vec<Span<'static>>| {
                    let used: usize = spans
                        .iter()
                        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
                        .sum();
                    let extra = pad_to.saturating_sub(used);
                    let mut all = spans;
                    if extra > 0 {
                        all.push(Span::styled(" ".repeat(extra), body_style));
                    }
                    Line::from(all).style(body_style)
                };
                push_line(&mut lines, &mut token_wraps, pad_line(Vec::new()), false);
                let mut wrapped = if text.is_empty() {
                    vec![String::new()]
                } else {
                    layout_input(text, 0, text_width).0
                };
                if !text.is_empty()
                    && !text.ends_with('\n')
                    && wrapped.last().is_some_and(String::is_empty)
                {
                    wrapped.pop();
                }
                for (row_idx, row_text) in wrapped.into_iter().enumerate() {
                    let lead = if row_idx == 0 { "  › " } else { "    " };
                    push_line(
                        &mut lines,
                        &mut token_wraps,
                        pad_line(vec![
                            Span::styled(lead, prompt_mark),
                            Span::styled(row_text, body_style),
                        ]),
                        false,
                    );
                }
                push_line(&mut lines, &mut token_wraps, pad_line(Vec::new()), false);
            }
            Item::Reasoning(_) if !show_thinking => {}
            Item::Reasoning(text) => {
                push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                let reasoning_style = dim.add_modifier(Modifier::ITALIC);
                let mut first = true;
                for l in text.lines() {
                    for (chunk, tok_wrap) in wrap_styled_spans(
                        &[Span::styled(l.to_string(), reasoning_style)],
                        body_width,
                        0,
                    ) {
                        let lead = if first { "  • " } else { "    " };
                        first = false;
                        let mut spans = vec![Span::styled(lead, reasoning_style)];
                        spans.extend(chunk);
                        push_line(&mut lines, &mut token_wraps, Line::from(spans), tok_wrap);
                    }
                }
            }
            Item::Assistant(text) => {
                push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                let rendered = super::super::markdown::render(text);
                if rendered.is_empty() {
                    push_line(
                        &mut lines,
                        &mut token_wraps,
                        Line::from(vec![Span::styled("  • ", Style::new().fg(theme::accent()))]),
                        false,
                    );
                } else {
                    let mut idx = 0;
                    let mut need_bullet = true;
                    while idx < rendered.len() {
                        if rendered[idx].style.bg.is_some() {
                            let start = idx;
                            while idx < rendered.len() && rendered[idx].style.bg.is_some() {
                                idx += 1;
                            }
                            push_code_block_lines(
                                &mut lines,
                                &rendered[start..idx],
                                body_width,
                                std::mem::take(&mut need_bullet),
                            );
                            token_wraps.resize(lines.len(), false);
                            continue;
                        }
                        let hang = markdown_hanging_indent(&rendered[idx]);
                        for (wrapped, tok_wrap) in
                            wrap_styled_spans(&rendered[idx].spans, body_width, hang)
                        {
                            let lead = if need_bullet {
                                need_bullet = false;
                                Span::styled("  • ", Style::new().fg(theme::accent()))
                            } else {
                                Span::raw("    ")
                            };
                            let mut spans = vec![lead];
                            spans.extend(wrapped);
                            push_line(
                                &mut lines,
                                &mut token_wraps,
                                Line::from(spans).style(prose.patch(rendered[idx].style)),
                                tok_wrap,
                            );
                        }
                        idx += 1;
                    }
                }
            }
            Item::Tool { name, .. } if tool_group(name).is_some() => {
                let group = tool_run(items, i);
                if !group.calls.iter().any(|&c| expanded_tool == Some(c)) {
                    if i == 0
                        || !matches!(items[i - 1], Item::ToolResult { .. } | Item::Tool { .. })
                    {
                        push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                    }
                    push_line(&mut lines, &mut token_wraps, group_line(&group), false);
                    i = group.end;
                    continue;
                }
                push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                for &c in &group.calls {
                    if let Item::Tool { name, summary } = &items[c] {
                        let open = expanded_tool == Some(c);
                        push_tool_card(&mut lines, items, c, name, summary, open);
                    }
                }
                token_wraps.resize(lines.len(), false);
                i = group.end;
                continue;
            }
            Item::Tool { name, summary } => {
                let expanded = expanded_tool == Some(i);
                let result = match items.get(i + 1) {
                    Some(Item::ToolResult { ok, preview, diff }) => Some((*ok, preview, diff)),
                    _ => None,
                };
                let dot = match result {
                    None => theme::warning(),
                    Some((true, ..)) => theme::success(),
                    Some((false, ..)) => theme::error(),
                };
                if i == 0 || !matches!(items[i - 1], Item::ToolResult { .. } | Item::Tool { .. }) {
                    push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                }
                push_line(
                    &mut lines,
                    &mut token_wraps,
                    Line::from(vec![
                        Span::styled("  • ", Style::new().fg(dot)),
                        Span::styled(name.clone(), Style::new().bold()),
                        Span::styled(format!("  {summary}"), dim),
                    ]),
                    false,
                );
                match result {
                    Some((true, preview, Some(diff))) => {
                        push_diff_lines(&mut lines, preview, diff, expanded);
                        token_wraps.resize(lines.len(), false);
                        i += 2;
                        continue;
                    }
                    Some((ok, preview, _)) => {
                        push_tool_result_lines(&mut lines, ok, preview, expanded);
                        token_wraps.resize(lines.len(), false);
                        i += 2;
                        continue;
                    }
                    None => push_line(
                        &mut lines,
                        &mut token_wraps,
                        Line::styled("    └ running…", dim),
                        false,
                    ),
                }
            }
            Item::ToolResult { ok, preview, .. } => {
                push_tool_result_lines(&mut lines, *ok, preview, false);
                token_wraps.resize(lines.len(), false);
            }
            Item::Command(text) => {
                push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
                push_line(
                    &mut lines,
                    &mut token_wraps,
                    Line::from(vec![
                        Span::styled("  › ", Style::new().fg(theme::accent()).bold()),
                        Span::styled(text.clone(), Style::new().bold()),
                    ]),
                    false,
                );
            }
            Item::Info(text) => {
                let run_start = items[..i]
                    .iter()
                    .rposition(|it| !matches!(it, Item::Info(_)));
                let under_command = run_start.is_some_and(|s| matches!(items[s], Item::Command(_)));
                if under_command {
                    let prefix = if run_start == i.checked_sub(1) {
                        "    └ "
                    } else {
                        "      "
                    };
                    if let Some((k, v)) = text
                        .split_once(": ")
                        .filter(|(k, _)| !k.trim().is_empty() && k.len() <= 20)
                    {
                        push_line(
                            &mut lines,
                            &mut token_wraps,
                            Line::from(vec![
                                Span::styled(prefix, dim),
                                Span::styled(format!("{k}: "), dim),
                                Span::raw(v.to_string()),
                            ]),
                            false,
                        );
                    } else {
                        push_line(
                            &mut lines,
                            &mut token_wraps,
                            Line::from(vec![Span::styled(prefix, dim), Span::raw(text.clone())]),
                            false,
                        );
                    }
                } else {
                    push_line(
                        &mut lines,
                        &mut token_wraps,
                        Line::from(vec![
                            Span::styled("    · ", dim),
                            Span::styled(text.clone(), theme::muted_style()),
                        ]),
                        false,
                    );
                }
            }
            Item::Error(text) => {
                let under_command = i > 0 && matches!(items[i - 1], Item::Command(_));
                let lead = if under_command { "    └ " } else { "  ✗ " };
                let err_style = Style::new().fg(theme::error());
                for (j, (chunk, tok_wrap)) in
                    wrap_styled_spans(&[Span::styled(text.clone(), err_style)], body_width, 0)
                        .into_iter()
                        .enumerate()
                {
                    let prefix = if j == 0 { lead } else { "      " };
                    let mut spans = vec![Span::styled(prefix, err_style)];
                    spans.extend(chunk);
                    push_line(&mut lines, &mut token_wraps, Line::from(spans), tok_wrap);
                }
            }
            Item::Note(text) => {
                for (chunk, tok_wrap) in
                    wrap_styled_spans(&[Span::styled(text.clone(), dim)], body_width, 0)
                {
                    let mut spans = vec![Span::raw("    ")];
                    spans.extend(chunk);
                    push_line(&mut lines, &mut token_wraps, Line::from(spans), tok_wrap);
                }
            }
        }
        i += 1;
    }

    if !app.queued.is_empty() {
        push_line(&mut lines, &mut token_wraps, Line::raw(""), false);
    }
    for text in &app.queued {
        push_line(
            &mut lines,
            &mut token_wraps,
            Line::from(vec![
                Span::styled("    ↳ queued  ", dim),
                Span::styled(text.clone(), dim),
            ]),
            false,
        );
    }
    (lines, token_wraps)
}

pub(super) fn draw_transcript(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.is_empty() {
        app.transcript_token_wraps.clear();
        return;
    }
    let (lines, logical_wraps) = transcript_lines_with_wraps(app, area.width);
    let mut visual_wraps = Vec::with_capacity(lines.len());
    for (line, tok_wrap) in lines.iter().zip(logical_wraps.iter().copied()) {
        if line.width() <= area.width as usize {
            visual_wraps.push(tok_wrap);
        } else {
            let count = Paragraph::new(std::slice::from_ref(line))
                .wrap(Wrap { trim: false })
                .line_count(area.width);
            visual_wraps.push(tok_wrap);
            visual_wraps.extend(std::iter::repeat_n(false, count.saturating_sub(1)));
        }
    }
    let paragraph = Paragraph::new(lines.clone()).wrap(Wrap { trim: false });
    let total = paragraph.line_count(area.width);
    let max_scroll = total.saturating_sub(area.height as usize);
    // Scroll stays on the same first row while content arrives; zero follows the latest row.
    if app.scroll > 0 && app.transcript_area.width == area.width {
        let first = app.scroll_limit.saturating_sub(app.scroll);
        app.scroll = max_scroll.saturating_sub(first);
    } else {
        app.scroll = app.scroll.min(max_scroll);
    }
    app.scroll_limit = max_scroll;
    let top_usize = max_scroll - app.scroll;
    // ratatui::Paragraph::scroll takes u16; when past u16::MAX wrapped rows,
    // render a suffix of lines covering the visible window so latest output always draws.
    let (render_para, top_u16) = if top_usize > u16::MAX as usize && area.height > 0 {
        let keep_rows = app.scroll.saturating_add(area.height as usize);
        let mut kept_rows = 0usize;
        let mut start_line = lines.len();
        for i in (0..lines.len()).rev() {
            let line_rows = Paragraph::new(vec![lines[i].clone()])
                .wrap(Wrap { trim: false })
                .line_count(area.width)
                .max(1);
            kept_rows += line_rows;
            start_line = i;
            if kept_rows >= keep_rows {
                break;
            }
        }
        let tail = Paragraph::new(lines[start_line..].to_vec()).wrap(Wrap { trim: false });
        let tail_total = tail.line_count(area.width);
        let tail_max = tail_total.saturating_sub(area.height as usize);
        let tail_top = tail_max.saturating_sub(app.scroll).min(u16::MAX as usize) as u16;
        (tail, tail_top)
    } else {
        (paragraph.clone(), top_usize as u16)
    };
    frame.render_widget(render_para.scroll((top_u16, 0)), area);
    app.transcript_area = area;
    app.transcript_top = top_usize;
    let vis_start = top_usize.min(visual_wraps.len());
    let vis_end = (vis_start + area.height as usize).min(visual_wraps.len());
    app.transcript_token_wraps = visual_wraps[vis_start..vis_end].to_vec();
    draw_selection(frame, area, app, &paragraph, total);
    if max_scroll > 0 && area.right() < frame.area().right() {
        use ratatui::widgets::{Scrollbar, ScrollbarState};
        let rail = Rect::new(area.right(), area.y, 1, area.height);
        let mut state = ScrollbarState::new(max_scroll + 1)
            .position(top_usize)
            .viewport_content_length(area.height as usize);
        frame.render_stateful_widget(
            Scrollbar::default()
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(None)
                .thumb_symbol("┃")
                .thumb_style(Style::new().fg(theme::border_subtle())),
            rail,
            &mut state,
        );
    }
}
