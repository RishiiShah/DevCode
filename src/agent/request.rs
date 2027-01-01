//! Model requests: retries, fallback eligibility and streamed progress.
use super::loop_runner::{LoopLimits, ProgressEvent};
use crate::agent::model::{CancelToken, Model, ModelError, Request, StreamChunk};
use std::time::{Duration, Instant};

/// Retries for a model request that fails on a dropped connection (reset, timeout, early end).
pub(super) const NETWORK_RETRIES: usize = 3;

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

/// Connection-level failures are worth retrying; HTTP status errors and non-transient
/// SSE error types were already retried or are final.
pub(super) fn retryable_network_error(reason: &str) -> bool {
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

pub(super) fn fallback_eligible(result: &Result<crate::agent::Response, ModelError>) -> bool {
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

pub(super) struct Completion {
    pub(super) result: Result<crate::agent::Response, ModelError>,
    pub(super) first_output_ms: Option<u64>,
    pub(super) callback_us: Option<u64>,
}

pub(super) fn complete_request(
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
