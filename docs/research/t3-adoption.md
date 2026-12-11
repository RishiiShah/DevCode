# Research Note: T3 Code Adoption Review (Pass 15)

```
================================================================================
DOCUMENT ID    : DEVCODE-RES-015
REVISION       : 0.1.0
STATUS         : Working notes
SOURCES        : references/t3code @ ce5da0e (docs/internals/03_providers.md,
                 docs/user/portable-handoffs.md, permission-modes.md, subagents.md,
                 packages/provider-core/src/server/{handoffBudget,failure}.ts,
                 apps/server/src/provider/ModelManifest.ts, model-manifest.json);
                 DevCode src/
RELATED        : docs/devcode.md §7.1, §7.1.1, §7.4; TODO §2.1–2.2; RES-005
DATE           : 2026-12-10
================================================================================
```

## Question

T3 Code is a desktop app around provider adapters and orchestration. Which of its
mechanisms fit DevCode's single-binary terminal harness, and which depend on an
architecture DevCode deliberately does not have?

## Scope

Audited by reading the files named above and listing the orchestration,
checkpointing, workspace, workflow and evals directories. Not audited: the
React UI, WebSocket protocol, and database schema. No code copied.

## Comparative matrix

| T3 Code (file/symbol) | DevCode (file/symbol) | T3 behavior | DevCode before | Decision | Improvement | Benefit | Risk | Acceptance |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `apps/server/src/provider/ModelManifest.ts`, `model-manifest.json` | `src/model_catalog.rs` (new) | Bundled catalog plus cached remote copy; `updatedAt` picks the newer; short TTL for on-demand refresh | Window came only from `provider.context_window`; presets wrote `32000` | **Adopt, adapted** | Bundled builtin table + per-provider `/models` cache, `connector\|base_url` key, 7-day TTL, `0` = auto | Unknown/known models stop compacting at 32k; `/status` names the source | Stale cache can report a retired window; builtin table can drift from vendor docs | `model_catalog::tests`, `catalog_tests` in `openai_compat.rs` |
| `ModelManifest.ts` non-chat entries | `Session::list_models`, `App::on_models` | Manifest marks chat capability | Picker showed every id, including embeddings and guards | **Adopt** | `is_chat_model` filters embed/rerank/guard/detector/tts/whisper/safety/OCR families | Picker is usable on NIM/OpenRouter catalogs | A name-based filter can hide an unusual chat id; typed `/model ID` still works | `model_picker_hides_non_chat_catalog_rows` |
| `packages/provider-core/src/server/handoffBudget.ts`, `docs/user/portable-handoffs.md` | `src/discipline/compaction.rs` | Token estimate, work reserve, history cap, 128k fallback, original request and recent turns kept, new prompt never shortened | Summary kept only the latest request plus 200-char earlier lines; last *command* was reported as the test result | **Adapt** (priority order and fallback only) | Keep current request verbatim, bounded original task, verification status of the configured test command, synthetic results for dropped tool calls, 2-step cooldown | Compaction no longer loses the task or reports `echo` as verification | Summary grows; 500-char cap is a guess | `m9_discipline` compaction tests |
| `failure.ts` error classes (`usage_limit`, 413 no-retry) | `src/agent/loop_runner.rs`, `openai_compat.rs` | Curated messages; some statuses are final | Retry on connection errors with exponential backoff in the provider | **Defer** taxonomy; **adopt** jitter independently | `retry_backoff` with ±20% bounded jitter | Parallel sessions do not retry in lockstep | Jitter range is untested against a live gateway | `backoff_is_bounded_jittered_exponential` |
| `docs/internals/03_providers.md` WebSocket startup/handshake | `src/agent/*`, `src/tui/worker.rs` channels | Server owns provider sessions over WebSocket | In-process adapter + worker thread | **Reject** | n/a | n/a | n/a | n/a |
| `permission-modes.md` | `src/profile.rs`, `src/tools/cap.rs` | Multiple modes and per-tool permissions | Five profiles with hard allowlists | **Reject** (already equivalent or stricter) | n/a | n/a | n/a | n/a |
| `subagents.md` | none | Child agents with their own context | Single agent loop | **Reject** | n/a | n/a | n/a | n/a |
| `orchestration/`, `checkpointing/`, `workspace/`, `workflow/` | `src/manifest/`, `src/discipline/` | App-level orchestration, DB checkpoints, workspaces | Step manifests + guard-set snapshots + rollback | **Reject** | n/a | n/a | n/a | n/a |
| `evals/` layout | `tests/` | Fixture-based evaluations | Cargo integration tests | **Reject** | n/a | n/a | n/a | n/a |

## What landed

1. `src/model_catalog.rs`: `ModelEntry`, `CatalogCache`, `WindowSource`, `resolve`,
   `builtin_entry`, `is_chat_model`, atomic save, TTL/invalidation.
2. `ProviderConfig.context_window = 0` in presets and `init_template`; `Session`
   resolves the window for `LoopLimits` and `/status`.
3. `Model::list_model_entries`; OpenAI-compatible `/models` parse for
   `context_window`, `context_length`, `max_context_length`, `max_model_len`,
   `max_sequence_length` and the output-ceiling aliases; cache write on picker load.
4. Compaction fidelity and cooldown; pending tool calls answered.
5. `retry_backoff(attempt, entropy)` with bounded jitter.
6. `src/manifest/gc.rs` + `devcode gc` (NFR-7; TODO S1), and the legacy
   `.devcode/` startup note (TODO S2).

## Known limits

- Live NIM `/models` metadata was not fetched (no key; no paid/live run). The
  builtin table, fallback 128k and provider-cache parsing are covered by offline
  tests only.
- The builtin table covers Gemini 2.x/3, Claude (non-2/instant), GPT-5/4.1/4o/4,
  o-series, DeepSeek, Qwen, Llama and Mistral. It is a guess where vendor docs
  were not reachable (web search returned HTTP 402 during this pass).
- Compaction still has no model-written summary; it remains deterministic.
- T3's token-estimate/work-reserve budget was not ported; DevCode already caps
  tool output at 24k bytes per result (NFR-4).

## Stop condition

Adopt the catalog, picker filter, compaction priority and retry jitter. Do not
adopt server/WebSocket/subagent/orchestration layers unless DevCode gains a
multi-client server. Re-check `ModelManifest.ts` when a second catalog source or
a live key is available.
