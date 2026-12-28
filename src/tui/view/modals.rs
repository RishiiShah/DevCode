use super::super::app::{App, ApprovalChoice, Modal, PickKind, CONFIRM_CHOICES, EDIT_CHOICES};
use super::super::{syntax::Syntax, theme};
use super::{centered_column, split_row};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

fn dim_backdrop(buf: &mut Buffer, area: Rect) {
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buf[(x, y)].set_style(Style::new().add_modifier(Modifier::DIM));
        }
    }
}

fn centered(area: Rect, pct_w: u16, pct_h: u16) -> Rect {
    let percent = |size: u16, pct: u16| (u32::from(size) * u32::from(pct) / 100) as u16;
    let w = percent(area.width, pct_w)
        .clamp(32.min(area.width), area.width)
        .min(86);
    let h = percent(area.height, pct_h).clamp(10.min(area.height), area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

fn bottom_sheet(screen: Rect, height: u16) -> Rect {
    let col = centered_column(screen);
    let height = height.min(screen.height);
    Rect::new(
        col.x,
        screen.bottom().saturating_sub(height),
        col.width,
        height,
    )
}

fn render_footer(frame: &mut Frame, area: Rect, left_text: &str, right_text: &str) {
    if area.is_empty() {
        return;
    }
    let dim = theme::dim_style();
    let row = split_row(
        vec![Span::styled(left_text.to_string(), dim)],
        vec![Span::styled(right_text.to_string(), dim)],
        area.width,
    );
    frame.render_widget(Paragraph::new(row), area);
}

pub(super) fn diff_lines(text: &str) -> Vec<Line<'static>> {
    let mut syntax = Syntax::default();
    text.lines()
        .map(|l| {
            if let Some(file) = l.strip_prefix("+++ ") {
                syntax = Syntax::new(file.rsplit('.').next().unwrap_or(""));
            }
            let style = if l.starts_with("+++") || l.starts_with("---") {
                Style::new().bold()
            } else if l.starts_with('+') {
                Style::new().fg(theme::diff_add_fg())
            } else if l.starts_with('-') {
                Style::new().fg(theme::diff_del_fg())
            } else if l.starts_with("@@") {
                Style::new().fg(theme::accent())
            } else if l.contains("[y]es") || l.contains("justification") {
                Style::new().bold().fg(theme::warning())
            } else {
                Style::new()
            };
            if let Some(rest) = l
                .strip_prefix(['+', '-', ' '])
                .filter(|_| !l.starts_with("+++") && !l.starts_with("---"))
            {
                let mut spans = vec![Span::styled(l[..1].to_string(), style)];
                spans.extend(syntax.line(rest, style));
                Line::from(spans).style(style)
            } else {
                Line::styled(l.to_string(), style)
            }
        })
        .collect()
}

struct ApprovalView {
    title: Vec<Span<'static>>,
    body: Vec<Line<'static>>,
    choices: &'static [ApprovalChoice],
}

fn approval_view(modal: &Modal) -> Option<ApprovalView> {
    let muted = theme::muted_style();
    let bright = Style::new();
    match modal {
        Modal::Approve { text, .. } => {
            let path = text
                .lines()
                .rev()
                .find_map(|l| l.split_once("Approve edit to '")?.1.split_once("'?"))
                .map_or("file", |(path, _)| path)
                .to_string();
            let (body, added, removed) = numbered_diff(text);
            Some(ApprovalView {
                title: vec![
                    Span::styled(format!("Edit {path}"), bright.bold()),
                    Span::styled(format!("  +{added}"), Style::new().fg(theme::diff_add_fg())),
                    Span::styled(
                        format!(" −{removed}"),
                        Style::new().fg(theme::diff_del_fg()),
                    ),
                ],
                body,
                choices: EDIT_CHOICES,
            })
        }
        Modal::Confirm { text, .. } => {
            let question = text.trim_end().trim_end_matches("[y]es / [n]o:").trim_end();
            let command = question
                .split_once("detected: '")
                .and_then(|(_, rest)| rest.rsplit_once("' ("))
                .map(|(cmd, rest)| (cmd.to_string(), rest.trim_end_matches(". Approve?")));
            let (title, body) = match command {
                Some((cmd, reason)) => {
                    let reason = reason.trim_end_matches(')').to_string();
                    let title = if reason.contains("long-running") {
                        "Start a background process?"
                    } else {
                        "Run a risky command?"
                    };
                    (
                        title.to_string(),
                        vec![
                            Line::from(vec![
                                Span::styled("$ ", Style::new().fg(theme::accent()).bold()),
                                Span::styled(cmd, bright.bold()),
                            ]),
                            Line::styled(reason, muted),
                        ],
                    )
                }
                None => (
                    "Confirm".to_string(),
                    question
                        .lines()
                        .map(|l| Line::styled(l.to_string(), bright))
                        .collect(),
                ),
            };
            Some(ApprovalView {
                title: vec![Span::styled(title, bright.bold())],
                body,
                choices: CONFIRM_CHOICES,
            })
        }
        _ => None,
    }
}

pub(super) fn numbered_diff(text: &str) -> (Vec<Line<'static>>, usize, usize) {
    let dim = theme::dim_style();
    let (mut old, mut new, mut added, mut removed) = (0usize, 0usize, 0usize, 0usize);
    let mut syntax = Syntax::default();
    let mut lines = Vec::new();
    for l in text.lines() {
        if let Some(file) = l.strip_prefix("+++ ") {
            syntax = Syntax::new(file.rsplit('.').next().unwrap_or(""));
        }
        if l.starts_with("---")
            || l.starts_with("+++")
            || l.starts_with('\\')
            || l.starts_with("Approve edit to '")
        {
            continue;
        }
        if let Some(hunk) = l.strip_prefix("@@ ") {
            let start = |prefix: char| {
                hunk.split_whitespace()
                    .find_map(|part| part.strip_prefix(prefix))
                    .and_then(|range| range.split(',').next()?.parse::<usize>().ok())
                    .unwrap_or(1)
            };
            old = start('-');
            new = start('+');
            if !lines.is_empty() {
                lines.push(Line::styled("     ⋮", dim));
            }
            continue;
        }
        let (sign, rest) = match l.chars().next() {
            Some(c @ ('+' | '-' | ' ')) => (c, &l[1..]),
            _ => (' ', l),
        };
        let (number, sign_style, row) = match sign {
            '+' => {
                added += 1;
                new += 1;
                (
                    new - 1,
                    Style::new().fg(theme::diff_add_fg()),
                    Style::new().bg(theme::diff_add_bg()),
                )
            }
            '-' => {
                removed += 1;
                old += 1;
                (
                    old - 1,
                    Style::new().fg(theme::diff_del_fg()),
                    Style::new().bg(theme::diff_del_bg()),
                )
            }
            _ => {
                old += 1;
                new += 1;
                (new - 1, Style::new(), Style::new())
            }
        };
        let mut spans = vec![
            Span::styled(format!("{number:>5} "), dim),
            Span::styled(format!("{sign} "), sign_style),
        ];
        spans.extend(syntax.line(rest, Style::new()));
        lines.push(Line::from(spans).style(row));
    }
    (lines, added, removed)
}

fn draw_detail(frame: &mut Frame, area: Rect, app: &mut App, lines: Vec<Line<'_>>) -> (u16, u16) {
    let detail = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max_scroll = detail
        .line_count(area.width)
        .saturating_sub(area.height as usize)
        .min(u16::MAX as usize) as u16;
    let scroll = app
        .modal
        .as_mut()
        .and_then(Modal::scroll_mut)
        .map_or(0, |offset| {
            *offset = (*offset).min(max_scroll);
            *offset
        });
    frame.render_widget(detail.scroll((scroll, 0)), area);
    (scroll, max_scroll)
}

fn draw_approval(frame: &mut Frame, screen: Rect, app: &mut App) {
    let Some(view) = app.modal.as_ref().and_then(approval_view) else {
        return;
    };
    let choices = view.choices.len() as u16;
    let wanted = view.body.len() as u16 + choices + 7;
    let max = (screen.height.saturating_sub(2) * 4 / 5).max(10);
    let floor = choices + 6;
    let height = wanted
        .clamp(floor, max.max(floor))
        .min(screen.height.saturating_sub(1).max(1));
    let area = bottom_sheet(screen, height);
    frame.render_widget(Clear, area);

    let card = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(theme::border_warn()))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = card.inner(area);
    frame.render_widget(card, area);
    if inner.is_empty() {
        return;
    }

    let [title, _, body, _, options, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(choices),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(Paragraph::new(Line::from(view.title)), title);

    let (scroll, max_scroll) = draw_detail(frame, body, app, view.body);

    let selected = app.approval_choice.min(view.choices.len() - 1);
    let rows: Vec<Line> = view
        .choices
        .iter()
        .enumerate()
        .map(|(i, choice)| {
            let chosen = i == selected;
            let style = if chosen {
                Style::new().fg(theme::accent()).bold()
            } else {
                Style::new()
            };
            let key_style = theme::dim_style();
            Line::from(vec![
                Span::styled(if chosen { "› " } else { "  " }, style),
                Span::styled(format!("{}. {}", i + 1, choice.label), style),
                Span::styled(format!(" ({})", choice.key), key_style),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(rows), options);

    let more = if max_scroll > 0 {
        format!(
            " · pgup/pgdn scroll ({}/{})",
            scroll as usize + 1,
            max_scroll as usize + 1
        )
    } else {
        String::new()
    };
    render_footer(
        frame,
        footer,
        &format!("↑↓ select · enter confirm{more}"),
        "esc reject",
    );
}

fn provider_summary(name: &str) -> &'static str {
    match name {
        "nim" => "NVIDIA NIM endpoints",
        "gemini" => "Google Gemini models",
        "openai" => "OpenAI API models",
        "anthropic" => "Anthropic Claude models",
        "openrouter" => "OpenRouter multi-provider gateway",
        "deepseek" => "DeepSeek Chat & Reasoner",
        _ => "Custom OpenAI-compatible provider",
    }
}

fn effort_summary(level: &str) -> &'static str {
    match level {
        "minimal" => "fastest replies, no deep deliberation",
        "low" => "faster replies, minimal thinking",
        "medium" => "balanced reasoning depth and speed",
        "high" => "deeper reasoning for complex tasks",
        "xhigh" | "max" => "maximum reasoning budget",
        _ => "",
    }
}

fn picker_copy(kind: PickKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        PickKind::Model => (
            "Select model",
            "models",
            "Switch active model or type a custom model id.",
        ),
        PickKind::Provider => (
            "Select provider",
            "providers",
            "Choose a provider backend for this session.",
        ),
        PickKind::Connection => (
            "Select provider",
            "connected providers",
            "Switch between connected provider credentials.",
        ),
        PickKind::Effort => (
            "Reasoning effort",
            "levels",
            "Adjust how deeply the active model reasons.",
        ),
        PickKind::Theme => ("Choose theme", "palettes", "Apply colors for this session."),
        PickKind::Command => ("Commands", "commands", "Run any DevCode slash command."),
        PickKind::Conversation => (
            "Resume conversation",
            "conversations",
            "Continue a previous workspace session.",
        ),
        PickKind::Tree => (
            "Conversation tree",
            "branches",
            "Inspect conversation branches and switch to one.",
        ),
        PickKind::Rewind => (
            "Rewind prompt",
            "prompts",
            "Jump back to an earlier prompt in this conversation.",
        ),
        PickKind::RewindMode => (
            "Rewind action",
            "actions",
            "Choose whether to rewind conversation, restore files, or fork a branch.",
        ),
        PickKind::PromptHistory => (
            "Prompt history",
            "saved prompts",
            "Search recent saved user prompts and insert one into the composer.",
        ),
        PickKind::FileMention => (
            "Mention a file",
            "workspace files",
            "Fuzzy search ignored, hidden, and shallow workspace paths.",
        ),
        PickKind::Statusline => (
            "Status line",
            "items",
            "Toggle items shown below the composer (/statusline minimal | all | off).",
        ),
    }
}

fn format_picker_row(
    kind: PickKind,
    index: usize,
    total_digits: usize,
    item: &str,
    chosen: bool,
    active: bool,
    width: u16,
) -> Line<'static> {
    let dim = theme::dim_style();
    let muted = theme::muted_style();
    let prefix = if chosen { "› " } else { "  " };
    let num = format!("{:>w$}. ", index + 1, w = total_digits);
    let prefix_style = if chosen {
        Style::new().fg(theme::accent()).bold()
    } else {
        dim
    };
    let num_style = if chosen {
        Style::new().fg(theme::accent()).bold()
    } else {
        muted
    };
    let main_style = if chosen {
        Style::new().fg(theme::accent()).bold()
    } else {
        Style::new()
    };

    let mut left = vec![
        Span::styled(prefix, prefix_style),
        Span::styled(num, num_style),
    ];
    let mut right: Vec<Span<'static>> = Vec::new();

    match kind {
        PickKind::Command => {
            left.push(Span::styled(format!("{item:<16}"), main_style));
            left.push(Span::styled(super::super::app::command_about(item), muted));
        }
        PickKind::Model => {
            if let Some((vendor, name)) = item.split_once('/') {
                left.push(Span::styled(format!("{vendor}/"), muted));
                left.push(Span::styled(name.to_owned(), main_style));
            } else {
                left.push(Span::styled(item.to_owned(), main_style));
            }
        }
        PickKind::Provider => {
            left.push(Span::styled(format!("{item:<14}"), main_style));
            let desc = provider_summary(item);
            if !desc.is_empty() {
                left.push(Span::styled(desc, muted));
            }
        }
        PickKind::Connection => {
            if let Some((name, meta)) = item.split_once("  · ") {
                left.push(Span::styled(format!("{name:<14}"), main_style));
                left.push(Span::styled(meta.to_owned(), muted));
            } else {
                left.push(Span::styled(item.to_owned(), main_style));
            }
        }
        PickKind::Effort => {
            left.push(Span::styled(format!("{item:<10}"), main_style));
            let desc = effort_summary(item);
            if !desc.is_empty() {
                left.push(Span::styled(desc, muted));
            }
        }
        PickKind::Theme
        | PickKind::Conversation
        | PickKind::Tree
        | PickKind::Rewind
        | PickKind::RewindMode
        | PickKind::PromptHistory
        | PickKind::FileMention => {
            left.push(Span::styled(item.to_owned(), main_style));
        }
        PickKind::Statusline => {
            let mark = if active { "[✓] " } else { "[ ] " };
            let mark_style = if active {
                Style::new().fg(theme::success()).bold()
            } else {
                dim
            };
            left = vec![
                Span::styled(prefix, prefix_style),
                Span::styled(mark, mark_style),
                Span::styled(format!("{item:<12}"), main_style),
            ];
            if let Some((_, about)) = super::super::app::STATUSLINE_ITEMS
                .iter()
                .find(|(n, _)| *n == item)
            {
                left.push(Span::styled(*about, muted));
            }
        }
    }

    if active && kind != PickKind::Statusline {
        let current_tag = Span::styled("  ✓ current", Style::new().fg(theme::success()));
        if matches!(kind, PickKind::Model | PickKind::Conversation) {
            left.push(current_tag);
        } else {
            right.push(current_tag);
        }
    }

    if right.is_empty() {
        Line::from(left)
    } else {
        split_row(left, right, width)
    }
}

fn draw_picker(frame: &mut Frame, screen: Rect, app: &App) {
    let Some(
        modal @ Modal::Picker {
            kind,
            filter,
            selected,
            loading,
            ..
        },
    ) = &app.modal
    else {
        return;
    };
    let (title, noun, subtitle) = picker_copy(*kind);
    let subtitle = if *kind == PickKind::Conversation && !app.conversation_diagnostics.is_empty() {
        format!(
            "{} saved conversation file(s) could not be loaded; details are in transcript",
            app.conversation_diagnostics.len()
        )
    } else {
        subtitle.to_string()
    };
    let current = app.picker_current();
    let shown = modal.visible();
    const MAX_ROWS: usize = 12;
    let list_rows = shown.len().clamp(1, MAX_ROWS) as u16;
    // top border (1) + top pad (1) + header (1) + subtitle (1) + filter (1) + blank (1) + list + blank (1) + footer (1)
    let height = (list_rows + 8).min(screen.height.saturating_sub(1).max(1));
    let area = bottom_sheet(screen, height);
    frame.render_widget(Clear, area);

    let card = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(theme::border_subtle()))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = card.inner(area);
    frame.render_widget(card, area);
    if inner.is_empty() {
        return;
    }

    let [head, sub_row, filter_row, _, list, _, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let dim = theme::dim_style();
    let mut left_head = vec![Span::styled(title, Style::new().bold())];
    if let Some(current) = &current {
        left_head.push(Span::styled(
            format!("   current: {current}"),
            theme::muted_style(),
        ));
    }

    let list_height = list.height as usize;
    let start = if *loading || shown.is_empty() || list_height == 0 {
        0
    } else {
        selected
            .saturating_sub(list_height / 2)
            .min(shown.len().saturating_sub(list_height))
    };
    let has_above = start > 0;
    let has_below = !*loading && start + list_height < shown.len();
    let overflow = match (has_above, has_below) {
        (true, true) => "↑↓ more",
        (true, false) => "↑ more",
        (false, true) => "↓ more",
        (false, false) => "",
    };
    frame.render_widget(
        Paragraph::new(split_row(
            left_head,
            vec![Span::styled(overflow, dim)],
            head.width,
        )),
        head,
    );

    frame.render_widget(Paragraph::new(Line::styled(subtitle, dim)), sub_row);

    let filter_spans = if filter.is_empty() {
        vec![
            Span::styled("› ", Style::new().fg(theme::accent()).bold()),
            Span::styled(format!("Type to filter {noun}"), dim),
        ]
    } else {
        vec![
            Span::styled("› ", Style::new().fg(theme::accent()).bold()),
            Span::raw(filter.clone()),
            Span::styled("▏", Style::new().fg(theme::accent())),
        ]
    };
    frame.render_widget(Paragraph::new(Line::from(filter_spans)), filter_row);

    let rows: Vec<Line> = if *loading {
        vec![Line::styled(
            format!("  Loading {noun}…"),
            theme::muted_style(),
        )]
    } else if shown.is_empty() {
        vec![Line::styled(
            match kind {
                PickKind::Model if !filter.trim().is_empty() => {
                    format!(
                        "  No match. Enter uses '{}' as the model id.",
                        filter.trim()
                    )
                }
                _ => format!("  No {noun} match."),
            },
            Style::new().fg(theme::warning()),
        )]
    } else {
        let total_digits = shown.len().to_string().len();
        shown
            .iter()
            .enumerate()
            .skip(start)
            .take(list_height)
            .map(|(i, item)| {
                let chosen = i == *selected;
                let active = match kind {
                    PickKind::Connection => item.split("  · ").next() == current.as_deref(),
                    PickKind::Statusline => app.statusline.iter().any(|s| s == *item),
                    _ => current.as_deref() == Some(*item),
                };
                format_picker_row(*kind, i, total_digits, item, chosen, active, list.width)
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(rows), list);

    let position = if shown.is_empty() {
        String::new()
    } else {
        format!("{}/{} · ", selected + 1, shown.len())
    };
    let (action_hint, esc_hint) = if *kind == PickKind::Statusline {
        (
            format!("{position}↑↓ move · Space/Enter toggle"),
            "Esc done",
        )
    } else {
        (format!("{position}↑↓ move · Enter select"), "Esc cancel")
    };
    render_footer(frame, footer, &action_hint, esc_hint);
}

fn draw_secret_prompt(frame: &mut Frame, screen: Rect, name: Option<&str>, input: &str) {
    let height = 8.min(screen.height);
    let area = bottom_sheet(screen, height);
    frame.render_widget(Clear, area);

    let card = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(theme::border_accent()))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = card.inner(area);
    frame.render_widget(card, area);
    if inner.is_empty() {
        return;
    }

    let [head, instruction_area, _, key, _, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(
        Paragraph::new(Line::styled(
            format!("Connect · {}", name.unwrap_or("provider")),
            Style::new().bold(),
        )),
        head,
    );
    let instruction = Paragraph::new(Line::styled(
        "Paste or type API key. Hidden and stored in your user config, not this repo.",
        theme::dim_style(),
    ))
    .wrap(Wrap { trim: true });
    frame.render_widget(instruction, instruction_area);

    let dots = "•".repeat(
        input
            .chars()
            .count()
            .min(key.width.saturating_sub(10) as usize),
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("› ", Style::new().fg(theme::accent()).bold()),
            Span::styled("key  ", Style::new().bold()),
            Span::styled(dots, Style::new().fg(theme::accent())),
            Span::styled("▏", Style::new().fg(theme::accent())),
        ])),
        key,
    );
    render_footer(frame, footer, "Enter store", "Esc cancel");
}

fn help_sheet_lines() -> Vec<Line<'static>> {
    let bg = theme::surface_modal();
    let sec = theme::dim_style().bg(bg).bold();
    let cmd_style = Style::new().fg(theme::accent()).bg(bg).bold();
    let key_style = Style::new().fg(theme::fg_bright()).bg(bg).bold();
    let desc = theme::muted_style().bg(bg);
    let row = |lhs: &'static str, lhs_style: Style, rhs: &'static str| {
        Line::from(vec![
            Span::styled(format!("{lhs:<22}"), lhs_style),
            Span::styled(rhs, desc),
        ])
    };

    vec![
        Line::styled("MODES & SESSION", sec),
        row(
            "/ask  /plan  /build",
            cmd_style,
            "Switch mode (Ask & Plan are read-only)",
        ),
        row(
            "/status  /usage",
            cmd_style,
            "Context, token breakdown, pricing & budget",
        ),
        row(
            "/tasks [subcommand]",
            cmd_style,
            "View or update structured session tasks",
        ),
        row(
            "/compact  /clear",
            cmd_style,
            "Compact context or start fresh",
        ),
        row("/fork [ID]", cmd_style, "Branch a saved conversation"),
        row("/export PATH", cmd_style, "Export a conversation"),
        row("/diff", cmd_style, "Review workspace changes"),
        row("/resume [ID]", cmd_style, "Continue a saved conversation"),
        row("/tree", cmd_style, "Browse and switch branches"),
        row("/rewind [TURN]", cmd_style, "Return to an earlier prompt"),
        row(
            "/rollback [N]",
            cmd_style,
            "Restore workspace to pre-step checkpoint",
        ),
        Line::styled("", Style::new().bg(bg)),
        Line::styled("PROVIDERS & TOOLS", sec),
        row(
            "/tools",
            cmd_style,
            "Inspect local tools and network policy",
        ),
        row("!COMMAND", cmd_style, "Run a guarded command in Build mode"),
        row(
            "/connect [PROV[:ACCT]]",
            cmd_style,
            "Pick provider and store API key",
        ),
        row(
            "/connections",
            cmd_style,
            "List saved accounts and key sources",
        ),
        row(
            "/model  /provider",
            cmd_style,
            "Switch model or connected provider",
        ),
        row(
            "/effort  /thinking",
            cmd_style,
            "Set reasoning effort or toggle thoughts",
        ),
        row(
            "/ps  /stop ID  /init",
            cmd_style,
            "Background processes or .devcode.json",
        ),
        row(
            "/theme  /statusline",
            cmd_style,
            "Choose colors or status line items",
        ),
        row("/vim [on|off]", cmd_style, "Toggle Vim composer keys"),
        row("/help  /exit", cmd_style, "Show this reference or quit"),
        Line::styled("", Style::new().bg(bg)),
        Line::styled("SHORTCUTS", sec),
        row("Ctrl-K", key_style, "Searchable command palette"),
        row(
            "Ctrl-B",
            key_style,
            "Collapse or expand status line details",
        ),
        row("Shift+Tab", key_style, "Cycle Ask -> Plan -> Build"),
        row(
            "Ctrl-T",
            key_style,
            "Cycle expanded tool cards, newest to oldest",
        ),
        row("Shift+Enter", key_style, "Newline without submitting"),
        row(
            "Ctrl-P / Ctrl-N",
            key_style,
            "History navigation while typing",
        ),
        row("Ctrl-R", key_style, "Search recent saved prompts"),
        row("@", key_style, "Mention a workspace file"),
        row("Ctrl-V", key_style, "Attach a clipboard image"),
        row("Ctrl-G", key_style, "Edit the draft in VISUAL or EDITOR"),
        row(
            "Ctrl-A/E  Ctrl-W/U",
            key_style,
            "Go to start/end, delete word/draft",
        ),
        row("Esc", key_style, "Clear the draft or cancel the run"),
        row("Esc Esc", key_style, "Rewind when idle with no draft"),
        row(
            "Ctrl-C",
            key_style,
            "Clear the draft, cancel the run, or press twice to quit",
        ),
        row("Ctrl-D", key_style, "Quit when idle with no draft"),
        row(
            "PgUp/PgDn  Ctrl-End",
            key_style,
            "Scroll transcript or jump to latest",
        ),
        row("Mouse drag", key_style, "Select transcript text and copy"),
    ]
}

fn draw_help(frame: &mut Frame, screen: Rect, app: &mut App) {
    dim_backdrop(frame.buffer_mut(), screen);
    let area = centered(screen, 80, 82);
    frame.render_widget(Clear, area);

    let modal_bg = theme::surface_modal();
    let card = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(theme::border_subtle()).bg(modal_bg))
        .style(Style::new().bg(modal_bg))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = card.inner(area);
    frame.render_widget(card, area);
    if inner.is_empty() {
        return;
    }

    let [head, _, body_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let bright = Style::new().fg(theme::fg_bright()).bg(modal_bg);
    frame.render_widget(
        Paragraph::new(Line::styled("DevCode Reference", bright.bold())),
        head,
    );
    draw_detail(frame, body_area, app, help_sheet_lines());
    let bg = Style::new().bg(modal_bg);
    frame.render_widget(
        Paragraph::new(
            split_row(
                vec![Span::styled(
                    "↑↓ / PgUp PgDn scroll",
                    theme::muted_style().bg(modal_bg),
                )],
                vec![Span::styled("esc close", theme::dim_style().bg(modal_bg))],
                footer_area.width,
            )
            .style(bg),
        ),
        footer_area,
    );
}

pub(super) fn draw_modal(frame: &mut Frame, screen: Rect, app: &mut App) {
    let Some(modal) = &app.modal else { return };
    if let Modal::Secret { name, input } = modal {
        draw_secret_prompt(frame, screen, name.as_deref(), input);
        return;
    }
    if matches!(modal, Modal::Approve { .. } | Modal::Confirm { .. }) {
        draw_approval(frame, screen, app);
        return;
    }
    if matches!(modal, Modal::Picker { .. }) {
        draw_picker(frame, screen, app);
        return;
    }
    if matches!(modal, Modal::Help { .. }) {
        draw_help(frame, screen, app);
        return;
    }

    let (title, accent, body, height, left_foot, right_foot): (
        &str,
        _,
        Vec<Line>,
        u16,
        &str,
        &str,
    ) = match modal {
        Modal::Approve { .. }
        | Modal::Confirm { .. }
        | Modal::Picker { .. }
        | Modal::Secret { .. }
        | Modal::Help { .. } => return,
        Modal::Diff { text, .. } => (
            "Workspace Diff",
            theme::border_accent(),
            diff_lines(text),
            screen.height.saturating_sub(2).max(1),
            "↑↓ / PgUp PgDn scroll",
            "Esc close",
        ),
        Modal::Text { text, input } => {
            let mut lines = diff_lines(text);
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled("› ", Style::new().bold().fg(theme::accent())),
                Span::raw(input.clone()),
                Span::styled("▏", Style::new().fg(theme::accent())),
            ]));
            let h = (lines.len() as u16 + 7)
                .clamp(9, 18)
                .min(screen.height.saturating_sub(1).max(1));
            (
                "Input Needed",
                theme::border_accent(),
                lines,
                h,
                "Enter submit",
                "Esc reject",
            )
        }
        Modal::ConfirmRollback { step } => {
            let what = match step {
                Some(n) => format!("Restore files to the state before step {n}?"),
                None => "Restore all files changed in the latest run?".to_string(),
            };
            (
                "Rollback",
                theme::border_warn(),
                vec![Line::raw(what)],
                8.min(screen.height.saturating_sub(1).max(1)),
                "y restore",
                "n / Esc cancel",
            )
        }
    };

    let area = bottom_sheet(screen, height);
    frame.render_widget(Clear, area);

    let card = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(accent))
        .padding(Padding::new(2, 2, 1, 0));
    let inner = card.inner(area);
    frame.render_widget(card, area);
    if inner.is_empty() {
        return;
    }
    let [head, _, body_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(Line::styled(title, Style::new().bold())),
        head,
    );
    draw_detail(frame, body_area, app, body);
    render_footer(frame, footer_area, left_foot, right_foot);
}

#[cfg(test)]
#[test]
fn centered_handles_very_large_terminals() {
    let area = Rect::new(0, 0, u16::MAX, u16::MAX);
    let sheet = centered(area, 80, 80);
    assert_eq!((sheet.width, sheet.height), (86, 52428));
}

#[cfg(test)]
#[test]
fn help_sheet_documents_the_main_shortcuts() {
    let text: Vec<String> = help_sheet_lines().iter().map(Line::to_string).collect();
    for shortcut in [
        "Ctrl-K",
        "Shift+Enter",
        "Ctrl-P",
        "Shift+Tab",
        "@",
        "Ctrl-V",
        "Ctrl-G",
        "Ctrl-C",
        "Clear the draft, cancel the run, or press twice to quit",
        "Quit when idle with no draft",
        "Esc Esc",
    ] {
        assert!(
            text.iter().any(|line| line.contains(shortcut)),
            "{shortcut}"
        );
    }
    for command in crate::tui::app::slash_command_items() {
        assert!(
            text.iter()
                .any(|line| line.split_whitespace().any(|word| word == *command)),
            "{command}"
        );
    }
}
