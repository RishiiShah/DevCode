//! Mouse drag selection highlight and off-screen wrapped copy extraction.
use super::super::app::App;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

pub(super) fn draw_selection(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    paragraph: &Paragraph,
    total: usize,
) {
    let Some((anchor, head)) = app.selection else {
        return;
    };
    if area.is_empty() || total == 0 {
        return;
    }
    let last_row = total - 1;
    let clamp = |(x, row): (u16, usize)| {
        (
            x.clamp(area.x, area.right() - 1) - area.x,
            row.min(last_row),
        )
    };
    let (anchor, head) = (clamp(anchor), clamp(head));
    let (start, end) = if (anchor.1, anchor.0) <= (head.1, head.0) {
        (anchor, head)
    } else {
        (head, anchor)
    };
    let span = |row: usize, width: u16| {
        let first = if row == start.1 { start.0 } else { 0 };
        let last = if row == end.1 { end.0 } else { width - 1 };
        first..=last
    };
    let top = app.transcript_top;
    let buffer = frame.buffer_mut();
    for row in start.1.max(top)..=end.1.min(top + area.height as usize - 1) {
        let y = area.y + (row - top) as u16;
        for x in span(row, area.width) {
            buffer[(area.x + x, y)].set_style(Style::new().add_modifier(Modifier::REVERSED));
        }
    }
    if !std::mem::take(&mut app.copy_requested) {
        return;
    }
    let rows = (end.1 - start.1 + 1).min(u16::MAX as usize) as u16;
    let off = Rect::new(0, 0, area.width, rows);
    let mut copy = ratatui::buffer::Buffer::empty(off);
    let scroll = start.1.min(u16::MAX as usize) as u16;
    ratatui::widgets::Widget::render(paragraph.clone().scroll((scroll, 0)), off, &mut copy);
    let mut text = String::new();
    for (i, row) in (start.1..=end.1).enumerate().take(rows as usize) {
        let mut line = String::new();
        let mut skip = 0usize;
        for x in span(row, area.width) {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let symbol = copy[(x, i as u16)].symbol();
            skip = symbol.width().saturating_sub(1);
            line.push_str(symbol);
        }
        if i > 0 {
            text.push('\n');
        }
        text.push_str(line.trim_end());
    }
    app.copied = Some(text);
}
