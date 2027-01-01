mod export;
mod history;
mod provider;

use crate::agent::factory::{build_model, configured_model, UnavailableModel};
use crate::{
    agent, approval, auth, auth_cli, cli, config, conversation, credentials, discipline, guard,
    manifest, model_catalog, resolve_config, settings, state, tools, Cli, Command, Config,
    DevCodeError, Profile,
};
use history::saved_turns_for;
pub use history::{CompactionReport, RewindMode, RewindOutcome, RewindPoint};

/// `DEVCODE_STREAM` gate. `0`, `false`, `off`, and `no` (any case) disable streaming.
/// Unset and every other value leave it on. Callers pass the variable's value;
/// this does not read the process environment.
pub fn stream_enabled(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    !matches!(
        value.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

pub struct Session {
    pub profile: Profile,
    config: Config,
    /// Trusted pre-step verification baseline; preserved if the agent edits `.devcode.json`.
    trusted_verification: config::VerificationConfig,
    root: std::path::PathBuf,
    tools: agent::ToolRegistry,
    model: std::sync::OnceLock<Result<Box<dyn agent::Model>, UnavailableModel>>,
    pub trace: bool,
    pub skip_tests: bool,
    pub progress: Option<agent::ProgressSink>,
    pub cancel: agent::CancelToken,
    pub(crate) history: Vec<agent::Message>,
    /// Uncompacted conversation history (persisted to archive when compaction runs).
    full_history: Vec<agent::Message>,
    usage: agent::UsageTotals,
    last_request_usage: Option<agent::RequestUsage>,
    /// Messages typed during a run; the loop reads them at its next step.
    pub steer: agent::SteerInbox,
    conversation: String,
    title: String,
    /// UI-only tool outcomes, kept outside model messages and context.
    tool_results: Vec<conversation::SavedToolResult>,
    /// Parent conversation id when forked, plus 0-based turn count at the branch point.
    parent_id: Option<String>,
    branched_at_turn: Option<usize>,
    /// Aligned per-user-turn snapshots (message index, manifest checkpoint, pre-turn tasks).
    turn_snapshots: Vec<TurnSnapshot>,
    cleanup_error: Option<String>,
}

#[derive(Debug, Clone)]
struct TurnSnapshot {
    msg_index: usize,
    checkpoint: Option<(String, usize)>,
    tasks: Option<discipline::TaskList>,
}

impl Session {
    pub fn new(
        root: std::path::PathBuf,
        config: Config,
        profile: Profile,
        model: Box<dyn agent::Model>,
        tools: agent::ToolRegistry,
    ) -> Self {
        let mut session = Self::deferred(root, config, profile, tools);
        session.model = Ok(model).into();
        session
    }

    fn deferred(
        root: std::path::PathBuf,
        config: Config,
        profile: Profile,
        tools: agent::ToolRegistry,
    ) -> Self {
        if let Some(context) = &tools.context {
            let mut ctx = context.lock().unwrap_or_else(|e| e.into_inner());
            ctx.processes.approved = credentials::config_dir()
                .ok()
                .and_then(|dir| settings::approved_processes(&dir, &ctx.root))
                .unwrap_or_default();
        }
        let cancel = tools.cancel_token().unwrap_or_default();
        let trusted_verification = config.verification.clone();
        Self {
            profile,
            config,
            trusted_verification,
            root,
            tools,
            model: Default::default(),
            trace: false,
            skip_tests: false,
            progress: None,
            cancel,
            history: Vec::new(),
            full_history: Vec::new(),
            usage: agent::UsageTotals::default(),
            last_request_usage: None,
            steer: Default::default(),
            conversation: conversation::new_id(),
            title: String::new(),
            tool_results: Vec::new(),
            parent_id: None,
            branched_at_turn: None,
            turn_snapshots: Vec::new(),
            cleanup_error: None,
        }
    }
    pub fn prompt(&mut self, prompt: &str) -> Result<agent::LoopResult, DevCodeError> {
        self.prompt_with_images(prompt, Vec::new())
    }

    pub fn prompt_with_images(
        &mut self,
        prompt: &str,
        images: Vec<agent::ImageAttachment>,
    ) -> Result<agent::LoopResult, DevCodeError> {
        let resolved = self.resolved_model();
        if !images.is_empty()
            && resolved.as_ref().is_some_and(|m| {
                m.capabilities.multimodal == model_catalog::SupportState::Unsupported
            })
        {
            let model_name = self
                .config
                .provider
                .as_ref()
                .map(|p| p.model.as_str())
                .filter(|m| !m.is_empty())
                .unwrap_or("current model");
            return Err(DevCodeError::Config(format!(
                "model '{model_name}' does not support image attachments"
            )));
        }
        let checkpoint = self.current_manifest_checkpoint();
        let initial_tasks = self.tasks();
        let prev_len = self.history.len();
        let prev_full_len = self.full_history().len();
        let turn_boundaries: agent::TurnBoundaryRecorder = Default::default();
        let pricing = resolved
            .as_ref()
            .and_then(|m| m.pricing.clone())
            .or_else(|| {
                self.config
                    .provider
                    .as_ref()
                    .and_then(|p| p.pricing.clone())
            });
        let collected = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        // A failed run returns no result, so its completed requests are counted here.
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let progress = Some({
            let sink = self.progress.clone();
            let collected = collected.clone();
            let requests = requests.clone();
            agent::ProgressSink(std::sync::Arc::new(move |event| {
                if let agent::ProgressEvent::UsageDetail(usage) = &event {
                    if let Ok(mut requests) = requests.lock() {
                        requests.push((**usage).clone());
                    }
                }
                if let agent::ProgressEvent::ToolResult {
                    name,
                    ok,
                    preview,
                    diff,
                } = &event
                {
                    if let Ok(mut results) = collected.lock() {
                        results.push(conversation::SavedToolResult {
                            name: name.clone(),
                            ok: *ok,
                            preview: preview.clone(),
                            diff: diff.clone(),
                        });
                    }
                }
                if let Some(sink) = &sink {
                    (sink.0)(event);
                }
            }))
        });
        let limits = agent::LoopLimits {
            history: self.history.clone(),
            // Catalog-aware window (config, provider metadata, built-in table, or fallback),
            // not the raw preset value: a 32k default was compacting every few steps.
            context_window: resolved.as_ref().map(|m| m.context_window),
            max_output_tokens: resolved.as_ref().map(|m| m.max_output_tokens),
            trace: self.trace,
            skip_tests: self.skip_tests,
            progress,
            stream: self.progress.is_some()
                && stream_enabled(std::env::var("DEVCODE_STREAM").ok().as_deref()),
            cancel: Some(self.cancel.clone()),
            steer: Some(self.steer.clone()),
            conversation_id: Some(self.conversation.clone()),
            budget: self.config.budget.clone(),
            pricing,
            initial_usage: self.usage.clone(),
            initial_images: images.clone(),
            turn_boundaries: Some(turn_boundaries.clone()),
            ..Default::default()
        };
        let mut active_config = self.config.clone();
        active_config.verification = self.trusted_verification.clone();
        let local = UnavailableModel("local tool inventory".into());
        let mut rejected = false;
        let result = agent::run_agent_with_config(
            self.profile,
            if agent::capabilities::requested(prompt) {
                &local
            } else {
                self.model()
            },
            &self.tools,
            prompt,
            &limits,
            &self.root,
            &active_config,
        )
        .map_err(|e| {
            rejected = matches!(
                e,
                agent::ModelError::Http {
                    status: 400 | 413 | 415 | 422,
                    ..
                }
            );
            DevCodeError::Config(e.to_string())
        });
        let mut compacted_in_run = false;
        match &result {
            Ok(run) => {
                self.usage.merge(&run.usage);
                if let Some(last) = &run.last_request_usage {
                    self.last_request_usage = Some(last.clone());
                }
                if let Some(full) = &run.full_messages {
                    compacted_in_run = true;
                    if self.full_history.is_empty() {
                        self.full_history = full.clone();
                    } else if full.len() >= prev_len {
                        self.full_history.extend_from_slice(&full[prev_len..]);
                    }
                } else if !self.full_history.is_empty() {
                    if run.messages.len() >= prev_len {
                        self.full_history
                            .extend_from_slice(&run.messages[prev_len..]);
                    }
                } else {
                    self.full_history = run.messages.clone();
                }
                self.history = run.messages.clone();
            }
            Err(e) => {
                if let Ok(mut requests) = requests.lock() {
                    for usage in requests.drain(..) {
                        self.usage.record_request(&usage);
                        self.last_request_usage = Some(usage);
                    }
                }
                // The run's own messages are lost with the error; keep the request and the
                // failure so the next turn ("continue") still knows what was asked.
                let user_msg = agent::Message::user_with_images(prompt, images.clone());
                let err_msg = agent::Message::assistant(
                    format!(
                        "(This turn stopped early: {e}. Changes made before the stop are still on disk.)"
                    ),
                    Vec::new(),
                );
                self.history.push(user_msg.clone());
                self.history.push(err_msg.clone());
                if !self.full_history.is_empty() {
                    self.full_history.push(user_msg);
                    self.full_history.push(err_msg);
                } else {
                    self.full_history = self.history.clone();
                }
                // Each request sends the saved images again, so a rejected one would fail them all.
                if rejected {
                    for message in self.history.iter_mut().chain(&mut self.full_history) {
                        let count = std::mem::take(&mut message.images).len();
                        if count > 0 {
                            message.content = format!(
                                "{}\n[{count} image(s) omitted: the provider rejected the request]",
                                message.content
                            )
                            .trim_start()
                            .to_string();
                        }
                    }
                }
            }
        }
        if result.is_ok() {
            if let Ok(mut results) = collected.lock() {
                self.tool_results.extend(std::mem::take(&mut *results));
            }
            self.add_missing_tool_results();
        }
        agent::loop_runner::close_dangling_tool_calls(&mut self.history);
        agent::loop_runner::close_dangling_tool_calls(&mut self.full_history);
        if self.title.is_empty() {
            self.title = if prompt.trim().is_empty() && !images.is_empty() {
                "Image prompt".into()
            } else {
                conversation::title_for(prompt)
            };
        }
        // Saving is best effort: a full disk must not fail the turn that already ran.
        if result.is_ok() {
            if let Ok(boundaries) = turn_boundaries.lock() {
                for b in boundaries.iter() {
                    let offset = b.msg_index.saturating_sub(prev_len);
                    self.turn_snapshots.push(TurnSnapshot {
                        msg_index: prev_full_len + offset,
                        checkpoint: b.checkpoint.clone(),
                        tasks: b.tasks.clone(),
                    });
                }
            }
        } else {
            self.turn_snapshots.push(TurnSnapshot {
                msg_index: prev_full_len,
                checkpoint,
                tasks: Some(initial_tasks),
            });
        }
        let tasks = self.tasks();
        let _ = self.save_current(&tasks);
        if compacted_in_run || conversation::archive_path(&self.root, &self.conversation).exists() {
            let full = self.full_history();
            let archive_turns = saved_turns_for(&self.turn_snapshots, full, full);
            let _ = conversation::save_archive_with_turns(
                &self.root,
                &self.conversation,
                full,
                &self.tool_results,
                &archive_turns,
            );
        }
        result
    }

    pub fn usage(&self) -> &agent::UsageTotals {
        &self.usage
    }

    pub fn last_request_usage(&self) -> Option<&agent::RequestUsage> {
        self.last_request_usage.as_ref()
    }

    pub fn usage_lines(&self) -> Vec<String> {
        let u = &self.usage;
        let mut lines = Vec::new();
        let reported = format!(
            "session     {} in / {} out reported ({} reported req, {} total req)",
            u.input_tokens, u.output_tokens, u.reported_requests, u.requests
        );
        lines.push(reported);
        if u.unreported_requests > 0 {
            lines.push(format!(
                "unreported  {} req without provider usage (~{} in / ~{} out est.)",
                u.unreported_requests, u.estimated_input_tokens, u.estimated_output_tokens
            ));
        }
        let mut details = Vec::new();
        if u.cached_input_reported_requests > 0 || u.cached_input_tokens > 0 {
            details.push(format!("{} cached", u.cached_input_tokens));
        }
        if u.cache_write_reported_requests > 0 || u.cache_write_tokens > 0 {
            details.push(format!("{} cache write", u.cache_write_tokens));
        }
        if u.reasoning_reported_requests > 0 || u.reasoning_tokens > 0 {
            details.push(format!("{} reasoning", u.reasoning_tokens));
        }
        if u.retries > 0 {
            details.push(format!("{} retries", u.retries));
        }
        if u.compactions > 0 {
            details.push(format!("{} compactions", u.compactions));
        }
        if !details.is_empty() {
            lines.push(format!("breakdown   {}", details.join(" · ")));
        }
        lines.push(format!("cost        {}", u.format_cost()));
        if let Some(last) = &self.last_request_usage {
            if let Some(model) = &last.model {
                lines.push(format!("last model  {model}"));
            }
            if let Some(first) = last.first_output_ms {
                lines.push(format!(
                    "stream      first output {first} ms · callbacks {} us",
                    last.stream_callback_us.unwrap_or(0)
                ));
            }
            let last_toks = if last.provider_reported {
                format!(
                    "{} in / {} out (reported)",
                    last.usage.input_tokens, last.usage.output_tokens
                )
            } else {
                format!(
                    "~{} in / ~{} out (est., unreported)",
                    last.estimated_input_tokens, last.estimated_output_tokens
                )
            };
            lines.push(format!(
                "last req    {last_toks} · overhead ~{} sys / ~{} tools / ~{} msgs",
                last.overhead.system_prompt_tokens,
                last.overhead.tool_schema_tokens,
                last.overhead.message_tokens
            ));
        }
        let b = &self.config.budget;
        if !b.is_empty() {
            let mut bparts = Vec::new();
            if let Some(t) = b.max_total_tokens {
                bparts.push(format!("total <= {t}"));
            }
            if let Some(i) = b.max_input_tokens {
                bparts.push(format!("in <= {i}"));
            }
            if let Some(o) = b.max_output_tokens {
                bparts.push(format!("out <= {o}"));
            }
            if let Some(m) = b.max_cost_usd_micros {
                bparts.push(format!(
                    "cost <= {}",
                    model_catalog::format_usd_pico((m as u128) * 1_000_000)
                ));
            }
            lines.push(format!("budget      {}", bparts.join(" · ")));
        }
        lines
    }

    pub fn format_usage(&self) -> String {
        self.usage_lines().join("\n")
    }

    /// Full uncompacted conversation history (recovers turns dropped by compaction).
    pub fn full_history(&self) -> &[agent::Message] {
        if self.full_history.is_empty() {
            &self.history
        } else {
            &self.full_history
        }
    }

    pub fn tasks(&self) -> discipline::TaskList {
        self.tools
            .task_tracker()
            .map(|t| t.snapshot())
            .unwrap_or_default()
    }

    fn task_tracker(&self) -> Result<discipline::TaskTracker, DevCodeError> {
        self.tools
            .task_tracker()
            .ok_or_else(|| DevCodeError::Config("task tracker unavailable for this session".into()))
    }

    /// Adds or replaces a task from user steering (`/tasks add ...`) and saves it if started.
    pub fn add_task(&mut self, item: discipline::TaskItem) -> Result<(), DevCodeError> {
        let tracker = self.task_tracker()?;
        tracker.upsert(item);
        self.persist_tasks();
        Ok(())
    }

    pub fn set_task_status(
        &mut self,
        id: &str,
        status: discipline::TaskStatus,
        note: Option<String>,
    ) -> Result<(), DevCodeError> {
        let tracker = self.task_tracker()?;
        if !tracker.set_status(id, status, note) {
            return Err(DevCodeError::Config(format!("unknown task id '{id}'")));
        }
        self.persist_tasks();
        Ok(())
    }

    pub fn remove_task(&mut self, id: &str) -> Result<(), DevCodeError> {
        let tracker = self.task_tracker()?;
        if !tracker.remove(id) {
            return Err(DevCodeError::Config(format!("unknown task id '{id}'")));
        }
        self.persist_tasks();
        Ok(())
    }

    fn save_current(&self, tasks: &discipline::TaskList) -> std::io::Result<()> {
        let turns = saved_turns_for(&self.turn_snapshots, &self.history, self.full_history());
        conversation::save_record(
            &self.root,
            &conversation::SaveRecord {
                id: &self.conversation,
                title: &self.title,
                messages: &self.history,
                tasks,
                tool_results: &self.tool_results,
                parent_id: self.parent_id.as_deref(),
                branched_at_turn: self.branched_at_turn,
                turn_boundaries: &turns,
            },
            false,
        )
    }

    fn persist_tasks(&self) {
        if !self.history.is_empty() || !self.title.is_empty() {
            let _ = self.save_current(&self.tasks());
        }
    }

    pub fn diff(&self) -> Result<String, DevCodeError> {
        let state = agent::session::session_state(&self.tools)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        Ok(state.diff())
    }

    /// Startup note for an old in-tree `.devcode/` directory (S2). Reported, never deleted.
    pub fn legacy_state_note(&self) -> Option<String> {
        state::legacy_state_note(&self.root, &state::dir(&self.root))
    }

    /// Why the cleanup of old state stopped at startup.
    pub fn cleanup_error(&self) -> Option<&str> {
        self.cleanup_error.as_deref()
    }

    pub fn statusline(&self) -> Option<Vec<String>> {
        let dir = credentials::config_dir().ok()?;
        settings::load_user_settings(&dir).ok()?.statusline
    }

    pub fn save_statusline(&self, items: Vec<String>) -> Result<(), DevCodeError> {
        let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
        let mut user =
            settings::load_user_settings(&dir).map_err(|e| DevCodeError::Config(e.to_string()))?;
        user.statusline = Some(items);
        settings::save_user_settings(&dir, &user).map_err(|e| DevCodeError::Config(e.to_string()))
    }

    pub fn vim_mode(&self) -> bool {
        credentials::config_dir()
            .ok()
            .and_then(|dir| settings::load_user_settings(&dir).ok())
            .is_some_and(|s| s.vim_mode)
    }

    pub fn save_vim_mode(&self, enabled: bool) -> Result<(), DevCodeError> {
        let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
        settings::set_vim_mode(&dir, enabled).map_err(|e| DevCodeError::Config(e.to_string()))
    }
    /// Use the session's guarded tools without adding a turn to model history.
    pub(crate) fn shell(&self, command: &str) -> Result<String, String> {
        if !self.profile.is_tool_allowed("run_command") {
            return Err("shell commands require build mode".into());
        }
        let context = self.tools.context.as_ref().ok_or("shell unavailable")?;
        {
            let mut context = context.lock().map_err(|e| e.to_string())?;
            context.sandbox = self.config.sandbox.clone();
            context.test_command = self.config.verification.test_command.clone();
        }
        let clean = |text: String| {
            self.model()
                .redact_sensitive(&text)
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                .collect::<String>()
        };
        self.tools
            .execute(&agent::ToolCall {
                id: "local-shell".into(),
                name: "run_command".into(),
                thought_signature: None,
                arguments: serde_json::json!({"command":command}).to_string(),
            })
            .map(clean)
            .map_err(clean)
    }

    /// Handle the TUI uses for /ps and /stop while a run works.
    pub(crate) fn process_control(&self) -> Option<tools::managed::ProcessControl> {
        self.tools.process_control()
    }

    pub fn processes(&self) -> Vec<String> {
        self.tools
            .with_processes(|processes, _| processes.list())
            .unwrap_or_default()
    }

    pub fn running_processes(&self) -> usize {
        self.tools
            .with_processes(|processes, _| processes.running_count())
            .unwrap_or(0)
    }

    pub fn stop_process(&self, id: &str) -> Result<String, String> {
        self.tools
            .with_processes(|processes, log| tools::managed::stop(processes, id, log, None))
            .unwrap_or_else(|| Err("no managed processes in this session".into()))
    }

    pub fn connections(&self) -> Result<Vec<String>, DevCodeError> {
        let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
        credentials::ensure_outside_workspace(&self.root, &dir)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let entries = credentials::load(&dir).map_err(|e| DevCodeError::Config(e.to_string()))?;
        let settings = crate::settings::load_user_settings(&dir)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let connector = self
            .config
            .provider
            .as_ref()
            .and_then(|p| p.connector.as_deref());
        let active_buf = connector
            .map(|c| credentials::selected_key(settings.active_slot.as_deref(), c).to_owned());
        let active = active_buf.as_deref().or(settings.active_slot.as_deref());
        let oauth_slots = auth::stored_oauth_slots(&dir);
        Ok(credentials::account_lines_with_oauth_slots(
            &entries,
            active,
            &oauth_slots,
        ))
    }
    pub fn connect(&mut self, name: Option<&str>) -> Result<(), DevCodeError> {
        use std::io::IsTerminal;
        self.connect_with(name, std::io::stdin().is_terminal(), || {
            guard::tty::read_secret().map_err(|e| DevCodeError::Config(e.to_string()))
        })
    }
    pub fn connect_with<F>(
        &mut self,
        name: Option<&str>,
        is_tty: bool,
        read: F,
    ) -> Result<(), DevCodeError>
    where
        F: FnOnce() -> Result<String, DevCodeError>,
    {
        let mut provider = self.config.provider.clone().ok_or_else(|| {
            DevCodeError::Config("provider.model is missing from configuration".into())
        })?;
        if provider.model.trim().is_empty() {
            return Err(DevCodeError::Config(
                "provider.model is missing from configuration".into(),
            ));
        }
        if !is_tty {
            return Err(DevCodeError::Config(
                "/connect requires a TTY for hidden input".into(),
            ));
        }
        let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
        credentials::ensure_outside_workspace(&self.root, &dir)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let name = match name {
            Some(n) => n.to_owned(),
            None => {
                let connector = provider
                    .connector
                    .clone()
                    .ok_or_else(|| DevCodeError::Config("connector name required".into()))?;
                credentials::selected_slot_name(&dir, &connector)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?
            }
        };
        credentials::ensure_api_key_slot_allowed(&name).map_err(DevCodeError::Config)?;
        let named_slot = credentials::parse_slot(&name).is_some();
        let connector = credentials::connector_of(&name).to_owned();
        let key = read()?;
        if key.is_empty() {
            return Err(DevCodeError::Config("API key cannot be empty".into()));
        }
        credentials::set_key(&dir, &name, &key).map_err(|e| DevCodeError::Config(e.to_string()))?;
        provider.connector = Some(connector.clone());
        // Match /provider: remember this account as the user default (best-effort).
        // Slot selection follows that write so persist_provider cannot drop it.
        let _ = crate::settings::persist_provider(&dir, &provider);
        if named_slot {
            crate::settings::set_active_slot(&dir, Some(&name))
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
        } else {
            // Plain /connect saves the default slot; a selected alias for this connector would shadow it.
            let active = crate::settings::load_user_settings(&dir)
                .map_err(|e| DevCodeError::Config(e.to_string()))?
                .active_slot;
            if active
                .as_deref()
                .is_some_and(|slot| credentials::selected_key(Some(slot), &connector) != connector)
            {
                crate::settings::set_active_slot(&dir, None)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
        }
        self.model = Ok(build_model(provider.clone())?).into();
        self.config.provider = Some(provider);
        Ok(())
    }
}

/// Opens a session whose approval prompts use the given reader and writer (the TUI's channels).
/// A missing or unusable provider does not fail here; the first prompt reports it.
pub fn open_session<R, W>(
    cli: &Cli,
    prompt: approval::ApprovalPrompt<R, W>,
) -> Result<Session, DevCodeError>
where
    R: std::io::BufRead + Send + 'static,
    W: std::io::Write + Send + 'static,
{
    let root = std::env::current_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
    let cleanup_error = collect_garbage(&root);
    let config = resolve_config(&root, cli).map_err(|e| DevCodeError::Config(e.to_string()))?;
    let tools = tools::registry_with_context(tools::MutationContext::new(
        root.clone(),
        tools::new_session_id(),
        prompt,
    ));
    let mut session = Session::deferred(root, config, cli.profile, tools);
    session.trace = cli.trace;
    session.skip_tests = cli.skip_tests;
    session.cleanup_error = cleanup_error;
    Ok(session)
}

/// Removes expired state at startup. A failure does not stop the session; the frontend reports it.
fn collect_garbage(root: &std::path::Path) -> Option<String> {
    match manifest::gc(root) {
        Ok(_) | Err(manifest::ManifestError::Busy) => None,
        Err(error) => Some(format!("state cleanup stopped: {error}")),
    }
}

pub enum RunOutput {
    Rollback(manifest::RollbackReport),
    Prompt(Box<agent::LoopResult>),
    Repl(Box<Session>),
    Auth(Vec<String>),
}

pub fn run(cli: Cli) -> Result<RunOutput, DevCodeError> {
    run_with_runtime(cli, None, None)
}

/// Frontends may observe progress and share cancellation with providers and tools.
pub fn run_with_runtime(
    cli: Cli,
    progress: Option<agent::ProgressSink>,
    cancel: Option<agent::CancelToken>,
) -> Result<RunOutput, DevCodeError> {
    let root = std::env::current_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
    if cli.output == Some(cli::OutputFormat::Jsonl) {
        if cli.command.is_some() || cli.prompt.is_none() {
            return Err(DevCodeError::Config(
                "JSONL output requires a direct prompt and no subcommand".into(),
            ));
        }
        if cli.resume.as_deref() == Some("") && !cli.continue_last {
            return Err(DevCodeError::Config(
                "JSONL output requires an explicit --resume ID or --continue".into(),
            ));
        }
    }
    if let Some(Command::Recover { ref session, step }) = cli.command {
        return manifest::recover_snapshot(&root, session, step)
            .map(|path| RunOutput::Auth(vec![format!("Recovered files to {}", path.display())]))
            .map_err(|e| DevCodeError::Config(e.to_string()));
    }
    if let Some(Command::Auth { ref action }) = cli.command {
        return auth_cli::auth(&root, &cli, action).map(RunOutput::Auth);
    }
    if let Some(Command::Rollback { step }) = cli.command {
        return manifest::rollback_latest(&root, step)
            .map(RunOutput::Rollback)
            .map_err(|e| match e {
                manifest::ManifestError::ManifestNotFound { .. } => DevCodeError::NoManifest,
                other => DevCodeError::Config(other.to_string()),
            });
    }
    if let Some(Command::Gc { dry_run }) = cli.command.as_ref() {
        let report = if *dry_run {
            manifest::gc::gc_dry_run(&root)
        } else {
            manifest::gc(&root)
        }
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
        return Ok(RunOutput::Auth(vec![report.summary()]));
    }
    if let Some(error) = collect_garbage(&root) {
        eprintln!("{error}");
    }
    let config = resolve_config(&root, &cli).map_err(|e| DevCodeError::Config(e.to_string()))?;
    let mut approval_prompt = approval::terminal_prompt(cli.yes);
    if cli.output == Some(cli::OutputFormat::Jsonl) {
        approval_prompt.is_tty = false;
    }
    let mut context =
        tools::MutationContext::new(root.clone(), tools::new_session_id(), approval_prompt);
    if let Some(cancel) = cancel {
        context.cancel = cancel;
    }
    let tools = tools::registry_with_context(context);
    let mut session = Session::deferred(root, config, cli.profile, tools);
    session.trace = cli.trace;
    session.skip_tests = cli.skip_tests;
    if let Some(prompt) = &cli.prompt {
        if !agent::capabilities::requested(prompt) {
            session.model = Ok(configured_model(&session.config)?).into();
        }
    }
    session.progress = progress;
    if cli.continue_last || cli.resume.is_some() {
        // Plain mode has no picker, so a bare `--resume` takes the latest, like `--continue`.
        let id = cli.resume.as_deref().unwrap_or("");
        session.resume(id)?;
        if let Some(skipped) = session.skipped_conversations().filter(|_| id.is_empty()) {
            eprintln!("{skipped}");
        }
    }
    match cli.prompt {
        Some(prompt) => session.prompt(&prompt).map(Box::new).map(RunOutput::Prompt),
        None => Ok(RunOutput::Repl(Box::new(session))),
    }
}

#[cfg(test)]
mod stream_enabled_tests {
    #[test]
    fn interactive_startup_and_tools_do_not_initialize_provider() {
        use super::*;
        use crate::provider_from_preset;
        let root = tempfile::tempdir().unwrap();
        let mut provider = provider_from_preset("nim").unwrap();
        provider.model.clear(); // Fail locally if the provider ever gets initialized.
        let config = Config {
            provider: Some(provider),
            ..Default::default()
        };
        let mut session = Session::deferred(
            root.path().to_owned(),
            config,
            Profile::Ask,
            tools::registry(root.path().to_owned(), false),
        );
        assert!(session.startup_note().is_none());
        session.prompt("/tools").unwrap();
        assert!(session.model.get().is_none());
        assert!(session.model().list_models().is_err());
        assert!(session.startup_note().unwrap().contains("provider.model"));
    }

    #[test]
    fn local_shell_respects_permissions_timeout_and_history() {
        use super::*;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let mut config = Config::default();
        config.sandbox.timeout_seconds = Some(1);
        let prompt = approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
        let tools = tools::registry_with_context(tools::MutationContext::new(
            root.clone(),
            tools::new_session_id(),
            prompt,
        ));
        let mut session = Session::new(
            root,
            config,
            Profile::Ask,
            Box::new(agent::ScriptedModel::new(vec![])),
            tools,
        );
        assert!(session.shell("echo local").is_err());
        session.profile = Profile::Build;
        assert!(session.shell("echo local").unwrap().contains("local"));
        let protected = temp.path().join("keep");
        std::fs::write(&protected, "unchanged").unwrap();
        assert!(session.shell("rm keep").unwrap_err().contains("rejected"));
        assert!(protected.exists());
        assert!(session.shell("sleep 3").unwrap_err().contains("timed out"));
        assert!(session.full_history().is_empty());
    }

    #[test]
    fn dangling_tool_calls_get_an_answer() {
        use crate::agent::{Message, ToolCall};
        let call = |id: &str| ToolCall {
            id: id.into(),
            name: "read_file".into(),
            arguments: "{}".into(),
            thought_signature: None,
        };
        let mut messages = vec![
            Message::user("go"),
            Message::assistant("", vec![call("a"), call("b")]),
            Message::tool("ok", "a"),
        ];
        crate::agent::loop_runner::close_dangling_tool_calls(&mut messages);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[3].tool_call_id.as_deref(), Some("b"));
        crate::agent::loop_runner::close_dangling_tool_calls(&mut messages);
        assert_eq!(messages.len(), 4, "already answered calls stay as they are");
    }

    #[test]
    fn prompt_with_images_rejects_non_multimodal_model_without_mutating_history() {
        use crate::*;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let mut config = Config::default();
        config.provider = Some(config::ProviderConfig {
            kind: config::ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:9".into(),
            api_key_env: String::new(),
            connector: None,
            model: "text-only".into(),
            context_window: 32_768,
            max_rpm: None,
            extra_body: Default::default(),
            pricing: None,
            capabilities: Some(model_catalog::ModelCapabilities {
                multimodal: model_catalog::SupportState::Unsupported,
                ..Default::default()
            }),
        });
        let prompt = approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
        let tools = tools::registry_with_context(tools::MutationContext::new(
            root.clone(),
            tools::new_session_id(),
            prompt,
        ));
        let mut session = Session::new(
            root,
            config,
            Profile::Ask,
            Box::new(agent::ScriptedModel::new(vec![])),
            tools,
        );
        let err = session
            .prompt_with_images(
                "describe",
                vec![agent::ImageAttachment {
                    media_type: "image/png".into(),
                    data: "AQID".into(),
                    label: None,
                }],
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not support image attachments"), "{err}");
        assert!(session.full_history().is_empty());
    }

    #[test]
    fn a_rejected_request_drops_every_saved_image() {
        use crate::*;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let prompt = approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
        let tools = tools::registry_with_context(tools::MutationContext::new(
            root.clone(),
            tools::new_session_id(),
            prompt,
        ));
        let http = |status| {
            Err(agent::ModelError::Http {
                status,
                message: "invalid image".into(),
            })
        };
        let model = agent::ScriptedModel::new(vec![
            http(501),
            Err(agent::ModelError::Other("local".into())),
            http(400),
            http(422),
        ]);
        let mut session = Session::new(
            root,
            Config::default(),
            Profile::Ask,
            Box::new(model),
            tools,
        );
        let image = || agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "AQID".into(),
            label: None,
        };
        let images = |messages: &[agent::Message]| -> usize {
            messages.iter().map(|m| m.images.len()).sum()
        };
        session
            .prompt_with_images("describe", vec![image()])
            .unwrap_err();
        session.prompt_with_images("", vec![image()]).unwrap_err();
        assert_eq!(images(&session.history), 2);
        assert_eq!(images(&session.full_history), 2);

        // The images of the earlier prompts are in this request too.
        session.prompt("no image").unwrap_err();
        for history in [&session.history, &session.full_history] {
            let marker = "[1 image(s) omitted: the provider rejected the request]";
            assert_eq!(images(history), 0);
            assert_eq!(history[0].content, format!("describe\n{marker}"));
            assert_eq!(history[2].content, marker);
            assert_eq!(history[4].content, "no image");
        }

        session
            .prompt_with_images("again", vec![image()])
            .unwrap_err();
        assert_eq!(images(&session.history), 0);
        assert!(session.full_history[6]
            .content
            .contains("1 image(s) omitted"));
    }

    use super::stream_enabled;

    #[test]
    fn unset_and_other_values_enable_streaming() {
        assert!(stream_enabled(None));
        assert!(stream_enabled(Some("")));
        assert!(stream_enabled(Some("1")));
        assert!(stream_enabled(Some("true")));
        assert!(stream_enabled(Some("yes")));
        assert!(stream_enabled(Some("on")));
        assert!(stream_enabled(Some("false ")));
        assert!(stream_enabled(Some(" off")));
    }

    #[test]
    fn off_switches_are_case_insensitive() {
        for value in [
            "0", "false", "FALSE", "False", "off", "OFF", "no", "No", "nO",
        ] {
            assert!(!stream_enabled(Some(value)), "{value}");
        }
    }
}
