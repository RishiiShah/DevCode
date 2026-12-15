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
    let top = app.transcript_top;
    let clamp = |(x, row): (u16, usize)| {
        (
            x.clamp(area.x, area.right() - 1) - area.x,
            row.min(last_row),
        )
    };
    let mut cell_start = |(x, row): (u16, usize)| {
        let (mut x, row) = clamp((x, row));
        if row >= top && row < top + area.height as usize {
            let y = area.y + (row - top) as u16;
            let buffer = frame.buffer_mut();
            for left in (0..x).rev() {
                if left as usize + UnicodeWidthStr::width(buffer[(area.x + left, y)].symbol())
                    > x as usize
                {
                    x = left;
                    break;
                }
            }
        }
        (x, row)
    };
    let (anchor, head) = (cell_start(anchor), cell_start(head));
    let (mut start, mut end) = if (anchor.1, anchor.0) <= (head.1, head.0) {
        (anchor, head)
    } else {
        (head, anchor)
    };
    if start == end && app.clicks > 1 && start.1 >= app.transcript_top {
        let offset = start.1 - app.transcript_top;
        if offset < area.height as usize {
            let y = area.y + offset as u16;
            let buffer = frame.buffer_mut();
            let word = |x| !buffer[(area.x + x, y)].symbol().trim().is_empty();
            if app.clicks == 3 {
                start.0 = 0;
                end.0 = area.width - 1;
            } else if word(start.0) {
                while start.0 > 0 && word(start.0 - 1) {
                    start.0 -= 1;
                }
                while end.0 + 1 < area.width && word(end.0 + 1) {
                    end.0 += 1;
                }
            }
        }
    }
    let span = |row: usize, width: u16| {
        let first = if row == start.1 { start.0 } else { 0 };
        let last = if row == end.1 { end.0 } else { width - 1 };
        first..=last
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tui::app::App, Profile};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn selecting_trailing_cell_of_wide_glyph_copies_the_glyph() {
        let mut app = App::new(Profile::Ask, "test".into(), None);
        app.selection = Some(((1, 0), (1, 0)));
        app.copy_requested = true;
        let mut terminal = Terminal::new(TestBackend::new(4, 1)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                let paragraph = Paragraph::new("界");
                frame.render_widget(paragraph.clone(), area);
                draw_selection(frame, area, &mut app, &paragraph, 1);
            })
            .unwrap();
        assert_eq!(app.copied.as_deref(), Some("界"));
    }
}
