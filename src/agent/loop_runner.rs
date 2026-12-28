use crate::agent::model::{
    CancelToken, Message, Model, ModelError, Request, RequestOverhead, RequestUsage, Role,
    StreamChunk, Usage, UsageTotals,
};
use crate::agent::tool::ToolRegistry;
use crate::discipline::summary::TaskSummary;
use crate::profile::Profile;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Messages the user sends while a run works. The loop hands them to the model at its next
/// step, as Codex steers a turn, instead of waiting for the run to end.
pub type SteerInbox = Arc<Mutex<Vec<String>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    Completed,
    StepLimitExceeded,
    TimeLimitExceeded,
    FormatErrorLimitExceeded,
    RateLimited,
    NoProgress,
    BudgetExceeded,
    Cancelled,
    /// Declared scope was not followed by any meaningful workspace change.
    Incomplete,
    /// Completion stayed blocked by verification or gate failures after bounded recovery.
    VerificationFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationOutcome {
    NotApplicable,
    Verified,
    Unverified,
}

/// Live progress notifications for a UI. Never carries file contents beyond a short preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressEvent {
    Thinking {
        step: usize,
    },
    Reasoning {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        name: String,
        summary: String,
    },
    /// Preparation only; arguments remain untrusted until response validation finishes.
    ToolArguments {
        name: String,
        argument_bytes: usize,
    },
    ToolResult {
        name: String,
        ok: bool,
        preview: String,
        /// Unified diff when the call edited a file (shown to the user, not the model).
        diff: Option<String>,
    },
    Usage {
        input: u64,
        output: u64,
    },
    UsageDetail(Box<RequestUsage>),
    /// Estimated active context occupancy when the provider omits usage metrics.
    ContextEstimate {
        tokens: u64,
    },
    Compacted {
        before_tokens: u64,
        after_tokens: u64,
    },
    /// The model request failed on a dropped connection and is being retried from the start;
    /// text streamed by the failed attempt is void.
    Retry {
        attempt: usize,
        max: usize,
        reason: String,
    },
    ModelFallback {
        model: String,
    },
    Steered {
        text: String,
    },
}

/// Retries for a model request that fails on a dropped connection (reset, timeout, early end).
const NETWORK_RETRIES: usize = 3;

/// Exponential backoff (1, 2, 4, ... seconds, capped) with bounded ±20% jitter so parallel
/// sessions do not retry in lockstep. `attempt` is 1-based; `entropy` only selects the offset.
pub fn retry_backoff(attempt: usize, entropy: u64) -> Duration {
    let shift = attempt.saturating_sub(1).min(4) as u32;
    let base_ms = 1_000u64 << shift;
    let span = base_ms / 5;
    let offset = if span == 0 {
        0
    } else {
        entropy % (span * 2 + 1)
    };
    Duration::from_millis(base_ms - span + offset)
}

pub(crate) fn retry_entropy() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64
}

/// True for user-role messages that the loop wrote itself. The user did not send them, so they
/// are neither the goal of a turn nor a turn boundary.
pub(crate) fn is_harness_nudge(message: &Message) -> bool {
    if let Some(from_loop) = message.from_loop {
        return from_loop;
    }
    // A record from an older version does not name the writer.
    let content = &message.content;
    [
        "Format error: ",
        "Verification blocked: ",
        "Completion blocked: ",
        "Unfinished required tasks remain:\n",
        "Workspace changed since the test command ran.",
        "Loop detected: repeated unchanged '",
        "Loop detected (recovery ",
        "Note: repeated identical '",
    ]
    .iter()
    .any(|prefix| content.starts_with(prefix))
        || (content.starts_with("Note: '")
            && (content.contains("' failed identically twice. ")
                || content.contains("' returned to an earlier state. ")))
}

/// What the archive held before the run. An earlier compaction makes it longer than the history
/// that the run starts from, so the run's messages extend it.
type ArchiveBase = (
    Vec<Message>,
    Vec<crate::conversation::SavedToolResult>,
    Vec<crate::conversation::SavedTurn>,
);

/// Replaces old turns with the bounded summary. Shared by the pre-flight budget check and post-response safety check.
#[allow(clippy::too_many_arguments)]
fn compact_history(
    messages: &mut Vec<Message>,
    full_messages: &[Message],
    run_start: usize,
    archive_base: &mut Option<ArchiveBase>,
    tools: &ToolRegistry,
    context: Option<(&std::path::Path, &crate::config::Config)>,
    window: u64,
    system_prompt: &str,
    tool_schemas_json: &str,
    reserve: u64,
    conversation_id: Option<&str>,
) -> Result<(), ModelError> {
    let state = crate::agent::session::session_state(tools)?;
    let default_config = crate::config::Config::default();
    let config = context.map(|(_, config)| config).unwrap_or(&default_config);
    let diff = state.diff();
    let archive_ref = context.and_then(|(root, _)| {
        let id = conversation_id?;
        let path = crate::conversation::archive_path(root, id);
        if archive_base.is_none() {
            *archive_base = match crate::conversation::load_archive_with_turns(root, id) {
                Ok(base) => Some(base),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Some((full_messages[..run_start].to_vec(), Vec::new(), Vec::new()))
                }
                // Never replace an archive that cannot be read.
                Err(_) => None,
            };
        }
        if let Some((messages, tool_results, turns)) = archive_base {
            let all = [messages, &full_messages[run_start..]].concat();
            let _ =
                crate::conversation::save_archive_with_turns(root, id, &all, tool_results, turns);
        }
        Some(path.display().to_string())
    });
    let ctx = crate::discipline::compaction::CompactionContext {
        context_window: window,
        active_manifest: state.manifest.as_ref(),
        current_diff: &diff,
        config,
        tool_log: &state.log,
    };
    let tasks = tools.task_tracker().map(|t| t.snapshot());
    *messages = crate::discipline::compaction::compact_messages_bounded_with_tasks(
        messages,
        &ctx,
        system_prompt,
        tool_schemas_json,
        reserve,
        archive_ref.as_deref(),
        tasks.as_ref(),
    )
    .map_err(ModelError::Other)?;
    Ok(())
}

#[cfg(test)]
mod backoff_tests {
    use super::retry_backoff;
    use std::time::Duration;

    #[test]
    fn backoff_is_bounded_jittered_exponential() {
        for (attempt, low, high) in [(1, 800, 1_200), (2, 1_600, 2_400), (3, 3_200, 4_800)] {
            for entropy in [0, 1, 17, 999, u64::MAX] {
                let delay = retry_backoff(attempt, entropy);
                assert!(delay >= Duration::from_millis(low), "{attempt} {delay:?}");
                assert!(delay <= Duration::from_millis(high), "{attempt} {delay:?}");
            }
        }
        // A cap keeps a long retry ladder from stalling a turn indefinitely.
        assert!(retry_backoff(50, u64::MAX) <= Duration::from_millis(19_200));
        assert!(retry_backoff(0, 0) >= Duration::from_millis(800));
    }
}

/// Newest tool outputs that `age_tool_outputs` always keeps verbatim, besides unseen ones.
const RECENT_KEEP: usize = 2;
const AGE_MIN_BYTES: usize = 600;

/// True when `age_tool_outputs` replaces this output once it is no longer recent.
fn is_ageable(content: &str) -> bool {
    if content.len() < AGE_MIN_BYTES {
        return false;
    }
    let lower = content.to_ascii_lowercase();
    let has_nonzero_exit = lower.lines().any(|line| {
        line.split_once("exit code:")
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('0'))
    });
    let keep_verbatim = has_nonzero_exit
        || [
            "error",
            "failed",
            "timed out: true",
            "denied",
            "rejected",
            "conflict",
            "approval",
            "panic",
            "traceback",
            "exception",
            "permission",
            "assertion",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
        || content.contains("[aged ");
    !keep_verbatim
}

/// H4b progressive observation aging for outgoing requests.
/// Never mutates `full_messages`; preserves recent tool outputs, short outputs,
/// and all error/failure/approval/safety diagnostics verbatim.
fn age_tool_outputs(messages: &[Message]) -> Vec<Message> {
    let tool_positions: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (m.role == Role::Tool).then_some(i))
        .collect();
    if tool_positions.len() <= RECENT_KEEP {
        return messages.to_vec();
    }
    // The model has not seen the results that follow its last message, however many there are.
    let last_assistant = messages
        .iter()
        .rposition(|m| m.role == Role::Assistant)
        .unwrap_or(0);
    let cutoff = tool_positions[tool_positions.len() - RECENT_KEEP].min(last_assistant);

    // Pair each Role::Tool message with its matching preceding tool call by FIFO
    // occurrence per id, so repeated tool-call IDs across turns never overwrite
    // earlier file path hints or mutate historical aged placeholders.
    let mut pending_meta = std::collections::HashMap::<
        String,
        std::collections::VecDeque<(String, Option<String>)>,
    >::new();
    let mut resolved_meta: Vec<(String, Option<String>)> =
        vec![("tool".to_owned(), None); messages.len()];
    for (idx, msg) in messages.iter().enumerate() {
        for tc in &msg.tool_calls {
            let path = if tc.name == "read_file" {
                serde_json::from_str::<serde_json::Value>(&tc.arguments)
                    .ok()
                    .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(str::to_owned))
            } else {
                None
            };
            pending_meta
                .entry(tc.id.clone())
                .or_default()
                .push_back((tc.name.clone(), path));
        }
        if msg.role == Role::Tool {
            if let Some(id) = msg.tool_call_id.as_deref() {
                if let Some(queue) = pending_meta.get_mut(id) {
                    if let Some(meta) = queue.pop_front() {
                        resolved_meta[idx] = meta;
                    }
                }
            }
        }
    }

    let mut seen_hashes = std::collections::HashMap::<String, String>::new();
    let mut out = messages.to_vec();

    // Pre-seed seen_hashes from recent (verbatim) tool outputs so older duplicates reference them cleanly.
    for (idx, msg) in out.iter().enumerate() {
        if msg.role == Role::Tool && idx >= cutoff && msg.content.len() >= AGE_MIN_BYTES {
            let tool_name = resolved_meta[idx].0.as_str();
            let digest = sha256_str(&msg.content);
            seen_hashes
                .entry(digest)
                .or_insert_with(|| tool_name.to_owned());
        }
    }

    for (idx, msg) in out.iter_mut().enumerate().take(cutoff) {
        if msg.role != Role::Tool || !is_ageable(&msg.content) {
            continue;
        }
        let tool_name = resolved_meta[idx].0.as_str();
        let file_path = resolved_meta[idx].1.as_deref();
        let digest = sha256_str(&msg.content);
        let hash8 = digest[..8].to_owned();
        let hint = match file_path {
            Some(p) => format!("re-read {p} with read_file"),
            None => "call read_file/read_tool_output for full content".to_owned(),
        };
        if let Some(prev_tool) = seen_hashes.get(&digest) {
            msg.content = format!(
                "[aged duplicate observation: sha256={hash8}, {} bytes; identical to {prev_tool} output — {hint}]",
                msg.content.len()
            );
        } else {
            seen_hashes.insert(digest, tool_name.to_owned());
            let line_count = msg.content.lines().count();
            let head = preview_lines(&msg.content);
            let head_short: String = head.chars().take(120).collect();
            msg.content = format!(
                "[aged {tool_name} output: sha256={hash8}, {} bytes, {line_count} lines; head: {head_short:?}; {hint}]",
                msg.content.len()
            );
        }
    }
    out
}

#[cfg(test)]
mod aging_tests {
    use super::{age_tool_outputs, Message};
    use crate::agent::ToolCall;

    #[test]
    fn results_the_model_has_not_seen_are_never_aged() {
        let read = |id: &str| ToolCall {
            id: id.into(),
            name: "read_file".into(),
            arguments: format!(r#"{{"path":"{id}.txt"}}"#),
            thought_signature: None,
        };
        let output = |id: &str| Message::tool(format!("{id} line\n").repeat(200), id);
        let ids = ["r1", "r2", "r3", "r4"];
        let mut messages = vec![
            Message::user("read four files"),
            Message::assistant("", ids.map(read).to_vec()),
        ];
        messages.extend(ids.map(output));
        // A note from the loop after the batch does not make the results old.
        messages.push(Message::user("Note: try a different target."));
        assert!(age_tool_outputs(&messages) == messages);

        messages.push(Message::assistant("", vec![read("r5")]));
        messages.push(output("r5"));
        let aged: Vec<bool> = age_tool_outputs(&messages)
            .iter()
            .filter(|m| m.tool_call_id.is_some())
            .map(|m| m.content.starts_with("[aged "))
            .collect();
        assert_eq!(aged, [true, true, true, false, false]);
    }
}

fn compute_diff_sha(changes: &[(std::path::PathBuf, String, String)]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for (path, old, new) in changes {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update([0]);
        hasher.update(old.as_bytes());
        hasher.update([0]);
        hasher.update(new.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

/// Connection-level failures are worth retrying; HTTP status errors and non-transient
/// SSE error types were already retried or are final.
fn retryable_network_error(reason: &str) -> bool {
    !reason.contains("HTTP ")
        && ![
            "invalid_request_error",
            "authentication_error",
            "permission_error",
            "not_found_error",
        ]
        .iter()
        .any(|kind| reason.contains(kind))
}

/// Cloneable callback wrapper so `LoopLimits` keeps `Debug` and `Clone`.
#[derive(Clone)]
pub struct ProgressSink(pub std::sync::Arc<dyn Fn(ProgressEvent) + Send + Sync>);
impl std::fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProgressSink")
    }
}

fn preview_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out: Vec<String> = lines
        .iter()
        .take(3)
        .map(|l| {
            let l = l.replace('\t', "    ");
            if l.chars().count() > 110 {
                format!("{}…", l.chars().take(110).collect::<String>())
            } else {
                l
            }
        })
        .collect();
    if lines.len() > 3 {
        out.push(format!("… {} more lines", lines.len() - 3));
    }
    out.join("\n")
}

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max).collect();
        format!("{cut}…")
    }
}

pub fn call_summary(arguments: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(arguments).unwrap_or_default();
    for key in ["path", "command", "pattern", "query"] {
        if let Some(text) = value.get(key).and_then(|v| v.as_str()) {
            return short(text, 100);
        }
    }
    if let Some(files) = value.get("files").and_then(|v| v.as_array()) {
        let names: Vec<_> = files.iter().filter_map(|f| f.as_str()).collect();
        return short(&names.join(", "), 100);
    }
    String::new()
}

#[derive(Debug, Clone)]
pub struct LoopLimits {
    pub max_steps: usize,
    pub max_wall_time: Duration,
    pub max_consecutive_format_errors: usize,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub trace: bool,
    /// User `--skip-tests` flag: an audited bypass when the gate refuses for missing or stale tests.
    pub skip_tests: bool,
    pub progress: Option<ProgressSink>,
    /// When a progress sink is set, deliver assistant text as it arrives.
    /// No sink (for example `--plain`) stays on one `complete` call.
    pub stream: bool,
    pub cancel: Option<CancelToken>,
    pub history: Vec<Message>,
    pub steer: Option<SteerInbox>,
    pub conversation_id: Option<String>,
    /// Bounded recovery prompts injected for alternating/stalled tool loops before NoProgress.
    pub max_no_progress_recoveries: usize,
    /// Optional session budget overrides (merged with `Config::budget`).
    pub budget: crate::config::BudgetConfig,
    pub pricing: Option<crate::model_catalog::ModelPricing>,
    /// Prior cumulative usage carried into this run (for session-wide budgets).
    pub initial_usage: UsageTotals,
    pub tool_timeout: Option<Duration>,
    pub initial_images: Vec<crate::agent::ImageAttachment>,
    pub turn_boundaries: Option<TurnBoundaryRecorder>,
}

#[derive(Debug, Clone)]
pub struct TurnBoundary {
    pub msg_index: usize,
    pub checkpoint: Option<(String, usize)>,
    pub tasks: Option<crate::discipline::TaskList>,
}

pub type TurnBoundaryRecorder = Arc<Mutex<Vec<TurnBoundary>>>;

impl LoopLimits {
    fn emit(&self, event: ProgressEvent) {
        if let Some(sink) = &self.progress {
            (sink.0)(event);
        }
    }

    /// Moves messages the user sent during the run into the conversation. True if any came.
    fn take_steering(
        &self,
        tools: &ToolRegistry,
        messages: &mut Vec<Message>,
        full_messages: &mut Vec<Message>,
    ) -> bool {
        let Some(inbox) = &self.steer else {
            return false;
        };
        let texts: Vec<String> = match inbox.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return false,
        };
        for text in &texts {
            let boundary_idx = full_messages.len();
            let msg = Message::user(text.clone());
            messages.push(msg.clone());
            full_messages.push(msg);
            record_turn_boundary(&self.turn_boundaries, tools, boundary_idx);
            self.emit(ProgressEvent::Steered { text: text.clone() });
        }
        !texts.is_empty()
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
    }
}

impl Default for LoopLimits {
    fn default() -> Self {
        Self {
            max_steps: 50,
            max_wall_time: Duration::from_secs(30 * 60), // 30 minutes
            max_consecutive_format_errors: 3,
            context_window: None,
            max_output_tokens: None,
            trace: false,
            skip_tests: false,
            progress: None,
            stream: true,
            cancel: None,
            history: Vec::new(),
            steer: None,
            conversation_id: None,
            max_no_progress_recoveries: 2,
            budget: Default::default(),
            pricing: None,
            initial_usage: Default::default(),
            tool_timeout: None,
            initial_images: Vec::new(),
            turn_boundaries: None,
        }
    }
}

fn record_turn_boundary(
    recorder: &Option<TurnBoundaryRecorder>,
    tools: &ToolRegistry,
    msg_index: usize,
) {
    let Some(recorder) = recorder else {
        return;
    };
    let checkpoint = tools
        .context
        .as_ref()
        .and_then(|c| c.lock().ok())
        .map(|c| (c.session.clone(), c.step));
    let tasks = tools.task_tracker().map(|t| t.snapshot());
    if let Ok(mut list) = recorder.lock() {
        list.push(TurnBoundary {
            msg_index,
            checkpoint,
            tasks,
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopResult {
    pub exit_reason: ExitReason,
    pub steps: usize,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub usage: UsageTotals,
    pub last_request_usage: Option<RequestUsage>,
    pub compactions: usize,
    pub messages: Vec<Message>,
    pub full_messages: Option<Vec<Message>>,
    pub summary: Option<TaskSummary>,
    pub verification: Option<String>,
    pub verification_outcome: VerificationOutcome,
    pub policy_rejected: bool,
    pub no_progress: Option<(String, usize)>,
    pub fallback_models: Vec<String>,
}

pub fn measure_prompt_overhead(req: &Request) -> RequestOverhead {
    let sys_tokens = crate::discipline::compaction::estimate_tokens(&req.system_prompt);
    let schemas_json = serde_json::to_string(&req.tools).unwrap_or_default();
    let schema_tokens = crate::discipline::compaction::estimate_tokens(&schemas_json);
    let total = crate::discipline::compaction::estimate_request_tokens(
        &req.system_prompt,
        &req.messages,
        &schemas_json,
    );
    let msg_tokens = total
        .saturating_sub(sys_tokens)
        .saturating_sub(schema_tokens);
    RequestOverhead {
        system_prompt_tokens: sys_tokens,
        tool_schema_tokens: schema_tokens,
        message_tokens: msg_tokens,
        estimated_total_input_tokens: total,
    }
}

/// Builds the loop system prompt from the profile, project test command, active model,
/// and initial task list so prompt prefixes stay identical across steps in a turn.
pub fn system_prompt_for_config(
    profile: Profile,
    config: Option<&crate::config::Config>,
    tasks_summary: Option<&str>,
) -> String {
    let test_cmd = config.and_then(|c| c.verification.test_command.as_deref());
    let mut system_prompt = profile.system_prompt_for(test_cmd);
    if let Some(p) = config
        .and_then(|c| c.provider.as_ref())
        .filter(|p| !p.model.trim().is_empty())
    {
        let provider_label = p
            .connector
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(match p.kind {
                crate::config::ProviderKind::OpenaiCompat => "openai-compatible",
                crate::config::ProviderKind::Anthropic => "anthropic",
            });
        system_prompt.push_str(&format!(
            "\nActive model: {} ({provider_label})",
            p.model.trim()
        ));
    }
    if let Some(summary) = tasks_summary {
        system_prompt.push_str("\nActive tasks:\n");
        system_prompt.push_str(summary);
    }
    system_prompt
}

pub(crate) fn request_prompt(
    profile: Profile,
    config: Option<&crate::config::Config>,
    tasks_summary: Option<&str>,
    access: &str,
) -> String {
    let mut prompt = system_prompt_for_config(profile, config, tasks_summary);
    prompt.push_str("\nUse current access over prior claims. Check unlisted programs before declaring them missing. ");
    prompt.push_str(access);
    prompt
}

/// Executes the core agent loop with profile-based permissions and system prompts.
/// Tools outside the active profile allowlist are excluded from the request schema
/// and rejected at execution time if called anyway (defense in depth).
pub fn run_agent_loop(
    profile: Profile,
    model: &dyn Model,
    tools: &ToolRegistry,
    initial_user_message: &str,
    limits: &LoopLimits,
) -> Result<LoopResult, ModelError> {
    run_loop(profile, model, tools, initial_user_message, limits, None)
}

pub fn run_agent_with_config(
    profile: Profile,
    model: &dyn Model,
    tools: &ToolRegistry,
    initial_user_message: &str,
    limits: &LoopLimits,
    root: &std::path::Path,
    config: &crate::config::Config,
) -> Result<LoopResult, ModelError> {
    if let Some(context) = &tools.context {
        context
            .lock()
            .map_err(|err| ModelError::Other(err.to_string()))?
            .sandbox = config.sandbox.clone();
    }
    run_loop(
        profile,
        model,
        tools,
        initial_user_message,
        limits,
        Some((root, config)),
    )
}

fn run_loop(
    profile: Profile,
    model: &dyn Model,
    tools: &ToolRegistry,
    initial_user_message: &str,
    limits: &LoopLimits,
    context: Option<(&std::path::Path, &crate::config::Config)>,
) -> Result<LoopResult, ModelError> {
    let mut verification = None;
    if let Some((root, _)) = context {
        if let Err(err) = crate::gate::verify_audit_chain(root) {
            return Err(ModelError::Other(err.to_string()));
        }
    }
    let mut verification_outcome = if matches!(profile, Profile::Ask | Profile::Plan) {
        VerificationOutcome::NotApplicable
    } else {
        VerificationOutcome::Unverified
    };
    let mut policy_rejected = false;
    let mut scope_retries = std::collections::HashSet::new();
    let mut retried_scope = false;
    let mut no_progress = None;
    let mut seen = std::collections::HashMap::<(String, String), usize>::new();
    let mut tracker = ProgressTracker::default();
    let mut active_reads: Vec<ActiveRead> = Vec::new();

    let mut messages = limits.history.clone();
    let initial_idx = messages.len();
    let initial_user =
        Message::user_with_images(initial_user_message, limits.initial_images.clone());
    messages.push(initial_user.clone());
    let mut full_messages = messages.clone();
    record_turn_boundary(&limits.turn_boundaries, tools, initial_idx);
    let mut compacted_in_run = false;
    let mut archive_base = None;
    let mut tool_output_bounded = false;
    // The tool log spans the whole session; this run's summary counts only its own entries.
    let log_start = crate::agent::session::session_state(tools)
        .map(|s| s.log.entries.len())
        .unwrap_or(0);
    let mut steps = 0;
    let mut run_usage = UsageTotals::default();
    let mut last_request_usage: Option<RequestUsage> = None;
    let mut consecutive_format_errors = 0;
    let mut total_format_errors = 0usize;
    let max_total_format_errors = limits.max_consecutive_format_errors.saturating_mul(3);
    let mut task_nudges = 0usize;
    let mut gate_nudges = 0usize;
    let mut completion_nudges = 0usize;
    let mut declared_scope = false;
    let start_time = Instant::now();
    let mut last_compaction_step: Option<usize> = None;
    let mut used_fallback_models = Vec::new();

    let effective_budget = merge_budget(&limits.budget, context.map(|(_, c)| &c.budget));
    let effective_pricing = limits
        .pricing
        .clone()
        .or_else(|| context.and_then(|(_, c)| c.provider.as_ref().and_then(|p| p.pricing.clone())));

    let tools_unsupported = context
        .and_then(|(_, c)| c.provider.as_ref())
        .is_some_and(|p| {
            crate::model_catalog::resolve_cached(p).capabilities.tools
                == crate::model_catalog::SupportState::Unsupported
        });
    let tool_schemas: Vec<_> = if tools_unsupported {
        Vec::new()
    } else {
        tools
            .schemas()
            .into_iter()
            .filter(|t| profile.is_tool_allowed(&t.name))
            .collect()
    };
    let tool_schemas_json = serde_json::to_string(&tool_schemas).unwrap_or_default();

    // Build system_prompt once before the loop so prompt prefixes remain byte-identical
    // across steps for provider prompt caching.
    let initial_tasks_summary = tools.task_tracker().and_then(|t| {
        let list = t.snapshot();
        (!list.is_empty()).then(|| list.format_summary())
    });
    let access = super::capabilities::access(context.map(|(_, c)| c), &tool_schemas);
    let system_prompt = request_prompt(
        profile,
        context.map(|(_, c)| c),
        initial_tasks_summary.as_deref(),
        &access,
    );

    let exit_reason = 'agent: loop {
        if limits.is_cancelled() {
            break ExitReason::Cancelled;
        }
        if steps == 0 && super::capabilities::requested(initial_user_message) {
            let names = tool_schemas
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let text = format!(
                "DevCode {} · {} tools\n{}\n{}",
                env!("CARGO_PKG_VERSION"),
                profile.name(),
                if names.is_empty() {
                    "No tools supplied"
                } else {
                    &names
                },
                access
            );
            limits.emit(ProgressEvent::Assistant { text: text.clone() });
            messages.push(Message::assistant(text, vec![]));
            verification_outcome = VerificationOutcome::NotApplicable;
            break ExitReason::Completed;
        }
        if budget_exceeded(&effective_budget, &limits.initial_usage, &run_usage) {
            break ExitReason::BudgetExceeded;
        }
        if steps >= limits.max_steps {
            break ExitReason::StepLimitExceeded;
        }

        if start_time.elapsed() >= limits.max_wall_time {
            break ExitReason::TimeLimitExceeded;
        }
        if steps > 0 {
            limits.take_steering(tools, &mut messages, &mut full_messages);
        }

        // Budget the complete next request before sending it: system prompt, every message
        // (including tool results appended since the last response), tool schemas, and a
        // reserve for the answer. Provider usage is only known after a request, so waiting for
        // the post-response check lets the next request overflow.
        let mut request_input_tokens = crate::discipline::compaction::estimate_request_tokens(
            &system_prompt,
            &messages,
            &tool_schemas_json,
        );
        let mut step_compaction: Option<(u64, u64)> = None;
        if let Some(window) = limits.context_window.filter(|w| *w > 0) {
            let reserve =
                crate::discipline::compaction::output_reserve_for(window, limits.max_output_tokens);
            let mut estimated = request_input_tokens.saturating_add(reserve);
            let hard_overflow = estimated > window;
            let cooled_due = crate::discipline::compaction::compaction_due(
                steps,
                last_compaction_step,
                estimated,
                window,
            );
            if messages.len() > 1 && (hard_overflow || cooled_due) {
                let before_est = request_input_tokens;
                compact_history(
                    &mut messages,
                    &full_messages,
                    initial_idx,
                    &mut archive_base,
                    tools,
                    context,
                    window,
                    &system_prompt,
                    &tool_schemas_json,
                    reserve,
                    limits.conversation_id.as_deref(),
                )?;
                active_reads.clear();
                compacted_in_run = true;
                run_usage.compactions += 1;
                last_compaction_step = Some(steps);
                request_input_tokens = crate::discipline::compaction::estimate_request_tokens(
                    &system_prompt,
                    &messages,
                    &tool_schemas_json,
                );
                step_compaction = Some((before_est, request_input_tokens));
                estimated = request_input_tokens.saturating_add(reserve);
                limits.emit(ProgressEvent::Compacted {
                    before_tokens: before_est,
                    after_tokens: request_input_tokens,
                });
            }
            if estimated > window {
                return Err(ModelError::Other(format!(
                    "request (~{estimated} tokens incl. {reserve}-token output reserve) exceeds the {window}-token context window; shorten it or set provider.context_window"
                )));
            }
        }

        let req = Request {
            system_prompt: system_prompt.clone(),
            messages: age_tool_outputs(&messages),
            tools: tool_schemas.clone(),
        };
        let overhead = measure_prompt_overhead(&req);
        let request_input_tokens = overhead.estimated_total_input_tokens;

        let step_start = Instant::now();
        limits.emit(ProgressEvent::Thinking { step: steps + 1 });
        let mut network_retries = 0;
        let base_cancel = limits.cancel.clone().unwrap_or_default();
        let request_cancel = start_time.checked_add(limits.max_wall_time).map_or_else(
            || base_cancel.clone(),
            |deadline| base_cancel.until(deadline),
        );
        let mut last_streamed = false;
        let mut first_output_ms = None;
        let mut stream_callback_us = None;
        let mut completion = loop {
            if request_cancel.is_cancelled() {
                break Err(ModelError::Cancelled);
            }
            let attempt = complete_request(model, &req, &request_cancel, limits);
            first_output_ms = attempt.first_output_ms;
            stream_callback_us = attempt.callback_us;
            let streamed = attempt.first_output_ms.is_some();
            if request_cancel.is_cancelled() {
                break Err(ModelError::Cancelled);
            }
            last_streamed |= streamed;
            match attempt.result {
                Err(ModelError::Network(reason) | ModelError::Timeout(reason))
                    if !streamed
                        && network_retries < NETWORK_RETRIES
                        && retryable_network_error(&reason) =>
                {
                    network_retries += 1;
                    limits.emit(ProgressEvent::Retry {
                        attempt: network_retries,
                        max: NETWORK_RETRIES,
                        reason: model.redact_sensitive(&reason),
                    });
                    let backoff = retry_backoff(network_retries, retry_entropy());
                    if let Err(e) =
                        crate::agent::sse::sleep_cancellable(Some(&request_cancel), backoff)
                    {
                        break Err(e);
                    }
                }
                other => break other,
            }
        };
        let mut response_pricing = effective_pricing.clone();
        let mut response_model = context
            .and_then(|(_, c)| c.provider.as_ref())
            .map(|p| p.model.clone());
        if let Some((_, config)) = context {
            if let Some(provider) = &config.provider {
                let mut tried = std::collections::HashSet::from([provider.model.clone()]);
                for id in config.fallback_models.iter().take(3) {
                    if last_streamed
                        || request_cancel.is_cancelled()
                        || !fallback_eligible(&completion)
                    {
                        break;
                    }
                    if !tried.insert(id.clone()) {
                        continue;
                    }
                    let mut candidate = provider.clone();
                    candidate.model = id.clone();
                    candidate.context_window = 0;
                    candidate.capabilities = None;
                    candidate.pricing = None;
                    candidate.extra_body.remove("thinking");
                    candidate.extra_body.remove("reasoning_effort");
                    candidate.extra_body.remove("reasoning");
                    let cache = crate::credentials::config_dir()
                        .ok()
                        .and_then(|dir| crate::model_catalog::load(&dir, &candidate));
                    let resolved = crate::model_catalog::resolve(&candidate, cache.as_ref());
                    let reserve = crate::discipline::compaction::output_reserve_for(
                        resolved.context_window,
                        Some(resolved.max_output_tokens),
                    );
                    if (effective_budget.max_cost_usd_micros.is_some()
                        && resolved.pricing.is_none())
                        || request_input_tokens.saturating_add(reserve) > resolved.context_window
                        || resolved.capabilities.chat
                            == crate::model_catalog::SupportState::Unsupported
                        || (!req.tools.is_empty()
                            && resolved.capabilities.tools
                                == crate::model_catalog::SupportState::Unsupported)
                        || (req.messages.iter().any(|m| !m.images.is_empty())
                            && resolved.capabilities.multimodal
                                == crate::model_catalog::SupportState::Unsupported)
                    {
                        continue;
                    }
                    let fallback = crate::build_model(candidate)
                        .map_err(|e| ModelError::Other(e.to_string()))?;
                    limits.emit(ProgressEvent::ModelFallback { model: id.clone() });
                    used_fallback_models.push(id.clone());
                    network_retries += 1;
                    response_model = Some(id.clone());
                    response_pricing = resolved.pricing;
                    let attempt =
                        complete_request(fallback.as_ref(), &req, &request_cancel, limits);
                    first_output_ms = attempt.first_output_ms;
                    stream_callback_us = attempt.callback_us;
                    last_streamed |= attempt.first_output_ms.is_some();
                    completion = attempt.result;
                }
            }
        }
        if request_cancel.is_cancelled() {
            completion = Err(ModelError::Cancelled);
        }
        let request_usage = |usage: &Usage, estimated_output_tokens| RequestUsage {
            model: response_model.clone(),
            first_output_ms,
            stream_callback_us,
            usage: usage.clone(),
            estimated_input_tokens: request_input_tokens,
            estimated_output_tokens,
            overhead: overhead.clone(),
            cost_pico_usd: response_pricing
                .as_ref()
                .and_then(|p| p.cost_pico_usd(usage)),
            provider_reported: usage.is_reported(),
        };
        let mut record_usage = |req_usage: &RequestUsage| {
            run_usage.record_request(req_usage);
            last_request_usage = Some(req_usage.clone());
            limits.emit(ProgressEvent::Usage {
                input: run_usage.input_tokens,
                output: run_usage.output_tokens,
            });
            limits.emit(ProgressEvent::UsageDetail(Box::new(req_usage.clone())));
        };
        if let Err(ModelError::Truncated { message, usage }) = completion {
            // A rejected answer was billed too, so it counts against the budget.
            record_usage(&request_usage(&usage, 0));
            completion = Err(ModelError::FormatError(message));
        }
        let mut response = match completion {
            Ok(resp) => {
                consecutive_format_errors = 0;
                resp
            }
            Err(ModelError::Cancelled) => {
                break if limits.is_cancelled() {
                    ExitReason::Cancelled
                } else if start_time.elapsed() >= limits.max_wall_time {
                    ExitReason::TimeLimitExceeded
                } else {
                    ExitReason::Cancelled
                };
            }
            Err(ModelError::FormatError(err_msg)) => {
                run_usage.retries += 1;
                consecutive_format_errors += 1;
                total_format_errors += 1;
                if consecutive_format_errors >= limits.max_consecutive_format_errors
                    || (max_total_format_errors > 0
                        && total_format_errors >= max_total_format_errors)
                {
                    break ExitReason::FormatErrorLimitExceeded;
                }
                let recovery = format!(
                    "Format error: {err_msg}. Please reply with plain text or a valid tool call matching the declared JSON schema."
                );
                if let Some(last) = messages
                    .last_mut()
                    .filter(|m| is_harness_nudge(m) && m.content.starts_with("Format error:"))
                {
                    last.content = recovery.clone();
                } else {
                    messages.push(Message::nudge(recovery.clone()));
                }
                full_messages.push(Message::nudge(recovery));
                continue;
            }
            Err(ModelError::RateLimited | ModelError::Http { status: 429, .. }) => {
                break ExitReason::RateLimited;
            }
            Err(e) => return Err(e),
        };

        if let Some(text) = &mut response.text {
            *text = model.redact_sensitive(text);
        }
        for call in &mut response.tool_calls {
            call.arguments = model.redact_sensitive(&call.arguments);
        }
        let model_time = step_start.elapsed();
        let out_est = estimate_response_output_tokens(&response);
        let req_usage = request_usage(&response.usage, out_est);
        record_usage(&req_usage);
        run_usage.retries += network_retries as u64;
        steps += 1;
        if !req_usage.provider_reported {
            limits.emit(ProgressEvent::ContextEstimate {
                tokens: request_input_tokens.saturating_add(out_est),
            });
        }
        if let Some(text) = response.text.as_deref().filter(|t| !t.trim().is_empty()) {
            limits.emit(ProgressEvent::Assistant {
                text: text.to_string(),
            });
        }

        if response.tool_calls.is_empty() {
            if limits.trace {
                if let Some((root, _)) = context {
                    trace_step(
                        root,
                        steps,
                        "(final)",
                        0,
                        response.text.as_ref().map_or(0, String::len),
                        &req_usage,
                        network_retries as u64,
                        run_usage.compactions,
                        step_compaction,
                        (model_time, Duration::ZERO, Duration::ZERO),
                    )?;
                }
            }
            if let Some(text) = response.text {
                let msg = Message {
                    role: Role::Assistant,
                    content: text,
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                    images: Vec::new(),
                    from_loop: None,
                };
                full_messages.push(msg.clone());
                messages.push(msg);
            }
            // A message sent while the model wrote its answer continues the same run.
            if limits.take_steering(tools, &mut messages, &mut full_messages) {
                continue 'agent;
            }
            if profile == Profile::Build {
                let task_list = tools
                    .task_tracker()
                    .map(|t| t.snapshot())
                    .unwrap_or_default();
                let unfinished = task_list.unfinished_required();
                if !unfinished.is_empty() {
                    let details = unfinished
                        .iter()
                        .map(|t| format!("- {} ({}): {}", t.id, t.status.as_str(), t.title))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if task_nudges < 2 {
                        task_nudges += 1;
                        verification = Some(format!(
                            "Verification Summary: UNVERIFIED. Unfinished required tasks:\n{details}"
                        ));
                        let msg = Message::nudge(format!(
                            "Unfinished required tasks remain:\n{details}\nComplete them or update task status before finishing."
                        ));
                        full_messages.push(msg.clone());
                        messages.push(msg);
                        continue;
                    }
                    verification = Some(format!(
                        "Verification Summary: UNVERIFIED. Unfinished required tasks:\n{details}"
                    ));
                    break ExitReason::VerificationFailed;
                }
                if let Some((root, config)) = context {
                    let process_changes = tools.check_process_dependencies();
                    let mut state = crate::agent::session::session_state(tools)?;
                    for change in process_changes.iter().flatten() {
                        if !state.changes.iter().any(|(path, ..)| *path == change.0) {
                            state.changes.push(change.clone());
                        }
                    }
                    if let Some((task, cmd)) =
                        task_list
                            .required_verifications()
                            .into_iter()
                            .find(|(_, cmd)| {
                                state.log.check_status_for_command(cmd)
                                    != crate::gate::CheckStatus::Fresh
                                    && !(limits.skip_tests
                                        && config.verification.test_command.as_deref() == Some(cmd))
                            })
                    {
                        let reason = format!(
                            "Task '{}' requires fresh verification command '{}'. Run it before finishing.",
                            task.id, cmd
                        );
                        verification = Some(format!("Verification Summary: UNVERIFIED. {reason}"));
                        if task_nudges < 2 {
                            task_nudges += 1;
                            let msg = Message::nudge(format!("Verification blocked: {reason}"));
                            full_messages.push(msg.clone());
                            messages.push(msg);
                            continue;
                        }
                        break ExitReason::VerificationFailed;
                    }
                    if !policy_rejected
                        && declared_scope
                        && !has_meaningful_changes(root, &state.changes)
                        && !state.missing_snapshot
                    {
                        let reason = "Scope was declared, but no files changed. Apply the requested edit before finishing.";
                        verification = Some(format!("Verification Summary: INCOMPLETE. {reason}"));
                        if completion_nudges < 2 {
                            completion_nudges += 1;
                            let msg = Message::nudge(format!("Completion blocked: {reason}"));
                            full_messages.push(msg.clone());
                            messages.push(msg);
                            continue;
                        }
                        break ExitReason::Incomplete;
                    }
                    let mut tests_bypassed = false;
                    if let Some(hash) = &state.log.test_workspace_hash {
                        if config
                            .verification
                            .test_command
                            .as_deref()
                            .is_some_and(|cmd| {
                                state.log.check_status_for_command(cmd)
                                    == crate::gate::CheckStatus::Fresh
                            })
                            && *hash != crate::agent::session::workspace_hash(root)?
                        {
                            if !limits.skip_tests {
                                let reason = format!(
                                    "Workspace changed since the test command ran. Run `{}` again.",
                                    config.verification.test_command.as_deref().unwrap()
                                );
                                verification = Some(format!("Verification Summary: {}", reason));
                                if gate_nudges < 2 {
                                    gate_nudges += 1;
                                    let msg = Message::nudge(&reason);
                                    full_messages.push(msg.clone());
                                    messages.push(msg);
                                    continue;
                                }
                                break ExitReason::VerificationFailed;
                            }
                            tests_bypassed = true;
                        }
                    }
                    let diff_sha = compute_diff_sha(&state.changes);
                    let evaluate = |skip_tests| {
                        if let Err(reason) = &process_changes {
                            return Err(crate::gate::GateError::Io(std::io::Error::other(
                                reason.clone(),
                            )));
                        }
                        crate::gate::evaluate_gate(
                            root,
                            config,
                            &state.log,
                            &state.changes,
                            skip_tests,
                            None,
                            &diff_sha,
                        )
                    };
                    let mut gate = evaluate(tests_bypassed);
                    // The bypass covers only test evidence; other refusals occur again.
                    if gate.is_err() && limits.skip_tests && !tests_bypassed {
                        tests_bypassed = true;
                        gate = evaluate(true);
                    }
                    match gate {
                        Ok(summary) => {
                            let has_meaningful_changes =
                                has_meaningful_changes(root, &state.changes);
                            verification_outcome = if !has_meaningful_changes {
                                VerificationOutcome::NotApplicable
                            } else if tests_bypassed {
                                VerificationOutcome::Unverified
                            } else {
                                VerificationOutcome::Verified
                            };
                            verification = Some(if tests_bypassed && has_meaningful_changes {
                                format!("Verification Summary: UNVERIFIED. Tests bypassed by --skip-tests (recorded in the audit log).\n{summary}")
                            } else {
                                summary.to_string()
                            });
                        }
                        // No test command configured: the model cannot satisfy the gate, so
                        // finish honestly as unverified instead of looping until the step limit.
                        Err(e @ crate::gate::GateError::TestCommandNotRun)
                            if config.verification.test_command.is_none() =>
                        {
                            verification = Some(format!(
                                "Verification Summary: UNVERIFIED. {}",
                                e.guidance(root, None)
                            ));
                        }
                        Err(e) => {
                            if matches!(
                                &e,
                                crate::gate::GateError::SuspiciousTestChange(_)
                                    | crate::gate::GateError::PolicyTampering(_)
                                    | crate::gate::GateError::UnapprovedDependency(_)
                            ) {
                                policy_rejected = true;
                            }
                            let reason =
                                e.guidance(root, config.verification.test_command.as_deref());
                            verification = Some(format!("Verification Summary: {reason}"));
                            if gate_nudges < 2 {
                                gate_nudges += 1;
                                let msg = Message::nudge(format!("Verification blocked: {reason}"));
                                full_messages.push(msg.clone());
                                messages.push(msg);
                                continue;
                            }
                            break ExitReason::VerificationFailed;
                        }
                    }
                }
            }
            break ExitReason::Completed;
        }

        let assistant_call_msg = Message {
            role: Role::Assistant,
            content: response.text.unwrap_or_default(),
            tool_calls: response.tool_calls.clone(),
            tool_call_id: None,
            images: Vec::new(),
            from_loop: None,
        };
        full_messages.push(assistant_call_msg.clone());
        messages.push(assistant_call_msg);

        let tool_start = Instant::now();
        let wait_before = tools.approval_wait();
        let mut output_bytes = 0;
        let mut turn_tool_tokens = 0u64;
        let mut recovery_note: Option<String> = None;
        let total_calls = response.tool_calls.len();
        let mut call_idx = 0usize;
        while call_idx < total_calls {
            if limits.is_cancelled() {
                break 'agent ExitReason::Cancelled;
            }
            if start_time.elapsed() >= limits.max_wall_time {
                break 'agent ExitReason::TimeLimitExceeded;
            }
            let first = &response.tool_calls[call_idx];
            if profile.is_tool_allowed(&first.name) && tools.is_read_only(&first.name) {
                let mut end_idx = call_idx + 1;
                while end_idx < total_calls
                    && profile.is_tool_allowed(&response.tool_calls[end_idx].name)
                    && tools.is_read_only(&response.tool_calls[end_idx].name)
                {
                    end_idx += 1;
                }
                if end_idx - call_idx >= 2 {
                    let batch = &response.tool_calls[call_idx..end_idx];
                    for call in batch {
                        limits.emit(ProgressEvent::ToolCall {
                            name: call.name.clone(),
                            summary: call_summary(&call.arguments),
                        });
                    }
                    let outcomes = execute_read_batch(tools, batch, limits, start_time);
                    for (offset, outcome) in outcomes.into_iter().enumerate() {
                        let call = &batch[offset];
                        let Some(res) = outcome else {
                            if limits.is_cancelled() {
                                break 'agent ExitReason::Cancelled;
                            }
                            break 'agent ExitReason::TimeLimitExceeded;
                        };
                        let (tool_ok, observation) = match res {
                            Ok(output) => (true, output),
                            Err(err) => {
                                policy_rejected |= err.is_policy_denied();
                                (
                                    false,
                                    format!("Error executing tool '{}': {}", call.name, err),
                                )
                            }
                        };
                        let observation = model.redact_sensitive(&observation);
                        record_tool_observation(
                            call,
                            tool_ok,
                            &observation,
                            None,
                            context.map(|(r, _)| r),
                            limits,
                            total_calls.saturating_sub(call_idx + offset + 1) as u64,
                            &mut output_bytes,
                            &mut turn_tool_tokens,
                            &mut tool_output_bounded,
                            &mut active_reads,
                            &mut full_messages,
                            &mut messages,
                        );
                        match tracker.record(
                            call,
                            &observation,
                            tool_ok,
                            limits.max_no_progress_recoveries,
                        ) {
                            ProgressOutcome::Continue(note) => {
                                if note.is_some() {
                                    recovery_note = note;
                                }
                            }
                            ProgressOutcome::Halt(label, count) => {
                                no_progress = Some((label, count));
                                break 'agent ExitReason::NoProgress;
                            }
                        }
                    }
                    call_idx = end_idx;
                    continue;
                }
            }

            let call = &response.tool_calls[call_idx];
            let is_read_only_call = tools.is_read_only(&call.name);
            let is_file_edit = matches!(call.name.as_str(), "write_file" | "edit_file");
            let edit_path = if is_file_edit {
                serde_json::from_str::<serde_json::Value>(&call.arguments)
                    .ok()
                    .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(str::to_owned))
            } else {
                None
            };
            let (baseline_required, edits_before) = if !is_read_only_call {
                let log = crate::agent::session::session_state(tools)?.log;
                let baseline = if profile == Profile::Build && is_file_edit {
                    context
                        .and_then(|(_, config)| config.verification.test_command.as_deref())
                        .filter(|cmd| {
                            !log.entries.iter().any(|e| {
                                e.kind == crate::gate::ToolKind::RunCommand && e.detail == *cmd
                            })
                        })
                } else {
                    None
                };
                (baseline, log.entries.len())
            } else {
                (None, 0)
            };
            let before = if baseline_required.is_none() {
                if let (Some((root, _)), Some(path)) = (context, edit_path.as_deref()) {
                    state_hash(root, path)?
                } else {
                    None
                }
            } else {
                None
            };
            limits.emit(ProgressEvent::ToolCall {
                name: call.name.clone(),
                summary: call_summary(&call.arguments),
            });
            let mut tool_ok = true;
            let observation = if !profile.is_tool_allowed(&call.name) {
                tool_ok = false;
                policy_rejected = true;
                format!(
                    "tool '{}' is disabled in '{}' profile",
                    call.name,
                    profile.name()
                )
            } else if let Some(cmd) = baseline_required {
                tool_ok = false;
                format!(
                    "Run the configured test command first: {}. This records whether the problem reproduces.",
                    cmd
                )
            } else {
                if !is_read_only_call {
                    tools.take_diff();
                }
                let exec_start = Instant::now();
                let res = tools.execute_classified(call);
                let dur = exec_start.elapsed();
                match limits.tool_timeout.filter(|t| dur > *t) {
                    Some(t) => {
                        tool_ok = false;
                        format!(
                            "Error executing tool '{}': timed out after {:?}",
                            call.name, t
                        )
                    }
                    None => match res {
                        Ok(output) => output,
                        Err(err) => {
                            tool_ok = false;
                            if let (crate::tools::ToolError::ScopeRequired, Some(path)) =
                                (&err, &edit_path)
                            {
                                scope_retries.insert(path.clone());
                            } else {
                                policy_rejected |= err.is_policy_denied();
                            }
                            format!("Error executing tool '{}': {}", call.name, err)
                        }
                    },
                }
            };

            let observation = model.redact_sensitive(&observation);
            if tool_ok && call.name == "declare_scope" {
                declared_scope = true;
            }
            let diff = if is_read_only_call {
                None
            } else {
                tools.take_diff().map(|d| model.redact_sensitive(&d))
            };
            record_tool_observation(
                call,
                tool_ok,
                &observation,
                diff,
                context.map(|(r, _)| r),
                limits,
                total_calls.saturating_sub(call_idx + 1) as u64,
                &mut output_bytes,
                &mut turn_tool_tokens,
                &mut tool_output_bounded,
                &mut active_reads,
                &mut full_messages,
                &mut messages,
            );
            if !is_read_only_call {
                if let Some((root, config)) = context {
                    let state = crate::agent::session::session_state(tools)?;
                    if call.name == "run_command" {
                        if let Some(cmd) = config.verification.test_command.as_deref() {
                            if state.log.entries.iter().skip(edits_before).any(|e| {
                                e.kind == crate::gate::ToolKind::RunCommand && e.detail == cmd
                            }) {
                                tools
                                    .set_test_workspace_hash(crate::agent::session::workspace_hash(
                                        root,
                                    )?)
                                    .map_err(ModelError::Other)?;
                            }
                        }
                    }
                    let mutated_files = state.log.entries.iter().skip(edits_before).any(|e| {
                        matches!(
                            e.kind,
                            crate::gate::ToolKind::FileEdit
                                | crate::gate::ToolKind::CommandFileChange
                        )
                    });
                    if mutated_files {
                        tracker.on_workspace_edit();
                        active_reads.clear();
                    }
                    if let Some(path) = edit_path {
                        if state
                            .log
                            .entries
                            .iter()
                            .skip(edits_before)
                            .any(|e| e.kind == crate::gate::ToolKind::FileEdit)
                        {
                            if tool_ok && declared_scope {
                                retried_scope |= scope_retries.remove(&path);
                            }
                            if let Some(hash) = before {
                                seen.entry((path.clone(), hash)).or_insert(1);
                            }
                            if let Some(hash) = state_hash(root, &path)? {
                                let count = seen.entry((path.clone(), hash)).or_default();
                                if *count >= 2 {
                                    no_progress = Some((path, *count + 1));
                                    break 'agent ExitReason::NoProgress;
                                }
                                *count += 1;
                                if *count == 2 && recovery_note.is_none() {
                                    recovery_note = Some(format!(
                                        "Note: '{path}' returned to an earlier state. Avoid edit-revert-edit cycles; verify what failed before editing again."
                                    ));
                                }
                            }
                        }
                    }
                } else if tool_ok && is_file_edit {
                    tracker.on_workspace_edit();
                    active_reads.clear();
                }
            }
            match tracker.record(
                call,
                &observation,
                tool_ok,
                limits.max_no_progress_recoveries,
            ) {
                ProgressOutcome::Continue(note) => {
                    if note.is_some() {
                        recovery_note = note;
                    }
                }
                ProgressOutcome::Halt(label, count) => {
                    no_progress = Some((label, count));
                    break 'agent ExitReason::NoProgress;
                }
            }
            call_idx += 1;
        }
        if let Some(note) = recovery_note {
            let msg = Message::nudge(note);
            full_messages.push(msg.clone());
            messages.push(msg);
        }

        if limits.trace {
            if let Some((root, _)) = context {
                let names = response
                    .tool_calls
                    .iter()
                    .map(|c| {
                        if tool_schemas.iter().any(|s| s.name == c.name) {
                            c.name.as_str()
                        } else {
                            "unknown"
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let wait = tools.approval_wait().saturating_sub(wait_before);
                trace_step(
                    root,
                    steps,
                    &names,
                    response.tool_calls.iter().map(|c| c.arguments.len()).sum(),
                    output_bytes,
                    &req_usage,
                    network_retries as u64,
                    run_usage.compactions,
                    step_compaction,
                    (model_time, tool_start.elapsed().saturating_sub(wait), wait),
                )?;
            }
        }
        if let Some(window) = limits.context_window.filter(|w| *w > 0) {
            if crate::discipline::compaction::compaction_due(
                steps,
                last_compaction_step,
                response
                    .usage
                    .input_tokens
                    .saturating_add(response.usage.output_tokens),
                window,
            ) {
                let reserve = crate::discipline::compaction::output_reserve_for(
                    window,
                    limits.max_output_tokens,
                );
                let before_est = request_input_tokens;
                compact_history(
                    &mut messages,
                    &full_messages,
                    initial_idx,
                    &mut archive_base,
                    tools,
                    context,
                    window,
                    &system_prompt,
                    &tool_schemas_json,
                    reserve,
                    limits.conversation_id.as_deref(),
                )?;
                active_reads.clear();
                compacted_in_run = true;
                run_usage.compactions += 1;
                last_compaction_step = Some(steps);
                let after_est = crate::discipline::compaction::estimate_request_tokens(
                    &system_prompt,
                    &messages,
                    &tool_schemas_json,
                );
                if limits.trace {
                    if let Some((root, _)) = context {
                        let _ = trace_compaction(
                            root,
                            steps,
                            before_est,
                            after_est,
                            run_usage.compactions,
                        );
                    }
                }
                limits.emit(ProgressEvent::Compacted {
                    before_tokens: before_est,
                    after_tokens: after_est,
                });
            }
        }
    };

    close_dangling_tool_calls(&mut messages);
    if compacted_in_run || tool_output_bounded {
        close_dangling_tool_calls(&mut full_messages);
    }

    let state = crate::agent::session::session_state(tools)?;
    let turn_log = crate::gate::tool_log::ToolLog {
        entries: state
            .log
            .entries
            .get(log_start..)
            .unwrap_or_default()
            .to_vec(),
        test_workspace_hash: state.log.test_workspace_hash.clone(),
        ..Default::default()
    };
    let distinct = |kind| crate::agent::session::distinct_details(&turn_log, kind);
    let default_config = crate::config::Config::default();
    let (root, config) = context.unwrap_or((std::path::Path::new("."), &default_config));
    let tests_changed = crate::gate::agent_test_changes(root, config, &turn_log, &state.changes)
        .0
        .len();
    let summary = TaskSummary {
        steps,
        tokens_in: run_usage.input_tokens,
        tokens_out: run_usage.output_tokens,
        files_edited: distinct(crate::gate::ToolKind::FileEdit),
        tests_changed,
        files_changed_by_commands: distinct(crate::gate::ToolKind::CommandFileChange),
        files_outside_scope: distinct(crate::gate::ToolKind::OutsideScope),
        dependencies_added: turn_log
            .entries
            .iter()
            .filter(|e| e.kind == crate::gate::ToolKind::DependencyJustification)
            .count(),
        generated_artifacts: distinct(crate::gate::ToolKind::GeneratedArtifact),
    };

    Ok(LoopResult {
        exit_reason,
        steps,
        total_input_tokens: run_usage.input_tokens,
        total_output_tokens: run_usage.output_tokens,
        compactions: run_usage.compactions as usize,
        usage: run_usage,
        last_request_usage,
        messages,
        full_messages: (compacted_in_run || tool_output_bounded).then_some(full_messages),
        summary: Some(summary),
        verification,
        verification_outcome,
        policy_rejected: policy_rejected
            || !scope_retries.is_empty()
            || (retried_scope && verification_outcome != VerificationOutcome::Verified),
        no_progress,
        fallback_models: used_fallback_models,
    })
}

#[cfg(test)]
mod verification_outcome_tests {
    use super::has_meaningful_changes;
    use std::path::PathBuf;

    #[test]
    fn generated_artifacts_do_not_count_as_verified_changes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_meaningful_changes(
            dir.path(),
            &[(
                PathBuf::from("__pycache__/module.pyc"),
                String::new(),
                "compiled".into(),
            )]
        ));
        assert!(has_meaningful_changes(
            dir.path(),
            &[(
                PathBuf::from("src/main.rs"),
                String::new(),
                "fn main() {}".into(),
            )]
        ));
    }
}

fn has_meaningful_changes(
    root: &std::path::Path,
    changes: &[(std::path::PathBuf, String, String)],
) -> bool {
    let artifacts = crate::gate::ArtifactFilter::new(root);
    changes
        .iter()
        .any(|(path, _, _)| !artifacts.is_artifact(path))
}

fn fallback_eligible(result: &Result<crate::agent::Response, ModelError>) -> bool {
    match result {
        Err(ModelError::Network(reason)) => retryable_network_error(reason),
        Err(
            ModelError::Timeout(_)
            | ModelError::RateLimited
            | ModelError::Http {
                status: 408 | 429 | 500 | 502 | 503 | 504 | 529,
                ..
            },
        ) => true,
        _ => false,
    }
}

fn flush_stream_progress(
    limits: &LoopLimits,
    text: &str,
    reasoning: &str,
    sent: &mut (usize, usize),
    tool: &mut Option<(String, usize)>,
) {
    if text.len() != sent.0 && !text.trim().is_empty() {
        limits.emit(ProgressEvent::Assistant {
            text: text.to_owned(),
        });
        sent.0 = text.len();
    }
    if reasoning.len() != sent.1 && !reasoning.trim().is_empty() {
        limits.emit(ProgressEvent::Reasoning {
            text: reasoning.to_owned(),
        });
        sent.1 = reasoning.len();
    }
    if let Some((name, argument_bytes)) = tool.take() {
        limits.emit(ProgressEvent::ToolArguments {
            name,
            argument_bytes,
        });
    }
}

struct Completion {
    result: Result<crate::agent::Response, ModelError>,
    first_output_ms: Option<u64>,
    callback_us: Option<u64>,
}

fn complete_request(
    model: &dyn Model,
    req: &Request,
    cancel: &CancelToken,
    limits: &LoopLimits,
) -> Completion {
    if !limits.stream || limits.progress.is_none() {
        return Completion {
            result: model.complete_cancellable(req, Some(cancel)),
            first_output_ms: None,
            callback_us: None,
        };
    }
    let start = Instant::now();
    let mut first_output_ms = None;
    let mut callback_us = 0u64;
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool = None;
    let mut sent = (0, 0);
    let mut last_flush: Option<Instant> = None;
    let result = model.complete_stream_cancellable(req, Some(cancel), &mut |chunk| {
        let callback_start = Instant::now();
        first_output_ms
            .get_or_insert_with(|| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX));
        match chunk {
            StreamChunk::Text(delta) => text.push_str(delta),
            StreamChunk::Reasoning(delta) => reasoning.push_str(delta),
            StreamChunk::ToolArguments {
                name,
                argument_bytes,
            } => tool = Some((name.to_owned(), argument_bytes)),
        }
        // Coalesce snapshots before they enter frontend queues, always flushing the final state.
        if last_flush.is_none_or(|last| last.elapsed() >= Duration::from_millis(32)) {
            flush_stream_progress(limits, &text, &reasoning, &mut sent, &mut tool);
            last_flush = Some(Instant::now());
        }
        callback_us = callback_us.saturating_add(
            u64::try_from(callback_start.elapsed().as_micros()).unwrap_or(u64::MAX),
        );
    });
    let flush_start = Instant::now();
    flush_stream_progress(limits, &text, &reasoning, &mut sent, &mut tool);
    callback_us = callback_us
        .saturating_add(u64::try_from(flush_start.elapsed().as_micros()).unwrap_or(u64::MAX));
    Completion {
        result,
        first_output_ms,
        callback_us: Some(callback_us),
    }
}

fn estimate_response_output_tokens(response: &crate::agent::model::Response) -> u64 {
    let text_toks = response
        .text
        .as_deref()
        .map(crate::discipline::compaction::estimate_tokens)
        .unwrap_or(0);
    let call_toks: u64 = response
        .tool_calls
        .iter()
        .map(|c| {
            crate::discipline::compaction::estimate_tokens(&c.name)
                .saturating_add(crate::discipline::compaction::estimate_tokens(&c.arguments))
        })
        .sum();
    text_toks.saturating_add(call_toks)
}

fn merge_budget(
    overrides: &crate::config::BudgetConfig,
    from_config: Option<&crate::config::BudgetConfig>,
) -> crate::config::BudgetConfig {
    let base = from_config.cloned().unwrap_or_default();
    crate::config::BudgetConfig {
        max_input_tokens: overrides.max_input_tokens.or(base.max_input_tokens),
        max_output_tokens: overrides.max_output_tokens.or(base.max_output_tokens),
        max_total_tokens: overrides.max_total_tokens.or(base.max_total_tokens),
        max_cost_usd_micros: overrides.max_cost_usd_micros.or(base.max_cost_usd_micros),
    }
}

fn budget_exceeded(
    budget: &crate::config::BudgetConfig,
    initial: &UsageTotals,
    run: &UsageTotals,
) -> bool {
    if budget.is_empty() {
        return false;
    }
    let total_in = initial
        .effective_input_tokens()
        .saturating_add(run.effective_input_tokens());
    let total_out = initial
        .effective_output_tokens()
        .saturating_add(run.effective_output_tokens());
    let total_all = total_in.saturating_add(total_out);
    if budget.max_input_tokens.is_some_and(|max| total_in >= max) {
        return true;
    }
    if budget.max_output_tokens.is_some_and(|max| total_out >= max) {
        return true;
    }
    if budget.max_total_tokens.is_some_and(|max| total_all >= max) {
        return true;
    }
    if let Some(max_micros) = budget.max_cost_usd_micros {
        let total_pico = initial.cost_pico_usd.saturating_add(run.cost_pico_usd);
        if total_pico >= (max_micros as u128).saturating_mul(1_000_000) {
            return true;
        }
    }
    false
}

fn append_trace(root: &std::path::Path, entry: &serde_json::Value) -> Result<(), ModelError> {
    use std::io::Write;
    let dir = crate::state::dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| ModelError::Other(e.to_string()))?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("trace.jsonl"))
        .map_err(|e| ModelError::Other(e.to_string()))?;
    writeln!(file, "{entry}").map_err(|e| ModelError::Other(e.to_string()))
}

#[allow(clippy::too_many_arguments)]
fn trace_step(
    root: &std::path::Path,
    step: usize,
    tool_name: &str,
    argument_bytes: usize,
    output_bytes: usize,
    req_usage: &RequestUsage,
    retries: u64,
    compactions: u64,
    compaction_stats: Option<(u64, u64)>,
    timings: (Duration, Duration, Duration),
) -> Result<(), ModelError> {
    let entry = serde_json::json!({
        "step": step,
        "model": req_usage.model,
        "first_output_ms": req_usage.first_output_ms,
        "stream_callback_us": req_usage.stream_callback_us,
        "tool_name": tool_name,
        "argument_bytes": argument_bytes,
        "output_bytes": output_bytes,
        "input_tokens": req_usage.usage.input_tokens,
        "output_tokens": req_usage.usage.output_tokens,
        "cached_input_tokens": req_usage.usage.cached_input_tokens,
        "cache_write_tokens": req_usage.usage.cache_write_tokens,
        "reasoning_tokens": req_usage.usage.reasoning_tokens,
        "usage_reported": req_usage.provider_reported,
        "estimated_input_tokens": req_usage.estimated_input_tokens,
        "estimated_output_tokens": req_usage.estimated_output_tokens,
        "system_prompt_tokens": req_usage.overhead.system_prompt_tokens,
        "tool_schema_tokens": req_usage.overhead.tool_schema_tokens,
        "message_tokens": req_usage.overhead.message_tokens,
        "retries": retries,
        "compactions": compactions,
        "compaction_before_tokens": compaction_stats.map(|(b, _)| b),
        "compaction_after_tokens": compaction_stats.map(|(_, a)| a),
        "cost_pico_usd": req_usage.cost_pico_usd.map(|p| u64::try_from(p).unwrap_or(u64::MAX)),
        "model_ms": timings.0.as_millis(),
        "tool_ms": timings.1.as_millis(),
        "approval_wait_ms": timings.2.as_millis(),
    });
    append_trace(root, &entry)
}

fn trace_compaction(
    root: &std::path::Path,
    step: usize,
    before_tokens: u64,
    after_tokens: u64,
    compactions: u64,
) -> Result<(), ModelError> {
    let entry = serde_json::json!({
        "step": step,
        "tool_name": "(compaction)",
        "compactions": compactions,
        "compaction_before_tokens": before_tokens,
        "compaction_after_tokens": after_tokens,
    });
    append_trace(root, &entry)
}

const MAX_PARALLEL_READ_WORKERS: usize = 4;

fn execute_read_batch(
    tools: &ToolRegistry,
    batch: &[crate::agent::ToolCall],
    limits: &LoopLimits,
    run_start: Instant,
) -> Vec<Option<Result<String, crate::tools::ToolError>>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get().clamp(2, MAX_PARALLEL_READ_WORKERS))
        .min(batch.len());
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Result<String, crate::tools::ToolError>>>> =
        (0..batch.len()).map(|_| Mutex::new(None)).collect();

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if limits.is_cancelled() || run_start.elapsed() >= limits.max_wall_time {
                    break;
                }
                let idx = next.fetch_add(1, Ordering::Relaxed);
                if idx >= batch.len() {
                    break;
                }
                let call_start = Instant::now();
                let mut res = tools.execute_classified(&batch[idx]);
                let dur = call_start.elapsed();
                if let Some(t) = limits.tool_timeout.filter(|t| dur > *t) {
                    res = Err(crate::tools::ToolError::Execution(format!(
                        "timed out after {:?}",
                        t
                    )));
                }
                if let Ok(mut guard) = slots[idx].lock() {
                    *guard = Some(res);
                }
            });
        }
    });

    slots
        .into_iter()
        .map(|slot| slot.into_inner().ok().flatten())
        .collect()
}

fn bound_turn_observation(
    root: Option<&std::path::Path>,
    candidate: &str,
    turn_tool_tokens: &mut u64,
    remaining_calls: u64,
) -> String {
    let reserve_tokens = remaining_calls.saturating_mul(32);
    let rem_tokens = 6_000u64
        .saturating_sub(*turn_tool_tokens)
        .saturating_sub(reserve_tokens);
    let remaining_bytes =
        (rem_tokens.saturating_mul(3)).min(crate::tools::TOOL_OUTPUT_CAP as u64) as usize;
    let bounded = if remaining_bytes < 160 {
        let ref_line =
            match root.and_then(|r| crate::tools::cap::save_tool_output(r, candidate).ok()) {
                Some((ref_id, _)) => format!("[bounded; read_tool_output ref_id=\"{ref_id}\"]"),
                None => "[bounded: turn tool token budget reached]".to_owned(),
            };
        let max_bytes = (6_000u64.saturating_sub(*turn_tool_tokens) * 3) as usize;
        if ref_line.len() <= max_bytes {
            ref_line
        } else {
            crate::tools::truncate_output(&ref_line, max_bytes)
        }
    } else {
        crate::tools::bound_tool_output_with_ref(root, candidate, remaining_bytes)
    };
    *turn_tool_tokens =
        turn_tool_tokens.saturating_add(crate::discipline::compaction::estimate_tokens(&bounded));
    bounded
}

#[allow(clippy::too_many_arguments)]
fn record_tool_observation(
    call: &crate::agent::ToolCall,
    tool_ok: bool,
    observation: &str,
    diff: Option<String>,
    root: Option<&std::path::Path>,
    limits: &LoopLimits,
    remaining_calls: u64,
    output_bytes: &mut usize,
    turn_tool_tokens: &mut u64,
    tool_output_bounded: &mut bool,
    active_reads: &mut Vec<ActiveRead>,
    full_messages: &mut Vec<Message>,
    messages: &mut Vec<Message>,
) {
    limits.emit(ProgressEvent::ToolResult {
        name: call.name.clone(),
        ok: tool_ok,
        preview: preview_lines(observation),
        diff,
    });
    *output_bytes += observation.len();
    let deduped = if tool_ok && call.name == "read_file" {
        root.and_then(|r| {
            dedup_or_record_read(
                r,
                call,
                observation,
                messages,
                remaining_calls as usize,
                active_reads,
            )
        })
    } else {
        None
    };
    let candidate = deduped.as_deref().unwrap_or(observation);
    let bounded = bound_turn_observation(root, candidate, turn_tool_tokens, remaining_calls);
    if bounded.len() < observation.len() {
        *tool_output_bounded = true;
    }
    full_messages.push(Message::tool(observation.to_owned(), &call.id));
    messages.push(Message::tool(bounded, &call.id));
}

#[derive(Debug, Clone)]
struct ActiveRead {
    canonical_path: std::path::PathBuf,
    sha256: String,
    start_line: usize,
    end_line: usize,
    msg_idx: usize,
}

fn dedup_or_record_read(
    root: &std::path::Path,
    call: &crate::agent::ToolCall,
    observation: &str,
    messages: &[Message],
    remaining_calls: usize,
    active_reads: &mut Vec<ActiveRead>,
) -> Option<String> {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).ok()?;
    let rel_path = args.get("path").and_then(|v| v.as_str())?;
    let canonical = crate::guard::canonicalize(root, std::path::Path::new(rel_path)).ok()?;
    let sha = state_hash(root, rel_path).ok().flatten()?;
    let req_start = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|v| (v as usize).max(1))
        .unwrap_or(1);
    let mut req_end = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(usize::MAX);
    if let Some(pos) = observation.find("... [output truncated at line ") {
        let rest = &observation[pos + "... [output truncated at line ".len()..];
        if let Some(num) = rest
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<usize>().ok())
        {
            req_end = req_end.min(num);
        }
    }

    active_reads.retain(|entry| {
        messages
            .get(entry.msg_idx)
            .is_some_and(|m| m.role == Role::Tool && m.tool_call_id.is_some())
            && (entry.canonical_path != canonical || entry.sha256 == sha)
            && {
                // This result and the rest of the turn also push the earlier read back.
                let newer = messages[entry.msg_idx + 1..]
                    .iter()
                    .filter(|m| m.role == Role::Tool)
                    .count()
                    + 1
                    + remaining_calls;
                newer < RECENT_KEEP || !is_ageable(&messages[entry.msg_idx].content)
            }
    });

    if let Some(hit) = active_reads.iter().find(|entry| {
        entry.canonical_path == canonical
            && entry.sha256 == sha
            && entry.start_line <= req_start
            && entry.end_line >= req_end
    }) {
        let short_sha = &sha[..sha.len().min(12)];
        let end_label = if hit.end_line == usize::MAX {
            "EOF".to_owned()
        } else {
            hit.end_line.to_string()
        };
        return Some(format!(
            "[unchanged since earlier active read of '{rel_path}' lines {}..={} (sha256:{short_sha}); reuse prior context]",
            hit.start_line, end_label
        ));
    }

    active_reads.push(ActiveRead {
        canonical_path: canonical,
        sha256: sha,
        start_line: req_start,
        end_line: req_end,
        msg_idx: messages.len(),
    });
    None
}

fn state_hash(root: &std::path::Path, path: &str) -> Result<Option<String>, ModelError> {
    use sha2::{Digest, Sha256};
    let path = std::path::Path::new(path);
    if path.components().any(|c| c.as_os_str() == ".env") {
        return Ok(None);
    }
    let path = match crate::guard::check_write_path(root, path) {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };
    match std::fs::read(path) {
        Ok(data) => Ok(Some(format!("{:x}", Sha256::digest(data)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ModelError::Other(e.to_string())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionRecord {
    name: String,
    args: String,
    obs_hash: String,
    tool_ok: bool,
    edit_epoch: usize,
}

enum ProgressOutcome {
    Continue(Option<String>),
    Halt(String, usize),
}

#[derive(Default)]
struct ProgressTracker {
    edit_epoch: usize,
    identical_streak: usize,
    last_fingerprint: Option<(String, String, String)>,
    prior_reads: HashMap<(String, String), (usize, String)>,
    redundant_unchanged_reads: usize,
    recent: VecDeque<ActionRecord>,
    recovery_attempts: usize,
}

impl ProgressTracker {
    fn on_workspace_edit(&mut self) {
        self.edit_epoch += 1;
        self.redundant_unchanged_reads = 0;
        self.last_fingerprint = None;
        self.identical_streak = 0;
    }

    fn record(
        &mut self,
        call: &crate::agent::model::ToolCall,
        observation: &str,
        tool_ok: bool,
        max_recoveries: usize,
    ) -> ProgressOutcome {
        let args = canonical_tool_args(&call.name, &call.arguments);
        let obs_hash = sha256_str(observation);
        let is_read_search = matches!(call.name.as_str(), "read_file" | "glob" | "grep");

        if is_read_search {
            let fp = (call.name.clone(), args.clone(), obs_hash.clone());
            if self.last_fingerprint.as_ref() == Some(&fp) {
                self.identical_streak += 1;
            } else {
                self.identical_streak = 1;
                self.last_fingerprint = Some(fp);
            }
            if self.identical_streak >= 3 {
                let label = format!("{} {}", call.name, call_summary(&call.arguments));
                return ProgressOutcome::Halt(label.trim().to_string(), self.identical_streak);
            }
        } else {
            self.last_fingerprint = None;
            self.identical_streak = 0;
        }

        let mut note = (self.identical_streak == 2).then(|| {
            if tool_ok {
                format!(
                    "Note: repeated identical '{} {}' with unchanged output. Use the prior result or try a different target.",
                    call.name,
                    call_summary(&call.arguments)
                )
            } else {
                format!(
                    "Note: '{} {}' failed identically twice. Check the path or arguments, or change approach.",
                    call.name,
                    call_summary(&call.arguments)
                )
            }
        });

        if tool_ok && is_read_search {
            let key = (call.name.clone(), args.clone());
            if let Some((prev_epoch, prev_obs)) = self.prior_reads.get(&key) {
                if *prev_epoch == self.edit_epoch && *prev_obs == obs_hash {
                    self.redundant_unchanged_reads += 1;
                    if self.redundant_unchanged_reads >= 2 && note.is_none() {
                        note = Some(format!(
                            "Loop detected: repeated unchanged '{} {}' without edits. Apply changes or inspect a different file.",
                            call.name,
                            call_summary(&call.arguments)
                        ));
                    }
                } else {
                    self.redundant_unchanged_reads = 0;
                    self.prior_reads
                        .insert(key, (self.edit_epoch, obs_hash.clone()));
                }
            } else {
                self.redundant_unchanged_reads = 0;
                self.prior_reads
                    .insert(key, (self.edit_epoch, obs_hash.clone()));
            }
        }

        if self.recent.len() >= 16 {
            self.recent.pop_front();
        }
        self.recent.push_back(ActionRecord {
            name: call.name.clone(),
            args,
            obs_hash,
            tool_ok,
            edit_epoch: self.edit_epoch,
        });

        let len = self.recent.len();
        let abab = len >= 4 && {
            let (r0, r1, r2, r3) = (
                &self.recent[len - 4],
                &self.recent[len - 3],
                &self.recent[len - 2],
                &self.recent[len - 1],
            );
            r0 == r2 && r1 == r3 && r0 != r1 && r0.edit_epoch == r3.edit_epoch
        };
        let failing_cmd_repeat = len >= 3 && {
            let (r0, r1, r2) = (
                &self.recent[len - 3],
                &self.recent[len - 2],
                &self.recent[len - 1],
            );
            r0.name == "run_command"
                && r0 == r1
                && r1 == r2
                && (!r0.tool_ok || observation_looks_failed(observation))
        };

        let redundant_reads_stall = self.redundant_unchanged_reads >= 3;
        if abab || failing_cmd_repeat || redundant_reads_stall {
            self.recovery_attempts += 1;
            if self.recovery_attempts > max_recoveries {
                let label = if abab {
                    let a = &self.recent[len - 2].name;
                    let b = &self.recent[len - 1].name;
                    format!("{a} <-> {b}")
                } else if redundant_reads_stall {
                    format!("{} {}", call.name, call_summary(&call.arguments))
                } else {
                    format!("run_command {}", call_summary(&call.arguments))
                };
                return ProgressOutcome::Halt(label.trim().to_string(), self.recovery_attempts);
            }
            let feedback = if abab {
                let a = &self.recent[len - 2];
                let b = &self.recent[len - 1];
                format!(
                    "Loop detected (recovery {}/{}): alternating calls ({} <-> {}) produced identical outputs without workspace changes. Change approach, edit code, or answer.",
                    self.recovery_attempts, max_recoveries, a.name, b.name
                )
            } else if redundant_reads_stall {
                format!(
                    "Loop detected (recovery {}/{}): repeated unchanged reads/searches without workspace edits. Use the collected context to edit code or answer.",
                    self.recovery_attempts, max_recoveries
                )
            } else {
                format!(
                    "Loop detected (recovery {}/{}): '{}' failed identically 3 times without intervening edits. Inspect the failure and change code or command.",
                    self.recovery_attempts,
                    max_recoveries,
                    call_summary(&call.arguments)
                )
            };
            self.recent.clear();
            self.redundant_unchanged_reads = 0;
            note = Some(feedback);
        }

        ProgressOutcome::Continue(note)
    }
}

fn observation_looks_failed(obs: &str) -> bool {
    let lower = obs.trim().to_ascii_lowercase();
    lower.starts_with("error")
        || lower.starts_with("failed")
        || lower.contains("exit code: some(")
        || lower.contains("command exited with code ")
}

fn sha256_str(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn canonical_tool_args(name: &str, raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.trim().to_string();
    };
    if let Some(obj) = val.as_object_mut() {
        let keys: Vec<String> = obj.keys().cloned().collect();
        for k in keys {
            if obj.get(&k).is_some_and(serde_json::Value::is_null) {
                obj.remove(&k);
            }
        }
        if let Some(path) = obj
            .get("path")
            .and_then(|v| v.as_str())
            .map(normalize_rel_path)
        {
            if name == "grep" && (path.is_empty() || path == ".") {
                obj.remove("path");
            } else {
                obj.insert("path".into(), serde_json::Value::String(path));
            }
        }
        if name == "glob" {
            if let Some(pat) = obj
                .get("pattern")
                .and_then(|v| v.as_str())
                .map(normalize_rel_path)
            {
                obj.insert("pattern".into(), serde_json::Value::String(pat));
            }
        }
    }
    serde_json::to_string(&val).unwrap_or_else(|_| raw.trim().to_string())
}

fn normalize_rel_path(path: &str) -> String {
    let mut p = path.trim();
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    if p.len() > 1 {
        p = p.trim_end_matches('/');
    }
    p.to_string()
}

/// A turn cut short (cancel, step limit) can end on tool calls without results, which providers
/// reject on the next request. Answer each one so the conversation stays valid.
pub(crate) fn close_dangling_tool_calls(messages: &mut Vec<Message>) {
    let Some(last_call) = messages
        .iter()
        .rposition(|m| m.role == Role::Assistant && !m.tool_calls.is_empty())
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
        messages.push(Message::tool("Error: not run (the turn stopped)", id));
    }
}
