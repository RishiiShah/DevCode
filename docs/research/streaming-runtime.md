# Research Note: End-to-end Streaming (Pass 17)

DOCUMENT ID: DEVCODE-RES-017
REVISION: 0.1.0
DATE: 2026-12-11
RELATED: ARCH §7.6; MVP §M4.2; TODO DC-014/U2a

## Confirmed gaps and failing tests

`tests/m41_plain_stream.rs` initially failed because direct plain CLI prompts sent `stream: false`. A new provider regression observed no tool-argument preparation callbacks. Another regression demonstrated that OpenAI-compatible SSE could return a tool call after clean socket EOF with no completion marker. These failed before their corresponding implementations.

## Implementation and evidence

`run_with_runtime` preserves `run` while letting the CLI share progress/cancellation with the existing Session, provider adapters, and tool registry. The CLI flushes text incrementally to stdout, writes reasoning/preparation diagnostics to stderr, and suppresses duplicate final text. A scoped POSIX SIGINT bridge cancels the shared token; its signal handler performs only an atomic store, its watcher joins on drop, and the original handler is restored. The direct CLI cancellation test requires exit 130. Plain REPL and `DEVCODE_STREAM=0` are independently covered.

All three adapters report declared tool names and argument byte counts without exposing raw argument values. OpenAI-compatible and Anthropic response assembly now rejects missing completion markers; the existing Anthropic thinking-only fixture gained its required `message_stop`, preserving all content/redaction assertions. A dedicated negative fixture rejects its absence. Code Assist keeps its existing HTTP-delimited behavior and complete function-call validation.

The loop coalesces cumulative snapshots before enqueueing them, preserving first/final output. A 5,000-chunk deterministic acceptance fixture requires complete final text and fewer than 100 assistant snapshots. Optional first-output/callback timings reach `/usage` and metadata-only traces; unobserved timing remains absent.

## Verification

Targeted suite: `m41_plain_stream` (4), `m24_openai_stream` (13), `m24_anthropic_stream` (14), `m24_stream_loop` (5), and `m25_code_assist` (5) pass.
`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass; full suite: 524 passed, zero failed, two ignored live tests across 54 suites.
`cargo build --release`: passed.

## Limits and measurements

Before/after performance improvement: Not measured. No claim against percentage targets or peer parity.
`first_output_ms` measures the first content/preparation callback, not provider-reported first-token latency. `stream_callback_us` covers callback/coalescing work, not all network/SSE parsing.
Live keyed providers, full-screen dogfood, and Linux/Windows execution: not checked; U2a remains open at the peer bar.
The SIGINT bridge targets the repository's current macOS/Linux POSIX support; native Windows remains A1.
Existing socket read timeout limitations from RES-016 remain. New CLI fixture runs isolate both configuration and session state in temporary directories.
