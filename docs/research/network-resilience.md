# Research Note: Provider Resilience (Pass 16)

DOCUMENT ID: DEVCODE-RES-016
REVISION: 0.1.0
DATE: 2026-12-11
RELATED: ARCH §7.5; MVP §M4.1; TODO DC-013

## Confirmed defects

At working-tree base `85e28b2`, `tests/m40_network_resilience.rs` initially failed four regressions: authentication errors were generic network errors; permanent HTTP 501 responses were issued three times; a model emitting partial output and failing was called four times; retry backoff exceeded a 25 ms remaining run budget and still returned `Completed`. A separate HTTP-date `Retry-After` regression initially returned `None` instead of zero for an expired date. Concurrent work added an IMF-fixdate parser before this pass resumed; it was replaced with the existing cached `httpdate` crate to avoid custom calendar validation/overflow risks and cover obsolete HTTP date forms.

## Implementation and acceptance

`HttpRetries` in `src/agent/sse.rs` centralizes adapter HTTP retry budgets, using existing jittered `retry_backoff`. `ModelError` separates authentication, HTTP status, timeout, transport, interrupted stream, malformed response, and cancellation. Existing pooled `ureq::Agent` clones remain in use. Deadline-bearing clones of `CancelToken` bound channel receives, pacing, and waits without cancelling a reusable parent token. Model transport retries and configured fallback happen before tool execution; streamed output prevents replay.

Root-level `fallback_models` is opt-in, bounded to three IDs, and restricted to the same provider/account/endpoint. Candidate context/capabilities/pricing resolve independently; a candidate that cannot fit the request or cannot safely satisfy the current tool/cost requirements is skipped. Selection remains request-local. Model IDs appear in progress, completion diagnostics, `/usage`, and request traces. Tests exercise recovery after a non-idempotent mutation and assert that mutation runs once; negative cases cover authentication and oversized fallback requests.

Source for HTTP semantics: [RFC 9110 §10.2.3](https://www.rfc-editor.org/rfc/rfc9110.html#name-retry-after).

## Verification

- `tests/m40_network_resilience.rs`: 9 passed.
- `agent::sse::retry_after_regression`: 4 passed.
- `cargo fmt --check`: passed.
- `cargo clippy --all-targets -- -D warnings`: passed.
- `cargo test`: 515 passed, zero failed, two ignored live-provider tests across 53 suites.
- `cargo build --release`: passed.

Clippy initially found an independently edited picker helper with eight arguments; its signature changed to seven before the passing rerun. This pass did not edit that helper. The existing OpenAI stream test now requires `StreamInterrupted`, preserving its one-request assertion and strengthening the failure contract.

## Limits and measurements

Performance: Not measured; no token, latency, task-success, or peer-parity improvement is claimed.
Live paid provider calls: not performed. Linux/Windows: not checked.
Cancellation closes receivers immediately but cannot preempt a blocked OS socket read; background HTTP workers remain bounded by existing transport timeouts.
Unknown fallback models retain the catalog's conservative estimates. Provider-side billing/usage for failed or interrupted requests is unavailable and cannot be inferred as zero.
Fallback applies to the current request; later steps start with the selected primary model. Failed stream recovery remains explicit rather than automatic.
