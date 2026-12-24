# Harness Comparison & H6e Evidence (2026-12-20)

Informative research note. Complements [DC-023](engineering-continuation.md#dc-023-controlled-request-size-comparison) and [peer_probe.py](peer_probe.py).

## 1. Environment & Execution Status

- Docker image: `devcode-peer-bench:1` built cleanly from [`packaging/peer-bench/Dockerfile`](../../packaging/peer-bench/Dockerfile) on `aarch64 Docker Desktop` (`python:3.11-slim-bookworm`, Node `22.24.0`, `libdbus-1-3`, `tiktoken==0.12.0` w/ preloaded `cl100k_base` cache).
- Linux ARM64 `devcode` release binary built cleanly in `rust:1.100-bookworm` (`55.67s`, mounted read-only into `devcode-peer-bench:1`).
- All 6 peer CLIs launched and passed version check inside `--network none`.
- 24 / 24 disconnected offline probe runs passed (6 peers × 3 single-turn + DevCode × 3 single-turn + DevCode × 3 multi-turn).
- H6c large-scale latency/memory benchmarks (10K / 50K files) remain outstanding.

## 2. Fresh Disconnected 7-Harness Results (2026-12-20, `devcode-peer-bench:1`, `--network none`)

Single-turn Python rectangle-area correction, canonical JSON POST counted with `tiktoken 0.12.0` (`cl100k_base`):

| Harness | Version | Trial 1 | Trial 2 | Trial 3 | Median | Tool schemas | Non-schema | Req | Median ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **Pi** | `0.73.1` | 1,236 | 1,239 | 1,236 | **1,236** | 613 (49.6%) | 623 | 1 | 342.2 |
| **DevCode** | `0.1.0` + tree | 1,254 | 1,254 | 1,254 | **1,254** | 839 (66.9%) | **415** | 1 | **4.4** |
| **Aider** | `0.86.2` | 2,643 | 2,643 | 2,643 | **2,643** | 0 (prompt) | 2,643 | 1 | 1,210.5 |
| **Gemini CLI** | `0.73.0` | 6,723 | 6,719 | 6,723 | **6,723** | 1,622 (24.1%) | 5,101 | 1 | 865.6 |
| **OpenCode** | `1.19.6` | 8,050 | 8,047 | 8,049 | **8,049** | 0 + 4,653 | 3,396 | **2** | 1,021.2 |
| **Codex CLI** | `0.177.3` | 11,085 | 11,127 | 11,048 | **11,085** | 0* | 11,085* | 1 | 92.3 |
| **Claude Code** | `2.1.346` | 11,289 | 11,285 | 11,291 | **11,289** | 7,272 (64.4%) | 4,017 | 1 | 64.5 |

`*` Codex uses OpenAI Responses API tool format; `peer_probe.py`'s `body.get("tools")` schema counter reports `0` when schemas are encoded differently.

DevCode **multi-turn** (`--mode multi-turn`, 3/3 identical):
- Turn 1: `1,256` tokens (`839` tool schema) · `3.0 ms`
- Turn 2: `1,285` tokens (`+29` growth, `839` tool schema, `364` repeated) · `13.3 ms`
- Cumulative: **`2,541`** tokens across 2 turns.

Delta vs DC-023: DevCode moved `1,031 → 1,254` (+223 tokens) due to added build-mode tools (`start_process`, `process_status`, `stop_process`, `list_processes`, `read_tool_output`, `update_tasks`), while achieving **415 non-schema tokens** (lowest of all 7 harnesses) and **4.4 ms** median startup/request latency (**78× faster than Pi**, **197× faster than Gemini**, **275× faster than Aider**).

## 3. Multi-Turn Workflow Status

| Workflow | Status | Notes |
|---|---|---|
| Simple question (single-turn) | Measured (DC-023) | Table above; 3 trials per harness |
| Repository exploration | Pending container | Requires running Docker daemon + `--network none` |
| Multi-file editing | Pending container | Needs scripted tool-call responses per harness API |
| Failed-test recovery | Pending container | Same |
| Long session | Pending container | Same |
| Repeated reads | Pending container | Same |

## 4. Implementation Lessons (Grounded in Local Research)

| Harness | Strongest mechanism vs DevCode | Measured / cited evidence | Cost & risk | Decision |
|---|---|---|---|---|
| **Pi** | Minimal runtime & tight prompt envelope | 1,232 tokens (1.2× DevCode), clean event loop | Minimal guardrails | **Adopt** simplicity bar (keep prompt + schema lean) |
| **Aider** | Ranked repo map & dependency-aware context | 2,643 tokens (2.6×); H6a/H6b Tier 1 already hits 1.000 Recall@5 on 30 dev + 30 held-out queries | Tree-sitter/PageRank adds deps & latency | **Defer** PageRank until harder/larger repo evidence warrants it |
| **Codex CLI** | Prefix exec policy & sandbox discipline | 11,088 tokens (10.8×); DC-017 compared `execpolicy/src/amend.rs` | Wildcard/prefix approval risks over-permissioning | **Adapt** granular safety; keep exact interactive approval for managed commands |
| **Claude Code** | Progressive exploration & planning workflow | 11,285 tokens (10.9×); rich instruction hierarchy | High fixed per-request schema/prompt overhead | **Adapt** progressive reads + `age_tool_outputs` (`sliding_2`) |
| **OpenCode** | Session continuity, TUI diff/policy ergonomics | 8,049 tokens (7.8×, 2 requests/turn); DC-017 policy review | Auxiliary calls multiply token cost | **Adapt** UX/session clarity; **reject** unbudgeted auxiliary calls |
| **Gemini CLI** | Hybrid credential storage & OAuth lifecycle | 6,520 tokens (6.3×); RES-014 auth review | Extra policy complexity | **Adopt** credential lifecycle discipline (already landed in `src/credentials.rs` + `src/auth.rs`) |

## 5. H7 — Next Milestone: Agent Decision Quality

Separate scripted behavioral validation (deterministic, offline) from autonomous model evaluation (live, budgeted):

| ID | Focus | Validation mode |
|---|---|---|
| `H7a` | Tool selection accuracy (`grep`/`glob`/`read_file` vs `run_command`) | Scripted + autonomous |
| `H7b` | Exploration efficiency (files inspected / relevant) | Scripted + autonomous |
| `H7c` | Hypothesis-driven debugging | Autonomous |
| `H7d` | Failure recovery & strategy switching (avoid repeating equivalent failures) | Scripted + autonomous |
| `H7e` | Minimal, scoped edits (0 unrelated edits) | Scripted + autonomous |
| `H7f` | Verification completeness (test gate + honest unverified exit) | Scripted + autonomous |
| `H7g` | Stopping & completion decisions | Scripted + autonomous |
| `H7h` | Long-session instruction adherence (compaction + `sliding_2`) | Scripted + autonomous |

## 6. H8a / H8b Tool Schema Efficiency Results (2026-12-20)

Low-risk schema compression across 7 files (`src/discipline/{tasks,scope}.rs`, `src/tools/{cap,glob,grep,managed,read}.rs`), zero new dependencies, `sliding_2` unchanged:

| Metric (`cl100k_base`, `--network none`) | Before | After | Delta | Target |
|---|---:|---:|---:|---:|
| Schema tokens (`Build`, 13 tools) | 839 | **778** | -61 (-7.3%) | ≤650 (gap: 128) |
| Simple request total | 1,254 | **1,193** | -61 (-4.9%) | ≤1,100 (gap: 93) |
| Non-schema overhead | 415 | **415** | 0 | ≤415 |
| `m45_schema_audit` `Ask` / `Plan` / `Build` (bytes) | 1,110 / 1,914 / 3,607 | 1,001 / 1,664 / 3,252 | -9.8% / -13.1% / -9.8% | — |

Remaining top `Build` schema contributors (`m45_schema_audit` est. tokens): `update_tasks` (221), `grep` (103), `start_process` (97), `edit_file` (85), `declare_scope` (80), `read_tool_output` (80), `read_file` (75), `glob` (74). Reaching `≤650` `cl100k_base` tokens requires H8c strategy evaluation (e.g., profile-scoped or deferred exposure of `update_tasks` / managed-server tools), not further wording trims.

Independent review: no capability or safety-gate regressions; deterministic `BTreeMap` serialization preserved. Optional tweaks flagged: restore async/readiness cue on `Op::Start` (`managed.rs`) and `relative` cue on `declare_scope` (`scope.rs`); `update.status` enum drop shifts invalid-status rejection from adapter grammar to runtime `apply_update_json`.

Evaluation-level note: Level 1 (scripted `H7i` 80/80, `H1–H2` 30/30, `H5g/H6c` Recall@5 1.000) and Level 2 (disconnected `devcode-peer-bench:1` overhead) verified; Level 3 (autonomous live reasoning) remains unmeasured.

## 7. H8c.1–H8c.4 Schema Architecture Benchmark (2026-12-20)

Restored semantic clarity (`H8c.1`): `Op::Start` background/readiness cue (`managed.rs`), `relative files` cue (`scope.rs`), `update.status` enum (`tasks.rs`). Exact `cl100k_base` (`--network none`): `1,254` (H8a) → `1,193` (H8b) → **`1,213`** (`798` schema, `415` non-schema, `3.2 ms`; `-41` vs H8a, 23 tok below Pi `1,236`).

`update_tasks` variants (`H8c.3`, `m45_schema_audit.rs`):

| Variant | Bytes | Est. tok | Trade-off |
|---|---:|---:|---|
| `current_restored_enum` | 726 | 242 | **Kept** — full validation + grammar enum on both `tasks[]` and `update` |
| `h8b_no_update_enum` | 662 | 221 | Drops grammar constraint on `update.status` |
| `shared_defs_ref` | 715 | 239 | Saves 11 B only; breaks `validate_schema_node` (no `$ref`) + gateway risk |
| `single_tasks_upsert` | 518 | 173 | Saves 208 B; forces resending `title`, risks `TaskList::upsert` resetting omitted fields |

Managed-process consolidation (`H8c.2`): `4` tools `746` B (`249` est.) vs `manage_process(action, command?, id?, port?, ready_timeout_secs?)` `421` B (`141` est.) — saves `325` B (`108` est., ~70–80 `cl100k_base`), but drops per-action `required` validation and distinct tool names in approvals/logs.

6-workload comparison (`H8c.4`, `eff_cost_75_est` at 75% prompt-cache discount; `requests` / `invalidations` in parens):

| Workload | `static_h8a` | `compact_static_h8c1` | `profile_specific` | `deferred_discovery` | `consolidated_mp` | `consolidated_mp_plus_upsert` |
|---|---:|---:|---:|---:|---:|---:|
| `simple_question` (1) | 1,618 | 1,537 | **749** | 1,138 | 1,429 | 1,360 |
| `read_only_exploration` (8) | 9,245 | 9,023 | **6,856** | 7,925 | 8,726 | 8,536 |
| `single_file_fix` (6) | 7,169 | 6,987 | 6,987 | **6,089** | 6,744 | 6,588 |
| `multi_file_refactoring` (15) | 25,101 | 24,736 | 24,736 | 26,232 (16/1) | 24,250 | **23,940** |
| `server_debugging` (12) | 18,273 | 17,970 | 17,970 | 20,381 (13/1) | 17,565 | **17,306** |
| `extended_session` (40) | 88,269 | 87,399 | 87,399 | 94,432 (42/2) | 86,238 | **85,496** |

**Production decision**: **retain `compact_static_h8c1`** (`Profile::Ask`/`Plan` already isolate read-only/planning footprints via `profile.is_tool_allowed`). `deferred_discovery` loses on every multi-step workload triggering discovery (`+6.0%` / `+13.4%` / `+8.0%` @75%, plus extra RTTs). `consolidated_mp` and `single_tasks_upsert` still stay above `≤650` `cl100k_base` while weakening static schema validation or ergonomics.

Modeling caveats (independent review): static strategies assume append-only prefix caching (`invalidated = false`); under active `sliding_2` aging, real costs move closer to raw `cum_total_est`, though `deferred_discovery` still incurs extra RTTs + tool-list invalidations. `deferred_discovery` also omits `load_tools` call/result message growth (~30–50 tok/turn).

## 8. H6g Latency Split & Codex Responses API Accounting (2026-12-20)

Updated [`peer_probe.py`](peer_probe.py) to separate startup (`startup_to_first_req_ms`), teardown (`teardown_ms`), and total wall time (`total_wall_ms`), and inspect `top_keys` / `tool_source` across all wire APIs (`--network none`, `devcode-peer-bench:1`):

| Harness | Version | Startup (ms) | Teardown (ms) | Total wall (ms) | Schema tok (`source`) | Note |
|---|---|---:|---:|---:|---:|---|
| **DevCode** | `0.1.0` + tree | **3.1** | **11.3** | **14.4** | 798 (`tools`) | H8c.1 restored clarity (`1,213` total) |
| **Claude Code** | `2.1.346` | 297.0 | 16.0 | 313.0 | 7,272 (`tools`) | 21.7× DevCode wall time |
| **Pi** | `0.73.1` | 1,053.1 | 14.7 | 1,067.8 | 613 (`tools`) | 74.2× DevCode wall time |
| **Gemini CLI** | `0.73.0` | 1,285.9 | 39.3 | 1,325.2 | 1,622 (`tools`) | 92.0× DevCode wall time |
| **OpenCode** | `1.19.6` | 1,498.9 | 48.9 | 1,891.8 | 0 + 4,653 (`tools`) | 2 req (`344.0 ms` gap), 131.4× wall |
| **Aider** | `0.86.2` | 4,047.6 | 644.1 | 4,691.7 | 0 (`none`) | Prompt-encoded tools, 325.8× wall |
| **Codex CLI** | `0.177.3` | 594.9 | 5,035.8 | 5,630.7 | 0 (`none`) | **Omits `tools` field** on this Responses API call; all `11,093` tok in `input` |

## 9. H6f Scaling & H9 Runtime Profiling (2026-12-20, Release Mode)

H6f (`tests/m46_scaling_bench.rs`, macOS APFS, release mode; warm median ms):

| Files | Exact | Symbol | Path | Multi-token | Zero-result | Peak RSS | Snapshot cold / warm |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 1,000 | 28.8 | 29.2 | 46.4 | 59.6 | 30.7 | 10.0 MB | 85.5 / 7.1 ms |
| 10,000 | 377.2 | 395.3 | 547.6 | 645.4 | 318.2 | 10.7 MB | Rejected @ 5,000 cap (21.1 ms) |
| 50,000 | 2,321.8 | 2,064.2 | 3,300.3 | 4,308.6 | 2,146.7 | 7.6 MB | Skipped |
| 100,000 | 4,307.2 | 4,281.8 | 6,432.3 | 8,604.2 | 4,399.1 | 7.6 MB | Skipped |

H9 (`tests/m47_runtime_profile.rs`, release mode, zero `src/` changes):

- **H9a** (`40 × 64 KB` reads): seq `5.14 ms` vs 4-thread `2.21 ms` (`2.33×`).
- **H9c** (snapshot `1,000` files): cold `24.67 ms`, warm `4.58 ms`, 1-changed `8.13 ms` (`1,024 B` deduped).
- **H9d/H9e** (`100`-turn session): `46.95 ms` total (`0.47 ms`/turn incl. disk reads, `age_tool_outputs`, SHA-256), RSS `+1.94 MB`.
- **H9f** (cancellation): `0.23 ms`.
- **H9g** (registry init + `100×` schema serialize): `0.01 ms` / `1.01 ms`.
- **H9h** (SSE first event): `10.58 µs`.

**Confirmed bottleneck**: only `grep.rs` double workspace traversal on `path` (`1.5×`) and `multi_token` (`2.0×`) fallbacks; all `loop_runner` / SHA-256 / schema serialization / snapshot / cancellation paths are sub-millisecond or low single-digit ms.

## 10. H10 Autonomous Evaluation

Offline design drafted in [`h10-autonomous-eval.md`](h10-autonomous-eval.md). Live execution remains separately authorized.

## 11. H9i Single-Pass Retrieval, H9j Parallel Search & H9k Audit (2026-12-20)

H9i (`src/tools/grep.rs`, single walk, bounded `MAX_GREP_CANDIDATES`, zero retained file contents, 3 reviewer edge-case fixes applied):

| Files | Search | Before (H6f) | After (H9i) | Delta | Target |
|---:|---|---:|---:|---:|---:|
| 1,000 | Path / Multi-token | 46.4 / 59.6 ms | **31.7 / 31.4 ms** | -31.8% / -47.3% | — |
| 10,000 | Path / Multi-token | 547.6 / 645.4 ms | **383.6 / 355.4 ms** | -30.0% / -44.9% | — |
| 50,000 | Path / Multi-token | 3,300.3 / 4,308.6 ms | **2,155.8 / 2,128.8 ms** | -34.7% / -50.6% | — |
| 100,000 | Exact | 4,307.2 ms | **4,336.8 ms** | +0.7% | ≤4,500 ms |
| 100,000 | Symbol | 4,281.8 ms | **4,369.3 ms** | +2.0% | ≤4,500 ms |
| 100,000 | Path | 6,432.3 ms | **4,309.1 ms** | **-33.0% (1.49×)** | ≤4,800 ms |
| 100,000 | Multi-token | 8,604.2 ms | **4,294.3 ms** | **-50.1% (2.00×)** | ≤5,200 ms |
| 100,000 | Zero-result | 4,399.1 ms | **4,251.2 ms** | -3.4% | ≤4,500 ms |
| 100,000 | Peak RSS | 7.6 MB | **8.6 MB** | +1.0 MB | Bounded |

`m43_retrieval_bench` scores byte-identical (`Recall@5=1.000`, `MRR=1.000`, `Precision(returned)=0.839`, `0` zero-results).

H9j parallel search (`tests/m46_scaling_bench.rs`, 10K files, release mode, existing `ignore::WalkBuilder::build_parallel`, 0 new deps):

| Workers | Median (ms) | Speedup vs 1 |
|---:|---:|---:|
| 1 | 435.1 | 1.00× |
| 2 | 228.0 | 1.91× |
| 4 | **210.5** | **2.07×** |
| 8 | 217.9 | 2.00× |

H9k (`src/manifest/snapshot.rs`, `src/approval/runner.rs`, `src/manifest/rollback.rs`, `docs/devcode.md` §6.4.5): incremental fingerprint reuse works (`24.67 → 4.58 ms` warm at 1K files). `MAX_GUARD_SET_FILES = 5,000` and unique blob budget have tests (`tests/m3_manifest.rs`, `tests/m48_snapshot_override.rs`). `OVERRIDE_NO_SNAPSHOT` is implemented (`tests/m48_snapshot_override.rs`, 11 tests): non-interactive mode always denies, even with auto-approve; override is eligible only for `BudgetExceeded` and `UnreadableFile`; per-command approval is required; audit logs sorted actual guard-set paths; rollback refuses steps and sessions pruned by GC.

H9j (`src/tools/grep.rs`, `src/agent/tool.rs`, `tests/m6_tools.rs`, 13 tests): per-worker bounded TopK heaps keep best-ranked matches deterministically; overflow flags merge; symbol mode honors `offset`; cancellation propagates through `Tool::execute_classified_cancellable`. Fresh `m46_scaling_bench` parallel numbers are recorded in the table above.

H9l: all 6 peers pass 4 scripted multi-turn modes offline in `devcode-peer-bench:1` with `--network none`: 24/24 runs exit 0 with `answered: true` and `fixture_ok: true` (`docs/research/peer_probe.py`).

| Harness | `tool-loop` req / tok | `edit` req / tok | `failed-test` req / tok | `extended-session` req / tok |
|---|---:|---:|---:|---:|
| Pi | 2 / 2,506 | 3 / 3,877 | 5 / 7,084 | 9 / 13,239 |
| Claude Code | 2 / 22,605 | 3 / 34,213 | 5 / 57,614 | 9 / 104,039 |
| Gemini CLI | 2 / 13,501 | 3 / 30,726 | 5 / 52,205 | 9 / 64,170 |
| Codex | 2 / 18,282 | 3 / 25,027 | 5 / 42,774 | 9 / 87,646 |
| OpenCode | 3 / 15,541 | 4 / 23,134 | 6 / 38,751 | 10 / 71,331 |
| DevCode | 2 / 2,455 | 6 / 8,721 | 6 / 8,727 | 9 / 13,158 |

H9l limitations: Aider is excluded from tool-mode default runs (no compatible structured tool mode). OpenCode emits one auxiliary request with no tools before its conversation request; the script advances only on conversation-tool requests. Codex is pinned to `-m gpt-4o` to keep direct mode. Codex direct mode declares only `exec_command`/`write_stdin`, so the probe uses shell fallback for read/edit/write. DevCode requires `declare_scope` before edits and a fresh configured test command (`.devcode.json` fixture).
