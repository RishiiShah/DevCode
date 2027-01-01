//! Status line, /status text and git branch.
use super::{tokens, Action, App, Item, Modal, PickKind};
use crate::tui::worker::Cmd;
use std::time::Instant;

impl App {
    pub fn context_left(&self) -> Option<u64> {
        let window = self.context_window.filter(|w| *w > 0)?;
        (self.context_used > 0).then(|| 100 - (self.context_used.min(window) * 100 / window))
    }

    pub(super) fn status_lines(&self) -> Vec<String> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let context = match (self.context_window, self.context_used) {
            (Some(w), 0) => format!("{} window, nothing sent yet", tokens(w)),
            (Some(w), used) => {
                let prefix = if self.context_estimated { "~" } else { "" };
                let suffix = if self.context_estimated { ", est." } else { "" };
                format!(
                    "{prefix}{} of {} used ({}% left{suffix})",
                    tokens(used),
                    tokens(w),
                    self.context_left().unwrap_or(0)
                )
            }
            (None, _) => "unknown window".into(),
        };
        let context = match self.context_source {
            Some(source) => format!("{context} · {source}"),
            None => context,
        };
        vec![
            format!(
                "DevCode v{} · profile {}",
                env!("CARGO_PKG_VERSION"),
                self.profile.name()
            ),
            format!("model       {}", self.provider),
            format!("context     {context}"),
            format!(
                "tokens      {} in / {} out this session{}",
                tokens(self.total_in),
                tokens(self.total_out),
                if self.usage.unreported_requests > 0 {
                    format!(
                        " (+ ~{} in / ~{} out est. across {} unreported req)",
                        tokens(self.usage.estimated_input_tokens),
                        tokens(self.usage.estimated_output_tokens),
                        self.usage.unreported_requests
                    )
                } else if self.usage.cached_input_tokens > 0 || self.usage.cost_known_requests > 0 {
                    format!(
                        " · cached {} · cost {}",
                        tokens(self.usage.cached_input_tokens),
                        self.usage.format_cost()
                    )
                } else {
                    String::new()
                }
            ),
            format!(
                "branch      {}",
                self.branch.as_deref().unwrap_or("(not a git repo)")
            ),
            format!("folder      {}", cwd.display()),
            format!("background  {} running (/ps)", self.bg_processes),
        ]
    }

    /// `/statusline` opens an interactive toggle list; `/statusline ITEM|minimal|all|off` updates directly.
    pub(super) fn statusline_command(&mut self, arg: Option<&str>) -> Vec<Action> {
        let Some(raw) = arg else {
            let items = STATUSLINE_ITEMS
                .iter()
                .map(|(name, _)| name.to_string())
                .collect();
            self.modal = Some(Modal::picker(PickKind::Statusline, items, false));
            return Vec::new();
        };
        let name = raw.trim().to_ascii_lowercase();
        match name.as_str() {
            "off" | "none" | "hide" => {
                self.statusline.clear();
                self.flash = Some(("status line: all hidden".into(), Instant::now()));
                return vec![Action::Send(Cmd::SaveStatusline(self.statusline.clone()))];
            }
            "minimal" | "min" => {
                self.statusline = vec!["context".to_string()];
                self.show_statusline_details = true;
                self.flash = Some(("status line: minimal".into(), Instant::now()));
                return vec![Action::Send(Cmd::SaveStatusline(self.statusline.clone()))];
            }
            "all" | "on" | "show" | "default" => {
                self.statusline = STATUSLINE_ITEMS
                    .iter()
                    .map(|(n, _)| n.to_string())
                    .collect();
                self.show_statusline_details = true;
                self.flash = Some(("status line: all shown".into(), Instant::now()));
                return vec![Action::Send(Cmd::SaveStatusline(self.statusline.clone()))];
            }
            _ => {}
        }
        if !STATUSLINE_ITEMS.iter().any(|(n, _)| *n == name) {
            let names: Vec<&str> = STATUSLINE_ITEMS.iter().map(|(n, _)| *n).collect();
            self.items.push(Item::Error(format!(
                "unknown item '{raw}'; one of: {} (or minimal, all, off)",
                names.join(", ")
            )));
            return Vec::new();
        }
        self.toggle_statusline_item(&name)
    }

    pub(super) fn toggle_statusline_item(&mut self, name: &str) -> Vec<Action> {
        if let Some(at) = self.statusline.iter().position(|s| s == name) {
            self.statusline.remove(at);
            self.flash = Some((format!("status line: {name} hidden"), Instant::now()));
        } else {
            // Keep the default order so the drop order on narrow rows stays predictable.
            self.statusline.push(name.to_string());
            self.statusline
                .sort_by_key(|s| STATUSLINE_ITEMS.iter().position(|(n, _)| n == s));
            self.show_statusline_details = true;
            self.flash = Some((format!("status line: {name} shown"), Instant::now()));
        }
        vec![Action::Send(Cmd::SaveStatusline(self.statusline.clone()))]
    }

    pub(super) fn toggle_statusline_details(&mut self) {
        self.show_statusline_details = !self.show_statusline_details;
        let msg = if self.show_statusline_details {
            "status line expanded"
        } else {
            "status line collapsed (Ctrl-B to expand)"
        };
        self.flash = Some((msg.into(), Instant::now()));
    }
}

/// Status line items in default order; the last ones drop first on narrow rows.
pub const STATUSLINE_ITEMS: &[(&str, &str)] = &[
    ("model", "active model name"),
    ("processes", "background processes"),
    ("context", "context left"),
    ("tokens", "session tokens in / out"),
    ("branch", "git branch"),
    ("folder", "working folder"),
];

/// Current git branch (or short commit when detached), read from `.git/HEAD` without git.
pub fn git_branch() -> Option<String> {
    git_branch_at(&std::env::current_dir().ok()?)
}

fn git_branch_at(cwd: &std::path::Path) -> Option<String> {
    let dot_git = cwd
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    // Worktrees and submodules point to the real git dir from a `.git` file.
    let git_dir = if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let dir = text.trim().strip_prefix("gitdir:")?.trim().to_string();
        dot_git.parent()?.join(dir)
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_string(),
        None => head.chars().take(7).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::ProgressEvent;
    use crate::tui::app::tests::{app, key, type_str};
    use crate::tui::worker::Ev;
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    #[test]
    fn context_left_follows_the_latest_request() {
        let mut a = app();
        a.context_window = Some(100_000);
        assert_eq!(a.context_left(), None, "nothing sent yet");
        a.on_event(Ev::Progress(ProgressEvent::Usage {
            input: 30_000,
            output: 500,
        }));
        assert_eq!(a.context_left(), Some(70));
        a.on_event(Ev::Progress(ProgressEvent::Usage {
            input: 70_000,
            output: 900,
        }));
        assert_eq!(a.context_left(), Some(60));
        type_str(&mut a, "/clear");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.context_left(), None);
    }

    #[test]
    fn statusline_command_toggles_and_saves_items() {
        let mut a = app();
        assert!(a.statusline.iter().any(|s| s == "branch"));
        type_str(&mut a, "/statusline branch");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(!a.statusline.iter().any(|s| s == "branch"));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::SaveStatusline(items))] if !items.contains(&"branch".to_string()))
        );
        type_str(&mut a, "/statusline branch");
        a.on_key(key(KeyCode::Enter));
        let names: Vec<&str> = STATUSLINE_ITEMS.iter().map(|(n, _)| *n).collect();
        assert_eq!(a.statusline, names, "shown again in its default place");
        type_str(&mut a, "/statusline nope");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(a.items.last(), Some(Item::Error(e)) if e.contains("unknown item")));

        type_str(&mut a, "/statusline");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(
            a.modal,
            Some(Modal::Picker {
                kind: PickKind::Statusline,
                ..
            })
        ));
        let actions = a.on_key(key(KeyCode::Char(' ')));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::SaveStatusline(items))] if !items.contains(&"model".to_string())
        ));
        assert!(a.modal.is_some(), "modal stays open for multi-toggle");
        a.on_key(key(KeyCode::Esc));
        assert!(a.modal.is_none());

        type_str(&mut a, "/statusline minimal");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.statusline, vec!["context".to_string()]);
        a.on_key(KeyEvent::new_with_kind(
            KeyCode::Char('b'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        ));
        assert!(!a.show_statusline_details);
        a.on_key(KeyEvent::new_with_kind(
            KeyCode::Char('b'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        ));
        assert!(a.show_statusline_details);
    }

    #[test]
    fn status_command_lists_session_details() {
        let mut a = app();
        a.context_window = Some(128_000);
        a.context_source = Some("default fallback");
        type_str(&mut a, "/status");
        a.on_key(key(KeyCode::Enter));
        let text = format!("{:?}", a.items);
        for part in [
            "model",
            "context     128.0k window",
            "default fallback",
            "tokens",
            "branch",
            "folder",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn git_branch_reads_repository_head() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::write(
            root.path().join(".git/HEAD"),
            "ref: refs/heads/test-branch\n",
        )
        .unwrap();
        assert_eq!(git_branch_at(root.path()).as_deref(), Some("test-branch"));
    }
}
