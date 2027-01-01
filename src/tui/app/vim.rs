//! Vim normal mode for the composer.
use super::{Action, App, Item};
use crate::tui::worker::Cmd;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

impl App {
    pub(super) fn clamp_normal_cursor(&mut self) {
        let start = self.line_start(self.cursor);
        let end = self.line_end(self.cursor);
        if end > start && self.cursor >= end {
            self.cursor = end - 1;
        }
    }

    pub(super) fn vim_normal_key(&mut self, key: KeyEvent, ctrl: bool) -> Vec<Action> {
        if ctrl {
            return self.ctrl_key(key.code);
        }

        match key.code {
            KeyCode::Enter
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert_newline();
                self.vim_insert = true;
                self.vim_pending = None;
                return Vec::new();
            }
            KeyCode::Enter => {
                self.vim_pending = None;
                self.vim_insert = true;
                return self.submit();
            }
            KeyCode::Esc => {
                if self.vim_pending.take().is_some() {
                    return Vec::new();
                }
                if self.input.is_empty() && !self.pending_images.is_empty() {
                    self.pending_images.pop();
                } else if self.input.is_empty() && !self.queued.is_empty() {
                    if let Some(last) = self.queued.pop() {
                        self.cursor = last.chars().count();
                        self.input = last.clone();
                        return vec![Action::Unsteer(last)];
                    }
                } else if self.input.is_empty() && self.is_working() {
                    self.items.push(Item::Info("cancelling run…".into()));
                    return vec![Action::Cancel];
                } else if self.input.is_empty() {
                    if self
                        .esc_armed
                        .take()
                        .is_some_and(|t| t.elapsed() <= Duration::from_millis(600))
                    {
                        self.pending_rewind_turn = None;
                        return vec![Action::Send(Cmd::RewindList)];
                    }
                    self.esc_armed = Some(Instant::now());
                }
                return Vec::new();
            }
            KeyCode::Up => {
                self.vim_pending = None;
                self.input_up();
                self.clamp_normal_cursor();
                return Vec::new();
            }
            KeyCode::Down => {
                self.vim_pending = None;
                self.input_down();
                self.clamp_normal_cursor();
                return Vec::new();
            }
            KeyCode::Left => {
                self.vim_pending = None;
                self.cursor = self.cursor.saturating_sub(1);
                return Vec::new();
            }
            KeyCode::Right => {
                self.vim_pending = None;
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                self.clamp_normal_cursor();
                return Vec::new();
            }
            KeyCode::Home => {
                self.vim_pending = None;
                self.cursor = self.line_start(self.cursor);
                return Vec::new();
            }
            KeyCode::End => {
                self.vim_pending = None;
                self.cursor = self.line_end(self.cursor);
                self.clamp_normal_cursor();
                return Vec::new();
            }
            KeyCode::PageUp => {
                self.scroll_transcript(10);
                return Vec::new();
            }
            KeyCode::PageDown => {
                self.scroll_transcript(-10);
                return Vec::new();
            }
            KeyCode::BackTab if !self.is_working() => return self.cycle_profile(),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) && !self.is_working() => {
                return self.cycle_profile();
            }
            KeyCode::Char(c) => {
                if let Some(op) = self.vim_pending.take() {
                    self.apply_vim_operator(op, c);
                    return Vec::new();
                }
                self.apply_vim_normal_char(c);
            }
            _ => {}
        }
        Vec::new()
    }

    fn apply_vim_operator(&mut self, op: char, arg: char) {
        match (op, arg) {
            ('r', ch) if !ch.is_control() => {
                let len = self.input.chars().count();
                if self.cursor < len {
                    let start = self.byte_at(self.cursor);
                    let end = self.byte_at(self.cursor + 1);
                    let mut buf = [0u8; 4];
                    self.input
                        .replace_range(start..end, ch.encode_utf8(&mut buf));
                }
            }
            ('g', 'g') => self.cursor = 0,
            ('d', 'd') => {
                self.vim_delete_line();
                self.clamp_normal_cursor();
            }
            ('c', 'c') => {
                self.vim_delete_line();
                self.vim_insert = true;
            }
            ('d', 'w') => {
                self.vim_delete_word_forward();
                self.clamp_normal_cursor();
            }
            ('c', 'w') => {
                self.vim_delete_word_forward();
                self.vim_insert = true;
            }
            ('d', '$') => {
                self.vim_delete_to_line_end();
                self.clamp_normal_cursor();
            }
            ('c', '$') => {
                self.vim_delete_to_line_end();
                self.vim_insert = true;
            }
            _ => {}
        }
    }

    fn apply_vim_normal_char(&mut self, c: char) {
        match c {
            'i' => self.vim_insert = true,
            'I' => {
                self.cursor = self.line_start(self.cursor);
                self.vim_insert = true;
            }
            'a' => {
                if self.cursor < self.line_end(self.cursor) {
                    self.cursor += 1;
                }
                self.vim_insert = true;
            }
            'A' => {
                self.cursor = self.line_end(self.cursor);
                self.vim_insert = true;
            }
            'o' => {
                self.cursor = self.line_end(self.cursor);
                self.insert_newline();
                self.vim_insert = true;
            }
            'O' => {
                let start = self.line_start(self.cursor);
                let byte = self.byte_at(start);
                self.input.insert(byte, '\n');
                self.cursor = start;
                self.vim_insert = true;
            }
            'h' => {
                let start = self.line_start(self.cursor);
                if self.cursor > start {
                    self.cursor -= 1;
                }
            }
            'l' => {
                let end = self.line_end(self.cursor);
                if self.cursor + 1 < end {
                    self.cursor += 1;
                }
            }
            'j' => {
                self.input_down();
                self.clamp_normal_cursor();
            }
            'k' => {
                self.input_up();
                self.clamp_normal_cursor();
            }
            '0' => self.cursor = self.line_start(self.cursor),
            '^' => {
                let start = self.line_start(self.cursor);
                let end = self.line_end(self.cursor);
                let chars: Vec<char> = self.input.chars().collect();
                let mut pos = start;
                while pos < end && chars[pos].is_whitespace() {
                    pos += 1;
                }
                self.cursor = if pos < end { pos } else { start };
            }
            '$' => {
                let start = self.line_start(self.cursor);
                let end = self.line_end(self.cursor);
                self.cursor = if end > start { end - 1 } else { start };
            }
            'w' => self.cursor = self.vim_next_word_start(),
            'b' => self.cursor = self.vim_prev_word_start(),
            'e' => self.cursor = self.vim_word_end(),
            'G' => {
                let len = self.input.chars().count();
                self.cursor = self.line_start(len);
            }
            'x' => {
                let end = self.line_end(self.cursor);
                if self.cursor < end {
                    let s = self.byte_at(self.cursor);
                    let e = self.byte_at(self.cursor + 1);
                    self.input.replace_range(s..e, "");
                    self.clamp_normal_cursor();
                }
            }
            'D' => {
                self.vim_delete_to_line_end();
                self.clamp_normal_cursor();
            }
            'C' => {
                self.vim_delete_to_line_end();
                self.vim_insert = true;
            }
            'S' => {
                self.vim_delete_line();
                self.vim_insert = true;
            }
            'd' | 'c' | 'g' | 'r' => self.vim_pending = Some(c),
            _ => {}
        }
    }

    fn vim_next_word_start(&self) -> usize {
        let chars: Vec<char> = self.input.chars().collect();
        let n = chars.len();
        let mut i = self.cursor;
        if i >= n {
            return n;
        }
        if !chars[i].is_whitespace() {
            while i < n && !chars[i].is_whitespace() {
                i += 1;
            }
        }
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= n && n > 0 {
            n - 1
        } else {
            i
        }
    }

    fn vim_prev_word_start(&self) -> usize {
        let chars: Vec<char> = self.input.chars().collect();
        let mut i = self.cursor;
        if i == 0 || chars.is_empty() {
            return 0;
        }
        i = i.saturating_sub(1);
        while i > 0 && chars[i].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn vim_word_end(&self) -> usize {
        let chars: Vec<char> = self.input.chars().collect();
        let n = chars.len();
        if n == 0 || self.cursor + 1 >= n {
            return n.saturating_sub(1);
        }
        let mut i = self.cursor + 1;
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        while i + 1 < n && !chars[i + 1].is_whitespace() {
            i += 1;
        }
        i.min(n - 1)
    }

    fn vim_delete_line(&mut self) {
        let start = self.line_start(self.cursor);
        let end = self.line_end(self.cursor);
        let s_byte = self.byte_at(start);
        let e_byte = self.byte_at(end);
        self.input.replace_range(s_byte..e_byte, "");
        self.cursor = start;
    }

    fn vim_delete_to_line_end(&mut self) {
        let end = self.line_end(self.cursor);
        if self.cursor < end {
            let s_byte = self.byte_at(self.cursor);
            let e_byte = self.byte_at(end);
            self.input.replace_range(s_byte..e_byte, "");
        }
    }

    fn vim_delete_word_forward(&mut self) {
        let next = self.vim_next_word_start();
        let line_end = self.line_end(self.cursor);
        let target = if next > self.cursor && next <= line_end {
            next
        } else {
            line_end
        };
        if target > self.cursor {
            let s_byte = self.byte_at(self.cursor);
            let e_byte = self.byte_at(target);
            self.input.replace_range(s_byte..e_byte, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::tests::{key, type_str};
    use crate::Profile;

    #[test]
    fn vim_mode_toggles_and_drives_modal_motions_and_edits() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        assert!(!a.vim_mode);
        type_str(&mut a, "/vim");
        let acts = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&acts[..], [Action::Send(Cmd::SetVim(true))]));
        assert!(a.vim_mode);
        assert!(a.vim_insert);

        type_str(&mut a, "hello world");
        a.on_key(key(KeyCode::Esc));
        assert!(!a.vim_insert);
        assert_eq!(a.input, "hello world");
        assert_eq!(a.cursor, 10);

        a.on_key(key(KeyCode::Char('0')));
        assert_eq!(a.cursor, 0);
        a.on_key(key(KeyCode::Char('w')));
        assert_eq!(a.cursor, 6);
        a.on_key(key(KeyCode::Char('r')));
        a.on_key(key(KeyCode::Char('W')));
        assert_eq!(a.input, "hello World");
        a.on_key(key(KeyCode::Char('b')));
        assert_eq!(a.cursor, 0);
        a.on_key(key(KeyCode::Char('d')));
        a.on_key(key(KeyCode::Char('w')));
        assert_eq!(a.input, "World");
        a.on_key(key(KeyCode::Char('$')));
        a.on_key(key(KeyCode::Char('a')));
        assert!(a.vim_insert);
        type_str(&mut a, "!");
        assert_eq!(a.input, "World!");

        a.on_key(key(KeyCode::Esc));
        a.on_key(key(KeyCode::Char('d')));
        a.on_key(key(KeyCode::Char('d')));
        assert!(a.input.is_empty());
        assert!(a.on_key(key(KeyCode::Esc)).is_empty());
        let rw = a.on_key(key(KeyCode::Esc));
        assert!(matches!(&rw[..], [Action::Send(Cmd::RewindList)]));

        a.on_key(key(KeyCode::Char('i')));
        type_str(&mut a, "/vim off");
        let off = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&off[..], [Action::Send(Cmd::SetVim(false))]));
        assert!(!a.vim_mode);
    }
}
