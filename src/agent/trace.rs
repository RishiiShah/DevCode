//! Opt-in per-step trace log.
use crate::agent::model::{ModelError, RequestUsage};
use std::time::Duration;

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
pub(super) fn trace_step(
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

pub(super) fn trace_compaction(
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
