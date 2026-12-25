use crate::agent::model::{Message, Role};
use crate::config::Config;
use crate::discipline::tasks::TaskList;
use crate::gate::tool_log::{ToolKind, ToolLog};
use crate::manifest::record::StepManifest;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const SUMMARY_HEADER: &str = "--- HARNESS DETERMINISTIC COMPACTION SUMMARY ---";
const SUMMARY_FOOTER: &str = "------------------------------------------------";

pub struct CompactionContext<'a> {
    pub context_window: u64,
    pub active_manifest: Option<&'a StepManifest>,
    pub current_diff: &'a str,
    pub config: &'a Config,
    pub tool_log: &'a ToolLog,
}

/// Consecutive compactions without new work do not shrink history; require steps between them.
pub const COMPACTION_COOLDOWN_STEPS: usize = 2;

/// Returns true when total tokens burned exceeds 75% of the configured context window.
pub fn should_compact(total_tokens: u64, context_window: u64) -> bool {
    if context_window == 0 {
        return false;
    }
    u128::from(total_tokens) * 4 > u128::from(context_window) * 3
}

pub fn compaction_due(
    step: usize,
    last_compaction_step: Option<usize>,
    total_tokens: u64,
    context_window: u64,
) -> bool {
    let cooled = last_compaction_step
        .is_none_or(|last| step.saturating_sub(last) >= COMPACTION_COOLDOWN_STEPS);
    cooled && should_compact(total_tokens, context_window)
}

/// Rough token estimate for prompt budgeting: one token per three bytes, rounded up.
/// Deliberately conservative for ASCII code (real tokenizers average nearer four bytes).
pub fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(3)
}

/// Rough token estimate for an attached image, bounded so large screenshots trigger compaction
/// without falsely overflowing standard vision windows on a single turn.
pub fn estimate_image_tokens(image: &crate::agent::ImageAttachment) -> u64 {
    1_600 + (image.data.len() as u64 / 1024).min(16_384)
}

pub fn estimate_message_tokens(messages: &[Message]) -> u64 {
    messages
        .iter()
        .map(|m| {
            let calls: u64 = m
                .tool_calls
                .iter()
                .map(|call| 4 + estimate_tokens(&call.name) + estimate_tokens(&call.arguments))
                .sum();
            let images: u64 = m.images.iter().map(estimate_image_tokens).sum();
            4 + estimate_tokens(&m.content) + calls + images
        })
        .sum()
}

/// Estimated size of the complete next request. Provider usage is unavailable before a request,
/// so the pre-flight check must include the system prompt, all messages (including new tool
/// results) and the tool schemas.
pub fn estimate_request_tokens(
    system_prompt: &str,
    messages: &[Message],
    tool_schemas_json: &str,
) -> u64 {
    estimate_tokens(system_prompt)
        + estimate_message_tokens(messages)
        + estimate_tokens(tool_schemas_json)
        + 16
}

/// Tokens kept free for the answer and estimator error. Scales with the window; capped so a
/// large model does not reserve half its context.
pub fn output_reserve(context_window: u64) -> u64 {
    if context_window == 0 {
        return 0;
    }
    (context_window / 4).clamp(512, 16_384)
}

pub fn output_reserve_for(context_window: u64, max_output_tokens: Option<u64>) -> u64 {
    let base = output_reserve(context_window);
    match max_output_tokens {
        Some(max_out) if max_out > 0 => base.min(max_out).max(512.min(context_window)),
        _ => base,
    }
}

/// Deterministic, model-call-free compaction. Pins manifest, current diff, config, and last test result.
pub fn compact_messages(messages: &[Message], ctx: &CompactionContext) -> Vec<Message> {
    build_compacted(messages, ctx, None, None, true)
}

/// Bounded compaction: trims optional diff / retained turns if needed to stay within
/// `ctx.context_window`, and returns an explicit error if mandatory context still overflows.
pub fn compact_messages_bounded(
    messages: &[Message],
    ctx: &CompactionContext,
    system_prompt: &str,
    tool_schemas_json: &str,
    reserve: u64,
    archive_ref: Option<&str>,
) -> Result<Vec<Message>, String> {
    compact_messages_bounded_with_tasks(
        messages,
        ctx,
        system_prompt,
        tool_schemas_json,
        reserve,
        archive_ref,
        None,
    )
}

pub fn compact_messages_bounded_with_tasks(
    messages: &[Message],
    ctx: &CompactionContext,
    system_prompt: &str,
    tool_schemas_json: &str,
    reserve: u64,
    archive_ref: Option<&str>,
    tasks: Option<&TaskList>,
) -> Result<Vec<Message>, String> {
    if messages.is_empty() {
        return Ok(Vec::new());
    }
    let mut compacted = build_compacted(messages, ctx, archive_ref, tasks, true);
    if ctx.context_window == 0 {
        return Ok(compacted);
    }
    let fits = |msgs: &[Message]| {
        estimate_request_tokens(system_prompt, msgs, tool_schemas_json).saturating_add(reserve)
            <= ctx.context_window
    };
    if fits(&compacted) {
        return Ok(compacted);
    }
    compacted = build_compacted(messages, ctx, archive_ref, tasks, false);
    if fits(&compacted) {
        return Ok(compacted);
    }
    if compacted.len() > 2 {
        let unseen_images = unseen_active_images(messages);
        if !unseen_images.is_empty() && compacted[0].images.is_empty() {
            compacted[0].images = unseen_images;
        }
        compacted.truncate(2);
        if fits(&compacted) {
            return Ok(compacted);
        }
    }
    let est = estimate_request_tokens(system_prompt, &compacted, tool_schemas_json)
        .saturating_add(reserve);
    Err(format!(
        "mandatory context (~{est} tokens incl. {reserve}-token output reserve) exceeds the {}-token context window",
        ctx.context_window
    ))
}

fn unseen_active_user_index(messages: &[Message]) -> Option<usize> {
    let idx = messages
        .iter()
        .rposition(|m| m.role == Role::User && m.tool_call_id.is_none())?;
    if messages[idx + 1..]
        .iter()
        .any(|m| m.role == Role::Assistant)
    {
        None
    } else {
        Some(idx)
    }
}

fn unseen_active_images(messages: &[Message]) -> Vec<crate::agent::ImageAttachment> {
    unseen_active_user_index(messages)
        .map(|idx| messages[idx].images.clone())
        .unwrap_or_default()
}

#[derive(Default)]
struct PriorSummary {
    original_task: Option<String>,
    constraints: Vec<String>,
    errors: Vec<String>,
    tasks: Vec<String>,
    archive_ref: Option<String>,
}

fn is_summary_message(m: &Message) -> bool {
    m.role == Role::Assistant && m.content.starts_with(SUMMARY_HEADER)
}

fn parse_prior_summary(messages: &[Message]) -> PriorSummary {
    let mut prior = PriorSummary::default();
    let Some(summary) = messages.iter().rev().find(|m| is_summary_message(m)) else {
        return prior;
    };
    #[derive(Copy, Clone, PartialEq, Eq)]
    enum Section {
        None,
        Constraints,
        Errors,
        Tasks,
    }
    let mut section = Section::None;
    for raw in summary.content.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("Original task (first request): ") {
            if rest != "<none>" && !rest.is_empty() {
                prior.original_task = Some(rest.to_string());
            }
            section = Section::None;
        } else if let Some(rest) = line.strip_prefix("Archived History: ") {
            if rest != "<none>" && !rest.is_empty() {
                prior.archive_ref = Some(rest.to_string());
            }
            section = Section::None;
        } else if line == "Pinned Constraints & Decisions:" {
            section = Section::Constraints;
        } else if line == "Unresolved Errors:" {
            section = Section::Errors;
        } else if line == "Pinned Tasks:" {
            section = Section::Tasks;
        } else if line.starts_with("Files Modified:")
            || line.starts_with("Active State:")
            || line.starts_with("Verification:")
            || line.starts_with("Last Test Result:")
            || line.starts_with("Pinned Configuration:")
            || line.starts_with("Pinned Active Manifest:")
            || line.starts_with("Pinned Current Diff:")
            || line.starts_with("Earlier requests")
            || line == SUMMARY_FOOTER
        {
            section = Section::None;
        } else if let Some(item) = line.strip_prefix("- ") {
            if item != "none" && !item.is_empty() {
                match section {
                    Section::Constraints => push_unique(&mut prior.constraints, item, 12),
                    Section::Errors => push_unique(&mut prior.errors, item, 5),
                    Section::Tasks => prior.tasks.push(format!("- {item}")),
                    Section::None => {}
                }
            }
        }
    }
    prior
}

fn push_unique(list: &mut Vec<String>, candidate: &str, max_items: usize) {
    let clean = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return;
    }
    let key = clean.to_ascii_lowercase();
    if list
        .iter()
        .any(|existing| existing.to_ascii_lowercase() == key)
    {
        return;
    }
    if list.len() >= max_items {
        list.remove(0);
    }
    list.push(clean);
}

fn has_constraint_or_decision_cue(clause: &str) -> bool {
    let lower = clause.to_ascii_lowercase();
    [
        "must ",
        "mustn't",
        "never ",
        "do not ",
        "don't ",
        "only ",
        "constraint",
        "keep ",
        "preserve ",
        "avoid ",
        "decision",
        "decided",
        "rejected",
        "instead of",
        "without ",
        "always ",
        "require",
        "breaking",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
}

fn extract_constraints_and_decisions(messages: &[Message], prior: &[String]) -> Vec<String> {
    let mut items: Vec<String> = prior.to_vec();
    for msg in messages {
        if is_summary_message(msg) || !matches!(msg.role, Role::User | Role::Assistant) {
            continue;
        }
        for line in msg.content.lines() {
            for part in line.split("; ") {
                let trimmed = part.trim();
                if trimmed.len() < 8 || !has_constraint_or_decision_cue(trimmed) {
                    continue;
                }
                let bounded: String = trimmed.chars().take(220).collect();
                push_unique(&mut items, &bounded, 12);
            }
        }
    }
    items
}

fn is_error_observation(msg: &Message) -> bool {
    let trimmed = msg.content.trim();
    if trimmed.is_empty()
        || trimmed.contains("Error: not run (compaction happened")
        || trimmed.starts_with("[duplicate of ")
    {
        return false;
    }
    match msg.role {
        Role::Tool => {
            let lower = trimmed.to_ascii_lowercase();
            lower.starts_with("error")
                || lower.starts_with("failed")
                || lower.contains("panicked at")
                || lower.contains("exit code: some(")
        }
        Role::User => {
            crate::agent::loop_runner::is_harness_nudge(msg)
                && trimmed.starts_with("Verification blocked:")
        }
        _ => false,
    }
}

fn extract_unresolved_errors(
    messages: &[Message],
    prior: &[String],
    verification_fresh: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    for item in prior {
        if verification_fresh && item.starts_with("Verification blocked:") {
            continue;
        }
        push_unique(&mut errors, item, 5);
    }
    for msg in messages {
        if !is_error_observation(msg) {
            continue;
        }
        if verification_fresh && msg.content.starts_with("Verification blocked:") {
            continue;
        }
        let first_line = msg.content.lines().next().unwrap_or("").trim();
        let bounded: String = first_line.chars().take(240).collect();
        push_unique(&mut errors, &bounded, 5);
    }
    errors
}

fn short_sha256(text: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(text.as_bytes()));
    hex.chars().take(12).collect()
}

fn build_compacted(
    messages: &[Message],
    ctx: &CompactionContext,
    archive_ref: Option<&str>,
    tasks: Option<&TaskList>,
    include_diff: bool,
) -> Vec<Message> {
    if messages.is_empty() {
        return Vec::new();
    }

    let prior = parse_prior_summary(messages);
    let effective_archive = archive_ref.map(str::to_owned).or(prior.archive_ref.clone());

    let users: Vec<&Message> = messages
        .iter()
        .filter(|m| {
            m.role == Role::User
                && m.tool_call_id.is_none()
                && !crate::agent::loop_runner::is_harness_nudge(m)
        })
        .collect();
    let initial_goal = users
        .last()
        .map(|m| m.content.clone())
        .unwrap_or_else(|| "<no initial user instruction>".to_string());
    let original_task = prior.original_task.or_else(|| {
        (users.len() > 1).then(|| {
            let text: String = users[0].content.chars().take(500).collect();
            text.replace('\n', " ")
        })
    });
    let mut earlier: Vec<String> = Vec::new();
    for m in users.iter().take(users.len().saturating_sub(1)) {
        let single_line = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        if single_line == initial_goal {
            continue;
        }
        let text: String = single_line.chars().take(200).collect();
        push_unique(&mut earlier, &format!("- {text}"), 5);
    }

    let mut modified_files = HashSet::new();
    for entry in &ctx.tool_log.entries {
        if matches!(entry.kind, ToolKind::FileEdit | ToolKind::CommandFileChange) {
            modified_files.insert(entry.detail.clone());
        }
    }
    let mut files_list: Vec<String> = modified_files.into_iter().collect();
    files_list.sort();
    let files_display = if files_list.len() > 30 {
        let omitted = files_list.len() - 30;
        format!("{:?} (+{omitted} more)", &files_list[..30])
    } else {
        format!("{:?}", files_list)
    };

    let test_command = ctx.config.verification.test_command.as_deref();
    let last_test = ctx.tool_log.entries.iter().rev().find(|e| {
        e.kind == ToolKind::RunCommand && test_command.is_none_or(|command| e.detail == command)
    });
    let last_test_verbatim = last_test
        .map(|e| {
            format!(
                "Command: '{}', Exit Code: {:?}, Timestamp: {}",
                e.detail, e.exit_code, e.timestamp
            )
        })
        .unwrap_or_else(|| "No test command executed".to_string());
    let mut verification_fresh = false;
    let verification = match test_command {
        Some(command) => format!(
            "{command}: {}",
            match ctx.tool_log.check_status_for_command(command) {
                crate::gate::CheckStatus::Fresh => {
                    verification_fresh = true;
                    "passing (fresh)".to_string()
                }
                crate::gate::CheckStatus::Stale => {
                    "passing but stale after later edits".to_string()
                }
                crate::gate::CheckStatus::NotRun => "not run".to_string(),
                crate::gate::CheckStatus::Failed(code) => format!("failed (exit {code})"),
            }
        ),
        None => "no test command configured".to_string(),
    };

    let constraints = extract_constraints_and_decisions(messages, &prior.constraints);
    let constraints_block = if constraints.is_empty() {
        "- none".to_string()
    } else {
        constraints
            .iter()
            .map(|c| format!("- {c}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let unresolved_errors = extract_unresolved_errors(messages, &prior.errors, verification_fresh);
    let errors_block = if unresolved_errors.is_empty() {
        "- none".to_string()
    } else {
        unresolved_errors
            .iter()
            .map(|e| format!("- {e}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let active_state = format!(
        "{} file(s) modified; verification: {}",
        files_list.len(),
        verification
    );

    let pinned_config = format!(
        "Test Command: {:?}, Test Globs: {:?}",
        ctx.config.verification.test_command, ctx.config.verification.test_globs
    );
    let pinned_manifest = match ctx.active_manifest {
        Some(m) => format!(
            "Session: {}, Step: {}, Pre-Paths: {}, Post-Paths: {}",
            m.session_id,
            m.step_id,
            m.pre_state.len(),
            m.post_state.as_ref().map(|p| p.len()).unwrap_or(0)
        ),
        None => "No active manifest pinned".to_string(),
    };

    let diff_section = if !include_diff {
        if ctx.current_diff.is_empty() {
            String::new()
        } else {
            format!(
                "[diff omitted for context budget ({} bytes); {} file(s) modified; run `git diff`]",
                ctx.current_diff.len(),
                files_list.len()
            )
        }
    } else if ctx.context_window > 0 {
        let max_diff_bytes = (ctx.context_window as usize).saturating_mul(3) / 4;
        let max_diff_bytes = max_diff_bytes.min(12_000);
        if ctx.current_diff.len() > max_diff_bytes && max_diff_bytes > 0 {
            let cut: String = ctx.current_diff.chars().take(max_diff_bytes).collect();
            format!(
                "{cut}\n[... diff truncated ({} bytes total); run `git diff` ...]",
                ctx.current_diff.len()
            )
        } else {
            ctx.current_diff.to_string()
        }
    } else {
        ctx.current_diff.to_string()
    };

    let tasks_block = match tasks {
        Some(list) if !list.is_empty() => format!("\nPinned Tasks:\n{}", list.format_summary()),
        _ if !prior.tasks.is_empty() => format!("\nPinned Tasks:\n{}", prior.tasks.join("\n")),
        _ => String::new(),
    };

    let summary_text = format!(
        "{SUMMARY_HEADER}\n\
         Goal (the user's current request): {initial_goal}\n\
         Original task (first request): {}\n\
         Pinned Constraints & Decisions:\n{constraints_block}\n\
         Active State: {active_state}{tasks_block}\n\
         Unresolved Errors:\n{errors_block}\n\
         Archived History: {}\n\
         Earlier requests in this conversation (already handled):\n{}\n\
         Files Modified: {files_display}\n\
         Verification: {verification}\n\
         Last Test Result: {last_test_verbatim}\n\
         Pinned Configuration: {pinned_config}\n\
         Pinned Active Manifest: {pinned_manifest}\n\
         Pinned Current Diff:\n\
         {diff_section}\n\
         {SUMMARY_FOOTER}",
        original_task.unwrap_or_else(|| "<none>".to_string()),
        effective_archive.as_deref().unwrap_or("<none>"),
        if earlier.is_empty() {
            "- none".to_string()
        } else {
            earlier.join("\n")
        },
    );

    let unseen_idx = unseen_active_user_index(messages);
    let mut unseen_images = unseen_idx
        .map(|idx| messages[idx].images.clone())
        .unwrap_or_default();
    let mut compacted = Vec::new();
    compacted.push(Message::user(&initial_goal));
    compacted.push(Message {
        role: Role::Assistant,
        content: summary_text,
        tool_calls: Vec::new(),
        tool_call_id: None,
        images: Vec::new(),
        from_loop: None,
    });

    // Retain up to last 2 messages (e.g. latest assistant call and tool output)
    if messages.len() > 2 {
        let mut start = messages.len() - 2;
        if messages[start].role == Role::Tool {
            start = messages[..start]
                .iter()
                .rposition(|m| m.role == Role::Assistant && !m.tool_calls.is_empty())
                .unwrap_or(messages.len());
        }
        let retained_pairs: Vec<(usize, Message)> = messages[start..]
            .iter()
            .enumerate()
            .filter(|(_, m)| !is_summary_message(m))
            .map(|(off, m)| (start + off, m.clone()))
            .collect();
        let mut keep_unseen_at: Option<usize> = unseen_idx.and_then(|u_idx| {
            retained_pairs
                .iter()
                .position(|(orig_idx, _)| *orig_idx == u_idx)
        });
        let mut retained: Vec<Message> = retained_pairs.into_iter().map(|(_, m)| m).collect();
        // Avoid duplicating `initial_goal` when the tail only ends with that user turn.
        if retained.len() == 1
            && retained[0].role == Role::User
            && retained[0].content == initial_goal
        {
            retained.clear();
            keep_unseen_at = None;
        }
        drop_orphan_tools(&mut retained);
        if keep_unseen_at.is_some() {
            keep_unseen_at = retained
                .iter()
                .rposition(|m| m.role == Role::User && m.tool_call_id.is_none());
        }
        dedup_tool_observations(&mut retained);
        let ref_suffix = effective_archive
            .as_deref()
            .map(|p| format!("; full history: {p}"))
            .unwrap_or_default();
        for (ret_idx, m) in retained.iter_mut().enumerate() {
            if keep_unseen_at == Some(ret_idx) {
                unseen_images.clear();
            } else if !m.images.is_empty() {
                let count = m.images.len();
                m.images.clear();
                if !m.content.is_empty() {
                    m.content.push('\n');
                }
                m.content
                    .push_str(&format!("[{count} image(s) omitted in compacted context]"));
            }
            if m.content.len() > 1000 {
                let total_bytes = m.content.len();
                let digest = short_sha256(&m.content);
                let head: String = m.content.chars().take(300).collect();
                let tail: String = m
                    .content
                    .chars()
                    .rev()
                    .take(300)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                m.content = format!(
                    "{head}\n[... output truncated by compaction ...] ({total_bytes} bytes, sha256:{digest}{ref_suffix})\n{tail}"
                );
            }
        }
        compacted.extend(retained);
    }
    if !unseen_images.is_empty() {
        compacted[0].images = unseen_images;
    }
    answer_pending_tool_calls(&mut compacted);

    compacted
}

/// Drops `Role::Tool` messages that have no preceding `Role::Assistant` in `retained` (or
/// whose `tool_call_id` is absent from a preceding assistant turn that declared tool calls).
fn drop_orphan_tools(retained: &mut Vec<Message>) {
    let mut seen_assistant = false;
    let mut active_calls: Option<HashSet<String>> = None;
    let mut keep = Vec::with_capacity(retained.len());
    for msg in retained.drain(..) {
        match msg.role {
            Role::Assistant => {
                seen_assistant = true;
                active_calls = if msg.tool_calls.is_empty() {
                    None
                } else {
                    Some(msg.tool_calls.iter().map(|c| c.id.clone()).collect())
                };
                keep.push(msg);
            }
            Role::Tool => {
                let valid = seen_assistant
                    && match &active_calls {
                        Some(ids) => msg
                            .tool_call_id
                            .as_deref()
                            .is_some_and(|id| ids.contains(id)),
                        None => true,
                    };
                if valid {
                    keep.push(msg);
                }
            }
            _ => {
                active_calls = None;
                keep.push(msg);
            }
        }
    }
    *retained = keep;
}

/// Folds earlier identical tool observations (> 200 bytes) into a concise reference to the
/// latest identical observation so redundant reads don't waste context.
fn dedup_tool_observations(retained: &mut [Message]) {
    let mut latest_by_content: HashMap<(String, usize), (usize, String)> = HashMap::new();
    for (idx, msg) in retained.iter().enumerate() {
        if msg.role == Role::Tool
            && msg.content.len() > 200
            && !msg.content.starts_with("[duplicate of ")
            && !msg.content.contains("Error: not run (compaction happened")
        {
            let key = (short_sha256(&msg.content), msg.content.len());
            let id = msg
                .tool_call_id
                .clone()
                .unwrap_or_else(|| format!("step_{idx}"));
            latest_by_content.insert(key, (idx, id));
        }
    }
    for (idx, msg) in retained.iter_mut().enumerate() {
        if msg.role != Role::Tool || msg.content.len() <= 200 {
            continue;
        }
        let key = (short_sha256(&msg.content), msg.content.len());
        if let Some((latest_idx, latest_id)) = latest_by_content.get(&key) {
            if idx < *latest_idx {
                msg.content = format!(
                    "[duplicate of later tool output (call_id: {latest_id}, sha256:{}, {} bytes)]",
                    key.0, key.1
                );
            }
        }
    }
}

/// A compacted history that ends on tool calls without results is rejected by every provider.
/// Answer missing calls on any retained assistant turn locally.
fn answer_pending_tool_calls(compacted: &mut Vec<Message>) {
    let mut idx = 0;
    while idx < compacted.len() {
        if compacted[idx].role == Role::Assistant && !compacted[idx].tool_calls.is_empty() {
            let group_end = compacted[idx + 1..]
                .iter()
                .position(|m| m.role != Role::Tool)
                .map_or(compacted.len(), |offset| idx + 1 + offset);
            let answered: HashSet<String> = compacted[idx + 1..group_end]
                .iter()
                .filter_map(|m| m.tool_call_id.clone())
                .collect();
            let missing: Vec<(String, String)> = compacted[idx]
                .tool_calls
                .iter()
                .filter(|call| !answered.contains(&call.id))
                .map(|call| (call.id.clone(), call.name.clone()))
                .collect();
            let mut insert_at = group_end;
            for (id, name) in missing {
                compacted.insert(
                    insert_at,
                    Message::tool(
                        format!("Error: not run (compaction happened before '{name}' returned)"),
                        id,
                    ),
                );
                insert_at += 1;
            }
            idx = insert_at;
        } else {
            idx += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_reserve_for_respects_model_limit_and_zero_window() {
        assert_eq!(output_reserve(0), 0);
        assert_eq!(output_reserve_for(0, Some(4_096)), 0);
        assert_eq!(output_reserve_for(128_000, Some(4_096)), 4_096);
        assert_eq!(output_reserve_for(128_000, Some(65_536)), 16_384);
        assert_eq!(output_reserve_for(1_000, None), 512);
    }

    #[test]
    fn estimate_message_tokens_includes_image_attachments() {
        let img = crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "A".repeat(8_192),
            label: None,
        };
        let plain = estimate_message_tokens(&[Message::user("hi")]);
        let with_img = estimate_message_tokens(&[Message::user_with_images("hi", vec![img])]);
        assert!(
            with_img >= plain + 1_600,
            "plain={plain} with_img={with_img}"
        );
    }

    #[test]
    fn harness_nudges_do_not_replace_the_user_goal() {
        let cfg = Config::default();
        let log = ToolLog::default();
        let ctx = CompactionContext {
            context_window: 16_000,
            active_manifest: None,
            current_diff: "",
            config: &cfg,
            tool_log: &log,
        };
        for nudge in [
            "Format error: missing tool name. Please reply with plain text or a valid tool call matching the declared JSON schema.",
            "Verification blocked: run `cargo test`.",
            "Completion blocked: Scope was declared, but no files changed. Apply the requested edit before finishing.",
            "Unfinished required tasks remain:\n- t1 (pending): x\nComplete them or update task status before finishing.",
            "Workspace changed since the test command ran. Run `cargo test` again.",
            "Note: repeated identical 'read_file a.rs' with unchanged output. Use the prior result or try a different target.",
            "Note: 'grep x' failed identically twice. Check the path or arguments, or change approach.",
            "Note: 'a.rs' returned to an earlier state. Avoid edit-revert-edit cycles; verify what failed before editing again.",
            "Loop detected (recovery 1/2): alternating calls (grep <-> glob) produced identical outputs without workspace changes. Change approach, edit code, or answer.",
        ] {
            let msgs = vec![
                Message::user("fix the parser"),
                Message::assistant("done", Vec::new()),
                // As an older version saved it: the text alone must identify it.
                Message {
                    from_loop: None,
                    ..Message::user(nudge)
                },
                Message::assistant("still working", Vec::new()),
            ];
            let compacted = compact_messages_bounded(&msgs, &ctx, "", "[]", 512, None).unwrap();
            assert_eq!(compacted[0].content, "fix the parser", "nudge: {nudge}");
            assert!(compacted[1]
                .content
                .contains("Earlier requests in this conversation (already handled):\n- none"));
        }
    }

    #[test]
    fn compaction_preserves_unseen_user_images_and_strips_seen_ones() {
        let old_img = crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "OLD".into(),
            label: None,
        };
        let new_img = crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "NEW".into(),
            label: None,
        };
        let cfg = Config::default();
        let log = ToolLog::default();
        let ctx = CompactionContext {
            context_window: 16_000,
            active_manifest: None,
            current_diff: "",
            config: &cfg,
            tool_log: &log,
        };
        let msgs = vec![
            Message::user_with_images("old task", vec![old_img]),
            Message::assistant("done old task", Vec::new()),
            Message::user_with_images("check new screenshot", vec![new_img.clone()]),
        ];
        let compacted = compact_messages_bounded(&msgs, &ctx, "", "[]", 512, None).unwrap();
        let all_images: Vec<_> = compacted.iter().flat_map(|m| m.images.iter()).collect();
        assert_eq!(all_images, vec![&new_img], "compacted={compacted:?}");

        // Even when truncated to 2 messages (tight window), the unseen active image survives on goal.
        let tight = CompactionContext {
            context_window: 4_000,
            active_manifest: None,
            current_diff: "",
            config: &cfg,
            tool_log: &log,
        };
        let tight_msgs = vec![
            Message::user("earlier"),
            Message::assistant("x".repeat(6000), Vec::new()),
            Message::user_with_images("inspect tight", vec![new_img.clone()]),
        ];
        let bounded = compact_messages_bounded(&tight_msgs, &tight, "", "[]", 512, None).unwrap();
        let bounded_images: Vec<_> = bounded.iter().flat_map(|m| m.images.iter()).collect();
        assert_eq!(bounded_images, vec![&new_img], "bounded={bounded:?}");
    }
}
