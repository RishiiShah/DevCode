//! Tool observations: aging, bounds and read deduplication.
use super::loop_runner::{LoopLimits, ProgressEvent};
use crate::agent::model::{Message, ModelError, Role};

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
pub(super) fn age_tool_outputs(messages: &[Message]) -> Vec<Message> {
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
pub(super) fn record_tool_observation(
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
pub(super) struct ActiveRead {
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

pub(super) fn state_hash(root: &std::path::Path, path: &str) -> Result<Option<String>, ModelError> {
    use sha2::{Digest, Sha256};
    let path = std::path::Path::new(path);
    if path.components().any(|c| c.as_os_str() == ".env") {
        return Ok(None);
    }
    let path = match crate::guard::check_write_path(root, path) {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };
    Ok(crate::agent::session::read_file(&path)?.map(|data| format!("{:x}", Sha256::digest(data))))
}

pub(super) fn sha256_str(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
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
