//! Minimal markdown renderer: subtle shaded code blocks, clean headings, tables, and inline spans.
use super::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

fn code_inline_style(code: &str, base: Style) -> Style {
    let path = !code.contains(char::is_whitespace)
        && code.contains('/')
        && std::path::Path::new(code).extension().is_some();
    if path {
        base.fg(theme::accent()).bold()
    } else {
        base.fg(theme::inline_code())
    }
}

fn link(chars: &[char]) -> Option<(String, String, usize)> {
    let end = chars.iter().position(|c| matches!(c, '[' | ']'))?;
    if end == 0 || chars.get(end + 1) != Some(&'(') {
        return None;
    }
    let target = &chars[end + 2..];
    let len = target
        .iter()
        .position(|c| c.is_whitespace() || matches!(c, '(' | ')'))?;
    if len == 0 || target[len] != ')' {
        return None;
    }
    Some((
        chars[..end].iter().collect(),
        target[..len].iter().collect(),
        end + len + 4,
    ))
}

/// Inline code, emphasis and links. Keep destinations visible in terminal output.
fn inline(text: &str, base: Style) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut italic = false;
    let style = |b: bool, it: bool| {
        let mut st = base;
        if b {
            st = st.fg(theme::fg_bright()).bold();
        }
        if it {
            st = st.add_modifier(Modifier::ITALIC);
        }
        st
    };
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' && !buf.ends_with('!') {
            if let Some((label, target, consumed)) = link(&chars[i + 1..]) {
                let current = style(bold, italic);
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), current));
                }
                spans.push(Span::styled(
                    label,
                    current
                        .fg(theme::accent())
                        .add_modifier(Modifier::UNDERLINED),
                ));
                spans.push(Span::styled(format!(" ({target})"), current));
                i += consumed;
                continue;
            }
        }
        if chars[i] == '`' {
            if let Some(len) = chars[i + 1..].iter().position(|c| *c == '`') {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), style(bold, italic)));
                }
                let code: String = chars[i + 1..i + 1 + len].iter().collect();
                let code_style = code_inline_style(&code, style(bold, italic));
                spans.push(Span::styled(code, code_style));
                i += len + 2;
                continue;
            }
        }
        if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
            let closes = chars[i + 2..].windows(2).any(|w| w == ['*', '*']);
            if bold || closes {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), style(bold, italic)));
                }
                bold = !bold;
                i += 2;
                continue;
            }
        }
        if chars[i] == '*' && chars.get(i + 1) != Some(&'*') {
            // Paired stars belong to bold, including in a closing triple.
            let closes = chars[i + 1..]
                .chunk_by(|a, b| a == b)
                .any(|run| run[0] == '*' && run.len() % 2 == 1);
            if italic || closes {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), style(bold, italic)));
                }
                italic = !italic;
                i += 1;
                continue;
            }
        }
        buf.push(chars[i]);
        i += 1;
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, style(bold, italic)));
    }
    spans
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// Renders consecutive table lines with aligned columns; the first row is bold.
fn table(rows: &[&str]) -> Vec<Line<'static>> {
    let parsed: Vec<Vec<Vec<Span<'static>>>> = rows
        .iter()
        .filter(|r| !is_table_separator(r))
        .enumerate()
        .map(|(n, row)| {
            let base = if n == 0 {
                Style::new().bold()
            } else {
                Style::new()
            };
            row.trim()
                .trim_matches('|')
                .split('|')
                .map(|cell| inline(cell.trim(), base))
                .collect()
        })
        .collect();
    let columns = parsed.iter().map(Vec::len).max().unwrap_or(0);
    let width = |cell: &[Span]| Line::from(cell.to_vec()).width();
    let widths: Vec<usize> = (0..columns)
        .map(|c| {
            parsed
                .iter()
                .filter_map(|r| r.get(c))
                .map(|cell| width(cell))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let sep = theme::dim_style();
    parsed
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::raw("  ")];
            for (c, cell) in row.into_iter().enumerate() {
                if c > 0 {
                    spans.push(Span::styled("  │  ", sep));
                }
                let pad = widths[c].saturating_sub(width(&cell));
                spans.extend(cell);
                if c + 1 < columns {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
            }
            Line::from(spans)
        })
        .collect()
}

pub fn render(text: &str) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut in_code = false;
    let mut in_diff = false;
    let mut syntax = super::syntax::Syntax::default();
    let all: Vec<&str> = text.lines().collect();
    let mut index = 0;
    let dim = theme::dim_style();
    let code_bg = Style::new().bg(theme::surface_code());
    while index < all.len() {
        let raw = all[index];
        index += 1;
        let trimmed = raw.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if in_code {
                if all.get(index).is_some_and(|line| !line.trim().is_empty()) {
                    out.push(Line::default());
                }
            } else {
                if out.last().is_some_and(|line| line.width() > 0) {
                    out.push(Line::default());
                }
                let lang = rest.split_whitespace().next().unwrap_or_default();
                syntax = super::syntax::Syntax::new(lang);
                in_diff = lang.eq_ignore_ascii_case("diff") || lang.eq_ignore_ascii_case("patch");
                if !lang.is_empty() {
                    let label = code_bg.fg(theme::code_label()).bold();
                    out.push(
                        Line::from(vec![
                            Span::styled("  ", code_bg),
                            Span::styled(rest.trim().to_owned(), label),
                        ])
                        .style(code_bg),
                    );
                }
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            let (bg, row_fg) = if in_diff && raw.starts_with('+') {
                (theme::diff_add_bg(), theme::diff_add_fg())
            } else if in_diff && raw.starts_with('-') {
                (theme::diff_del_bg(), theme::diff_del_fg())
            } else {
                (theme::surface_code(), theme::fg_bright())
            };
            let row_bg = Style::new().bg(bg);
            let mut spans = vec![Span::styled("  ", row_bg)];
            spans.extend(syntax.line(&raw.replace('\t', "    "), Style::new().fg(row_fg).bg(bg)));
            out.push(Line::from(spans).style(row_bg));
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let title = trimmed[hashes..].trim();
            let style = Style::new().fg(theme::fg_bright()).bold();
            out.push(Line::from(inline(title, style)));
            continue;
        }
        if trimmed.len() >= 3 && trimmed.chars().all(|c| matches!(c, '-' | '*' | '_')) {
            out.push(Line::styled("  ────────────────────────", dim));
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            let quote_style = dim.add_modifier(Modifier::ITALIC);
            let mut spans = vec![Span::styled("  │ ", dim)];
            spans.extend(inline(quote.trim_start(), quote_style));
            out.push(Line::from(spans));
            continue;
        }
        if trimmed.starts_with('|') {
            let start = index - 1;
            while index < all.len() && all[index].trim_start().starts_with('|') {
                index += 1;
            }
            out.extend(table(&all[start..index]));
            continue;
        }
        let indent = raw.len() - trimmed.len();
        if let Some(item) = ["- ", "* ", "+ "]
            .iter()
            .find_map(|marker| trimmed.strip_prefix(marker))
        {
            let (marker, item) = match item.as_bytes() {
                [b'[', b' ', b']', b' ', ..] => ("☐", &item[4..]),
                [b'[', b'x' | b'X', b']', b' ', ..] => ("☑", &item[4..]),
                _ => ("•", item),
            };
            let mut spans = vec![Span::raw(format!("{}{marker} ", " ".repeat(indent)))];
            spans.extend(inline(item, Style::new()));
            out.push(Line::from(spans));
            continue;
        }
        out.push(Line::from(inline(raw, Style::new())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn tasks_keep_indentation_and_inline_styles() {
        let lines = render("- [ ] *pending*\n  + [X] **done**\n* [x] ok\n- [a] ordinary");
        assert_eq!(
            plain(&lines),
            ["☐ pending", "  ☑ done", "☑ ok", "• [a] ordinary"]
        );
        assert!(lines[0].spans[1]
            .style
            .add_modifier
            .contains(Modifier::ITALIC));
        assert!(lines[1].spans[1]
            .style
            .add_modifier
            .contains(Modifier::BOLD));
    }

    #[test]
    fn links_show_destinations_and_leave_code_and_incomplete_links_alone() {
        let lines = render("See [résumé](https://example.org/a_b) and [src](src/lib.rs)\n`[a](b)` [unfinished](url");
        assert_eq!(
            plain(&lines),
            [
                "See résumé (https://example.org/a_b) and src (src/lib.rs)",
                "[a](b) [unfinished](url"
            ]
        );
        assert!(lines[0].spans[1]
            .style
            .add_modifier
            .contains(Modifier::UNDERLINED));
    }

    #[test]
    fn unmatched_italic_does_not_consume_bold() {
        assert_eq!(plain(&render("*unfinished **bold**")), ["*unfinished bold"]);
        assert_eq!(plain(&render("*outer **inner***")), ["outer inner"]);
    }

    #[test]
    fn headings_lose_hashes_and_bullets_get_dots() {
        let out = plain(&render("## `calc.py`\n- one\n* two\n  - nested"));
        assert_eq!(out, vec!["calc.py", "• one", "• two", "  • nested"]);
    }

    #[test]
    fn fenced_code_is_shaded_and_not_parsed() {
        let lines = render("```python\ndef f(): # **x**\n    return 1\n```\nafter");
        let out = plain(&lines);
        assert_eq!(
            out,
            vec![
                "  python",
                "  def f(): # **x**",
                "      return 1",
                "",
                "after"
            ]
        );
        assert_eq!(lines[1].style.bg, Some(theme::surface_code()));
    }

    #[test]
    fn diff_fence_colors_added_and_removed_lines() {
        let lines = render("```diff\n+added\n-removed\n context\n```");
        assert_eq!(lines[1].style.bg, Some(theme::diff_add_bg()));
        assert_eq!(lines[2].style.bg, Some(theme::diff_del_bg()));
        assert_eq!(lines[3].style.bg, Some(theme::surface_code()));
    }

    #[test]
    fn inline_code_and_bold_lose_their_markers() {
        let lines = render("it **really** uses `a - b` here");
        assert_eq!(plain(&lines), vec!["it really uses a - b here"]);
        let bold = lines[0]
            .spans
            .iter()
            .find(|s| s.content == "really")
            .unwrap();
        assert!(bold.style.add_modifier.contains(Modifier::BOLD));
        let code = lines[0]
            .spans
            .iter()
            .find(|s| s.content == "a - b")
            .unwrap();
        assert_eq!(code.style.fg, Some(theme::inline_code()));
    }

    #[test]
    fn unclosed_markers_stay_literal() {
        assert_eq!(plain(&render("a ** b and `c")), vec!["a ** b and `c"]);
    }

    #[test]
    fn tables_drop_separator_rows() {
        let out = plain(&render(
            "| file | n |\n|---|---|\n| calc.py | 2 |\n| a | 10 |",
        ));
        assert_eq!(
            out,
            vec!["  file     │  n", "  calc.py  │  2", "  a        │  10"]
        );
    }

    #[test]
    fn numbered_and_plain_lines_pass_through() {
        assert_eq!(
            plain(&render("1. first\nplain text")),
            vec!["1. first", "plain text"]
        );
    }
}
