pub mod agent;
pub mod approval;
pub mod auth;
pub mod cli;
pub mod config;
pub mod conversation;
pub mod credentials;
pub mod discipline;
pub mod gate;
pub mod guard;
pub mod manifest;
pub mod model_catalog;
pub mod profile;
mod settings;
pub mod state;
pub mod tools;
pub mod tui;

pub use cli::{Cli, Command};
pub use config::{
    default_test_globs, load_config, parse_config, provider_from_preset, resolve_config,
    resolve_config_at, Config, ConfigError, SandboxConfig, VerificationConfig,
};
pub use profile::{handle_slash_command, Profile};
pub use settings::{load_user_settings, save_user_settings, UserSettings};

#[derive(Debug, PartialEq, Eq)]
pub enum DevCodeError {
    Config(String),
    NoManifest,
}
impl std::fmt::Display for DevCodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "{}", msg),
            Self::NoManifest => write!(f, "no manifest found"),
        }
    }
}
impl std::error::Error for DevCodeError {}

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
    pub progress: Option<agent::ProgressSink>,
    pub cancel: agent::CancelToken,
    /// Conversation so far, carried into the next prompt.
    history: Vec<agent::Message>,
    /// Uncompacted conversation history (persisted to archive when compaction runs).
    full_history: Vec<agent::Message>,
    /// Cumulative token, request, cache, retry, compaction, and cost accounting across turns.
    usage: agent::UsageTotals,
    /// Per-request breakdown from the most recent completed model request.
    last_request_usage: Option<agent::RequestUsage>,
    /// Messages typed during a run; the loop reads them at its next step.
    pub steer: agent::SteerInbox,
    /// Id and title under which the conversation is saved (`conversation`).
    conversation: String,
    title: String,
    /// UI-only tool outcomes, kept outside model messages and context.
    tool_results: Vec<conversation::SavedToolResult>,
    /// Parent conversation id when forked, plus 0-based turn count at the branch point.
    parent_id: Option<String>,
    branched_at_turn: Option<usize>,
    /// Aligned per-user-turn snapshots (message index, manifest checkpoint, pre-turn tasks).
    turn_snapshots: Vec<TurnSnapshot>,
}

#[derive(Debug, Clone)]
struct TurnSnapshot {
    msg_index: usize,
    checkpoint: Option<(String, usize)>,
    tasks: Option<discipline::TaskList>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindMode {
    ConversationOnly,
    ConversationAndFiles,
    Fork,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPoint {
    pub turn: usize,
    pub prompt: String,
    pub images: Vec<agent::ImageAttachment>,
    pub has_file_edits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindOutcome {
    pub prompt: String,
    pub images: Vec<agent::ImageAttachment>,
    pub messages: Vec<agent::Message>,
    pub tool_results: Vec<conversation::SavedToolResult>,
    pub rolled_back_files: usize,
    pub forked_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionReport {
    pub compacted: bool,
    pub before_messages: usize,
    pub after_messages: usize,
    pub before_tokens: u64,
    pub after_tokens: u64,
    pub archive_path: Option<std::path::PathBuf>,
}

/// A turn cut short (cancel, step limit) can end on tool calls without results, which providers
/// reject on the next request. Answer each one so the conversation stays valid.
fn close_dangling_tool_calls(messages: &mut Vec<agent::Message>) {
    let Some(last_call) = messages
        .iter()
        .rposition(|m| m.role == agent::Role::Assistant && !m.tool_calls.is_empty())
    else {
        return;
    };
    let answered: std::collections::HashSet<String> = messages[last_call + 1..]
        .iter()
        .filter_map(|m| m.tool_call_id.clone())
        .collect();
    let missing: Vec<String> = messages[last_call]
        .tool_calls
        .iter()
        .map(|call| call.id.clone())
        .filter(|id| !answered.contains(id))
        .collect();
    for id in missing {
        messages.push(agent::Message::tool(
            "Error: not run (the turn stopped)",
            id,
        ));
    }
}

fn is_internal_loop_nudge(message: &agent::Message) -> bool {
    message.content.starts_with("Format error: ")
        || message.content.starts_with("Verification blocked: ")
        || message
            .content
            .starts_with("Unfinished required tasks remain:\n")
        || message.content
            == "Workspace changed since the test command ran. Run the test command again."
}

fn saved_turns_for(
    snapshots: &[TurnSnapshot],
    target_messages: &[agent::Message],
    full_messages: &[agent::Message],
) -> Vec<conversation::SavedTurn> {
    if target_messages.len() == full_messages.len() {
        return snapshots
            .iter()
            .filter(|s| s.msg_index < target_messages.len())
            .map(|s| conversation::SavedTurn {
                msg_index: s.msg_index,
                checkpoint: s.checkpoint.clone(),
                tasks: s.tasks.clone(),
            })
            .collect();
    }
    let mut cursor = 0usize;
    let mut out = Vec::new();
    for s in snapshots {
        let Some(orig) = full_messages.get(s.msg_index) else {
            continue;
        };
        if let Some(rel) = target_messages[cursor..].iter().position(|m| {
            m.role == agent::Role::User
                && m.tool_call_id.is_none()
                && m.content == orig.content
                && m.images == orig.images
        }) {
            let mapped = cursor + rel;
            cursor = mapped + 1;
            out.push(conversation::SavedTurn {
                msg_index: mapped,
                checkpoint: s.checkpoint.clone(),
                tasks: s.tasks.clone(),
            });
        }
    }
    out
}

fn replay_tasks_from_messages(messages: &[agent::Message]) -> discipline::TaskList {
    let mut list = discipline::TaskList::default();
    let mut ok_ids = std::collections::HashSet::new();
    for message in messages {
        if message.role == agent::Role::Tool {
            if let Some(id) = &message.tool_call_id {
                if message.content.starts_with("Tasks updated")
                    || message.content.starts_with("Task list cleared")
                {
                    ok_ids.insert(id.as_str());
                }
            }
        }
    }
    for message in messages {
        if message.role == agent::Role::Assistant {
            for call in &message.tool_calls {
                if call.name == "update_tasks" && ok_ids.contains(call.id.as_str()) {
                    let _ = list.apply_update_json(&call.arguments);
                }
            }
        }
    }
    list
}

fn recover_tool_results(messages: &[agent::Message]) -> Vec<conversation::SavedToolResult> {
    let mut names = std::collections::VecDeque::new();
    let mut results = Vec::new();
    for message in messages {
        match message.role {
            agent::Role::Assistant => {
                names.extend(message.tool_calls.iter().map(|c| c.name.clone()))
            }
            agent::Role::Tool => {
                let preview = message
                    .content
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = message.content.trim_start().to_ascii_lowercase();
                let failed = text.starts_with("error:")
                    || text.starts_with("error executing tool ")
                    || (text.starts_with("tool '") && text.contains(" disabled in '"))
                    || text.starts_with("run the configured test command first:");
                results.push(conversation::SavedToolResult {
                    name: names.pop_front().unwrap_or_default(),
                    ok: !failed,
                    preview,
                    diff: None,
                });
            }
            _ => {}
        }
    }
    results
}

fn git_metadata_dirs(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_dir() {
        std::fs::canonicalize(dot_git).ok()
    } else {
        std::fs::read_to_string(dot_git).ok().and_then(|text| {
            let value = text.trim().strip_prefix("gitdir:")?.trim();
            let path = std::path::PathBuf::from(value);
            std::fs::canonicalize(if path.is_absolute() {
                path
            } else {
                root.join(path)
            })
            .ok()
        })
    };
    let Some(git_dir) = git_dir else {
        return Vec::new();
    };
    let mut dirs = vec![git_dir.clone()];
    if let Ok(value) = std::fs::read_to_string(git_dir.join("commondir")) {
        let path = std::path::PathBuf::from(value.trim());
        let common = if path.is_absolute() {
            path
        } else {
            git_dir.join(path)
        };
        if let Ok(common) = std::fs::canonicalize(common) {
            if !dirs.contains(&common) {
                dirs.push(common);
            }
        }
    }
    dirs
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
        }
    }
    /// Runs one user turn on top of the conversation so far and records the turn in it.
    pub fn prompt(&mut self, prompt: &str) -> Result<agent::LoopResult, DevCodeError> {
        self.prompt_with_images(prompt, Vec::new())
    }

    /// Runs one user turn with optional image attachments.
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
        let prev_full_len = if self.full_history.is_empty() {
            prev_len
        } else {
            self.full_history.len()
        };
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
        let progress = Some({
            let sink = self.progress.clone();
            let collected = collected.clone();
            agent::ProgressSink(std::sync::Arc::new(move |event| {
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
        .map_err(|e| DevCodeError::Config(e.to_string()));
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
            }
        }
        if result.is_ok() {
            if let Ok(mut results) = collected.lock() {
                self.tool_results.extend(std::mem::take(&mut *results));
            }
            let full = if self.full_history.is_empty() {
                &self.history
            } else {
                &self.full_history
            };
            let recovered = recover_tool_results(full);
            if self.tool_results.len() < recovered.len() {
                self.tool_results
                    .extend_from_slice(&recovered[self.tool_results.len()..]);
            }
        }
        close_dangling_tool_calls(&mut self.history);
        close_dangling_tool_calls(&mut self.full_history);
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

    /// Cumulative session usage accounting across turns and provider switches.
    pub fn usage(&self) -> &agent::UsageTotals {
        &self.usage
    }

    /// Most recent model request's detailed usage and prompt overhead breakdown.
    pub fn last_request_usage(&self) -> Option<&agent::RequestUsage> {
        self.last_request_usage.as_ref()
    }

    /// Multi-line usage summary for `/usage`.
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

    /// Manually compacts the current conversation history without an extra model call (`/compact`).
    pub fn compact(&mut self) -> Result<CompactionReport, DevCodeError> {
        if self.history.is_empty() {
            return Ok(CompactionReport {
                compacted: false,
                before_messages: 0,
                after_messages: 0,
                before_tokens: 0,
                after_tokens: 0,
                archive_path: None,
            });
        }
        if self.full_history.is_empty() {
            self.full_history = self.history.clone();
        }
        let archive_turns =
            saved_turns_for(&self.turn_snapshots, &self.full_history, &self.full_history);
        let archive = conversation::save_archive_with_turns(
            &self.root,
            &self.conversation,
            &self.full_history,
            &self.tool_results,
            &archive_turns,
        )
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let state = agent::session::session_state(&self.tools)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let diff = state
            .changes
            .iter()
            .map(|(path, old, new)| approval::format_diff(old, new, &path.to_string_lossy()))
            .collect::<String>();
        let resolved = self.resolved_model();
        let window = resolved
            .as_ref()
            .map(|m| m.context_window)
            .unwrap_or(model_catalog::DEFAULT_CONTEXT_WINDOW);
        let max_output = resolved.as_ref().map(|m| m.max_output_tokens);
        let reserve = discipline::output_reserve_for(window, max_output);
        let tool_schemas: Vec<_> = self
            .tools
            .schemas()
            .into_iter()
            .filter(|t| self.profile.is_tool_allowed(&t.name))
            .collect();
        let system_prompt = agent::loop_runner::request_prompt(
            self.profile,
            Some(&self.config),
            None,
            &agent::capabilities::access(Some(&self.config), &tool_schemas),
        );
        let tool_schemas_json = serde_json::to_string(&tool_schemas).unwrap_or_default();
        let before_messages = self.history.len();
        let before_tokens = discipline::estimate_message_tokens(&self.history);
        let ctx = discipline::CompactionContext {
            context_window: window,
            active_manifest: state.manifest.as_ref(),
            current_diff: &diff,
            config: &self.config,
            tool_log: &state.log,
        };
        let archive_str = archive.display().to_string();
        let tasks = self.tasks();
        let compacted = discipline::compact_messages_bounded_with_tasks(
            &self.history,
            &ctx,
            &system_prompt,
            &tool_schemas_json,
            reserve,
            Some(&archive_str),
            (!tasks.is_empty()).then_some(&tasks),
        )
        .map_err(DevCodeError::Config)?;
        let after_messages = compacted.len();
        let after_tokens = discipline::estimate_message_tokens(&compacted);
        self.history = compacted;
        let _ = self.save_current(&tasks);
        Ok(CompactionReport {
            compacted: true,
            before_messages,
            after_messages,
            before_tokens,
            after_tokens,
            archive_path: Some(archive),
        })
    }

    /// Current structured task list (empty for trivial sessions).
    pub fn tasks(&self) -> discipline::TaskList {
        self.tools
            .task_tracker()
            .map(|t| t.snapshot())
            .unwrap_or_default()
    }

    /// Adds or replaces a task from user steering (`/tasks add ...`) and saves it if started.
    pub fn add_task(&mut self, item: discipline::TaskItem) -> Result<(), DevCodeError> {
        let tracker = self.tools.task_tracker().ok_or_else(|| {
            DevCodeError::Config("task tracker unavailable for this session".into())
        })?;
        tracker.upsert(item);
        self.persist_tasks();
        Ok(())
    }

    /// Updates a task status from user steering (`/tasks done|fail|block|pending <id>`) and saves.
    pub fn set_task_status(
        &mut self,
        id: &str,
        status: discipline::TaskStatus,
        note: Option<String>,
    ) -> Result<(), DevCodeError> {
        let tracker = self.tools.task_tracker().ok_or_else(|| {
            DevCodeError::Config("task tracker unavailable for this session".into())
        })?;
        if !tracker.set_status(id, status, note) {
            return Err(DevCodeError::Config(format!("unknown task id '{id}'")));
        }
        self.persist_tasks();
        Ok(())
    }

    /// Removes a task from user steering (`/tasks rm <id>`) and saves.
    pub fn remove_task(&mut self, id: &str) -> Result<(), DevCodeError> {
        let tracker = self.tools.task_tracker().ok_or_else(|| {
            DevCodeError::Config("task tracker unavailable for this session".into())
        })?;
        if !tracker.remove(id) {
            return Err(DevCodeError::Config(format!("unknown task id '{id}'")));
        }
        self.persist_tasks();
        Ok(())
    }

    fn save_current(&self, tasks: &discipline::TaskList) -> std::io::Result<()> {
        let full = if self.full_history.is_empty() {
            &self.history
        } else {
            &self.full_history
        };
        let turns = saved_turns_for(&self.turn_snapshots, &self.history, full);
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

    /// Forgets the conversation (`/clear`); the next prompt starts a new saved one.
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.full_history.clear();
        self.usage = agent::UsageTotals::default();
        self.last_request_usage = None;
        if let Some(tracker) = self.tools.task_tracker() {
            tracker.replace(discipline::TaskList::default());
        }
        self.conversation = conversation::new_id();
        self.title.clear();
        self.tool_results.clear();
        self.parent_id = None;
        self.branched_at_turn = None;
        self.turn_snapshots.clear();
    }

    /// Saved conversations for this project, newest first.
    pub fn conversations(&self) -> Vec<conversation::Summary> {
        conversation::list(&self.root)
    }

    /// Saved conversation files that failed to load; left untouched for manual recovery.
    pub fn conversation_diagnostics(&self) -> Vec<(std::path::PathBuf, String)> {
        conversation::diagnostics(&self.root)
    }

    /// Continues a saved conversation: its messages become the history of the next prompt.
    /// An empty `id` picks the most recent one.
    pub fn resume(&mut self, id: &str) -> Result<Vec<agent::Message>, DevCodeError> {
        let id = if id.is_empty() {
            self.conversations()
                .first()
                .map(|s| s.id.clone())
                .ok_or_else(|| {
                    DevCodeError::Config("no saved conversation in this folder".into())
                })?
        } else {
            id.to_string()
        };
        self.restore_conversation(&id, false)?;
        Ok(self.history.clone())
    }

    fn restore_conversation(&mut self, id: &str, fork: bool) -> Result<(), DevCodeError> {
        let mut rec = conversation::load_record(&self.root, id)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        close_dangling_tool_calls(&mut rec.messages);
        let archive_path = conversation::archive_path(&self.root, &rec.id);
        let archive = match conversation::load_archive_with_turns(&self.root, &rec.id) {
            Ok(archive) => Some(archive),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(DevCodeError::Config(format!(
                    "cannot recover conversation archive at {}: {error}",
                    archive_path.display()
                )))
            }
        };
        let has_archive = archive.is_some();
        let (full_history, archived_results, archived_turns) =
            archive.unwrap_or_else(|| (rec.messages.clone(), Vec::new(), Vec::new()));
        let tool_results = if archived_results.is_empty() {
            rec.tool_results
        } else {
            archived_results
        };
        let loaded_turns = if !archived_turns.is_empty() {
            archived_turns
        } else if !has_archive && !rec.turn_boundaries.is_empty() {
            rec.turn_boundaries
        } else {
            Vec::new()
        };
        let restored_snapshots: Vec<TurnSnapshot> = if !loaded_turns.is_empty() {
            loaded_turns
                .into_iter()
                .filter(|t| t.msg_index < full_history.len())
                .map(|t| TurnSnapshot {
                    msg_index: t.msg_index,
                    checkpoint: t.checkpoint,
                    tasks: t.tasks,
                })
                .collect()
        } else {
            full_history
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    m.role == agent::Role::User
                        && m.tool_call_id.is_none()
                        && !is_internal_loop_nudge(m)
                })
                .map(|(msg_index, _)| TurnSnapshot {
                    msg_index,
                    checkpoint: None,
                    tasks: None,
                })
                .collect()
        };
        let (id, parent_id, branched_at_turn) = if fork {
            let branch_turn = restored_snapshots.len();
            let fork_turns_main =
                saved_turns_for(&restored_snapshots, &rec.messages, &full_history);
            let fork_id = loop {
                let candidate = conversation::new_id();
                match conversation::save_record(
                    &self.root,
                    &conversation::SaveRecord {
                        id: &candidate,
                        title: &rec.title,
                        messages: &rec.messages,
                        tasks: &rec.tasks,
                        tool_results: &tool_results,
                        parent_id: Some(&rec.id),
                        branched_at_turn: Some(branch_turn),
                        turn_boundaries: &fork_turns_main,
                    },
                    true,
                ) {
                    Ok(()) => break candidate,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(DevCodeError::Config(e.to_string())),
                }
            };
            if has_archive {
                let fork_turns_arch =
                    saved_turns_for(&restored_snapshots, &full_history, &full_history);
                conversation::save_archive_with_turns(
                    &self.root,
                    &fork_id,
                    &full_history,
                    &tool_results,
                    &fork_turns_arch,
                )
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            (fork_id, Some(rec.id), Some(branch_turn))
        } else {
            (rec.id, rec.parent_id, rec.branched_at_turn)
        };
        self.history = rec.messages;
        self.full_history = full_history;
        if let Some(tracker) = self.tools.task_tracker() {
            tracker.replace(rec.tasks);
        }
        self.conversation = id;
        self.title = rec.title;
        self.tool_results = tool_results;
        self.parent_id = parent_id;
        self.branched_at_turn = branched_at_turn;
        self.turn_snapshots = restored_snapshots;
        let recovered = recover_tool_results(&self.full_history);
        if self.tool_results.len() < recovered.len() {
            self.tool_results
                .extend_from_slice(&recovered[self.tool_results.len()..]);
        }
        Ok(())
    }

    fn current_manifest_checkpoint(&self) -> Option<(String, usize)> {
        let shared = self.tools.context.as_ref()?;
        let ctx = shared.lock().ok()?;
        Some((ctx.session.clone(), ctx.step))
    }

    fn checkpoint_for_turn(&self, turn_idx: usize, cur_sess: &str) -> Option<(String, usize)> {
        if let Some(cp) = self
            .turn_snapshots
            .get(turn_idx)
            .and_then(|s| s.checkpoint.as_ref())
        {
            return Some(cp.clone());
        }
        self.turn_snapshots
            .get(turn_idx..)?
            .iter()
            .filter_map(|s| s.checkpoint.as_ref())
            .find(|(sess, _)| sess == cur_sess)
            .cloned()
    }

    fn tasks_for_turn(&self, turn_idx: usize, prefix: &[agent::Message]) -> discipline::TaskList {
        if let Some(tasks) = self
            .turn_snapshots
            .get(turn_idx)
            .and_then(|s| s.tasks.as_ref())
        {
            return tasks.clone();
        }
        replay_tasks_from_messages(prefix)
    }

    /// Conversation lineage tree rows `(display_label, conversation_id)` for `/tree`.
    pub fn conversation_tree(&self) -> Vec<(String, String)> {
        conversation::tree_rows(&self.conversations(), &self.conversation)
    }

    /// User prompt turns eligible for `/rewind`.
    pub fn rewind_points(&self) -> Vec<RewindPoint> {
        let source = if self.full_history.is_empty() {
            &self.history
        } else {
            &self.full_history
        };
        let current_cp = self.current_manifest_checkpoint();
        self.turn_snapshots
            .iter()
            .enumerate()
            .filter_map(|(idx, snap)| {
                let msg = source.get(snap.msg_index)?;
                let has_file_edits = current_cp.as_ref().is_some_and(|(cur_sess, cur_step)| {
                    self.checkpoint_for_turn(idx, cur_sess)
                        .is_some_and(|(cp_sess, cp_step)| {
                            cp_sess == *cur_sess && *cur_step > cp_step
                        })
                });
                Some(RewindPoint {
                    turn: idx + 1,
                    prompt: msg.content.clone(),
                    images: msg.images.clone(),
                    has_file_edits,
                })
            })
            .collect()
    }

    /// Rewinds the active conversation (or forks a new branch) to just before 1-based `turn`.
    pub fn rewind_to(
        &mut self,
        turn: usize,
        mode: RewindMode,
    ) -> Result<RewindOutcome, DevCodeError> {
        let source = if self.full_history.is_empty() {
            self.history.clone()
        } else {
            self.full_history.clone()
        };
        if turn == 0 || turn > self.turn_snapshots.len() {
            return Err(DevCodeError::Config(format!(
                "turn {turn} out of range (1..={})",
                self.turn_snapshots.len()
            )));
        }
        let cut_idx = self.turn_snapshots[turn - 1].msg_index;
        let prompt = source[cut_idx].content.clone();
        let images = source[cut_idx].images.clone();
        let truncated_full = source[..cut_idx].to_vec();
        let kept_tool_count = truncated_full
            .iter()
            .filter(|m| m.role == agent::Role::Tool)
            .count();
        let kept_results: Vec<conversation::SavedToolResult> =
            if self.tool_results.len() >= kept_tool_count {
                self.tool_results[..kept_tool_count].to_vec()
            } else {
                recover_tool_results(&truncated_full)
            };
        let restored_tasks = self.tasks_for_turn(turn - 1, &truncated_full);

        match mode {
            RewindMode::Fork => {
                let parent = self.conversation.clone();
                let branch_turn = turn - 1;
                let title = if truncated_full.is_empty() {
                    format!("Branch of {}", self.title)
                } else {
                    self.title.clone()
                };
                let next_snapshots = self.turn_snapshots[..branch_turn].to_vec();
                let fork_turns = saved_turns_for(&next_snapshots, &truncated_full, &truncated_full);
                let fork_id = loop {
                    let candidate = conversation::new_id();
                    match conversation::save_record(
                        &self.root,
                        &conversation::SaveRecord {
                            id: &candidate,
                            title: &title,
                            messages: &truncated_full,
                            tasks: &restored_tasks,
                            tool_results: &kept_results,
                            parent_id: Some(&parent),
                            branched_at_turn: Some(branch_turn),
                            turn_boundaries: &fork_turns,
                        },
                        true,
                    ) {
                        Ok(()) => break candidate,
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(DevCodeError::Config(e.to_string())),
                    }
                };
                self.conversation = fork_id.clone();
                self.parent_id = Some(parent);
                self.branched_at_turn = Some(branch_turn);
                self.title = title;
                self.history = truncated_full.clone();
                self.full_history = truncated_full;
                self.tool_results = kept_results;
                self.turn_snapshots = next_snapshots;
                if let Some(tracker) = self.tools.task_tracker() {
                    tracker.replace(restored_tasks);
                }
                Ok(RewindOutcome {
                    prompt,
                    images,
                    messages: self.history.clone(),
                    tool_results: self.resume_tool_results().to_vec(),
                    rolled_back_files: 0,
                    forked_id: Some(fork_id),
                })
            }
            RewindMode::ConversationOnly | RewindMode::ConversationAndFiles => {
                let conv_path = conversation::path(&self.root, &self.conversation)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                let archive_path = conversation::archive_path(&self.root, &self.conversation);
                let archive_exists = archive_path.exists();
                if archive_exists {
                    conversation::load_archive_with_metadata(&self.root, &self.conversation)
                        .map_err(|e| {
                            DevCodeError::Config(format!("failed to verify rewind archive: {e}"))
                        })?;
                }
                let prev_conv = std::fs::read(&conv_path).ok();
                let prev_archive = archive_exists
                    .then(|| std::fs::read(&archive_path).ok())
                    .flatten();
                let next_title = if truncated_full.is_empty() {
                    String::new()
                } else {
                    self.title.clone()
                };
                let next_snapshots = self.turn_snapshots[..turn - 1].to_vec();
                let next_turns = saved_turns_for(&next_snapshots, &truncated_full, &truncated_full);

                // Persist conversation and archive before rolling back workspace files or pruning
                // manifests, so any persistence failure leaves files and manifests untouched.
                conversation::save_record(
                    &self.root,
                    &conversation::SaveRecord {
                        id: &self.conversation,
                        title: &next_title,
                        messages: &truncated_full,
                        tasks: &restored_tasks,
                        tool_results: &kept_results,
                        parent_id: self.parent_id.as_deref(),
                        branched_at_turn: self.branched_at_turn,
                        turn_boundaries: &next_turns,
                    },
                    false,
                )
                .map_err(|e| {
                    DevCodeError::Config(format!("failed to save rewound conversation: {e}"))
                })?;
                if archive_exists {
                    if let Err(e) = conversation::save_archive_with_turns(
                        &self.root,
                        &self.conversation,
                        &truncated_full,
                        &kept_results,
                        &next_turns,
                    ) {
                        let _ = conversation::restore_raw(
                            &self.root,
                            &self.conversation,
                            prev_conv.as_deref(),
                            None,
                        );
                        return Err(DevCodeError::Config(format!(
                            "failed to save rewound archive: {e}"
                        )));
                    }
                }

                let mut rolled_back_files = 0usize;
                if mode == RewindMode::ConversationAndFiles {
                    if let Some((cur_sess, cur_step)) = self.current_manifest_checkpoint() {
                        if let Some((cp_sess, cp_step)) =
                            self.checkpoint_for_turn(turn - 1, &cur_sess)
                        {
                            if cp_sess == cur_sess && cur_step > cp_step {
                                let rollback_res = (|| -> Result<usize, DevCodeError> {
                                    let report =
                                        manifest::rollback(&self.root, &cp_sess, Some(cp_step + 1))
                                            .map_err(|e| DevCodeError::Config(e.to_string()))?;
                                    manifest::prune_manifests_from(
                                        &self.root,
                                        &cp_sess,
                                        cp_step + 1,
                                    )
                                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                                    if let Some(shared) = &self.tools.context {
                                        if let Ok(mut ctx) = shared.lock() {
                                            ctx.step = cp_step;
                                            ctx.last_diff = None;
                                        }
                                    }
                                    Ok(report.restored_paths.len() + report.removed_paths.len())
                                })();
                                match rollback_res {
                                    Ok(count) => rolled_back_files = count,
                                    Err(err) => {
                                        let _ = conversation::restore_raw(
                                            &self.root,
                                            &self.conversation,
                                            prev_conv.as_deref(),
                                            prev_archive.as_deref(),
                                        );
                                        return Err(err);
                                    }
                                }
                            }
                        }
                    }
                }
                self.history = truncated_full.clone();
                self.full_history = truncated_full;
                self.tool_results = kept_results;
                self.turn_snapshots = next_snapshots;
                self.title = next_title;
                if let Some(tracker) = self.tools.task_tracker() {
                    tracker.replace(restored_tasks);
                }
                Ok(RewindOutcome {
                    prompt,
                    images,
                    messages: self.history.clone(),
                    tool_results: self.resume_tool_results().to_vec(),
                    rolled_back_files,
                    forked_id: None,
                })
            }
        }
    }

    /// Presentation-only historical tool outcomes from the most recent `resume`.
    pub fn resume_tool_results(&self) -> &[conversation::SavedToolResult] {
        let visible = self
            .history
            .iter()
            .filter(|m| m.role == agent::Role::Tool)
            .count();
        &self.tool_results[self.tool_results.len().saturating_sub(visible)..]
    }

    /// Current uncommitted workspace diff, formatted for `/diff`.
    pub fn diff(&self) -> Result<String, DevCodeError> {
        let state = agent::session::session_state(&self.tools)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        Ok(state
            .changes
            .iter()
            .map(|(path, old, new)| approval::format_diff(old, new, &path.to_string_lossy()))
            .collect())
    }

    /// Forks a saved conversation, or the active one when `id` is empty, and switches to it.
    pub fn fork(&mut self, id: &str) -> Result<String, DevCodeError> {
        let source_id = if id.is_empty() {
            self.conversation.clone()
        } else {
            id.to_owned()
        };
        self.restore_conversation(&source_id, true)?;
        Ok(self.conversation.clone())
    }

    /// Exports the active conversation as Markdown without overwriting any existing file.
    pub fn export(&self, path: &std::path::Path) -> Result<(), DevCodeError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let state_dir = state::dir(&self.root);
        let parent = path.parent().unwrap_or(&self.root);
        let parent =
            std::fs::canonicalize(parent).map_err(|e| DevCodeError::Config(e.to_string()))?;
        let state_dir = std::fs::canonicalize(&state_dir).unwrap_or(state_dir);
        let git_dirs = git_metadata_dirs(&self.root);
        let credentials_dir = credentials::config_dir()
            .ok()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
        let private_dirs = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .map(|h| {
                [h.join(".ssh"), h.join(".aws")].map(|p| std::fs::canonicalize(&p).unwrap_or(p))
            });
        let target_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if parent.starts_with(&state_dir)
            || git_dirs.iter().any(|p| parent.starts_with(p))
            || credentials_dir
                .as_ref()
                .is_some_and(|p| parent.starts_with(p))
            || private_dirs
                .as_ref()
                .is_some_and(|dirs| dirs.iter().any(|p| parent.starts_with(p)))
            || target_name == ".env"
            || target_name.starts_with(".env.")
            || target_name == ".devcode.json"
        {
            return Err(DevCodeError::Config(
                "refusing to export into a sensitive path".into(),
            ));
        }
        let mut body = String::new();
        let messages = if self.full_history.is_empty() {
            &self.history
        } else {
            &self.full_history
        };
        let mut result_index = 0;
        for message in messages {
            match message.role {
                agent::Role::User => {
                    body.push_str(&format!(
                        "## User\n\n{}",
                        self.model().redact_sensitive(&message.content)
                    ));
                    if !message.images.is_empty() {
                        body.push_str(&format!("\n\n[attached {} image(s)]", message.images.len()));
                    }
                    body.push_str("\n\n");
                }
                agent::Role::Assistant => {
                    body.push_str(&format!(
                        "## Assistant\n\n{}\n",
                        self.model().redact_sensitive(&message.content)
                    ));
                    for call in &message.tool_calls {
                        body.push_str(&format!("\n- Tool call: `{}`\n", call.name));
                    }
                    body.push('\n');
                }
                agent::Role::Tool => {
                    body.push_str(&format!(
                        "## Tool result\n\n{}\n",
                        self.model().redact_sensitive(&message.content)
                    ));
                    if let Some(result) = self.tool_results.get(result_index) {
                        if let Some(diff) = &result.diff {
                            body.push_str(&format!(
                                "\n```diff\n{}```\n",
                                self.model().redact_sensitive(diff)
                            ));
                        }
                    }
                    body.push('\n');
                    result_index += 1;
                }
                agent::Role::System => {}
            }
        }
        let target = parent.join(
            path.file_name()
                .ok_or_else(|| DevCodeError::Config("invalid export path".into()))?,
        );
        let temp = parent.join(format!(".devcode-export-{}.tmp", conversation::new_id()));
        let result = (|| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::hard_link(&temp, &target)?;
            std::fs::remove_file(&temp)?;
            conversation::sync_directory(&parent)?;
            Ok::<_, std::io::Error>(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(|e| DevCodeError::Config(format!("export failed: {e}")))
    }
    /// Re-reads `.devcode.json` and rebuilds the model; keeps tools and approval state.
    pub fn reload(&mut self, cli: &Cli) -> Result<(), DevCodeError> {
        let mut config =
            resolve_config(&self.root, cli).map_err(|e| DevCodeError::Config(e.to_string()))?;
        let agent_edited_config =
            agent::session::session_state(&self.tools)
                .ok()
                .is_some_and(|st| {
                    st.changes
                        .iter()
                        .any(|(p, _, _)| p == std::path::Path::new(".devcode.json"))
                });
        if agent_edited_config {
            config.verification = self.trusted_verification.clone();
        } else {
            self.trusted_verification = config.verification.clone();
        }
        // A running session must not lose isolation after a project config edit.
        config.sandbox = self.config.sandbox.clone();
        self.config = config;
        self.model.take();
        Ok(())
    }
    pub fn has_provider(&self) -> bool {
        self.config.provider.is_some()
    }
    fn model(&self) -> &dyn agent::Model {
        match self.model.get_or_init(|| {
            configured_model(&self.config).map_err(|e| UnavailableModel(e.to_string()))
        }) {
            Ok(model) => model.as_ref(),
            Err(error) => error,
        }
    }

    /// Inspect only an attempted connection. Opening the TUI must not unlock Keychain.
    pub fn startup_note(&self) -> Option<String> {
        self.model.get()?.as_ref().err().map(|e| e.0.clone())
    }

    pub(crate) fn cached_models(&self) -> Vec<String> {
        let Some(provider) = &self.config.provider else {
            return Vec::new();
        };
        credentials::config_dir()
            .ok()
            .and_then(|dir| model_catalog::load(&dir, provider))
            .map(|cache| {
                model_catalog::chat_models(cache.entries)
                    .into_iter()
                    .map(|e| e.id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Startup note for an old in-tree `.devcode/` directory (S2). Reported, never deleted.
    pub fn legacy_state_note(&self) -> Option<String> {
        state::legacy_state_note(&self.root, &state::dir(&self.root))
    }
    /// Configured context window of the current model, in tokens.
    pub fn context_window(&self) -> Option<u64> {
        self.resolved_model().map(|m| m.context_window)
    }

    /// Where that window came from (`config`, `provider catalog`, `built-in catalog`,
    /// `default fallback`), for `/status`.
    pub fn context_window_source(&self) -> Option<&'static str> {
        self.resolved_model().map(|m| m.window_source.as_str())
    }

    fn resolved_model(&self) -> Option<model_catalog::ResolvedModel> {
        let provider = self.config.provider.as_ref()?;
        Some(model_catalog::resolve_cached(provider))
    }

    /// Status line items saved by `/statusline`, if any.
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

    /// Whether optional Vim composer editing is enabled (`/vim`).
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

    pub fn provider_label(&self) -> String {
        match &self.config.provider {
            Some(p) => {
                let mut label = format!(
                    "{} · {}",
                    p.connector.as_deref().unwrap_or("custom"),
                    p.model
                );
                if let Some(effort) = p
                    .extra_body
                    .get("reasoning_effort")
                    .and_then(|v| v.as_str())
                {
                    label.push_str(&format!(" · effort {effort}"));
                }
                label
            }
            None => "no provider".into(),
        }
    }
    /// Rebuilds the model for `provider` and stores it. A missing key does not block the switch;
    /// the warning comes back so the UI can say how to fix it.
    fn apply_provider(&mut self, provider: config::ProviderConfig) -> Option<String> {
        self.config.provider = Some(provider);
        self.model.take();
        self.model();
        self.startup_note()
    }
    /// Effort values the current model accepts (empty: none selectable).
    pub fn effort_levels(&self) -> Vec<String> {
        self.config
            .provider
            .as_ref()
            .map(|p| p.effort_levels().into_iter().map(String::from).collect())
            .unwrap_or_default()
    }
    pub fn list_models(&self) -> Result<Vec<String>, DevCodeError> {
        match credentials::config_dir() {
            Ok(dir) => self.list_models_in(&dir),
            Err(_) => {
                let entries = self
                    .model()
                    .list_model_entries()
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                Ok(model_catalog::chat_models(entries)
                    .into_iter()
                    .map(|entry| entry.id)
                    .collect())
            }
        }
    }

    /// Lists chat/coding models using cache persistence in `dir` and falling back to cached
    /// catalog entries when the provider endpoint fails during an outage.
    pub fn list_models_in(&self, dir: &std::path::Path) -> Result<Vec<String>, DevCodeError> {
        match self.model().list_model_entries() {
            Ok(entries) => {
                if let Some(provider) = &self.config.provider {
                    let _ = model_catalog::save(dir, provider, entries.clone());
                }
                Ok(model_catalog::chat_models(entries)
                    .into_iter()
                    .map(|entry| entry.id)
                    .collect())
            }
            Err(err) => {
                if let Some(provider) = &self.config.provider {
                    if let Some(cached) = model_catalog::load_stale_fallback(dir, provider) {
                        let filtered = model_catalog::chat_models(cached.entries);
                        if !filtered.is_empty() {
                            return Ok(filtered.into_iter().map(|entry| entry.id).collect());
                        }
                    }
                }
                Err(DevCodeError::Config(err.to_string()))
            }
        }
    }
    /// Switches the model id. Session only; `.devcode.json` is not rewritten.
    pub fn set_model(&mut self, id: &str) -> Result<Option<String>, DevCodeError> {
        let id = id.trim();
        let mut provider = self.config.provider.clone().ok_or_else(|| {
            DevCodeError::Config("no provider configured; run /provider first".into())
        })?;
        if id.is_empty() {
            return Err(DevCodeError::Config("model id cannot be empty".into()));
        }
        provider.model = id.to_owned();
        // An effort the new model does not accept would make every request fail.
        let still_valid = provider
            .extra_body
            .get("reasoning_effort")
            .and_then(|v| v.as_str())
            .is_none_or(|e| provider.effort_levels().contains(&e));
        if !still_valid {
            provider.extra_body.remove("reasoning_effort");
        }
        Ok(self.apply_provider(provider))
    }
    /// Switches to a preset provider with its default model. Session only.
    pub fn set_provider(&mut self, name: &str) -> Result<Option<String>, DevCodeError> {
        let preset = config::preset(name).ok_or_else(|| {
            DevCodeError::Config(format!(
                "unknown provider '{name}'; choose one of: {}",
                config::PRESETS.map(|p| p.name).join(", ")
            ))
        })?;
        let old = self.config.provider.clone();
        let provider = config::ProviderConfig {
            kind: preset.kind,
            base_url: preset.base_url.into(),
            api_key_env: preset.api_key_env.into(),
            connector: Some(preset.name.into()),
            model: preset.default_model.into(),
            context_window: old.as_ref().map_or(0, |p| p.context_window),
            max_rpm: old.and_then(|p| p.max_rpm),
            // Provider-specific options such as reasoning_effort do not carry over.
            extra_body: Default::default(),
            pricing: None,
            capabilities: None,
        };
        let warning = self.apply_provider(provider.clone());
        if let Ok(dir) = credentials::config_dir() {
            if let Err(e) = crate::settings::persist_provider(&dir, &provider) {
                let msg = format!("could not save default provider: {e}");
                return Ok(Some(match warning {
                    Some(w) => format!("{w}; {msg}"),
                    None => msg,
                }));
            }
        }
        Ok(warning)
    }
    /// Sets or clears reasoning effort (low, medium, high). Session only; Gemini endpoint only.
    pub fn set_effort(&mut self, level: Option<&str>) -> Result<Option<String>, DevCodeError> {
        let mut provider = self.config.provider.clone().ok_or_else(|| {
            DevCodeError::Config("no provider configured; run /provider first".into())
        })?;
        if !provider.supports_effort() {
            return Err(DevCodeError::Config(
                "reasoning effort is not supported for this provider".into(),
            ));
        }
        match level {
            None => {
                provider.extra_body.remove("reasoning_effort");
            }
            Some(l) if provider.effort_levels().contains(&l) => {
                provider
                    .extra_body
                    .insert("reasoning_effort".into(), serde_json::json!(l));
            }
            Some(other) => {
                let levels = provider.effort_levels();
                return Err(DevCodeError::Config(if levels.is_empty() {
                    format!("{} has no selectable reasoning effort", provider.model)
                } else {
                    format!(
                        "{} does not take effort '{other}'; choose default or {}",
                        provider.model,
                        levels.join(", ")
                    )
                }));
            }
        }
        Ok(self.apply_provider(provider))
    }
    /// Use the session's guarded tools without adding a turn to model history.
    pub(crate) fn shell(&self, command: &str) -> Result<String, String> {
        if !self.profile.is_tool_allowed("run_command") {
            return Err("shell commands require build mode".into());
        }
        let context = self.tools.context.as_ref().ok_or("shell unavailable")?;
        context.lock().map_err(|e| e.to_string())?.sandbox = self.config.sandbox.clone();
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

    /// Managed background processes, one line each.
    pub fn processes(&self) -> Vec<String> {
        self.tools
            .with_processes(|processes, _| processes.list())
            .unwrap_or_default()
    }

    /// Number of managed background processes still running.
    pub fn running_processes(&self) -> usize {
        self.tools
            .with_processes(|processes, _| processes.running_count())
            .unwrap_or(0)
    }

    /// Stops a managed background process by id.
    pub fn stop_process(&self, id: &str) -> Result<String, String> {
        self.tools
            .with_processes(|processes, log| tools::managed::stop(processes, id, log))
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
    /// True when a non-empty stored key or OAuth grant is available for `connector`.
    pub fn has_stored_key(&self, connector: &str) -> bool {
        credentials::config_dir().ok().is_some_and(|dir| {
            credentials::stored_key(&dir, connector)
                .ok()
                .flatten()
                .is_some()
                || auth::has_oauth_for(&dir, connector)
        })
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
    let _ = manifest::gc(&root);
    let config = resolve_config(&root, cli).map_err(|e| DevCodeError::Config(e.to_string()))?;
    let tools = tools::registry_with_context(tools::MutationContext::new(
        root.clone(),
        tools::new_session_id(),
        prompt,
    ));
    let mut session = Session::deferred(root, config, cli.profile, tools);
    session.trace = cli.trace;
    Ok(session)
}

fn configured_model(config: &Config) -> Result<Box<dyn agent::Model>, DevCodeError> {
    config
        .provider
        .clone()
        .ok_or_else(|| DevCodeError::Config("provider.model is missing from configuration".into()))
        .and_then(build_model)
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
        return auth(&root, &cli, action).map(RunOutput::Auth);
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
    // Housekeeping at session start: expired checkpoints must not accumulate forever (NFR-7).
    let _ = manifest::gc(&root);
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
    if let Some(prompt) = &cli.prompt {
        if !agent::capabilities::requested(prompt) {
            session.model = Ok(configured_model(&session.config)?).into();
        }
    }
    session.progress = progress;
    if cli.continue_last || cli.resume.is_some() {
        // Plain mode has no picker, so a bare `--resume` takes the latest, like `--continue`.
        session.resume(cli.resume.as_deref().unwrap_or(""))?;
    }
    match cli.prompt {
        Some(prompt) => session.prompt(&prompt).map(Box::new).map(RunOutput::Prompt),
        None => Ok(RunOutput::Repl(Box::new(session))),
    }
}

fn auth(
    root: &std::path::Path,
    cli: &Cli,
    action: &cli::AuthCommand,
) -> Result<Vec<String>, DevCodeError> {
    use std::io::{BufRead, IsTerminal};
    let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
    let absolute = if dir.is_absolute() {
        dir
    } else {
        root.join(dir)
    };
    let mut ancestor = absolute.as_path();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .ok_or_else(|| DevCodeError::Config("invalid credentials directory".into()))?;
    }
    let canonical = ancestor
        .canonicalize()
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
    let workspace = root
        .canonicalize()
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
    if canonical.starts_with(&workspace) {
        return Err(DevCodeError::Config(
            "credentials directory must be outside the workspace".into(),
        ));
    }
    match action {
        cli::AuthCommand::List => {
            let entries =
                credentials::load(&absolute).map_err(|e| DevCodeError::Config(e.to_string()))?;
            let settings = crate::settings::load_user_settings(&absolute)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            let configured = resolve_config(root, cli)
                .ok()
                .and_then(|c| c.provider)
                .and_then(|p| p.connector);
            let active = settings.active_slot.as_deref().or(configured.as_deref());
            let oauth_slots = auth::stored_oauth_slots(&absolute);
            Ok(credentials::account_lines_with_oauth_slots(
                &entries,
                active,
                &oauth_slots,
            ))
        }
        cli::AuthCommand::Switch { name } => {
            let ok = if credentials::is_oauth_slot(name) {
                name.strip_suffix(":oauth")
                    .is_some_and(|c| auth::has_oauth_for(&absolute, c))
            } else {
                credentials::has_key(&absolute, name)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?
            };
            if !ok {
                return Err(DevCodeError::Config(format!(
                    "no stored credential for {name}"
                )));
            }
            crate::settings::set_active_slot(&absolute, Some(name))
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            Ok(vec![format!("active {name}")])
        }
        cli::AuthCommand::Logout { name } => {
            credentials::remove_key(&absolute, name)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            if let Some(connector) = name.strip_suffix(":oauth") {
                auth::delete_oauth_for(&absolute, connector)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            let settings = crate::settings::load_user_settings(&absolute)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            if settings.active_slot.as_deref() == Some(name.as_str()) {
                crate::settings::set_active_slot(&absolute, None)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            Ok(Vec::new())
        }
        cli::AuthCommand::Login {
            name,
            with_stdin,
            oauth,
            device,
            client_id,
            auth_url,
            token_url,
            device_url,
        } => {
            let configured = resolve_config(root, cli)
                .map_err(|e| DevCodeError::Config(e.to_string()))?
                .provider
                .and_then(|p| p.connector);
            let name = name
                .clone()
                .or_else(|| cli.provider.clone())
                .or(configured)
                .ok_or_else(|| DevCodeError::Config("connector name required".into()))?;
            if *oauth || *device {
                let overrides = auth::OAuthOverrides {
                    client_id: client_id.clone(),
                    authorize_url: auth_url.clone(),
                    token_url: token_url.clone(),
                    device_auth_url: device_url.clone(),
                    ..Default::default()
                };
                let client = auth::OAuthClient::for_connector(&name, &overrides)
                    .map_err(DevCodeError::Config)?;
                if *device {
                    auth::login_oauth_device(
                        &absolute,
                        &name,
                        &client,
                        |prompt| {
                            if let Some(full) = &prompt.verification_uri_complete {
                                eprintln!(
                                    "Open {} (or visit {} and enter code: {})",
                                    full, prompt.verification_uri, prompt.user_code
                                );
                            } else {
                                eprintln!(
                                    "Visit {} and enter code: {}",
                                    prompt.verification_uri, prompt.user_code
                                );
                            }
                        },
                        None,
                    )
                    .map_err(DevCodeError::Config)?;
                } else {
                    let pkce =
                        auth::generate_pkce().map_err(|e| DevCodeError::Config(e.to_string()))?;
                    let stdin = std::io::stdin();
                    let no_browser =
                        *with_stdin || !std::env::var("NO_BROWSER").unwrap_or_default().is_empty();
                    if !no_browser && stdin.is_terminal() {
                        let server = auth::LoopbackServer::bind()
                            .map_err(|e| DevCodeError::Config(e.to_string()))?;
                        let redirect_uri = server.redirect_uri.clone();
                        let url = auth::authorize_url_for(&client, &pkce, &redirect_uri);
                        eprintln!(
                            "Opening browser for {name} login. If it does not open, visit:\n{url}"
                        );
                        auth::open_browser(&url);
                        let code = server
                            .wait_for_code(&pkce.state, std::time::Duration::from_secs(300))
                            .map_err(DevCodeError::Config)?;
                        auth::login_oauth_with_redirect(
                            &absolute,
                            &name,
                            &code,
                            &pkce,
                            &client,
                            &redirect_uri,
                        )
                        .map_err(DevCodeError::Config)?;
                    } else {
                        let url = auth::authorize_url_for(&client, &pkce, &client.redirect_uri);
                        eprintln!("Visit this URL, then paste the authorization code:\n{url}");
                        let code = if *with_stdin {
                            let mut code = String::new();
                            stdin
                                .lock()
                                .read_line(&mut code)
                                .map_err(|e| DevCodeError::Config(e.to_string()))?;
                            code.trim().to_string()
                        } else if stdin.is_terminal() {
                            use std::os::fd::AsRawFd;
                            // SAFETY: stdin fd; TCIFLUSH drops typed-ahead bytes before the paste prompt.
                            if unsafe { libc::tcflush(stdin.as_raw_fd(), libc::TCIFLUSH) } != 0 {
                                return Err(DevCodeError::Config(
                                    std::io::Error::last_os_error().to_string(),
                                ));
                            }
                            let mut code = String::new();
                            stdin
                                .lock()
                                .read_line(&mut code)
                                .map_err(|e| DevCodeError::Config(e.to_string()))?;
                            code.trim().to_string()
                        } else {
                            return Err(DevCodeError::Config(
                                "use --with-stdin when no TTY is available".into(),
                            ));
                        };
                        if code.is_empty() {
                            return Err(DevCodeError::Config(
                                "authorization code cannot be empty".into(),
                            ));
                        }
                        auth::login_oauth_with_redirect(
                            &absolute,
                            &name,
                            &code,
                            &pkce,
                            &client,
                            &client.redirect_uri,
                        )
                        .map_err(DevCodeError::Config)?;
                    }
                }
                let file = auth::oauth_file(&name);
                let slot = auth::oauth_slot(&name);
                return Ok(vec![format!(
                    "saved {name} oauth tokens to {file} (active for {name} when no API key is set, or via `devcode auth switch {slot}`)"
                )]);
            }
            credentials::ensure_api_key_slot_allowed(&name).map_err(DevCodeError::Config)?;
            let stdin = std::io::stdin();
            let key = if *with_stdin {
                let mut key = String::new();
                stdin
                    .lock()
                    .read_line(&mut key)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                key.trim_end_matches(['\r', '\n']).to_string()
            } else if stdin.is_terminal() {
                guard::tty::read_secret().map_err(|e| DevCodeError::Config(e.to_string()))?
            } else {
                return Err(DevCodeError::Config(
                    "use --with-stdin when no TTY is available".into(),
                ));
            };
            if key.is_empty() {
                return Err(DevCodeError::Config("API key cannot be empty".into()));
            }
            credentials::set_key(&absolute, &name, &key)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            Ok(Vec::new())
        }
    }
}

struct UnavailableModel(String);
impl agent::Model for UnavailableModel {
    fn list_models(&self) -> Result<Vec<String>, agent::ModelError> {
        Err(agent::ModelError::Other(self.0.clone()))
    }
    fn complete(&self, _: &agent::Request) -> Result<agent::Response, agent::ModelError> {
        Err(agent::ModelError::Other(self.0.clone()))
    }
}
fn build_model(provider: config::ProviderConfig) -> Result<Box<dyn agent::Model>, DevCodeError> {
    if provider.model.trim().is_empty() {
        return Err(DevCodeError::Config(
            "provider.model is missing from configuration".into(),
        ));
    }
    let is_gemini = provider.connector.as_deref() == Some("gemini")
        || provider
            .base_url
            .contains("generativelanguage.googleapis.com")
        || provider.base_url.contains("cloudcode-pa.googleapis.com");
    let model: Box<dyn agent::Model> = match provider.kind {
        config::ProviderKind::OpenaiCompat if is_gemini => {
            let oauth_selected = credentials::config_dir()
                .ok()
                .and_then(|dir| crate::settings::load_user_settings(&dir).ok())
                .and_then(|s| s.active_slot)
                .is_some_and(|slot| slot == auth::OAUTH_SLOT);
            if oauth_selected {
                Box::new(
                    agent::code_assist::CodeAssist::new(provider.clone())
                        .map_err(|e| DevCodeError::Config(e.to_string()))?,
                )
            } else {
                match agent::openai_compat::OpenAiCompat::new(provider.clone()) {
                    Ok(m) => Box::new(m),
                    Err(compat_err) => {
                        let has_oauth = credentials::config_dir()
                            .ok()
                            .is_some_and(|dir| auth::has_oauth_gemini(&dir));
                        if has_oauth {
                            Box::new(
                                agent::code_assist::CodeAssist::new(provider.clone())
                                    .map_err(|e| DevCodeError::Config(e.to_string()))?,
                            )
                        } else {
                            return Err(DevCodeError::Config(compat_err.to_string()));
                        }
                    }
                }
            }
        }
        config::ProviderKind::OpenaiCompat => Box::new(
            agent::openai_compat::OpenAiCompat::new(provider.clone())
                .map_err(|e| DevCodeError::Config(e.to_string()))?,
        ),
        config::ProviderKind::Anthropic => Box::new(
            agent::anthropic::Anthropic::new(provider.clone())
                .map_err(|e| DevCodeError::Config(e.to_string()))?,
        ),
    };
    if let Some(rpm) = provider.max_rpm {
        Ok(Box::new(agent::session::RateLimitedModel::new(
            model,
            std::time::Duration::from_secs_f64(60.0 / f64::from(rpm)),
        )))
    } else {
        Ok(model)
    }
}

#[cfg(test)]
mod stream_enabled_tests {
    #[test]
    fn interactive_startup_and_tools_do_not_initialize_provider() {
        use super::*;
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
        config.sandbox.timeout_seconds = 1;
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
        super::close_dangling_tool_calls(&mut messages);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[3].tool_call_id.as_deref(), Some("b"));
        super::close_dangling_tool_calls(&mut messages);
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
