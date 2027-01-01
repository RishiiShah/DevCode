//! Composer: keys, paste, cursor, prompt history and submit.
use super::slash::{command_about, is_transient_slash, slash_command_items, takes_argument};
use super::{plural, Action, App, Item, Modal, Paste, PickKind, Status};
use crate::tui::worker::Cmd;
use crate::Profile;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

impl App {
    pub(in crate::tui) fn can_expand_paste(&self) -> bool {
        self.pastes
            .last()
            .is_some_and(|p| p.chars.end == self.cursor)
    }

    pub(in crate::tui) fn paste_preview(&self) -> Option<(String, usize)> {
        if self.pastes.is_empty() {
            return None;
        }
        let mut display = String::new();
        let mut cursor = self.cursor;
        let mut from = 0;
        for paste in &self.pastes {
            display.push_str(&self.input[from..paste.bytes.start]);
            let label = format!(
                "[Pasted content · {}]",
                plural(paste.lines, "line", "lines")
            );
            display.push_str(&label);
            cursor = cursor - paste.chars.len() + label.chars().count();
            from = paste.bytes.end;
        }
        display.push_str(&self.input[from..]);
        Some((display, cursor))
    }

    pub fn on_paste(&mut self, text: &str) {
        let clean = text.replace("\r\n", "\n").replace('\r', "\n");
        match &mut self.modal {
            Some(Modal::Secret { input, .. }) | Some(Modal::Text { input, .. }) => {
                input.push_str(clean.replace('\n', " ").trim());
            }
            Some(_) => {}
            None => {
                // One insertion keeps large pastes linear; tabs stay tabs.
                let text: String = clean
                    .chars()
                    .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
                    .collect();
                if self.pastes.last().is_some_and(|p| {
                    p.chars.end == self.cursor && self.input[p.bytes.clone()] == text
                }) {
                    self.pastes.pop();
                    return;
                }
                let at = self.byte_at(self.cursor);
                let start = self.cursor;
                self.input.insert_str(at, &text);
                self.cursor += text.chars().count();
                let lines = text.lines().count();
                // Never hide commands that Enter would execute locally.
                if (lines > 1 || self.cursor - start >= 256)
                    && !self.input.trim_start().starts_with(['!', '/'])
                {
                    self.pastes.push(Paste {
                        bytes: at..at + text.len(),
                        chars: start..self.cursor,
                        lines,
                    });
                }
            }
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Action> {
        self.selection = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code != KeyCode::Esc {
            self.esc_armed = None;
        }
        if ctrl && key.code == KeyCode::Char('c') {
            return self.on_ctrl_c();
        }
        self.quit_armed = false;
        if self.modal.is_some() {
            return self.on_modal_key(key);
        }
        if let Some(actions) = self.suggestion_key(key) {
            return actions;
        }
        let before = self.input.len();
        let actions = self.input_key(key, ctrl);
        // Moving into a paste reveals it before edits can invalidate its range.
        self.pastes.retain(|p| p.chars.end <= self.cursor);
        if self.input.len() != before {
            self.suggest = 0;
        }
        actions
    }

    /// Prefix matches first, then names containing the text.
    pub fn suggestions(&self) -> Vec<(&'static str, &'static str)> {
        let typed = self.input.as_str();
        if self.modal.is_some() || !typed.starts_with('/') || typed.contains(char::is_whitespace) {
            return Vec::new();
        }
        let names = slash_command_items();
        let prefix = names.iter().filter(|n| n.starts_with(typed));
        let inner = names
            .iter()
            .filter(|n| !n.starts_with(typed) && n.contains(&typed[1..]));
        prefix
            .chain(inner)
            .map(|n| (*n, command_about(n)))
            .collect()
    }

    /// Up/Down pick a suggestion, Tab completes it, Enter runs it. None: not a suggestion key.
    fn suggestion_key(&mut self, key: KeyEvent) -> Option<Vec<Action>> {
        let list = self.suggestions();
        if list.is_empty() || !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let pick = self.suggest.min(list.len() - 1);
        match key.code {
            KeyCode::Up => self.suggest = pick.checked_sub(1).unwrap_or(list.len() - 1),
            KeyCode::Down => self.suggest = (pick + 1) % list.len(),
            KeyCode::Tab => {
                let name = list[pick].0;
                self.input = if takes_argument(name) {
                    format!("{name} ")
                } else {
                    name.to_string()
                };
                self.cursor = self.input.chars().count();
                self.suggest = 0;
            }
            KeyCode::Enter => {
                let name = list[pick].0;
                if self.input != name && takes_argument(name) {
                    // Commands with arguments complete first so the argument can be typed.
                    self.input = format!("{name} ");
                    self.cursor = self.input.chars().count();
                    self.suggest = 0;
                    return Some(Vec::new());
                }
                self.input = name.to_string();
                self.suggest = 0;
                return Some(self.submit());
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    fn input_key(&mut self, key: KeyEvent, ctrl: bool) -> Vec<Action> {
        if self.vim_mode && !self.vim_insert {
            return self.vim_normal_key(key, ctrl);
        }
        match key.code {
            KeyCode::Enter
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert_newline();
            }
            KeyCode::Enter => {
                self.vim_pending = None;
                return self.submit();
            }
            KeyCode::Char(_) | KeyCode::End if ctrl => return self.ctrl_key(key.code),
            KeyCode::Char('@') => {
                self.modal = Some(Modal::picker(PickKind::FileMention, Vec::new(), true));
                return vec![Action::Send(Cmd::FileMentions)];
            }
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Backspace if self.can_expand_paste() => {
                if let Some(paste) = self.pastes.pop() {
                    self.input.replace_range(paste.bytes, "");
                    self.cursor = paste.chars.start;
                }
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let at = self.byte_at(self.cursor - 1);
                    self.input.remove(at);
                    self.cursor -= 1;
                } else if self.input.is_empty() && !self.pending_images.is_empty() {
                    self.pending_images.pop();
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.input.chars().count() {
                    let at = self.byte_at(self.cursor);
                    self.input.remove(at);
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.input.chars().count()),
            KeyCode::Home => self.cursor = self.line_start(self.cursor),
            KeyCode::End => self.cursor = self.line_end(self.cursor),
            KeyCode::Esc if self.input.is_empty() && !self.pending_images.is_empty() => {
                self.pending_images.pop();
            }
            KeyCode::Esc if self.input.is_empty() && !self.queued.is_empty() => {
                if let Some(last) = self.queued.pop() {
                    self.cursor = last.chars().count();
                    self.input = last.clone();
                    return vec![Action::Unsteer(last)];
                }
            }
            KeyCode::Esc if self.input.is_empty() && self.is_working() => {
                self.items.push(Item::Info("cancelling run…".into()));
                return vec![Action::Cancel];
            }
            KeyCode::Esc if self.input.is_empty() => {
                if self.vim_mode {
                    self.vim_insert = false;
                    self.vim_pending = None;
                }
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
            KeyCode::Esc if self.vim_mode => {
                self.vim_insert = false;
                self.vim_pending = None;
                self.clamp_normal_cursor();
            }
            KeyCode::Esc => {
                // Recoverable with Up: the cleared text goes into history.
                let cleared = self.input.trim().to_string();
                if !cleared.is_empty() && self.history.last() != Some(&cleared) {
                    self.history.push(cleared);
                }
                self.history_pos = None;
                self.set_input(String::new());
            }
            KeyCode::Up => self.input_up(),
            KeyCode::Down => self.input_down(),
            KeyCode::PageUp => self.scroll_transcript(10),
            KeyCode::PageDown => self.scroll_transcript(-10),
            KeyCode::BackTab if !self.is_working() => return self.cycle_profile(),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) && !self.is_working() => {
                return self.cycle_profile();
            }
            _ => {}
        }
        Vec::new()
    }

    /// Ctrl shortcuts, the same in normal editing and in Vim normal mode.
    pub(super) fn ctrl_key(&mut self, code: KeyCode) -> Vec<Action> {
        match code {
            KeyCode::Char('d') if self.input.is_empty() && !self.is_working() => {
                vec![Action::Quit]
            }
            KeyCode::Char('u') => {
                self.set_input(String::new());
                self.pending_images.clear();
                Vec::new()
            }
            KeyCode::Char('v') => vec![Action::PasteImage],
            KeyCode::Char('a') => {
                self.cursor = 0;
                Vec::new()
            }
            KeyCode::Char('e') => {
                self.cursor = self.input.chars().count();
                Vec::new()
            }
            KeyCode::Char('w') => {
                self.delete_word();
                Vec::new()
            }
            KeyCode::Char('g') if !self.is_working() => vec![Action::EditDraft],
            KeyCode::Char('t') => {
                self.toggle_expanded_tool();
                Vec::new()
            }
            KeyCode::Char('b') => {
                self.toggle_statusline_details();
                Vec::new()
            }
            KeyCode::Char('k') => {
                self.open_command_palette();
                Vec::new()
            }
            KeyCode::Char('p') => {
                self.history_prev();
                Vec::new()
            }
            KeyCode::Char('n') => {
                self.history_next();
                Vec::new()
            }
            KeyCode::Char('r') => {
                self.modal = Some(Modal::picker(PickKind::PromptHistory, Vec::new(), true));
                vec![Action::Send(Cmd::PromptHistory)]
            }
            KeyCode::End => {
                self.scroll = 0;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn cycle_profile(&mut self) -> Vec<Action> {
        let next = match self.profile {
            Profile::Ask => Profile::Plan,
            Profile::Plan => Profile::Build,
            Profile::Build => Profile::Ask,
        };
        self.profile = next;
        self.flash_profile();
        vec![Action::Send(Cmd::SetProfile(next))]
    }

    pub(super) fn flash_profile(&mut self) {
        let note = match self.profile {
            Profile::Ask => "ask: read-only answers",
            Profile::Plan => "plan: read-only planning",
            Profile::Build => "build: edits and commands, with approval",
        };
        self.flash = Some((note.into(), Instant::now()));
    }

    fn on_ctrl_c(&mut self) -> Vec<Action> {
        match self.modal.take() {
            Some(Modal::Approve { .. })
            | Some(Modal::Confirm { .. })
            | Some(Modal::Text { .. }) => {
                self.items
                    .push(Item::Info("cancelled; edit rejected".into()));
                return vec![Action::Answer("n".into())];
            }
            Some(_) => return Vec::new(),
            None => {}
        }
        if self.quit_armed {
            return vec![Action::Quit];
        }
        if !self.is_working() {
            let draft = self.input.trim().to_string();
            if !draft.is_empty() {
                if self.history.last() != Some(&draft) {
                    self.history.push(draft);
                }
                self.set_input(String::new());
                return Vec::new();
            }
            self.quit_armed = true;
            self.flash = Some(("press Ctrl-C again to quit".into(), Instant::now()));
            return Vec::new();
        }
        self.quit_armed = true;
        self.items.push(Item::Info(
            "cancelling run… (press Ctrl-C again to quit)".into(),
        ));
        vec![Action::Cancel]
    }

    pub(super) fn byte_at(&self, char_index: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_index)
            .map_or(self.input.len(), |(i, _)| i)
    }

    pub(super) fn insert(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        let at = self.byte_at(self.cursor);
        self.input.insert(at, c);
        self.cursor += 1;
    }

    pub(super) fn insert_mention(&mut self, text: &str) {
        let at = self.byte_at(self.cursor);
        self.input.insert_str(at, &format!("@{text}"));
        self.cursor += 1 + text.chars().count();
    }

    pub(super) fn insert_newline(&mut self) {
        let at = self.byte_at(self.cursor);
        self.input.insert(at, '\n');
        self.cursor += 1;
    }

    pub(super) fn line_start(&self, cursor: usize) -> usize {
        self.input[..self.byte_at(cursor)]
            .rfind('\n')
            .map(|i| self.input[..=i].chars().count())
            .unwrap_or(0)
    }

    pub(super) fn line_end(&self, cursor: usize) -> usize {
        let tail = &self.input[self.byte_at(cursor)..];
        tail.find('\n')
            .map(|i| cursor + tail[..i].chars().count())
            .unwrap_or_else(|| self.input.chars().count())
    }

    fn delete_word(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let mut start = self.cursor;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let rest: String = chars[self.cursor..].iter().collect();
        let head: String = chars[..start].iter().collect();
        self.input = head + &rest;
        self.cursor = start;
    }

    pub(in crate::tui) fn set_input(&mut self, text: String) {
        self.pastes.clear();
        self.history_pos = None;
        self.cursor = text.chars().count();
        self.input = text;
    }

    pub(super) fn input_up(&mut self) {
        if self.input.is_empty() {
            self.history_prev();
            return;
        }
        let line = self.cursor_line_index();
        if line > 0 {
            self.move_cursor_vert(-1);
        } else {
            self.scroll_transcript(1);
        }
    }

    pub(super) fn input_down(&mut self) {
        if self.input.is_empty() {
            self.history_next();
            return;
        }
        let line = self.cursor_line_index();
        let last = self.input_line_count().saturating_sub(1);
        if line < last {
            self.move_cursor_vert(1);
        } else {
            self.scroll_transcript(-1);
        }
    }

    fn input_line_count(&self) -> usize {
        self.input.split('\n').count()
    }

    fn cursor_line_index(&self) -> usize {
        self.input[..self.byte_at(self.cursor)]
            .matches('\n')
            .count()
    }

    fn move_cursor_vert(&mut self, delta: i32) {
        let (line, col) = self.cursor_line_col();
        let lines = self.input_line_count();
        let new_line = (line as i32 + delta).clamp(0, lines as i32 - 1) as usize;
        if new_line == line {
            return;
        }
        let line_chars = self
            .input
            .split('\n')
            .nth(new_line)
            .map(|l| l.chars().count())
            .unwrap_or(0);
        self.cursor = self.cursor_at_line_col(new_line, col.min(line_chars));
    }

    fn cursor_line_col(&self) -> (usize, usize) {
        let before = &self.input[..self.byte_at(self.cursor)];
        let line = before.matches('\n').count();
        let col = before
            .rsplit_once('\n')
            .map_or(before.chars().count(), |(_, tail)| tail.chars().count());
        (line, col)
    }

    fn cursor_at_line_col(&self, target_line: usize, target_col: usize) -> usize {
        let mut char_idx = 0;
        for (line_idx, line) in self.input.split('\n').enumerate() {
            if line_idx == target_line {
                return char_idx + target_col.min(line.chars().count());
            }
            char_idx += line.chars().count() + 1;
        }
        char_idx
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let pos = match self.history_pos {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(p) => p - 1,
        };
        self.set_input(self.history[pos].clone());
        self.history_pos = Some(pos);
    }

    fn history_next(&mut self) {
        match self.history_pos {
            None => {}
            Some(p) if p + 1 < self.history.len() => {
                self.set_input(self.history[p + 1].clone());
                self.history_pos = Some(p + 1);
            }
            Some(_) => {
                self.history_pos = None;
                self.set_input(String::new());
            }
        }
    }

    pub fn attach_image(&mut self, image: crate::agent::ImageAttachment) -> Result<(), String> {
        const MAX_ATTACHED_IMAGES: usize = 4;
        if self.pending_images.len() >= MAX_ATTACHED_IMAGES {
            return Err(format!(
                "at most {MAX_ATTACHED_IMAGES} images can be attached to one prompt"
            ));
        }
        let label = image
            .label
            .clone()
            .unwrap_or_else(|| format!("Image #{}", self.pending_images.len() + 1));
        self.pending_images.push(image);
        self.flash = Some((format!("attached {label}"), Instant::now()));
        Ok(())
    }

    pub(super) fn submit(&mut self) -> Vec<Action> {
        let mut line = std::mem::take(&mut self.input);
        let images = std::mem::take(&mut self.pending_images);
        self.pastes.clear();
        if line.trim_start().starts_with(['!', '/']) {
            line = line.trim().to_string();
        }
        self.cursor = 0;
        self.history_pos = None;
        if line.trim().is_empty() && images.is_empty() {
            return Vec::new();
        }
        if !images.is_empty() && line.trim_start().starts_with(['!', '/']) {
            self.pending_images = images;
            self.set_input(line);
            self.items.push(Item::Info(
                "Remove attached images before running a command.".into(),
            ));
            return Vec::new();
        }
        if let Some(command) = line.strip_prefix('!') {
            let command = command.trim();
            if self.is_working() || self.profile != Profile::Build || command.is_empty() {
                self.items
                    .push(Item::Info("Use !COMMAND while idle in build mode.".into()));
                self.set_input(line);
                return Vec::new();
            }
            self.scroll = 0;
            self.status = Status::Working { step: 0 };
            self.started = Some(Instant::now());
            self.items.push(Item::Command("! local shell".into()));
            return vec![Action::Send(Cmd::Shell(command.to_string()))];
        }
        if !line.trim().is_empty() && self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        self.scroll = 0;
        if line == "/tools" {
            if self.is_working() {
                self.items
                    .push(Item::Info("wait for the current run to finish".into()));
                return Vec::new();
            }
            return vec![Action::Send(self.start_run_with_images(line, Vec::new()))];
        }
        if let Some(rest) = line.strip_prefix('/') {
            let trimmed = rest.trim();
            let transient = is_transient_slash(trimmed);
            let before = self.items.len();
            let actions = self.slash(trimmed);
            if (!transient && !trimmed.eq_ignore_ascii_case("clear")) || self.items.len() > before {
                self.items
                    .insert(before.min(self.items.len()), Item::Command(line));
            }
            return actions;
        }
        if self.is_working() {
            if !images.is_empty() {
                self.pending_images = images;
                self.set_input(line);
                self.items.push(Item::Info(
                    "Wait for the current run to finish before sending images.".into(),
                ));
                return Vec::new();
            }
            self.queued.push(line.clone());
            return vec![Action::Steer(line)];
        }
        vec![Action::Send(self.start_run_with_images(line, images))]
    }

    fn start_run_with_images(
        &mut self,
        line: String,
        images: Vec<crate::agent::ImageAttachment>,
    ) -> Cmd {
        let user_idx = self.items.len();
        self.items
            .push(Item::User(format_user_with_images(&line, &images)));
        self.last_submitted = if images.is_empty() {
            None
        } else {
            Some((line.clone(), images.clone(), user_idx))
        };
        self.status = Status::Working { step: 0 };
        self.started = Some(Instant::now());
        self.run_in = 0;
        self.run_out = 0;
        Cmd::Prompt { text: line, images }
    }

    /// Queued messages, joined into one prompt, once the run and any dialog have finished.
    pub fn next_queued(&mut self) -> Option<Cmd> {
        if self.is_working() || self.modal.is_some() || self.queued.is_empty() {
            return None;
        }
        let line = std::mem::take(&mut self.queued).join("\n\n");
        Some(self.start_run_with_images(line, Vec::new()))
    }
}

pub(super) fn format_user_with_images(
    text: &str,
    images: &[crate::agent::ImageAttachment],
) -> String {
    if images.is_empty() {
        return text.to_owned();
    }
    let tags: Vec<String> = images
        .iter()
        .enumerate()
        .map(|(i, img)| {
            let label = img
                .label
                .clone()
                .unwrap_or_else(|| format!("Image #{}", i + 1));
            format!("[{label}]")
        })
        .collect();
    let badge = tags.join(" ");
    if text.trim().is_empty() {
        badge
    } else {
        format!("{text}\n{badge}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::tests::{app, ctrl, ctrl_key, key, shift_key, type_str};
    use crate::tui::worker::Ev;
    use crossterm::event::KeyEventKind;

    #[test]
    fn shell_is_build_only_and_never_steers_the_model() {
        let mut a = app();
        type_str(&mut a, "! echo local");
        assert!(
            matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Send(Cmd::Shell(cmd))] if cmd == "echo local")
        );
        type_str(&mut a, "!echo busy");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(a.queued.is_empty());
        a.set_input(String::new());
        a.on_event(Ev::Shell(Ok("local".into())));
        assert!(!a.is_working());
        a.profile = Profile::Plan;
        type_str(&mut a, "!echo blocked");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(!a.is_working());
    }

    #[test]
    fn ctrl_g_opens_editor_only_while_idle() {
        let mut a = app();
        a.input = "draft".into();
        assert!(matches!(
            a.on_key(ctrl('g')).as_slice(),
            [Action::EditDraft]
        ));
        assert_eq!(a.input, "draft");

        a.status = Status::Working { step: 1 };
        assert!(a.on_key(ctrl('g')).is_empty());
    }

    #[test]
    fn prompt_goes_to_worker_and_marks_working() {
        let mut a = app();
        type_str(&mut a, "fix the bug");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::Prompt { text: p, .. })] if p == "fix the bug")
        );
        assert!(a.is_working());
        assert!(a.items.contains(&Item::User("fix the bug".into())));
        assert!(a.input.is_empty());
    }

    #[test]
    fn second_prompt_while_working_is_not_sent() {
        let mut a = app();
        type_str(&mut a, "one");
        a.on_key(key(KeyCode::Enter));
        type_str(&mut a, "two");
        assert!(
            matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Steer(t)] if t == "two"),
            "a second prompt steers the run instead of starting another"
        );
    }

    #[test]
    fn ctrl_c_cancels_prompt_then_quits_when_idle() {
        let mut a = app();
        a.on_event(Ev::PromptText("Approve? [y]es / [n]o: ".into()));
        a.on_event(Ev::NeedInput);
        let actions = a.on_key(ctrl('c'));
        assert!(matches!(&actions[..], [Action::Answer(s)] if s == "n"));
        assert!(
            a.on_key(ctrl('c')).is_empty(),
            "first idle press only arms quit"
        );
        assert!(matches!(&a.on_key(ctrl('c'))[..], [Action::Quit]));
    }

    #[test]
    fn idle_ctrl_c_clears_draft_before_arming_quit() {
        let mut a = app();
        type_str(&mut a, "half a thought");
        assert!(a.on_key(ctrl('c')).is_empty());
        assert!(a.input.is_empty());
        assert!(!a.quit_armed);
    }

    #[test]
    fn ctrl_c_cancels_first_then_quits_on_second_press_while_working() {
        let mut a = app();
        type_str(&mut a, "go");
        a.on_key(key(KeyCode::Enter));
        assert!(matches!(&a.on_key(ctrl('c'))[..], [Action::Cancel]));
        assert!(matches!(&a.on_key(ctrl('c'))[..], [Action::Quit]));
    }

    #[test]
    fn empty_up_recalls_history() {
        let mut a = app();
        type_str(&mut a, "saved");
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.input, "saved");
    }

    #[test]
    fn nonempty_up_does_not_recall_history() {
        let mut a = app();
        type_str(&mut a, "saved");
        a.on_key(key(KeyCode::Enter));
        type_str(&mut a, "typing");
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.input, "typing");
        assert!(a.history_pos.is_none());
    }

    #[test]
    fn ctrl_p_recalls_history_while_typing() {
        let mut a = app();
        type_str(&mut a, "saved");
        a.on_key(key(KeyCode::Enter));
        type_str(&mut a, "partial");
        a.on_key(ctrl('p'));
        assert_eq!(a.input, "saved");
    }

    #[test]
    fn replacing_history_draft_clears_history_navigation() {
        let mut a = app();
        a.history.push("old".into());
        a.on_key(ctrl('p'));
        a.set_input("edited in external editor".into());
        a.on_key(ctrl('n'));
        assert_eq!(a.input, "edited in external editor");
        assert!(a.history_pos.is_none());
    }

    #[test]
    fn multiline_up_moves_cursor_not_history() {
        let mut a = app();
        type_str(&mut a, "first");
        a.on_key(shift_key(KeyCode::Enter));
        type_str(&mut a, "second");
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.cursor, 5);
    }

    #[test]
    fn history_and_editing() {
        let mut a = app();
        type_str(&mut a, "/clear");
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.input, "/clear");
        a.on_key(key(KeyCode::Backspace));
        a.on_key(ctrl('w'));
        assert_eq!(a.input, "");
        type_str(&mut a, "héllo");
        a.on_key(key(KeyCode::Left));
        a.on_key(key(KeyCode::Backspace));
        assert_eq!(a.input, "hélo");
    }

    #[test]
    fn ctrl_end_jumps_to_latest_when_pinned() {
        let mut a = app();
        a.scroll = 30;
        a.on_key(ctrl_key(KeyCode::End));
        assert_eq!(a.scroll, 0);
    }

    #[test]
    fn paste_submission_preserves_content_and_history() {
        let mut a = app();
        a.on_paste("  α\n\tcode\n");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::Prompt { text, .. })] if text=="  α\n\tcode\n")
        );
        assert_eq!(a.history.last().unwrap(), "  α\n\tcode\n");
    }

    #[test]
    fn backspace_removes_only_the_last_collapsed_paste() {
        let mut a = app();
        type_str(&mut a, "see ");
        a.on_paste("first\nblock");
        a.on_paste("second\nblock");
        a.on_key(key(KeyCode::Backspace));
        assert_eq!(a.input, "see first\nblock");
        a.on_paste("first\nblock");
        assert_eq!(a.input, "see first\nblock");
        a.on_key(key(KeyCode::Backspace));
        assert_eq!(a.input, "see first\nbloc");
    }

    #[test]
    fn paste_preview_respects_editing_commands_and_steering() {
        let mut a = app();
        for command in ["!echo test\necho next", "/tasks add one\nmore"] {
            a.on_paste(command);
            assert!(a.paste_preview().is_none());
            a.on_key(ctrl('u'));
        }
        a.on_paste("α\nβ");
        a.on_key(key(KeyCode::Left));
        assert!(a.paste_preview().is_none());
        a.on_key(ctrl('u'));
        a.on_paste("α\nβ");
        type_str(&mut a, " too");
        assert_eq!(
            a.paste_preview().unwrap().0,
            "[Pasted content · 2 lines] too"
        );
        assert!(!a.can_expand_paste());
        a.status = Status::Working { step: 1 };
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Steer(text)] if text=="α\nβ too"));
        assert!(a.paste_preview().is_none());
    }

    #[test]
    fn long_single_line_paste_preserves_outer_spaces() {
        let mut a = app();
        let text = format!("  {}  ", "x".repeat(256));
        a.on_paste(&text);
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::Prompt { text: line, .. })] if *line==text)
        );
    }

    #[test]
    fn paste_preserves_multiline_input() {
        let mut a = App::new(Profile::Ask, "p".into(), None);
        a.on_paste("one\r\ntwo\nthree");
        assert_eq!(a.input, "one\ntwo\nthree");
    }

    #[test]
    fn cursor_returns_to_empty_final_line() {
        let mut a = App::new(Profile::Ask, "p".into(), None);
        a.on_paste("one\n");
        a.input_up();
        a.input_down();
        assert_eq!(a.cursor, 4);
    }

    #[test]
    fn shift_enter_inserts_newline_without_submitting() {
        let mut a = app();
        type_str(&mut a, "hello");
        assert!(a.on_key(shift_key(KeyCode::Enter)).is_empty());
        assert!(!a.is_working());
        assert_eq!(a.input, "hello\n");
        assert_eq!(a.cursor, 6);
    }

    #[test]
    fn alt_enter_inserts_newline_without_submitting() {
        let mut a = app();
        type_str(&mut a, "x");
        let key = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::ALT, KeyEventKind::Press);
        assert!(a.on_key(key).is_empty());
        assert_eq!(a.input, "x\n");
    }

    #[test]
    fn plain_enter_still_submits_after_multiline_typing() {
        let mut a = app();
        type_str(&mut a, "line1");
        a.on_key(shift_key(KeyCode::Enter));
        type_str(&mut a, "line2");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::Prompt { text: p, .. })] if p == "line1\nline2"
        ));
        assert!(matches!(a.items.last(), Some(Item::User(u)) if u == "line1\nline2"));
    }

    #[test]
    fn shift_tab_cycles_ask_plan_build() {
        let mut a = App::new(Profile::Build, "nim · m".into(), None);
        assert_eq!(a.profile, Profile::Build);
        let actions = a.on_key(shift_key(KeyCode::Tab));
        assert_eq!(a.profile, Profile::Ask);
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::SetProfile(Profile::Ask))]
        ));
        a.on_key(shift_key(KeyCode::Tab));
        assert_eq!(a.profile, Profile::Plan);
        a.on_key(shift_key(KeyCode::Tab));
        assert_eq!(a.profile, Profile::Build);
    }

    #[test]
    fn back_tab_cycles_profile() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        a.on_key(KeyEvent::new_with_kind(
            KeyCode::BackTab,
            KeyModifiers::NONE,
            KeyEventKind::Press,
        ));
        assert_eq!(a.profile, Profile::Plan);
    }

    #[test]
    fn follow_up_typed_while_working_is_queued_and_sent_after_the_run() {
        let mut a = app();
        a.status = Status::Working { step: 1 };
        type_str(&mut a, "can you close the server?");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Steer(_)]
        ));
        assert!(a.input.is_empty());
        assert_eq!(a.queued, vec!["can you close the server?".to_string()]);
        assert!(a.next_queued().is_none(), "nothing is sent while working");
        type_str(&mut a, "and the port?");
        a.on_key(key(KeyCode::Enter));
        a.status = Status::Idle;
        let sent = a.next_queued();
        assert!(
            matches!(&sent, Some(Cmd::Prompt { text: p, .. }) if p == "can you close the server?\n\nand the port?")
        );
        assert!(a.queued.is_empty());
        assert!(a.is_working());
    }

    #[test]
    fn esc_on_empty_input_pulls_back_the_last_queued_message() {
        let mut a = app();
        a.status = Status::Working { step: 1 };
        type_str(&mut a, "oops");
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Esc));
        assert_eq!(a.input, "oops");
        assert!(a.queued.is_empty());
    }

    #[test]
    fn paste_keeps_indentation_and_places_cursor_after_text() {
        let mut a = app();
        type_str(&mut a, "ab");
        a.on_key(key(KeyCode::Left));
        a.on_paste("fn x() {\r\n\treturn;\n}");
        assert_eq!(a.input, "afn x() {\n\treturn;\n}b");
        assert_eq!(a.cursor, a.input.chars().count() - 1);
    }

    #[test]
    fn esc_clears_input_but_up_restores_it() {
        let mut a = app();
        type_str(&mut a, "long draft");
        a.on_key(key(KeyCode::Esc));
        assert!(a.input.is_empty());
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.input, "long draft");
    }

    #[test]
    fn typing_slash_lists_matching_commands_live() {
        let mut a = app();
        type_str(&mut a, "/c");
        let names: Vec<&str> = a.suggestions().iter().map(|(n, _)| *n).collect();
        assert_eq!(&names[..3], ["/connect", "/connections", "/clear"]);
        type_str(&mut a, "l");
        assert_eq!(a.suggestions()[0].0, "/clear");
        type_str(&mut a, " ");
        assert!(a.suggestions().is_empty(), "an argument hides the list");
    }

    #[test]
    fn suggestion_keys_pick_complete_and_run() {
        let mut a = app();
        type_str(&mut a, "/th");
        assert!(matches!(&a.on_key(key(KeyCode::Enter))[..], []));
        assert!(a.show_thinking, "Enter ran /thinking");
        assert!(a.input.is_empty());
        type_str(&mut a, "/s");
        a.on_key(key(KeyCode::Down));
        let second = a.suggestions()[1].0;
        a.on_key(key(KeyCode::Tab));
        assert!(a.input.starts_with(second));
        a.input.clear();
        a.cursor = 0;
        type_str(&mut a, "/sto");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(
            a.input, "/stop ",
            "commands with an argument complete first"
        );
    }

    #[test]
    fn ctrl_v_attaches_clipboard_image_and_submits_prompt_with_images() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        assert!(matches!(
            &a.on_key(ctrl_key(KeyCode::Char('v')))[..],
            [Action::PasteImage]
        ));
        a.attach_image(crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "AQID".into(),
            label: Some("Image #1 (PNG · 3 B)".into()),
        })
        .unwrap();
        assert_eq!(a.pending_images.len(), 1);
        type_str(&mut a, "check ui");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::Prompt { text, images })]
                if text == "check ui" && images.len() == 1 && images[0].data == "AQID"
        ));
        assert!(a.pending_images.is_empty());

        a.attach_image(crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "AQID".into(),
            label: Some("Image #1 (PNG · 3 B)".into()),
        })
        .unwrap();
        assert_eq!(a.pending_images.len(), 1);
        a.on_key(key(KeyCode::Backspace));
        assert!(a.pending_images.is_empty());
    }

    #[test]
    fn esc_while_working_with_empty_composer_cancels_run() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        a.status = Status::Working { step: 1 };
        let acts = a.on_key(key(KeyCode::Esc));
        assert!(matches!(&acts[..], [Action::Cancel]));
        assert!(!a.quit_armed);
        assert!(a
            .items
            .iter()
            .any(|it| matches!(it, Item::Info(s) if s.contains("cancelling run"))));
    }
}
