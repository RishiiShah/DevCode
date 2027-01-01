//! Slash commands and the command palette.
use super::{Action, App, Item, Modal, PickKind};
use crate::tui::theme;
use crate::tui::worker::Cmd;
use crate::Profile;
use std::time::Instant;

impl App {
    pub(super) fn open_command_palette(&mut self) {
        self.modal = Some(Modal::picker(
            PickKind::Command,
            slash_command_items()
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            false,
        ));
    }

    pub(super) fn slash(&mut self, rest: &str) -> Vec<Action> {
        let mut words = rest.split_whitespace();
        let name = words.next().unwrap_or("");
        let arg = words.next();
        let busy = self.is_working();
        let busy_block = |items: &mut Vec<Item>| {
            items.push(Item::Info("wait for the current run to finish".into()));
            Vec::new()
        };
        match name {
            "ask" | "plan" | "build" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                let profile = match name {
                    "ask" => Profile::Ask,
                    "plan" => Profile::Plan,
                    _ => Profile::Build,
                };
                self.profile = profile;
                self.flash_profile();
                vec![Action::Send(Cmd::SetProfile(profile))]
            }
            "connect" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                let current = self.provider.split(" · ").next().unwrap_or(&self.provider);
                let connector =
                    arg.and_then(|name| name.split_once(':').map(|(base, _)| base).or(Some(name)));
                if let Some(name) = arg {
                    if let Err(msg) = crate::credentials::ensure_api_key_slot_allowed(name) {
                        self.items.push(Item::Error(msg));
                        return Vec::new();
                    }
                    if name.contains(':') && crate::credentials::parse_slot(name).is_none() {
                        self.items.push(Item::Error(
                            "Account names use /connect PROVIDER:ACCOUNT (letters, numbers, _ or -).".into(),
                        ));
                        return Vec::new();
                    }
                    let connector = connector.unwrap_or(name);
                    if crate::config::preset(connector).is_some() {
                        self.pending_connect = Some(name.to_owned());
                        return vec![Action::Send(Cmd::SetProvider(connector.to_owned()))];
                    }
                    if connector == current && current != "no provider" {
                        self.modal = Some(Modal::Secret {
                            name: Some(name.to_owned()),
                            input: String::new(),
                        });
                        return Vec::new();
                    }
                    self.items.push(Item::Error(format!(
                        "Unknown provider '{connector}'. Run /connect to choose a provider or configure a custom endpoint."
                    )));
                    return Vec::new();
                }
                let mut names: Vec<String> = crate::config::PRESETS
                    .iter()
                    .map(|preset| preset.name.to_owned())
                    .collect();
                if current != "no provider" && !names.iter().any(|name| name == current) {
                    names.push(current.to_owned());
                }
                self.pending_connect = Some(String::new());
                self.modal = Some(Modal::picker(PickKind::Provider, names, false));
                self.focus_current();
                Vec::new()
            }
            "connections" => vec![Action::Send(Cmd::Connections)],
            "model" | "provider" | "effort" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                let actions = self.pick(name, arg);
                self.focus_current();
                actions
            }
            "init" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                vec![Action::Init(arg.unwrap_or("nim").to_string())]
            }
            "rollback" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                let step = match arg.map(|s| s.parse().map_err(|_| s)).transpose() {
                    Ok(step) => step,
                    Err(bad) => {
                        self.items.push(Item::Error(format!(
                            "invalid step '{bad}'. usage: /rollback [STEP]"
                        )));
                        return Vec::new();
                    }
                };
                self.modal = Some(Modal::ConfirmRollback { step });
                Vec::new()
            }
            "clear" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                self.items.clear();
                self.expanded_tool = None;
                self.total_in = 0;
                self.total_out = 0;
                self.usage = Default::default();
                self.last_request_usage = None;
                self.context_used = 0;
                self.context_estimated = false;
                self.items.push(Item::Note(
                    "New conversation. Earlier messages are forgotten.".into(),
                ));
                vec![Action::Send(Cmd::ClearHistory)]
            }
            "compact" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                vec![Action::Send(Cmd::Compact)]
            }
            "resume" | "continue" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                match arg {
                    Some(id) => vec![Action::Send(Cmd::Resume(id.to_string()))],
                    None => self.open_resume(),
                }
            }
            "help" | "?" => {
                self.modal = Some(Modal::Help { scroll: 0 });
                Vec::new()
            }
            "ps" | "processes" => vec![Action::Processes],
            "status" => {
                for line in self.status_lines() {
                    self.items.push(Item::Info(line));
                }
                Vec::new()
            }
            "theme" => {
                self.modal = Some(Modal::picker(PickKind::Theme, theme::theme_names(), false));
                self.focus_current();
                Vec::new()
            }
            "statusline" => self.statusline_command(arg),
            "usage" => vec![Action::Send(Cmd::Usage)],
            "diff" => vec![Action::Send(Cmd::Diff)],
            "fork" => vec![Action::Send(Cmd::Fork(arg.unwrap_or("").to_string()))],
            "tree" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                self.modal = Some(Modal::picker(PickKind::Tree, Vec::new(), true));
                vec![Action::Send(Cmd::Tree)]
            }
            "rewind" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                match arg {
                    Some(n) => match n.parse::<usize>() {
                        Ok(turn) if turn > 0 => {
                            self.pending_rewind_turn = Some(turn);
                            vec![Action::Send(Cmd::RewindList)]
                        }
                        _ => {
                            self.items.push(Item::Info("usage: /rewind [TURN]".into()));
                            Vec::new()
                        }
                    },
                    None => {
                        self.pending_rewind_turn = None;
                        vec![Action::Send(Cmd::RewindList)]
                    }
                }
            }
            "export" => {
                let path = rest
                    .strip_prefix("export")
                    .map(str::trim)
                    .filter(|path| !path.is_empty());
                match path {
                    Some(path) => vec![Action::Send(Cmd::Export(path.to_string()))],
                    None => {
                        self.items.push(Item::Info("usage: /export PATH".into()));
                        Vec::new()
                    }
                }
            }
            "tasks" => {
                if busy {
                    return busy_block(&mut self.items);
                }
                let full_arg = rest
                    .strip_prefix("tasks")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                vec![Action::Send(Cmd::Tasks(full_arg))]
            }
            "stop" => match arg {
                Some(id) => vec![Action::StopProcess(id.to_string())],
                None => {
                    self.items
                        .push(Item::Info("usage: /stop ID (see /ps for ids)".into()));
                    Vec::new()
                }
            },
            "thinking" => {
                self.show_thinking = !self.show_thinking;
                self.items.push(Item::Info(if self.show_thinking {
                    "model thinking is shown; /thinking hides it".into()
                } else {
                    "model thinking is hidden; /thinking shows it".into()
                }));
                Vec::new()
            }
            "vim" => {
                let next = match arg {
                    None => !self.vim_mode,
                    Some("on" | "enable" | "true") => true,
                    Some("off" | "disable" | "false") => false,
                    Some(_) => {
                        self.items.push(Item::Info("usage: /vim [on|off]".into()));
                        return Vec::new();
                    }
                };
                self.vim_mode = next;
                self.vim_insert = true;
                self.vim_pending = None;
                self.flash = Some((
                    if next {
                        "vim mode: on"
                    } else {
                        "vim mode: off"
                    }
                    .into(),
                    Instant::now(),
                ));
                vec![Action::Send(Cmd::SetVim(next))]
            }
            "exit" | "quit" => vec![Action::Quit],
            other => {
                self.items
                    .push(Item::Error(format!("unknown command /{other}; try /help")));
                Vec::new()
            }
        }
    }

    pub(super) fn open_rewind_mode(&mut self, turn: usize, has_file_edits: bool) {
        self.pending_rewind_turn = Some(turn);
        let items = if has_file_edits {
            vec![
                "Rewind conversation + restore files (manifest rollback)".into(),
                "Rewind conversation only (keep workspace files)".into(),
                "Fork new branch from before this prompt (/tree)".into(),
            ]
        } else {
            vec![
                "Rewind conversation".into(),
                "Fork new branch from before this prompt (/tree)".into(),
            ]
        };
        self.modal = Some(Modal::picker(PickKind::RewindMode, items, false));
    }

    /// `/model`, `/provider`, `/effort`: apply an argument directly, or open the picker.
    fn pick(&mut self, command: &str, arg: Option<&str>) -> Vec<Action> {
        match (command, arg) {
            ("model", Some(id)) => vec![Action::Send(Cmd::SetModel(id.to_string()))],
            ("provider", Some(name)) => vec![Action::Send(Cmd::SetProvider(name.to_string()))],
            ("effort", Some(level)) => vec![Action::Send(Cmd::SetEffort(
                (level != "default").then(|| level.to_string()),
            ))],
            ("model", None) => {
                if self.provider == "no provider" {
                    self.items.push(Item::Error(
                        "No provider yet. Run /provider to choose one.".into(),
                    ));
                    return Vec::new();
                }
                // Cache from connect/provider prefetch opens instantly; still refresh.
                if self.models.is_empty() {
                    self.modal = Some(Modal::picker(PickKind::Model, Vec::new(), true));
                } else {
                    self.modal = Some(Modal::picker(PickKind::Model, self.models.clone(), false));
                }
                vec![Action::Send(Cmd::ListModels)]
            }
            ("provider", None) => {
                vec![Action::Send(Cmd::SwitchProvider)]
            }
            _ => {
                if self.provider == "no provider" {
                    self.items.push(Item::Error(
                        "No provider yet. Run /provider to choose one.".into(),
                    ));
                    return Vec::new();
                }
                self.modal = Some(Modal::picker(PickKind::Effort, Vec::new(), true));
                vec![Action::Send(Cmd::ListEfforts)]
            }
        }
    }
}

pub fn command_about(name: &str) -> &'static str {
    match name {
        "/ask" => "read-only answers",
        "/plan" => "read-only planning",
        "/build" => "edit files and run commands, with approval",
        "/model" => "pick or set the model",
        "/provider" => "switch connected provider",
        "/effort" => "reasoning effort for this model",
        "/connect" => "choose provider and add its API key",
        "/connections" => "list accounts and key sources",
        "/init" => "create .devcode.json for this project",
        "/rollback" => "undo the latest run (or step N and later)",
        "/thinking" => "show or hide model thinking",
        "/ps" => "list background processes",
        "/stop" => "stop a background process",
        "/tools" => "local tool inventory and network policy",
        "/status" => "model, context, tokens, branch and folder",
        "/theme" => "choose a session color palette",
        "/statusline" => "choose what the status line shows",
        "/usage" => "token breakdown, overhead, pricing and budget",
        "/diff" => "view the current workspace diff",
        "/fork" => "branch this session or a saved conversation",
        "/tree" => "view conversation branches and switch between them",
        "/rewind" => "rewind to an earlier prompt (double-Esc)",
        "/export" => "write a redacted conversation export",
        "/tasks" => "view or update structured tasks",
        "/vim" => "toggle optional Vim composer keybindings",
        "/clear" => "start a new conversation",
        "/compact" => "compact conversation history now",
        "/resume" => "continue a saved conversation",
        "/help" => "keys and commands",
        "/exit" => "quit",
        _ => "",
    }
}

/// Slash commands that open a modal or flip mode silently rather than logging a command block.
pub(super) fn is_transient_slash(rest: &str) -> bool {
    let mut words = rest.split_whitespace();
    let name = words.next().unwrap_or("");
    let has_arg = words.next().is_some();
    match name {
        "ask" | "plan" | "build" | "help" | "?" | "rollback" => true,
        "model" | "provider" | "effort" | "connect" | "theme" | "statusline" | "resume"
        | "continue" => !has_arg,
        "tree" | "rewind" | "vim" => true,
        _ => false,
    }
}

pub(super) fn takes_argument(name: &str) -> bool {
    matches!(
        name,
        "/stop"
            | "/rollback"
            | "/init"
            | "/statusline"
            | "/tasks"
            | "/fork"
            | "/rewind"
            | "/export"
    )
}

pub fn slash_command_items() -> &'static [&'static str] {
    &[
        "/ask",
        "/plan",
        "/build",
        "/model",
        "/provider",
        "/effort",
        "/connect",
        "/connections",
        "/init",
        "/rollback",
        "/thinking",
        "/ps",
        "/stop",
        "/tools",
        "/status",
        "/statusline",
        "/theme",
        "/tasks",
        "/clear",
        "/compact",
        "/resume",
        "/help",
        "/exit",
        "/usage",
        "/diff",
        "/fork",
        "/tree",
        "/rewind",
        "/export",
        "/vim",
    ]
}

/// `.devcode.json` for a provider preset, or None for an unknown name.
pub fn init_template(provider: &str, test_command: Option<&str>) -> Option<String> {
    let preset = crate::config::preset(provider)?;
    let (connector, base_url, model) = (preset.name, preset.base_url, preset.default_model);
    let mut value = serde_json::json!({
        "provider": {
            "kind": preset.kind.as_str(),
            "base_url": base_url,
            "connector": connector,
            "api_key_env": preset.api_key_env,
            "model": model,
            // 0: resolve the window from provider metadata / the built-in catalog.
            "context_window": 0
        }
    });
    if let Some(cmd) = test_command {
        value["verification"] = serde_json::json!({ "test_command": cmd });
    }
    serde_json::to_string_pretty(&value).ok().map(|s| s + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{ExitReason, ProgressEvent};
    use crate::tui::app::tests::{app, key, type_str};
    use crate::tui::app::Status;
    use crate::tui::worker::Ev;
    use crossterm::event::KeyCode;

    #[test]
    fn profile_slash_commands_switch_profile() {
        let mut a = app();
        type_str(&mut a, "/plan");
        let actions = a.on_key(key(KeyCode::Enter));
        assert_eq!(a.profile, Profile::Plan);
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::SetProfile(Profile::Plan))]
        ));
    }

    #[test]
    fn rollback_asks_first() {
        let mut a = app();
        type_str(&mut a, "/rollback");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(
            a.modal,
            Some(Modal::ConfirmRollback { step: None })
        ));
        assert!(matches!(
            &a.on_key(key(KeyCode::Char('y')))[..],
            [Action::Send(Cmd::Rollback(None))]
        ));
    }

    #[test]
    fn rollback_rejects_an_invalid_step() {
        let mut a = app();
        type_str(&mut a, "/rollback 2a");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(a.modal.is_none());
        assert!(matches!(a.items.last(), Some(Item::Error(e)) if e.contains("2a")));
        type_str(&mut a, "/rollback 2");
        a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            a.modal,
            Some(Modal::ConfirmRollback { step: Some(2) })
        ));
    }

    #[test]
    fn provider_and_effort_commands() {
        let mut a = app();
        type_str(&mut a, "/provider gemini");
        assert!(
            matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Send(Cmd::SetProvider(p))] if p == "gemini")
        );
        type_str(&mut a, "/effort high");
        assert!(
            matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Send(Cmd::SetEffort(Some(l)))] if l == "high")
        );
        type_str(&mut a, "/effort default");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::SetEffort(None))]
        ));
        type_str(&mut a, "/provider");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::SwitchProvider)]
        ));
        a.on_event(Ev::Connections(vec![
            "● nim  stored · active".into(),
            "○ gemini  stored".into(),
        ]));
        a.on_key(key(KeyCode::Down));
        assert!(
            matches!(&a.on_key(key(KeyCode::Enter))[..], [Action::Send(Cmd::SetProvider(p))] if p == "gemini")
        );
    }

    #[test]
    fn model_picker_needs_a_provider() {
        let mut a = App::new(Profile::Build, "no provider".into(), None);
        type_str(&mut a, "/model");
        assert!(a.on_key(key(KeyCode::Enter)).is_empty());
        assert!(a.modal.is_none());
    }

    #[test]
    fn init_template_is_valid_config() {
        let json = init_template("gemini", Some("cargo test")).unwrap();
        let parsed = crate::parse_config(&json).expect("template must parse");
        assert_eq!(
            parsed.provider.as_ref().unwrap().connector.as_deref(),
            Some("gemini")
        );
        assert_eq!(
            parsed.provider.unwrap().context_window,
            0,
            "a new config defers the window to the model catalog"
        );
        assert!(init_template("nope", None).is_none());
    }

    #[test]
    fn ps_and_stop_work_while_a_run_is_going() {
        let mut a = app();
        a.status = Status::Working { step: 2 };
        type_str(&mut a, "/ps");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Processes]
        ));
        type_str(&mut a, "/stop proc-1");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::StopProcess(id)] if id == "proc-1"
        ));
    }

    #[test]
    fn thinking_command_toggles_reasoning_visibility() {
        let mut a = app();
        assert!(!a.show_thinking);
        type_str(&mut a, "/thinking");
        a.on_key(key(KeyCode::Enter));
        assert!(a.show_thinking);
        type_str(&mut a, "/thinking");
        a.on_key(key(KeyCode::Enter));
        assert!(!a.show_thinking);
    }

    #[test]
    fn modal_slash_commands_do_not_leave_orphans_on_cancel() {
        let mut a = app();
        a.items.clear();
        for cmd in [
            "/provider",
            "/connect",
            "/model",
            "/statusline",
            "/help",
            "/build",
        ] {
            type_str(&mut a, cmd);
            a.on_key(key(KeyCode::Enter));
            if a.modal.is_some() {
                a.on_key(key(KeyCode::Esc));
            }
        }
        assert!(
            a.items.is_empty(),
            "cancelled modal/mode slash commands should not clutter transcript: {:?}",
            a.items
        );
    }

    #[test]
    fn tools_command_requests_local_inventory() {
        let mut a = app();
        type_str(&mut a, "/tools");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&actions[..], [Action::Send(Cmd::Prompt { text: p, .. })] if p == "/tools")
        );
    }

    #[test]
    fn compact_slash_command_dispatches_and_reports() {
        let mut a = app();
        a.context_window = Some(100_000);
        type_str(&mut a, "/compact");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::Compact)]));
        a.on_event(Ev::Compacted {
            summary: "Compacted conversation: 8 -> 2 messages".into(),
            estimated_tokens: 1_500,
        });
        assert_eq!(a.context_used, 1_500);
        assert!(a.context_estimated);
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Info(t) if t.contains("8 -> 2 messages"))));
    }

    #[test]
    fn diff_slash_command_dispatches_to_worker() {
        let mut a = app();
        type_str(&mut a, "/diff");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::Diff)]
        ));
    }

    #[test]
    fn export_and_fork_commands_dispatch_the_backend_requests() {
        let mut a = app();
        type_str(&mut a, "/export /tmp/a transcript.json");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::Export(path))] if path == "/tmp/a transcript.json"
        ));
        type_str(&mut a, "/fork saved-id");
        assert!(matches!(
            &a.on_key(key(KeyCode::Enter))[..],
            [Action::Send(Cmd::Fork(id))] if id == "saved-id"
        ));
    }

    #[test]
    fn tasks_slash_command_dispatches() {
        let mut a = app();
        type_str(&mut a, "/tasks add fix bug");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::Tasks(Some(arg)))] if arg == "add fix bug"
        ));
    }

    #[test]
    fn usage_command_dispatches_and_budget_exceeded_reports() {
        use crate::agent::{LoopResult, RequestUsage, Usage, UsageTotals};
        let mut a = app();
        type_str(&mut a, "/usage");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::Usage)]));

        let mut totals = UsageTotals::default();
        let req = RequestUsage {
            model: None,
            first_output_ms: None,
            stream_callback_us: None,
            usage: Usage {
                input_tokens: 1_000,
                output_tokens: 200,
                cached_input_tokens: Some(400),
                cache_write_tokens: None,
                reasoning_tokens: Some(50),
                reported: true,
            },
            estimated_input_tokens: 950,
            estimated_output_tokens: 180,
            overhead: Default::default(),
            cost_pico_usd: Some(2_500_000_000),
            provider_reported: true,
        };
        totals.record_request(&req);
        a.on_event(Ev::Progress(ProgressEvent::UsageDetail(Box::new(
            req.clone(),
        ))));
        assert_eq!(a.last_request_usage.as_ref(), Some(&req));

        a.on_event(Ev::Done(Box::new(LoopResult {
            exit_reason: ExitReason::BudgetExceeded,
            steps: 1,
            total_input_tokens: 1_000,
            total_output_tokens: 200,
            usage: totals,
            last_request_usage: Some(req),
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: None,
            verification: None,
            verification_outcome: crate::agent::VerificationOutcome::NotApplicable,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        })));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Error(e) if e.contains("budget exceeded"))));
    }
}
