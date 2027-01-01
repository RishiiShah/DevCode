//! Keys for the open modal: approvals, prompts and pickers.
use super::{
    scrolled, Action, App, ApprovalChoice, Item, Modal, PickKind, CONFIRM_CHOICES, EDIT_CHOICES,
};
use crate::tui::worker::Cmd;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    pub(super) fn on_modal_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let Some(mut modal) = self.modal.take() else {
            return Vec::new();
        };
        let page = matches!(key.code, KeyCode::PageUp | KeyCode::PageDown);
        let arrow = matches!(key.code, KeyCode::Up | KeyCode::Down)
            && matches!(modal, Modal::Diff { .. } | Modal::Help { .. });
        if page || arrow {
            if let Some(scroll) = modal.scroll_mut() {
                *scroll = scrolled(*scroll, key.code);
                self.modal = Some(modal);
                return Vec::new();
            }
        }
        match modal {
            Modal::Approve { text, scroll } => {
                self.approval_key(Modal::Approve { text, scroll }, key.code, EDIT_CHOICES)
            }
            Modal::Confirm { text, scroll } => {
                self.approval_key(Modal::Confirm { text, scroll }, key.code, CONFIRM_CHOICES)
            }
            Modal::Text { text, mut input } => match key.code {
                KeyCode::Enter => {
                    let line = input.trim().to_string();
                    if line.is_empty() {
                        self.answer("n", "rejected")
                    } else {
                        self.answer(&line, "justification recorded")
                    }
                }
                KeyCode::Esc => self.answer("n", "rejected"),
                KeyCode::Backspace => {
                    input.pop();
                    self.modal = Some(Modal::Text { text, input });
                    Vec::new()
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    input.push(c);
                    self.modal = Some(Modal::Text { text, input });
                    Vec::new()
                }
                _ => {
                    self.modal = Some(Modal::Text { text, input });
                    Vec::new()
                }
            },
            Modal::Secret { name, mut input } => match key.code {
                KeyCode::Enter => {
                    if input.is_empty() {
                        self.items
                            .push(Item::Error("API key cannot be empty".into()));
                        return Vec::new();
                    }
                    self.items.push(Item::Info("storing key…".into()));
                    vec![Action::Send(Cmd::Connect { name, key: input })]
                }
                KeyCode::Esc => Vec::new(),
                KeyCode::Backspace => {
                    input.pop();
                    self.modal = Some(Modal::Secret { name, input });
                    Vec::new()
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    input.push(c);
                    self.modal = Some(Modal::Secret { name, input });
                    Vec::new()
                }
                _ => {
                    self.modal = Some(Modal::Secret { name, input });
                    Vec::new()
                }
            },
            Modal::ConfirmRollback { step } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    vec![Action::Send(Cmd::Rollback(step))]
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Vec::new(),
                _ => {
                    self.modal = Some(Modal::ConfirmRollback { step });
                    Vec::new()
                }
            },
            Modal::Diff { .. } => {
                if !matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                    self.modal = Some(modal);
                }
                Vec::new()
            }
            Modal::Picker {
                kind,
                items,
                mut filter,
                mut selected,
                loading,
            } => {
                let mut modal = Modal::Picker {
                    kind,
                    items,
                    filter: filter.clone(),
                    selected,
                    loading,
                };
                let count = modal.visible().len();
                match key.code {
                    KeyCode::Esc => {
                        if kind == PickKind::Provider {
                            self.pending_connect = None;
                        }
                        if kind == PickKind::FileMention {
                            self.insert_mention(&filter);
                        }
                        return Vec::new();
                    }
                    KeyCode::Char(' ') if kind == PickKind::Statusline => {
                        let chosen = modal.visible().get(selected).map(|s| s.to_string());
                        if let Some(value) = chosen {
                            let actions = self.toggle_statusline_item(&value);
                            self.modal = Some(modal);
                            return actions;
                        }
                    }
                    KeyCode::Enter => {
                        let original_idx = modal.visible_indices().get(selected).copied();
                        let chosen = modal.visible().get(selected).map(|s| s.to_string());
                        // Nothing matches: for models, use the typed text as an id.
                        let chosen = chosen.or_else(|| {
                            (kind == PickKind::Model && !filter.trim().is_empty())
                                .then(|| filter.trim().to_string())
                        });
                        let Some(value) = chosen else {
                            self.modal = Some(modal);
                            return Vec::new();
                        };
                        return match kind {
                            PickKind::Command => {
                                let name = value.strip_prefix('/').unwrap_or(&value);
                                self.slash(name)
                            }
                            PickKind::Model => {
                                vec![Action::Send(Cmd::SetModel(value))]
                            }
                            PickKind::Provider => {
                                if self.pending_connect.is_some() {
                                    if crate::config::preset(&value).is_some() {
                                        if self.pending_connect.as_deref() == Some("") {
                                            self.pending_connect = Some(value.clone());
                                        }
                                        vec![Action::Send(Cmd::SetProvider(
                                            value.split(':').next().unwrap_or(&value).to_owned(),
                                        ))]
                                    } else {
                                        self.pending_connect = None;
                                        self.modal = Some(Modal::Secret {
                                            name: Some(value),
                                            input: String::new(),
                                        });
                                        Vec::new()
                                    }
                                } else {
                                    vec![Action::Send(Cmd::SetProvider(value))]
                                }
                            }
                            PickKind::Connection => vec![Action::Send(Cmd::SetProvider(
                                value.split("  · ").next().unwrap_or(&value).to_owned(),
                            ))],
                            PickKind::Theme => {
                                self.theme = value;
                                Vec::new()
                            }
                            PickKind::Effort => vec![Action::Send(Cmd::SetEffort(
                                (value != "default").then_some(value),
                            ))],
                            PickKind::Conversation => {
                                let id = original_idx
                                    .and_then(|idx| self.conversations.get(idx))
                                    .map(|(_, id)| id.clone())
                                    .unwrap_or_default();
                                vec![Action::Send(Cmd::Resume(id))]
                            }
                            PickKind::Tree => {
                                let id = original_idx
                                    .and_then(|idx| self.tree_items.get(idx))
                                    .map(|(_, id)| id.clone())
                                    .unwrap_or_default();
                                vec![Action::Send(Cmd::Resume(id))]
                            }
                            PickKind::Rewind => {
                                let point = value
                                    .split('.')
                                    .next()
                                    .and_then(|n| n.trim().parse::<usize>().ok())
                                    .and_then(|turn| {
                                        self.rewind_points.iter().find(|p| p.turn == turn)
                                    })
                                    .cloned();
                                if let Some(point) = point {
                                    self.open_rewind_mode(point.turn, point.has_file_edits);
                                }
                                Vec::new()
                            }
                            PickKind::RewindMode => {
                                let turn = self.pending_rewind_turn.take().unwrap_or(1);
                                let mode = if value.contains("Fork") {
                                    crate::RewindMode::Fork
                                } else if value.contains("restore files") {
                                    crate::RewindMode::ConversationAndFiles
                                } else {
                                    crate::RewindMode::ConversationOnly
                                };
                                vec![Action::Send(Cmd::Rewind { turn, mode })]
                            }
                            PickKind::PromptHistory => {
                                self.set_input(value);
                                Vec::new()
                            }
                            PickKind::FileMention => {
                                self.insert_mention(&value);
                                Vec::new()
                            }
                            PickKind::Statusline => {
                                let actions = self.toggle_statusline_item(&value);
                                self.modal = Some(modal);
                                actions
                            }
                        };
                    }
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => selected = (selected + 1).min(count.saturating_sub(1)),
                    KeyCode::PageUp => selected = selected.saturating_sub(10),
                    KeyCode::PageDown => selected = (selected + 10).min(count.saturating_sub(1)),
                    KeyCode::Backspace => {
                        filter.pop();
                        selected = 0;
                    }
                    KeyCode::Char(c)
                        if !c.is_control()
                            && !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        filter.push(c);
                        selected = 0;
                    }
                    _ => {}
                }
                if let Modal::Picker {
                    filter: f,
                    selected: s,
                    ..
                } = &mut modal
                {
                    *f = filter;
                    *s = selected;
                }
                self.modal = Some(modal);
                Vec::new()
            }
            Modal::Help { .. } => Vec::new(),
        }
    }

    /// Keys in the approval panel: ↑↓ pick an option, Enter or a number confirms it, y/a/f/n
    /// answer directly, Esc rejects, PgUp/PgDn scroll the diff.
    fn approval_key(
        &mut self,
        modal: Modal,
        code: KeyCode,
        choices: &[ApprovalChoice],
    ) -> Vec<Action> {
        let by_answer = |answer: &str| choices.iter().position(|c| c.answer == answer);
        let pick = match code {
            KeyCode::Enter => Some(self.approval_choice.min(choices.len() - 1)),
            KeyCode::Char(c @ '1'..='9') => {
                Some(c as usize - '1' as usize).filter(|&i| i < choices.len())
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => by_answer("y"),
            KeyCode::Char('a') | KeyCode::Char('A') => by_answer("a"),
            KeyCode::Char('f') | KeyCode::Char('F') => by_answer("file\n"),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => by_answer("n"),
            _ => None,
        };
        if let Some(i) = pick {
            let choice = &choices[i];
            return self.answer(choice.answer, choice.note);
        }
        match code {
            KeyCode::Up => self.approval_choice = self.approval_choice.saturating_sub(1),
            KeyCode::Down => {
                self.approval_choice = (self.approval_choice + 1).min(choices.len() - 1)
            }
            _ => {}
        }
        self.modal = Some(modal);
        Vec::new()
    }

    fn answer(&mut self, line: &str, note: &str) -> Vec<Action> {
        self.items.push(Item::Info(note.into()));
        vec![Action::Answer(line.to_string())]
    }

    /// What the open picker's kind is set to now, read from the provider label
    /// (`connector · model · effort LEVEL`).
    pub fn picker_current(&self) -> Option<String> {
        let Some(Modal::Picker { kind, .. }) = &self.modal else {
            return None;
        };
        let mut parts = self.provider.split(" · ");
        let provider = parts.next()?;
        let model = parts.next();
        let effort = parts.find_map(|p| p.strip_prefix("effort "));
        match kind {
            PickKind::Provider | PickKind::Connection => Some(provider.to_string()),
            PickKind::Model => model.map(str::to_string),
            PickKind::Theme => Some(self.theme.clone()),
            PickKind::Effort => Some(effort.unwrap_or("default").to_string()),
            PickKind::Command
            | PickKind::Conversation
            | PickKind::Tree
            | PickKind::Rewind
            | PickKind::RewindMode
            | PickKind::PromptHistory
            | PickKind::FileMention
            | PickKind::Statusline => None,
        }
    }

    pub(super) fn focus_current(&mut self) {
        let Some(current) = self.picker_current() else {
            return;
        };
        let at = self
            .modal
            .as_ref()
            .and_then(|m| m.visible().iter().position(|v| *v == current));
        if let (
            Some(at),
            Some(Modal::Picker {
                selected, filter, ..
            }),
        ) = (at, &mut self.modal)
        {
            if filter.is_empty() {
                *selected = at;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::slash::slash_command_items;
    use crate::tui::app::tests::{app, ctrl, ctrl_key, key, picker, type_str};
    use crate::tui::theme;
    use crate::tui::worker::Ev;
    use crate::Profile;

    #[test]
    fn theme_picker_tracks_session_choice() {
        theme::register_custom_themes([("test-palette-api".into(), theme::palette("claude"))])
            .unwrap();
        let mut a = app();
        type_str(&mut a, "/theme");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.picker_current().as_deref(), Some("default"));
        assert!(matches!(
            &a.modal,
            Some(Modal::Picker { items, .. }) if items.iter().any(|item| item == "test-palette-api")
        ));
        type_str(&mut a, "violet");
        a.on_key(key(KeyCode::Enter));
        type_str(&mut a, "/theme");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.picker_current().as_deref(), Some("violet"));
    }

    #[test]
    fn edit_prompt_opens_approve_modal_and_answers() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "--- a/x\n+++ b/x\nApprove edit to 'x'? [y]es / [a]lways / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(matches!(a.modal, Some(Modal::Approve { .. })));
        let actions = a.on_key(key(KeyCode::Char('a')));
        assert!(matches!(&actions[..], [Action::Answer(s)] if s == "a"));
        assert!(a.modal.is_none());
    }

    #[test]
    fn approve_modal_y_and_n_still_answer() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "--- a/x\n+++ b/x\nApprove edit to 'x'? [y]es / [a]lways / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(matches!(
            &a.on_key(key(KeyCode::Char('y')))[..],
            [Action::Answer(s)] if s == "y"
        ));
        assert!(a.modal.is_none());

        a.on_event(Ev::PromptText(
            "--- a/x\n+++ b/x\nApprove edit to 'x'? [y]es / [a]lways / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(matches!(
            &a.on_key(key(KeyCode::Char('n')))[..],
            [Action::Answer(s)] if s == "n"
        ));
        assert!(a.modal.is_none());
    }

    #[test]
    fn approve_modal_scroll_bounds_survive_page_keys() {
        use crate::tui::view::draw;
        use ratatui::{backend::TestBackend, Terminal};
        let mut text = String::from("--- a/x\n+++ b/x\n");
        for i in 0..80 {
            text.push_str(&format!("+line-{i:04}\n"));
        }
        text.push_str("Approve edit to 'x'? [y]es / [a]lways / [n]o: ");
        let mut a = app();
        a.on_event(Ev::PromptText(text));
        a.on_event(Ev::NeedInput);
        for _ in 0..200 {
            a.on_key(key(KeyCode::PageDown));
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &mut a)).unwrap();
        let Modal::Approve { scroll, .. } = a.modal.clone().expect("modal") else {
            panic!("expected approve modal");
        };
        assert!(scroll < 200);
        let before = scroll;
        a.on_key(key(KeyCode::PageDown));
        terminal.draw(|f| draw(f, &mut a)).unwrap();
        let Modal::Approve { scroll, .. } = a.modal.clone().expect("modal") else {
            panic!("expected approve modal");
        };
        assert_eq!(scroll, before);
    }

    #[test]
    fn command_prompt_is_yes_no_and_esc_rejects() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "Destructive command detected: 'rm x' (r). Approve? [y]es / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        let actions = a.on_key(key(KeyCode::Esc));
        assert!(matches!(&actions[..], [Action::Answer(s)] if s == "n"));
    }

    #[test]
    fn dependency_prompt_takes_text() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "Dependency addition detected in 'Cargo.toml'. Enter justification to approve: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(matches!(a.modal, Some(Modal::Text { .. })));
        type_str(&mut a, "needed for tui");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Answer(s)] if s == "needed for tui"));
    }

    #[test]
    fn secret_modal_sends_connect_and_keeps_key_out_of_transcript() {
        let mut a = app();
        type_str(&mut a, "/connect gemini");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetProvider(p))] if p == "gemini"));
        assert!(a.modal.is_none());
        a.on_event(Ev::Provider(
            "gemini · gemini-3-flash-preview".into(),
            Some(1_000_000),
            Some("builtin"),
        ));
        assert!(matches!(a.modal, Some(Modal::Secret { .. })));
        a.on_paste("sk-secret-123");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::Connect { name: Some(n), key })] if n == "gemini" && key == "sk-secret-123")
        );
        let dump = format!("{:?}", a.items);
        assert!(!dump.contains("sk-secret-123"));
        assert!(!format!("{:?}", a.history).contains("sk-secret-123"));
    }

    #[test]
    fn connect_without_argument_opens_provider_picker_and_connects_selected_provider() {
        let mut a = app();
        type_str(&mut a, "/connect");
        a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            a.modal,
            Some(Modal::Picker {
                kind: PickKind::Provider,
                ..
            })
        ));
        a.on_key(key(KeyCode::Down));
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetProvider(p))] if p == "gemini"));
        a.on_event(Ev::Provider(
            "gemini · gemini-3-flash-preview".into(),
            Some(1_000_000),
            Some("builtin"),
        ));
        assert!(matches!(a.modal, Some(Modal::Secret { name: Some(n), .. }) if n == "gemini"));
    }

    #[test]
    fn provider_opens_one_step_switcher_for_saved_providers() {
        let mut a = app();
        type_str(&mut a, "/provider");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SwitchProvider)]));
        a.on_event(Ev::Connections(vec![
            "● nim  stored · active".into(),
            "○ openai  stored".into(),
            "○ anthropic  missing".into(),
        ]));
        let Some(Modal::Picker { kind, items, .. }) = &a.modal else {
            panic!("expected connection picker");
        };
        assert_eq!(*kind, PickKind::Connection);
        assert_eq!(items, &["nim  · stored", "openai  · stored"]);
        a.on_key(key(KeyCode::Down));
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetProvider(p))] if p == "openai"));
    }

    fn model_picker_modal(items: Vec<String>, filter: &str) -> Modal {
        Modal::Picker {
            kind: PickKind::Model,
            items,
            filter: filter.to_string(),
            selected: 0,
            loading: false,
        }
    }

    #[test]
    fn fuzzy_model_picker_typo_surfaces_nemotron() {
        let items = vec![
            "openai/gpt-4".into(),
            "meta/llama-3".into(),
            "nvidia/nemotron-70b-instruct".into(),
        ];
        let modal = model_picker_modal(items, "nemtron");
        assert_eq!(modal.visible(), vec!["nvidia/nemotron-70b-instruct"]);
        let modal = model_picker_modal(
            vec!["anthropic/claude".into(), "nvidia/nemotron-mini".into()],
            "nemo",
        );
        assert_eq!(modal.visible(), vec!["nvidia/nemotron-mini"]);
    }

    #[test]
    fn fuzzy_picker_empty_filter_keeps_item_order() {
        let items = vec!["first".into(), "second".into(), "third".into()];
        let modal = model_picker_modal(items.clone(), "");
        assert_eq!(
            modal.visible(),
            items.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[test]
    fn fuzzy_picker_up_down_enter_unchanged() {
        let mut a = app();
        type_str(&mut a, "/model");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Models(Ok(vec![
            "nvidia/nemotron-70b".into(),
            "openai/gpt-4".into(),
        ])));
        type_str(&mut a, "nemtron");
        assert_eq!(picker(&a).visible(), vec!["nvidia/nemotron-70b"]);
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::SetModel(m))] if m == "nvidia/nemotron-70b"
        ));
    }

    #[test]
    fn model_picker_loads_filters_and_selects() {
        let mut a = app();
        type_str(&mut a, "/model");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::ListModels)]));
        assert!(matches!(picker(&a), Modal::Picker { loading: true, .. }));
        a.on_event(Ev::Models(Ok(vec![
            "alpha".into(),
            "beta-large".into(),
            "beta-small".into(),
        ])));
        type_str(&mut a, "beta");
        assert_eq!(picker(&a).visible(), vec!["beta-large", "beta-small"]);
        a.on_key(key(KeyCode::Down));
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetModel(m))] if m == "beta-small"));
    }

    #[test]
    fn model_picker_accepts_typed_id_when_nothing_matches() {
        let mut a = app();
        type_str(&mut a, "/model");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Models(Ok(vec!["alpha".into()])));
        type_str(&mut a, "custom-id");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetModel(m))] if m == "custom-id"));
    }

    #[test]
    fn effort_picker_shows_only_levels_the_model_accepts() {
        let mut a = app();
        type_str(&mut a, "/effort");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::ListEfforts)]));
        a.on_event(Ev::Efforts(vec!["low".into(), "high".into()]));
        assert_eq!(picker(&a).visible(), vec!["default", "low", "high"]);
        a.on_key(key(KeyCode::Down));
        a.on_key(key(KeyCode::Down));
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::SetEffort(Some(l)))] if l == "high"));
    }

    fn command_picker(a: &App) -> &Modal {
        match a.modal.as_ref() {
            Some(Modal::Picker {
                kind: PickKind::Command,
                ..
            }) => a.modal.as_ref().unwrap(),
            _ => panic!("expected command palette"),
        }
    }

    #[test]
    fn command_palette_opens_on_ctrl_k() {
        let mut a = app();
        assert!(a.modal.is_none());
        assert!(a.on_key(ctrl('k')).is_empty());
        assert!(matches!(
            a.modal,
            Some(Modal::Picker {
                kind: PickKind::Command,
                loading: false,
                ..
            })
        ));
        assert_eq!(
            command_picker(&a).visible().len(),
            slash_command_items().len()
        );
    }

    #[test]
    fn command_palette_filter_narrows_list() {
        let mut a = app();
        a.on_key(ctrl('k'));
        type_str(&mut a, "roll");
        let shown = command_picker(&a).visible();
        assert_eq!(shown, vec!["/rollback"]);
        type_str(&mut a, "zzz");
        assert!(command_picker(&a).visible().is_empty());
    }

    #[test]
    fn command_palette_enter_invokes_slash_handler() {
        let mut a = app();
        a.on_key(ctrl('k'));
        type_str(&mut a, "plan");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(a.modal.is_none());
        assert_eq!(a.profile, Profile::Plan);
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::SetProfile(Profile::Plan))]
        ));
    }

    #[test]
    fn command_palette_esc_closes_without_action() {
        let mut a = app();
        let before = a.items.len();
        a.on_key(ctrl('k'));
        assert!(a.on_key(key(KeyCode::Esc)).is_empty());
        assert!(a.modal.is_none());
        assert_eq!(a.items.len(), before);
        assert_eq!(a.profile, Profile::Build);
    }

    #[test]
    fn command_palette_down_moves_selection_before_enter() {
        let mut a = app();
        a.on_key(ctrl('k'));
        let all = command_picker(&a).visible();
        let clear_pos = all.iter().position(|c| *c == "/clear").expect("/clear");
        for _ in 0..clear_pos {
            a.on_key(key(KeyCode::Down));
        }
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::ClearHistory)]
        ));
        assert!(a.modal.is_none());
        assert!(matches!(&a.items[..], [Item::Note(_)]));
    }

    #[test]
    fn approval_panel_arrows_pick_and_enter_confirms() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "--- a/x\n+++ b/x\nApprove edit to 'x'? [y]es / [a]lways / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        a.on_key(key(KeyCode::Down));
        assert_eq!(a.approval_choice, 1);
        assert!(matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Answer(s)] if s == "a"));
        a.on_event(Ev::PromptText(
            "Destructive command detected: 'npm run dev' (starts a managed long-running process). Approve? [y]es / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert_eq!(
            a.approval_choice, 0,
            "each question starts on the first option"
        );
        assert!(matches!(&a.on_key(key(KeyCode::Char('2')))[..], [Action::Answer(s)] if s == "n"));
    }

    #[test]
    fn edit_approval_can_allow_current_file_with_f() {
        let mut a = app();
        a.on_event(Ev::PromptText(
            "Approve edit to 'src/lib.rs'? [y]es / [a]lways / [n]o: ".into(),
        ));
        a.on_event(Ev::NeedInput);
        assert!(
            matches!(&a.on_key(key(KeyCode::Char('f')))[..], [Action::Answer(s)] if s == "file\n")
        );
    }

    #[test]
    fn ctrl_r_searches_saved_prompts_and_inserts_selection() {
        let mut a = app();
        assert!(matches!(
            &a.on_key(ctrl_key(KeyCode::Char('r')))[..],
            [Action::Send(Cmd::PromptHistory)]
        ));
        a.on_event(Ev::PromptHistory(vec![
            "fix parser edge case".into(),
            "write docs".into(),
        ]));
        type_str(&mut a, "parser");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.input, "fix parser edge case");
        assert!(a.modal.is_none());
    }

    #[test]
    fn at_opens_fuzzy_file_picker_and_inserts_at_cursor() {
        let mut a = app();
        a.input = "inspect ".into();
        a.cursor = a.input.chars().count();
        assert!(matches!(
            &a.on_key(key(KeyCode::Char('@')))[..],
            [Action::Send(Cmd::FileMentions)]
        ));
        a.on_event(Ev::FileMentions(vec![
            "src/main.rs".into(),
            "docs/guide.md".into(),
        ]));
        type_str(&mut a, "main");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.input, "inspect @src/main.rs");
    }

    #[test]
    fn esc_in_the_file_picker_keeps_the_typed_text() {
        let mut a = app();
        a.input = "mail  now".into();
        a.cursor = 5;
        a.on_key(key(KeyCode::Char('@')));
        type_str(&mut a, "bob");
        a.on_key(key(KeyCode::Esc));
        assert_eq!(a.input, "mail @bob now");
        assert_eq!(a.cursor, 9);
        assert!(a.modal.is_none());

        a.on_key(key(KeyCode::Char('@')));
        a.on_event(Ev::FileMentions(Vec::new()));
        assert_eq!(a.input, "mail @bob@ now");
    }

    #[test]
    fn double_esc_and_tree_slash_drive_rewind_and_branch_pickers() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        assert!(a.on_key(key(KeyCode::Esc)).is_empty());
        assert!(a.modal.is_none());

        let actions = a.on_key(key(KeyCode::Esc));
        assert!(matches!(&actions[..], [Action::Send(Cmd::RewindList)]));

        a.on_event(Ev::RewindPoints(vec![
            crate::RewindPoint {
                turn: 1,
                prompt: "first prompt".into(),
                images: Vec::new(),
                has_file_edits: false,
            },
            crate::RewindPoint {
                turn: 2,
                prompt: "second prompt".into(),
                images: Vec::new(),
                has_file_edits: true,
            },
        ]));
        assert!(matches!(
            &a.modal,
            Some(Modal::Picker {
                kind: PickKind::Rewind,
                ..
            })
        ));
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(
            &a.modal,
            Some(Modal::Picker {
                kind: PickKind::RewindMode,
                ..
            })
        ));
        let chosen = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &chosen[..],
            [Action::Send(Cmd::Rewind {
                turn: 2,
                mode: crate::RewindMode::ConversationAndFiles
            })]
        ));

        type_str(&mut a, "/tree");
        let tree_act = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&tree_act[..], [Action::Send(Cmd::Tree)]));
        a.on_event(Ev::Tree(vec![
            ("* main".into(), "c1".into()),
            ("└─ branch".into(), "c2".into()),
        ]));
        assert!(matches!(
            &a.modal,
            Some(Modal::Picker {
                kind: PickKind::Tree,
                ..
            })
        ));
        a.on_key(key(KeyCode::Down));
        let pick_act = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &pick_act[..],
            [Action::Send(Cmd::Resume(id))] if id == "c2"
        ));
    }

    #[test]
    fn tree_picker_distinguishes_identical_display_labels() {
        let mut a = App::new(Profile::Ask, "nim · m".into(), None);
        a.on_event(Ev::Tree(vec![
            (
                "└─ branch  (1 turn · just now · aabbccdd)".into(),
                "first-id".into(),
            ),
            (
                "└─ branch  (1 turn · just now · aabbccdd)".into(),
                "second-id".into(),
            ),
        ]));
        a.on_key(key(KeyCode::Down));
        let chosen = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &chosen[..],
            [Action::Send(Cmd::Resume(id))] if id == "second-id"
        ));
    }
}
