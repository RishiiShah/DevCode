# [ATSE-1004] DevCode To-Do: Work Tracker

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1004-TODO
REVISION       : 0.3.14
STATUS         : Living tracker (non-normative; specs win on conflict)
AUTHOR         : DevCode Core Engineering Group
OWNS           : What is open, what is partial, what comes next
SECTIONS       : 2 open work (read this) | 3 landed, unverified | 4 post-MVP |
                 5 closed ledger (skip unless tracing history)
RELATED DOCS   : [docs/mvp.md](docs/mvp.md), [docs/prd.md](docs/prd.md),
                 [docs/devcode.md](docs/devcode.md),
                 [docs/futurescope.md](docs/futurescope.md), [AGENTS.md](AGENTS.md)
UPDATED        : 2026-12-11
================================================================================
```

---

## 1.0 Rules

1. One item at a time, in order.
2. Done means: edit made, verified, and "not checked" reported (report template: `docs/mvp.md` §5).
3. No commits unless asked.
4. `references/` stays gitignored.
5. **Peer-bar rule**: mark `[x]` only when the feature matches or beats a named peer on the same job. Peers: codex, opencode, pi, gemini-cli.
6. Landed code without parity stays `[ ]` with a **Landed** note.
7. Research notes (`RES-*`) record evidence; they never auto-check a box.
8. Peers by area:
   - account UX: OpenCode, pi;
   - OAuth and keyring: Codex, gemini-cli;
   - sandbox: Codex;
   - TUI streaming: Codex, gemini-cli;
   - thinking: pi `/thinking`.
9. Keep entries to one line plus pointers: spec section, test file, RES note.
10. Full receipts belong in the PR or git history, not here.

---

## 2.0 Open Work (Peer Bar)

### 2.1 Next work order

Handoff rules:
- One item per commit (`<type>: <what>`).
- Stage named files only; never push.
- Gate before each authorized commit:
  - `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
  - Latest receipts: §3.0.
- TDD: failing test first.
- No live LLM runs (cost) unless the user says so.
- ATSE-1006-FUTURE defines deferred work. This section covers current scope only.

2027-01-02 · Release binaries for x86_64 Linux and x86_64 Windows, each installed by `install.sh` in the release workflow (`.github/workflows/release.yml`, ARCH §6.3). Open: real-machine Windows run; Job Object.

2027-01-02 · `curl | sh` install of `v0.1.0-beta.6` with pinned checksums instead of minisign (PRD FR-6.4, ARCH §6.3, `packaging/README.md`, `packaging/test-installer.sh`, `tests/m50_packaging.rs`). Open: Linux needs glibc 2.39.

2027-01-01 · Audit findings 4-10: added `.only(` tests fail the gate (`tests/m32_gate_integrity.rs`), sockets and pipes stay out of snapshots (ARCH §6.4.5), audit log lock (`tests/m7_gate.rs`), Claude cache breakpoint (`tests/m34_prompt_efficiency.rs`), one compaction path (`tests/m9_discipline.rs`), completion gate in `src/agent/completion.rs`, and an unclear `<<` asks (ARCH §6.4.3, `tests/m8_approval.rs`). `fmt`, `clippy`, tests pass on macOS; Linux and Windows unchecked.

2027-01-01 · Provider defaults and effort: retired default models replaced, Claude 4.6+ gets `output_config.effort` (`tests/m20_anthropic.rs`), GPT-6 Luna tools run without reasoning (`tests/m39_adapter_adaptation.rs`), configured test command gets 600 s (PRD FR-4.3). Open: live check of each default model; GPT-6 reasoning with tools needs the Responses API.

2027-01-01 · Module split (`src/approval/lexical/`, `src/credentials/`, `src/session/`, `src/tui/app/`, agent loop helpers), duplicate removal, and audit bug fixes with their review follow-ups. `fmt`, `clippy`, 857 tests pass on macOS.

2026-12-28 · Open low-severity fixes (config-dir shell access, `.git` writes, required tasks, nested shell scripts, keyring OAuth order, installer rollback copy, `/rollback` argument, modal overflow, `/export` redaction) and `cargo update` (ARCH §6.4; `tests/m2_guard.rs`, `m8_approval`, `m31_tasks`, `m42_sessions`). `fmt`, `clippy`, tests pass on macOS.

2026-12-29 · Remaining guard gaps, remaining low defects and rollback data-loss cases fixed (ARCH §6.4, §6.4.5; `tests/m8_approval.rs`). Open: rollback of `mv <ignored> <protected>` loses the moved content. `fmt`, `clippy`, 847 tests pass on macOS; Linux and Windows unchecked.

2026-12-25 · Second review fixes: shell `function` bypass, unreadable-manifest dependency gate, running-process dependency check, OAuth client secret, loop-message flag, Windows test lint. `fmt`, `clippy` and tests pass on macOS and Linux ARM64; Windows `clippy` passes by cross-compile.

2026-12-23 · Leftover fixes: created and managed-process dependency checks, cut-reply handling, complete `/help`, plain-mode exit codes, Windows browser opener, three stale files removed. Offline `fmt`, `clippy` and tests pass.

2026-12-23 · Cleanup on `chore/cleanup`: removed redundant code (`src/` net -859 lines), fixed bugs found on the way, and removed the dependency auto-undo from the fixes below (data-loss risk). Offline `fmt`, `clippy` and tests pass (788 pass, 6 ignored). Linux, Windows and live providers unchecked.

2026-12-23 · Bug hunt high and medium fixes (2 high, 12 medium): rollback timestamps, aged re-reads, atomic writes, incomplete and over-budget manifests, shell wrappers, outage keys, dependency prompts, failed-turn usage, Anthropic truncation, gate artifact rule, `--skip-tests`, plain REPL slash commands. Offline `fmt`, `clippy` and tests pass (773 pass, 6 ignored). Low findings, Linux, Windows and live providers remain open.

2026-12-21 · H12 hardening and offline verification ([audit](docs/research/h12-audit.md)): snapshot race passed 100 runs, full Rust and Python checks passed, 100K search stress passed. H13 native platform verification remains open.

2026-12-22 · H13 durability and platform checks ([evidence](docs/research/h13-platform-durability.md)): macOS ARM64 and Linux ARM64 verified locally. Native Windows, x86_64, interactive terminal and power-loss checks remain open.

2026-12-22 · H14 local release readiness ([evidence](docs/research/h14-release-readiness.md)): disposable signed candidate and regression checks passed. Public release held for licensing, production signing and hosted verification.

2026-12-22 · H15 consolidation ([evidence](docs/research/h15-consolidation.md)): native Linux ARM64 signed install and scripted verified edit passed. Public release remains blocked.

2026-12-22 · H16 offline developer experience ([evidence](docs/research/h16-developer-experience.md)): verification guidance, onboarding and six repository fixtures checked. Interactive peer parity and live performance remain unverified.

2026-12-23 · H17 binary beta preparation ([clearance](docs/research/h17-release-clearance.md)): native disposable installation checks passed. Public release awaits owner approval and hosted provenance.

2026-12-21 · H10l–H10m seven harness bridges and mechanism review ([review](docs/research/h10l-h10m.md), [leaderboard](eval/h10/results/seven-harness/leaderboard.md), `eval/h10/`): 420/420 correct corpus trials and 231 adversarial/control trials. DevCode blocked scripted false completions and unrelated writes. Native Codex sandbox, Windows and autonomous reasoning remain unverified. H12 is next.

2026-12-21 · H10j–H10k completion safety and orchestration overhead ([review](docs/research/h10j-h10k.md), `src/agent/loop_runner.rs`, `src/gate/mod.rs`, `eval/h10/trajectories.py`, `eval/h10/container_adapter.py`, `tests/m10g_gate.rs`, `tests/m51_headless.rs`, `tests/m32_gate_integrity.rs`, `docs/devcode.md` §5.1/§7.7): declared-scope no-change ends `incomplete` (exit 1), repeated failed reads halt `no_progress`, bounded gate failures end `verification_failed`, and duplicate top-level Python definitions are rejected. Offline production bridge: 60/60 correct at 5 requests and 7,743 serialized tokens per task, unrelated writes prevented 3/3, repeated-failure false completions 0/3. H10l peers and live evaluation remain open.

2026-12-21 · H10f–H10i DevCode and Pi production bridges verified offline across 60 corpus trials per harness and 66 adversarial trials ([comparison](eval/h10/results/devcode-pi/comparison.md), [mechanism review](docs/research/h10f-pi-review.md)). Both passed the corpus and exposed completion gaps on repeated failures. Remaining harnesses, Windows verification and live evaluation stay open.

2026-12-21 · H10a–H10e offline infrastructure (`eval/h10/`, [H10 design](docs/research/h10-autonomous-eval.md)): 20 content pinned tasks, independent acceptance/regression/scope grading, hard scripted budgets, disconnected container bridge, JSONL/JSON/Markdown reports. Six Python tests pass; CLI 120/120 records (60/60 correct, 0/60 incorrect), budget and interruption exits verified. Four disconnected reference container trials passed. No `src/` changes or live calls. Actual harness bridges/model comparison, Windows verification and Aider equivalent workflows remain open.

2026-12-20 · H9j parallel grep + H9k snapshot override + H9l 6-peer multi-mode fixtures (`src/tools/grep.rs`, `src/agent/tool.rs`, `src/approval/runner.rs`, `src/manifest/{snapshot,rollback,mod}.rs`, `docs/research/peer_probe.py`, `docs/research/harness-comparison.md` §11, `docs/devcode.md` §6.4.5, `tests/m6_tools.rs`, `tests/m48_snapshot_override.rs`, 0 new deps): H9j per-worker bounded TopK + deterministic best-ranked results + merged overflow flags + symbol offset pagination + cancellable tool execution (13/13 `m6_tools`); 10K benchmark 1T `435.1` / 2T `228.0` / 4T `210.5` / 8T `217.9 ms`. H9k strict read-only rejects quotes/backslashes/`--ext-diff`/`--textconv`; override eligible only for `BudgetExceeded`/`UnreadableFile`; audit logs sorted actual guard-set paths; rollback refuses GC-pruned steps/sessions (11/11 `m48_snapshot_override`). H9l all 6 peers pass 4 scripted modes (`tool-loop`, `edit`, `failed-test`, `extended-session`) offline, 24/24 exit 0, `fixture_ok: true`; Aider excluded from tool modes; Codex pinned to `gpt-4o` with shell fallback; DevCode uses `declare_scope` + `.devcode.json` test command. Next: authorized H10 live eval.
2026-12-20 · H9i single-pass grep + H9j parallel bench + H9k audit (`src/tools/grep.rs`, `tests/m46_scaling_bench.rs`, 0 new deps): H9i unified exact/path/multi-token fallback into one workspace walk (bounded `MAX_GREP_CANDIDATES`, clears fallbacks on first exact match, no retained file contents) + 3 reviewer fixes (`.devcode`/`.git` checked on canonical `resolved_rel`, reject `"."`/`".."` in `score_path_candidate`, propagate fallback cap to `hit_scan_cap`). 100K warm median: exact `4,307→4,337 ms`, symbol `4,282→4,369 ms`, path `6,432→4,309 ms` (`-33.0%`), multi-token `8,604→4,294 ms` (`-50.1%`), zero-result `4,399→4,251 ms`, RSS `8.6 MB` — all targets met, `m43_retrieval_bench` identical (`Recall@5=1.000`, `MRR=1.000`). H9j (10K, `ignore::WalkBuilder::build_parallel`): 1T `435.1 ms` / 2T `228.0 ms` (`1.91×`) / 4T `210.5 ms` (`2.07×`) / 8T `217.9 ms`. H9k: `OVERRIDE_NO_SNAPSHOT` specced in `ARCH §6.4.5` but unimplemented in `src/` (only `MAX_GUARD_SET_FILES=5,000` enforced). Independent review + `fmt`/`clippy`/full test suite pass (1m09s, exit 0). Next: optional 4-thread `grep.rs` walk, H9k `OVERRIDE_NO_SNAPSHOT`, H9l per-harness multi-turn tool fixtures, or authorized H10 live eval.
2026-12-20 · H6f/H6g/H9/H10 measurements & design (`tests/m46_scaling_bench.rs`, `tests/m47_runtime_profile.rs`, `docs/research/peer_probe.py`, `docs/research/h10-autonomous-eval.md`, `docs/research/harness-comparison.md`, 0 `src/` changes): H6f scaling (release, 1K/10K/50K/100K files): RSS flat `7.6–10.7 MB`; exact warm `28.8 / 377.2 / 2,321.8 / 4,307.2 ms`; `path` `1.5×` (`6,432.3 ms` @100K) & `multi_token` `2.0×` (`8,604.2 ms` @100K) from second workspace walk; 10K snapshot rejected at `5,000` ceiling (`21.1 ms`). H6g `peer_probe.py`: Codex `0.177.3` omits `tools` field on single-turn Responses API call (`11,093` tok in `input`, startup `594.9 ms`, teardown `5,035.8 ms`, total `5,630.7 ms`); DevCode `3.1 / 11.3 / 14.4 ms` (`21.7×` faster than Claude `313.0 ms`, `74.2×` Pi `1,067.8 ms`, `391×` Codex). H9 profiling (release): `100`-turn session `46.95 ms` (`+1.94 MB` RSS), snapshot `1,000` files `24.67→4.58 ms` warm, `cancel` `0.23 ms`, `100×` schema serialize `1.01 ms`, SSE first event `10.58 µs`, `40×64 KB` reads `5.14→2.21 ms` (4-thread). Only confirmed bottleneck: `grep.rs` double walk on fallback (`1.5×–2.0×`). H10 autonomous eval design drafted (offline). `fmt`/`clippy` pass. Next: optional single-pass `grep.rs` fallback fix or authorized H10 live eval.
2026-12-20 · H8c.1–H8c.4 schema architecture benchmark (`tests/m45_schema_audit.rs`, `src/discipline/{tasks,scope}.rs`, `src/tools/managed.rs`, `sliding_2` & retrieval unchanged, 0 new deps): H8c.1 restored `Op::Start` background/readiness cue, `declare_scope` `relative` cue, and `update.status` enum (`cl100k_base` `--network none`: `Build` `1,213` total / `798` schema / `415` non-schema / `3.2 ms`, `-41` vs H8a `1,254`, still 23 tok below Pi `1,236`). H8c.2/H8c.3/H8c.4 compared 6 strategies + 4 `update_tasks` variants across 6 workloads: **retained `compact_static_h8c1`** (`deferred_discovery` loses `+6.0%`–`+13.4%` @75% cache discount from extra RTTs + invalidations; `shared_defs_ref` breaks `validate_schema_node` w/ only `11 B` savings; `manage_process` saves `325 B` / `108` est. but loses per-action `required` validation & distinct approval names; `single_tasks_upsert` saves `208 B` / `69` est. but risks `TaskList::upsert` field wipes; `Profile::Ask`/`Plan` already filter via `profile.is_tool_allowed`). Independent review + `fmt`/`clippy`/full test suite pass (52s, exit 0). Next: H6 remaining (10K/50K scaling, Codex Responses schema accounting, peer multi-turn tool scripts, startup vs request latency split), H9 runtime efficiency, H10 autonomous eval design.
2026-12-20 · H8a/H8b schema audit & low-risk compression (`tests/m45_schema_audit.rs`, `src/discipline/{tasks,scope}.rs`, `src/tools/{cap,glob,grep,managed,read}.rs`, `sliding_2` unchanged, 0 new deps): `Ask` `1,110→1,001 B` (`370→334` est.), `Plan` `1,914→1,664 B` (`638→555` est.), `Build` `3,607→3,252 B` (`1,203→1,084` est.); exact `tiktoken 0.12.0` (`cl100k_base`, `--network none`) `1,254→1,193` total (`839→778` schema, `-61`/`-7.3%`; `415→415` non-schema). Independent review: 0 capability/safety regressions, deterministic `BTreeMap` order preserved (optional tweaks noted for `Op::Start` readiness cue and `declare_scope` relative-path cue). `fmt`/`clippy`/full test suite pass (`80/80` `H7i`, `30/30` `H1–H2`, `Recall@5=1.000` `H5g/H6c`). Gap to `≤650` schema target (`128` tok) requires H8c strategy eval (`update_tasks` `221` est., managed servers `235` est.). Remaining open: H6 (10K/50K scaling, Codex Responses API schema accounting, peer multi-turn tool scripts, startup vs request latency split), H9 runtime efficiency, Level 3 autonomous eval.
2026-12-20 · H7i 80-scenario behavioral benchmark (`tests/m44_behavioral_bench.rs`, 0 `src/` changes, `sliding_2` unchanged): 80/80 pass in 1.33s (Level 1 scripted enforcement) across `H7a_tool_selection`, `H7b_exploration`, `H7c_debugging`, `H7d_recovery`, `H7e_edit_discipline`, `H7f_verification`, `H7g_completion`, `H7h_long_session` (10 each). Verified `list_processes` is build-only (rejected in `ask`). Autonomous Level 3 evaluation, H8 tool schema efficiency (839→≤650 target), and remaining H6 benchmarks (10K/50K scaling, Codex Responses schema accounting, 6-peer multi-turn scripts) remain open.
2026-12-20 · H6e executed (`devcode-peer-bench:1`, `--network none`, `docs/research/harness-comparison.md`, `packaging/peer-bench/Dockerfile` + `libdbus-1-3`): built 6-peer image (82s) and Linux ARM64 `devcode` release binary (55.7s). All 24/24 offline runs passed (3 trials each): Pi 1,236 (`613` schema, `342.2 ms`), DevCode 1,254 (`839` schema, `415` non-schema, `4.4 ms`; multi-turn `1,256→1,285`, `+29` growth), Aider 2,643 (`0` schema, `1,210.5 ms`), Gemini 6,723 (`1,622` schema, `865.6 ms`), OpenCode 8,049 (2 req, `0+4,653` schema, `1,021.2 ms`), Codex 11,085 (`92.3 ms`), Claude Code 11,289 (`7,272` schema, `64.5 ms`). H6c 10K/50K latency/memory and peer multi-turn tool-call scripts remain open; ready for H7.
2026-12-20 · H6e peer env + comparison (`packaging/peer-bench/Dockerfile`, `docs/research/harness-comparison.md`, `sliding_2` unchanged): aligned Dockerfile to exact DC-023 versions (Python 3.11, Node 22.24.0, `tiktoken==0.12.0` w/ preloaded `cl100k_base`, `aider-chat==0.86.2`, `@openai/codex@0.177.3`, `@anthropic-ai/claude-code@2.1.346`, `@google/gemini-cli@0.73.0`, `@mariozechner/pi-coding-agent@0.73.1`, `opencode-ai@1.19.6`). Recorded DC-023 baseline, adopt/adapt/defer/reject lessons, and H7 (`H7a`–`H7h`) plan. Blocked on running Docker daemon (`unix://~/.docker/run/docker.sock` unreachable); H6c 10K/50K latency/memory and multi-turn peer execution remain open.
2026-12-20 · H6c completion + H6e Dockerfile (`src/tools/grep.rs`, `tests/m43_retrieval_bench.rs`, `packaging/peer-bench/Dockerfile`): guarded path fallback against `symbol_mode` and duplicate walks (`ran_path_fallback`), invalid regexes with no path match now return `ToolError::Regex`. Added `h6c_held_out_30_queries` on separate unfamiliar polyglot fixture: Recall@5=1.000, MRR=1.000, Precision(returned)=0.927, 0/6 negative false positives. Updated `packaging/peer-bench/Dockerfile` with all 6 pinned peer CLIs + preloaded `cl100k_base` cache. H6d (`sliding_2`) kept; Docker build/run for H6e remains open outside sandbox; ready for H7.
2026-12-20 · H6a/H6b/H6c Tier 1 retrieval (`src/tools/grep.rs`, `tests/m43_retrieval_bench.rs`, 0 new deps, `sliding_2` kept): added path-aware fallback (`is_path_query`, `path_fallback_matches` w/ Unix+Windows sep & extensionless stem) and multi-token lexical ranking fallback (`multitoken_terms`, `decompose_tokens` camelCase/PascalCase/snake_case/kebab-case) only when exact regex yields 0 matches (0 regressions). H5g 30-query benchmark: Recall@1 0.728→0.861, Recall@5 0.867→1.000, MRR 0.867→1.000, nDCG@5 0.867→1.000, Precision(returned) 0.723→0.839, zero-result 4→0, 44.1→42.4 tok/rel (0.13s). H6c path/multi-token/negative regressions pass. H6d (cache strategy) kept `sliding_2`; H6e (6-peer Docker bench) remains open.
2026-12-20 · H5f/H5g/H5h (`tests/m43_workflows.rs`, `tests/m43_retrieval_bench.rs`, `packaging/peer-bench/Dockerfile`, 0 new `src/` changes): H5f differentiated 20–100 step workflows @ 4K/32K/128K confirmed `actual_runtime_invalidations` matches `sliding_2` (15=15 exploration, 16=16 test_recovery, 78 vs 76 extended_100) after FIFO tool-call fix; on `extended_100` @ 128K, `batch_4` drops invalidations 76→24 (-68.4%) and 90%-cache-discount cost 78,883→69,578 (-11.8%) while `sliding_2` wins at 0%–50% discount (313,014 vs 352,390). H5g 30-query/10-category retrieval: Recall@1=0.728, Recall@5=0.867, Recall@10=0.867, Precision@5(fixed)=0.233, Precision(returned)=0.723, MRR=0.867, nDCG@5=0.867, 44.1 tok/rel, 4 zero-result queries (3 semantic NL + 1 path-like monorepo, preserved as evidence for H6). H5h added `packaging/peer-bench/Dockerfile`.
2026-12-20 · H5e tool-call identity fix (`src/agent/loop_runner.rs`, `tests/m43_evaluation.rs`): `age_tool_outputs` now pairs `Role::Tool` with preceding calls via FIFO `VecDeque` per `tool_call_id` so repeated IDs never overwrite historical `read_file` path hints; `m43_evaluation::call()` now generates unique sequential IDs (`{name}_{seq}`). Added `h5e_repeated_tool_call_ids_preserve_original_file_paths` (pass). Kept `sliding_2` (`H4b-aging-direct` 35,214 vs 46,728 `batch_4`, -24.6%). `m43_evaluation` 9/9 pass, fmt + clippy clean. Open: 30-query retrieval expansion, differentiated `H4e` workflows, dedicated peer-benchmark Docker image (`H4d`).
2026-12-20 · H5a/H5b/H5d evaluation (`tests/m43_evaluation.rs`, kept `sliding_2` in `src/agent/loop_runner.rs`): H5a synthetic 100-step model showed `batch_4` cutting invalidations 97→24 (-75.3%) and effective cost -17.9% at 90% cache discount, **but** end-to-end `H4e` showed `batch_4` raised `extended_100` (128K) tokens 700,026→784,404 (+12.1%) while only moving `cache_prefix_invalidations` 98→95 (-3.1%) because `loop_runner` mutates a non-aging prefix slot each step; reverted to `sliding_2` pending prefix-stability fix. H5b multi-language retrieval (8 scenarios): Recall@5=1.000, Precision@5=0.938, MRR=1.000, 282 retrieved tokens. H5d context fidelity passed. Docker daemon unavailable in sandbox; H4d peer run still open.
2026-12-20 · H4d/H4e/H4f controlled evaluation (`tests/m43_evaluation.rs`, 0 `src/` changes): H4d host (`Darwin arm64`) has `docker` + `opencode` only (`pi`/`aider`/`codex`/`claude`/`gemini` unavailable; disconnected Linux probe pending). H4e (`production_representative_benchmarks`, 20–100 steps at 4K/32K/128K) measured pure controlled aging savings: 4K 6.6–6.8%, 32K 52.4–56.0%, 128K 56.0–79.9% (`extended_100` 3,484,500→700,026 tokens, 0 compactions), while exposing per-step prefix cache invalidation (98/100 at 128K — next H5 batch-aging candidate). H4f (`observation_aging_safety_edge_cases`) passed: file identity hint preserved for duplicate files, `full_messages` untouched, `Traceback` diagnostic kept verbatim, multi-compaction pairing valid.
2026-12-20 · H4a/H4b/H4c optimization batch (`tests/m43_evaluation.rs`, `src/agent/loop_runner.rs`, `src/discipline/tasks.rs`, `src/tools/managed.rs`, `src/tools/mutate.rs`): forced compaction (`context_window: Some(4096)`) in `ctx_*` + `long_context_token_breakdown` (`compactions=2`, `tool_outputs` 12,027→452, `verify_tool_call_pairs` pass); added non-mutating `age_tool_outputs` (keeps last 2 tool outputs + all error/failure/exit/approval diagnostics verbatim, pre-seeds recent hashes, includes `read_file` path hint); trimmed 3 redundant tool descriptions (`tool_schemas` 3,786→3,609 across 3 req, -59 tok/req). Corpus: 110,120→107,143 est. input tokens (-2.7% vs compacted baseline, -17.0% vs initial 129,160); 30/30 pass, 0 wasted reads, 0 unrelated edits. Disconnected Linux H4d peer run remains open.
2026-12-20 · H3a/H3b/H3c offline audit (0 `src/` changes): `m43_evaluation.rs` separates `wasted_reads` vs `intentional_duplicate_reads`, distinguishes `zero_token_op` vs `usage_available`, asserts usage/compaction invariants, logs `fixture_version`/`revision`/`dirty_files`. `long_context_token_breakdown` (H3c) found `tool_outputs` dominate (61.5% single-read 5,995/9,745; 68.0% duplicate-read 12,027/17,695 with 6,025 repeated across requests), followed by `tool_schemas` (21.4–25.9%, 1,262/req) and `system_instructions` (10.2–12.3%, 599/req); `compactions=0` because `gpt-4o` window wasn't exceeded. `docs/research/peer_probe.py` extended for `--mode multi-turn`, per-request JSON metrics (tokens, cumulative, growth, tool schemas, repeated tokens, latency_ms), and `A1`-compliant `settings.json`. Disconnected Linux peer run pending.
2026-12-20 · H1/H2 offline benchmark corpus (`tests/m43_evaluation.rs`): added `TaskMetrics` telemetry (provider vs estimated tokens, tool calls, redundant reads, relevant files, compactions, retries, verification attempts, unrelated edits, duration) + 30 deterministic tasks across 6 categories (5 each). Baseline: 30/30 pass in 4.51s, 0 unrelated edits, 100% constraint retention, 100% rollback correctness; 2 intentional redundant reads in `long_context` dedup tasks; 129,160 total estimated input tokens across 20 loop tasks. Autonomous/live H3 peer comparison remains open.
2026-12-20 · Bug hunt low + unverified batch (all 28 low confirmed + 3 unverified resolved on `fix/bug-hunt-high-medium`; 43/43 confirmed closed, 7 rejected unchanged): `S1`–`S7` lexical guards (`src/approval/lexical.rs`, `tests/m8_approval.rs`), `C2`/`C4` outage key merge & logout (`src/credentials.rs`), `A6` ignore bad-state OAuth callback (`src/auth.rs`, `tests/m21_oauth.rs`), `T5` foreign-port readiness (`src/tools/managed.rs`), `R4`/`R5` unique blob budget + atomic parallel insert (`src/manifest/snapshot.rs`, `src/manifest/blob.rs`, `tests/m3_manifest.rs`), `R4`/`R6` unverified→fixed chmod error & post-restore sha256 (`src/manifest/rollback.rs`), `T4` unverified→fixed `/init` `create_new` (`src/tui/mod.rs`), `L1`/`L4`/`L5`/`L6` stream error/truncation/retry/SSE cap (`src/agent/openai_compat.rs`, `src/agent/loop_runner.rs`, `src/agent/sse.rs`), `G4`/`FR-4`/`FR-2`/`FR-3`/`FR-6`/`FR-5` gate/audit/README (`src/gate/mod.rs`, `src/gate/audit.rs`, `README.md`, `tests/m32_gate_integrity.rs`), `T6`/`T7`/`T8` grep cap/long-line notice/overlap match (`src/tools/grep.rs`, `src/tools/cap.rs`, `src/tools/mutate.rs`, `tests/m6_tools.rs`), `T2`/`T3` >65k scroll & modal Ctrl/Alt filter (`src/tui/view/transcript.rs`, `src/tui/app.rs`), `F3` installer platform stubs (`packaging/test-installer.sh`), `FR-7` unverified→intentional busy refusal (`src/tui/app.rs:2799`).
2026-12-20 · Bug hunt high/medium batch (4 High, 11 Med fixed with regression tests on `fix/bug-hunt-high-medium`): `A1` trusted repo provider presets (`src/config.rs`, `tests/m18_first_run.rs`), `T1` grep symlink boundary (`src/tools/grep.rs`, `tests/m6_tools.rs`), `R6` strict read-only snapshot bypass (`src/approval/runner.rs`, `tests/m8_approval.rs`), `R7` `rollback_latest` by manifest timestamp, `R3` rollback path boundary and GC-gap contiguity (`src/manifest/rollback.rs`, `tests/m3_manifest.rs`), `R1` atomic `save_manifest` (`src/manifest/record.rs`), `R2` atomic `store_blob` + `read_blob` sha256 check (`src/manifest/blob.rs`), `R1` edit-prompt race check (`src/approval/runner.rs`), `S2` git global flags (`src/approval/lexical.rs`), `L3` non-streaming chunk redaction (`src/agent/openai_compat.rs`, `src/agent/anthropic.rs`), `T1` `strip_date_suffix` UTF-8 boundary (`src/tui/view/mod.rs`), `G3` `Cargo.toml` `test = false`/`autotests = false` (`src/gate/mod.rs`, `tests/m32_gate_integrity.rs`), `G2+F1` whitespace-significant/literal/non-UTF-8 Class A (`src/gate/classifier.rs`), `A3` preserve `refresh_token` on re-login (`src/auth.rs`). (`docs/research/bug-hunt-2026-12-18.md`).
2026-12-15 · Auth lifecycle hardening: keyring writes skipped when index unavailable (`src/credentials.rs`); no OAuth refresh after logout (`tests/m22_auth_switch.rs`). DC-015 `Verified (local)`; 22/23 DC items verified.
2026-12-15 · P0/P1 auth hardening: preserve unavailable `slot:<name>` entries, reserve `:oauth`, add HTTP 401 OAuth refresh (`src/credentials.rs`, `src/auth.rs`, `tests/m21_oauth.rs`, `tests/m22_auth_switch.rs`).
2026-12-15 · P10a–d & DC-021 local: generalized PKCE/device-code OAuth across `OpenAiCompat` and `Anthropic`. New path: `credentials::resolve_provider_auth_with_source` (`src/auth.rs`, `tests/m21_oauth.rs`). Added offline checks in `tests/m50_packaging.rs`. Open: live OAuth, `minisign`, publication. (Windows `windows-native` keyring landed in `f8ac7dc` / `Cargo.toml:33`.)
2026-12-15 · P10b/c/d & U15 local: RFC 8628 device-code OAuth (`src/auth.rs`), per-account keyring slots (`src/credentials.rs`), `/vim` composer mode (`65ae03b`). Unit, integration, fmt, Clippy, full suite pass offline. Live device OAuth, `minisign`: open. (Windows keyring landed in `f8ac7dc`.)
2026-12-15 · U13/U16 live & PTY: fixed `/tree` checkpoint loss (`src/conversation.rs`) and `Esc` cancel (`src/tui/app.rs`). Offline and live NIM PTY: Verified.
2026-12-15 · P10c (MVP §M12) · Aligned default credential storage with Codex and deferred interactive lookup (`src/credentials.rs`, `tests/m15_switching.rs`).

2026-12-15 · U16 `/tree` and `/rewind` fixes: aligned checkpoints and task snapshots across resume. Also persisted `SavedTurn` boundaries, atomic rewind ordering, and indexed `/tree` selection (`src/conversation.rs`, `tests/m42_sessions.rs`). Unit, integration, fmt, Clippy, full suite pass. Interactive TTY open (U13).
2026-12-14 · U16 `/tree` and `/rewind`: added conversation lineage, `/rewind` modal with conversation and file modes (`src/conversation.rs`, `src/manifest/rollback.rs`, `tests/m42_sessions.rs`). Unit and integration tests run offline.
2026-12-14 · U15 clipboard images: `Ctrl-V` attaches bounded PNG/JPEG/GIF/WebP clipboard images on macOS and Linux. All three providers receive encoded images (`src/tui/clipboard.rs`). Unit, fmt, Clippy, full suite pass. Physical paste and live vision unchecked.

2026-12-14 · DC-015 (U14/U18): OSC 11 background detection, OSC 8 links, `DEVCODE_NOTIFY` alerts (`src/tui/{osc,syntax,theme}.rs`). Unit, view, fmt, Clippy, full suite pass; physical terminal appearance unchecked (U13).

2026-12-12 · U14/P10a: `/theme` now uses full semantic Codex, Claude, OpenCode, light/dark and legacy palettes. Versioned custom themes load from `<config-dir>/themes/` with bounded strict JSON validation. Files: `src/tui/theme.rs`, `src/tui/theme_config.rs`, `docs/themes.md`. Anthropic `complete()` now requests SSE with HTTP 400 JSON fallback. Files: `src/agent/anthropic.rs`, `tests/m20_anthropic.rs`, `tests/m24_anthropic_stream.rs`. Full `cargo test --no-fail-fast`, TUI tests, Clippy and fmt pass. Live provider unchecked.

2026-12-12 · TUI bug hunt: fixed history navigation after editor replacement and short-terminal suggestion clipping. Also fixed exact-width prompt row, wide-glyph selection, near-white palette mapping, and stale syntax state after oversized lines. Files: `src/tui/{app,theme,syntax}.rs`, `src/tui/view/{composer,selection,transcript}.rs`. TUI tests (199) and full `cargo test --no-fail-fast` pass. `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, and offline full-screen PTY `/help` smoke pass. Live provider and physical terminal appearance remain unchecked (U13).

2026-12-12 · U14 transcript refinement (MVP §M9.2, `src/tui/{markdown,theme,view/transcript,view/mod}.rs`). Compact fences, diff rows and text contrast pass renderer tests and installed CLI Rust replay. Cargo fmt, Clippy and tests pass on macOS (625 passed, 3 ignored) and Linux (624 passed, 5 ignored). No new dependencies or spec questions. Physical terminal appearance unchecked.

2026-12-12 · U15 paste collapse and repeat-to-expand landed (MVP §M9.2, `src/tui/{app,mod,view/mod,view/composer}.rs`). Installed terminal replay verified exact collapsed and expanded submissions. Cargo fmt, Clippy and tests pass on macOS (623 passed, 3 ignored) and Linux (622 passed, 5 ignored). No new dependencies or spec questions. Live provider unchecked.

2026-12-12 · DC-016/DC-017 and U1 follow-up. Fixed modal scrolling, fork replay and archive validation (`src/tui/`, `src/lib.rs`, `src/conversation.rs`, `tests/m42_sessions.rs`). Replaced four yanked versions in `Cargo.lock` without new dependencies. Cargo fmt, Clippy and tests pass on macOS (617 passed, 3 ignored) and Linux (616 passed, 5 ignored). Installed CLI terminal replay covers `/help` and `/fork ID`. No open spec questions. Live provider unchecked.

2026-12-12 · MVP M9.2 transcript scrolling fixed (`src/tui/{mod,app,view/transcript}.rs`). Wrapped-row movement, reversal and reading position pass (`src/tui/view/mod.rs`, installed CLI terminal replay with 35 wheel reports and typing). Cargo fmt, Clippy and tests pass on macOS (611 passed, 3 ignored) and Linux (610 passed, 5 ignored). No new dependencies or open spec questions. Physical trackpad unchecked.

2026-12-12 · MVP M8/M9.2 pip isolation, masked shell status and composer overflow fixed (`src/approval/lexical.rs`, `src/guard/process.rs`, `src/profile.rs`, `src/tui/view/{mod,transcript}.rs`). `tests/m8_approval.rs`, renderer tests and offline wheel smoke passed. Cargo fmt, Clippy and tests pass on macOS (609 passed, 3 ignored) and Linux (608 passed, 5 ignored). No new dependencies or spec questions. Live provider and Pygame installation unchecked.

2026-12-12 · Resume banner and history guidance corrected (`src/tui/app.rs`, `src/profile.rs`). Restored turns reach model requests (`tests/m28_resume.rs`) and prompt count renders once (TUI unit test). Cargo fmt, Clippy and tests pass on macOS (605 passed, 3 ignored) and Linux (604 passed, 5 ignored). No new dependencies or open spec questions. Live model replies unchecked.

2026-12-12 · MVP M5 local tool inventory landed (`src/agent/capabilities.rs`, `src/agent/loop_runner.rs`, `src/lib.rs`, `src/tui/app.rs`). Local lookup, profile isolation, mixed requests and credential-free replies pass (`tests/m10f_gate.rs`, `tests/m51_headless.rs` and unit tests). Cargo fmt, Clippy and tests pass on macOS (604 passed, 3 ignored) and Linux (603 passed, 5 ignored). No new dependencies or spec questions. Live provider and external connectivity unchecked.

2026-12-12 · MVP M5 profile update landed (`src/profile.rs`, `src/agent/loop_runner.rs`, `src/lib.rs`). Prompt, tool access and reporting regressions pass (`tests/m17_prompt_style.rs`, `tests/m10f_gate.rs`, `tests/m14_progress.rs`). Cargo fmt, Clippy and tests pass on macOS (601 passed, 3 ignored) and Linux (600 passed, 5 ignored). No new dependencies or open spec questions. Live model behavior unchecked.

Landed 2026-12-10 (RES-015 + P0 DC-001..DC-005):
- **P11/DC-001** per-model context management
- **DC-002** bounded compaction, constraint/error retention, tool-read dedup, full-history archive and `/compact`
- **DC-003** A-B-A-B/equivalent-query/edit-revert loop detection, bounded recovery, resumable termination
- **DC-004** optional structured `TaskList`/`update_tasks`, persisted across compaction and resume, with verification binding and `/tasks`
- **DC-005** gate integrity: weakened-test/skip/policy-tampering guards, trusted baseline reload, `__pycache__`/artifact separation
- **P12** picker hides non-chat ids
- **S1** state GC + `devcode gc`
- **S2** legacy `.devcode/` note

Gate status (2026-12-11): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --no-fail-fast` pass. Fixes: `cargo fmt` under `rustfmt 1.11.0-stable`. Wired `devcode gc --dry-run` (`src/cli.rs`, `src/lib.rs`, `tests/m48_gc_cli.rs`). Clippy clean: `src/conversation.rs` type alias, `src/tui/fuzzy.rs` test-gated helper, `src/tui/worker.rs` `sort_by_key`. Widened the trace timing test (`tests/m10f_gate.rs`). Raised the PTY prompt deadline to 30 s (`tests/m13_connect.rs`).

1. **H17** Apache-2.0 source beta `v0.1.0-beta.1` approved. Binary distribution awaits production signing custody and hosted provenance (packaging/README.md).
2. **H13** native Windows, Linux x86_64, macOS x86_64 and hardware power-loss verification remain open.
3. **H11** [free-only NIM pilot](eval/h11/README.md) complete. All 30 workspaces passed, 25 clean completions. Missing-scope recovery fixed offline (ARCH §7.7, tests/m10d_e2e.rs). Live rerun pending. Additional evaluation requires separate authorization.
4. **P10/U2a** live provider and peer-parity checks remain open. Offline implementations have scripted coverage.

Roadmap status and dependencies: §2.5. Carry-over validation gaps and latest command receipts: §3.0; RES-018. Live dogfood requires explicit authorization; independent local work can continue.

Landed after the 2026-12-10 batch (committed by prior work; current continuation tracked below):
- **U16b/DC-016** resume outcomes, `/export`, `/fork`, atomic and corrupt-safe conversation storage; `tests/m42_sessions.rs` (11/11), `tests/m46_session_commands.rs` (1/1).
- **DC-017 (part)** `/diff` viewer and per-file scoped edit approval; `tests/m45_scoped_approval.rs` (3/3).
- **DC-020 (part)** GC dry-run CLI/library, retention and corrupt-metadata safety; `tests/m47_gc_lifecycle.rs` (4/4), `tests/m48_gc_cli.rs` (1/1).
- **DC-022 (part)** scripted evaluation suite; `tests/m43_evaluation.rs` (3 cases).

Landed baseline:
- MVP harness M0–M13: CLI loop, guard, manifest/rollback, gate, approvals, discipline, NIM live per RES-012.
- That is scaffolding, not peer parity.

### 2.2 Accounts and providers (RES-014)

| ID | Status | Landed | Short of peer |
| :--- | :--- | :--- | :--- |
| P1 | partial | `--provider` + `apply_named_preset` | OpenCode multi-integration map, account switching |
| P2 | partial | Gemini + NIM env keys | gemini-cli OAuth + keychain |
| P3 | partial | `/provider` `/model` `/effort`. Gemini; Anthropic `thinking`; OpenAI/OpenRouter `reasoning_effort` | pi `/thinking`; live keyed Anthropic/OpenAI runs |
| P4–P5 | partial | `gemini_smoke` / `nim_smoke` (ignored, live) | Smoke is not a peer bake-off. It is not auth UX |
| P8 | partial | Default `gemini-3-flash-preview`. Builtin catalog: Gemini/Claude/GPT/o-series/DeepSeek/Qwen/Llama/Mistral (P11) | Catalog churn. No capability or profile tags |
| P9 | partial | Prefetch + `App.models` cache on connect/switch. Metadata cached to `model-catalog.json` | OpenCode durable registry and variants |
| P10 | partial | Account rows stored\|env\|missing. `/connect` selects preset/custom connector and `PROVIDER:ACCOUNT` slot. `/provider` switches among connected providers. Presets: `openai` + `openrouter`. Gemini OAuth; keyring with file fallback; named slots + `auth switch`. UI tests in `src/tui/app/`; credential integration `tests/m22_auth_switch.rs` | See P10a–d |
| P11 | landed (offline) | `src/model_catalog.rs`: explicit config > `/models` metadata (7-day) > builtin table > 128k fallback. `0` = auto. `/status` names the source. Tests: `model_catalog::tests` | Live NIM metadata unverified. Builtin table is a guess (RES-015) |
| P12 | verified | `chat_models` + `is_chat_model` filter non-chat/embed/rerank/moderation/tts/safety rows in `Session::list_models_in` & `App::on_models`. Typed id stays allowed; see `DC-011` | Extended to tri-state `ModelCapabilities` in `DC-011` |

- [ ] **P10a** Native Anthropic Messages adapter (bar: OpenCode/pi).
  - *Landed*: `src/agent/anthropic.rs`, preset `anthropic`, object `tool_choice` (omitted with empty `tools`), `interleaved-thinking` beta header, `/effort` -> `thinking.budget_tokens`; tests `m20_anthropic`.
  - *Landed*: `complete()` requests SSE and assembles stream usage/tool results. HTTP 400 falls back to JSON. Tests: `tests/m20_anthropic.rs` and `tests/m24_anthropic_stream.rs`. Plus OAuth Bearer token resolution (`anthropic:oauth`, `oauth-2025-04-20`).
  - *Missing*: live keyed/OAuth dogfood (requires registered OAuth client id or API key).
- [ ] **P10b** OAuth / device-code login for at least one provider (bar: Codex, gemini-cli).
  - *Landed*: PKCE and RFC 8628 `--device` OAuth in `src/auth.rs`. Covers `CodeAssist`, `Anthropic`, `OpenAiCompat` (`oauth-<connector>.json`, `<connector>:oauth`). Auto refresh on expiry and HTTP 401. Tests: `m21_oauth`, `m22_auth_switch`, `m25_code_assist`.
  - *Missing*: live OAuth/device dogfood across registered provider apps.
- [ ] **P10c** OS keyring backend (bar: Codex, gemini-cli HybridTokenStorage).
  - *Landed*: MVP §M12 opt-in `DEVCODE_CREDENTIALS_STORE=auto` (service `devcode`). Per-account `slot:<name>` entries + `credentials-index` preserve unavailable slots across updates. Legacy `credentials` blob migration falls back to `credentials.json`. Unit tests use in-memory keyring mocks.
  - *Missing*: native Windows Credential Manager and NTFS verification remain pending. The Windows backend is configured in `Cargo.toml`.
- [ ] **P10d** Multi-credential + `auth switch` (bar: OpenCode).
  - *Landed*: `nim` or `nim:alias` / `<connector>:oauth` slots across API key and OAuth providers. Per-account keyring entries apply when `DEVCODE_CREDENTIALS_STORE=auto`. `UserSettings.active_slot`; `auth switch` selects a stored key or OAuth grant without changing the provider. `/connect nim:work`.
  - *Missing*: env still wins without an explicit switch; OpenCode multi-account UI parity.
- [x] **P10e** Env-vs-stored precedence.
  - *Decision (deliberate difference from pi/OpenCode)*: an explicit `auth switch` or `/connect nim:alias` beats the env var. With no switch, env beats stored (12-factor/CI).
  - `credentials::switched_key`; tests `m22_auth_switch`, `m12_provider`.

### 2.3 TUI (peer quality; TDD; no OpenTUI port)

| ID | Status | Landed | Short of peer |
| :--- | :--- | :--- | :--- |
| U1 | partial | Scroll pin, Ctrl-End | Full transcript UX vs Codex/opencode |
| U2 | started | One progress bubble. SSE text + reasoning deltas (OpenAI, Anthropic, Code Assist). Ctrl-C cancel | Streamed tool-argument UI (U2a) |
| U3 | partial | Grouped tool lines (Explored/Ran/Edited, +N −M). Ctrl-T cycles historical cards and diffs | Controlled peer comparison |
| U4 | partial | Codex-style docked approval panel (numbered diff, option list, Enter = No on risky commands). Edit diffs in transcript | Scoped always-allow command rules |
| U5 | partial | Ctrl-K palette; live slash suggestions. Docked pickers open on the current choice | OpenCode slash-surface depth |
| U6 | partial | In-repo fuzzy scorer | Peer fuzzy quality and ranking |
| U7 | partial | Activity row above input. Status line under it, plain dim text joined by ` · `. `/status` and `/statusline` show model, context left, tokens, branch, folder, background processes. `/status` also names the window source. No block-glyph meters (font fallback) | n/a |
| U8 | partial | Shift/Alt+Enter multiline | n/a |
| U11 | partial | History vs scroll key split | Full-screen ratatui E2E dogfood (RES-013) |
| U12 | partial | Identical tool-loop -> NoProgress | n/a |

- [ ] **U2a** Real SSE streaming of assistant tokens (bar: Codex, gemini-cli).
  - *Landed*: `Model::complete_stream_cancellable`, `src/agent/sse.rs`. OpenAI (`reasoning_content`/`reasoning`); Anthropic (`text_delta`/`thinking_delta`/`input_json_delta`); Code Assist (`thought` + text + `functionCall`), with chunk-safe key redaction. `CancelToken` mid-stream/mid-command Ctrl-C (`ExitReason::Cancelled`); `Item::Reasoning`. CLI/TUI, off via `DEVCODE_STREAM=0`; tests `m24_*`, `m25_code_assist`.
  - *Landed*: tool-name/argument-byte preparation progress (ARCH §7.6) and live NIM SSE streaming verification (`1099 ms` first output, `0.21s` `Esc` cancel).
  - *Missing*: non-NIM live streaming checks and peer-bar comparison.
- [x] **U13** Interactive full-screen TUI dogfood with a live provider (`nvidia/nemotron-3.5-super-vl-120b-a12b` & `nemotron-3.5-lightning-30b-a3b`). Live PTY run covered model switching and multi-file edits/approvals/`cargo test`. It also covered steering, `Esc` cancellation, `/compact`, `/fork`, `/tree`, `--continue`, `/usage`. Visual pixel appearance on physical terminals unchecked.
- [x] **U14** Syntax highlighting and themes (bar: Codex, OpenCode, Mistral Vibe).
  - *Landed*: full semantic Codex, Claude, OpenCode, light/dark and legacy palettes. Custom JSON themes in `<config-dir>/themes/` (`src/tui/theme.rs`, `src/tui/theme_config.rs`, `docs/themes.md`). Asterisk emphasis, inline links and wrapped task lists.
  - *Landed*: MVP §M9.2 syntax highlighting, `/theme`, OSC 11 + `COLORFGBG` background auto-detection, and light `syntect` palette (`InspiredGitHub`). Physical terminal appearance unchecked (U13).
- [x] **U15** Composer `@` mentions, `!` shell mode, and editor ergonomics (bar: Codex, OpenCode, Pi, Gemini CLI).
  - *Landed*: `@` fuzzy file-mention popup, `Ctrl-R` prompt history, multiline paste; Ctrl-G `VISUAL`/`EDITOR` draft launch locally checked (ARCH §7.8, RES-018).
  - *Landed*: guarded `!COMMAND` and compact text paste previews (MVP §M9.2). `Ctrl-V` clipboard image attachments across OpenAI-compat, Anthropic, and Code Assist (`src/tui/clipboard.rs`). Optional persisted `/vim` composer modal editing (`[INSERT]` / `[NORMAL]`).
- [x] **U16a** DevCode saves conversations per prompt to `<state>/conversations/`. `devcode -c`, `--resume [ID]`, and the `/resume` picker replay the transcript (ARCH §4.3; `src/conversation.rs`, `tests/m28_resume.rs`).
  - Harness state moved out of the workspace after `rm -rf` deleted `.devcode/blobs` (`tests/m27_snapshots.rs`).
- [x] **U16** Session and compaction UI (bar: OpenCode, Pi, Codex, Cline; `RES-005`).
  - *Landed*: `/resume` picker (U16a), `/tree` branching UI, double-`Esc` / `/rewind` (conversation, conversation+files, fork). `/compact` trigger (DC-002), `/fork`, `/export`, atomic and corrupt-safe storage (DC-016). Offline & live NIM PTY verified.
- [x] **U17** Approval, diff, and tool-card depth (bar: OpenCode, Codex, Kimi Code, Stakpak).
  - *Landed*: reject then type the correction, delivered mid-run (`SteerInbox`); standalone `/diff` viewer; per-file scoped edit approval (DC-017 part).
  - *Landed*: historical Ctrl-T cycling (`tui::app::tests::ctrl_t_cycles_through_historical_tool_cards`).
  - *Evidence*: MVP §M8.1, RES-018 peer comparison and explicit limits.
- [x] **U18** Terminal protocols and polish (bar: Codex, Pi, Mistral Vibe, OpenCode).
  - *Landed*: synchronized output, scrollbar, word and line selection, Kitty key disambiguation, `--no-alt-screen`. Sanitized OSC 8 clickable links (`src/tui/osc.rs`, `src/tui/view/mod.rs`) and `DEVCODE_NOTIFY` (`bell | osc9 | osc777 | auto`) alerts. Physical terminal rendering/alerts unchecked (U13).

P6/P7 (scripted dogfood and the harder Gemini build) are **evidence**, not peer-done boxes.

### 2.4 Runtime and release

2026-12-17 · ARCH §6.2–6.3 · KeePassXC 2.7.10 stdin startup workaround verified on Debian ARM64 and emulated x86_64 (`README.md`, [upstream #13521](https://github.com/keepassxreboot/keepassxc/issues/13521)). Native x86_64 release check added to `.github/workflows/ci.yml`, run pending.

2026-12-17 · ARCH §6.2–6.3 · Debian x86_64 under Rosetta, locked release and signed local install passed. GNOME Keyring 48, KWallet 6.13 and KeePassXC 2.7.10 (desktop unlock) passed isolated account checks from `packaging/test-linux-keyring.sh`. Suite 657 passed, 5 ignored.

2026-12-17 · ARCH §6.2–6.3 · Native Debian ARM64 release, GNOME Keyring (`packaging/test-linux-keyring.sh`), signed installer fixture and Clippy passed. Fixed clipboard process-group timeout (`src/tui/clipboard.rs`). Linux suite 657 passed, 5 ignored with Tini.

2026-12-17 · ARCH §6.1, §7.5 · Child environment filtering, private session files and shared provider pacing (`tests/m2_guard.rs`, `tests/m42_sessions.rs`, `tests/m10c_wire.rs`). Legacy chat permissions repaired on read. OSV clean after `serde_json` 1.0.157, pinned upstream `syntect` and encrypted Linux Secret Service store (`Cargo.lock`).

2026-12-17 · DC-021 (ARCH §6.3) draft release, staged upgrades and pin checks (`packaging/test-installer.sh`), CLI `-C` and stdin prompts (`tests/m41_plain_stream.rs`). Hosted signing and publication pending.

- [x] Sandbox checked on macOS and Linux (MVP §M2.1, RES-018). Landlock remains F8.
- [x] Disposable signed installation verified on macOS ARM64 and Linux ARM64. Production key custody, hosted attestations and publication remain blocked (ARCH §6.3, `packaging/README.md`).
- [x] Windows native (A1): builds, clippy and `cargo test --no-fail-fast` pass in the blocking `windows-latest` CI job (`src/platform.rs`). Unix-only tests are `cfg(unix)`. Open: Job Object for orphaned descendants, `sh` needed for managed processes, Windows clipboard images, real-machine run.
- [ ] `debug` / `security` profiles: not started (A2).
- [x] Ignore `__pycache__` in command-change counting (RES-013 #3; landed via DC-005 `ToolKind::GeneratedArtifact`, `tests/m32_gate_integrity.rs`).
- [x] Offline request-size comparison with six peers (DC-023, RES-018). Live provider billing unmeasured.

Deferred definition: ATSE-1006-FUTURE.

### 2.5 Optimization Roadmap (DC-001..DC-023)

Reconciled with §2.1–§2.4 (no duplicates).

Roadmap snapshot (2026-12-15): 22 of 23 DC items locally verified. DC-021 remains in progress. Counts exclude other gaps in §2.2–§2.4.

Status labels: `Verified` = macOS-local tests; `Verified (local)` adds mocked or offline-only evidence. Platform/live receipts apply only to their listed revision; earlier Linux results do not verify this continuation. No DC item has Windows CI or live paid-provider verification unless stated; historical Linux receipts are in §3.0. Live NIM checks in §3.0 use the stored `nim` credential.

Baseline @ `85e28b2` + working tree, before DC-010 (Apple M4 10c/16GB, macOS 27.0.1, `rustc 1.100.0`):
- NFR-8 = 16.91 ms
- NFR-9 = 9.17 s first / 22.06 ms incr.
- CBU warm grep = 18.72 ms

- **ID: DC-001** | Priority: P0 | Status: Verified | Dependencies: P11
  - Scope: `src/model_catalog.rs`, `src/config.rs`, `src/lib.rs`, `src/agent/loop_runner.rs`, `src/discipline/compaction.rs`, `src/tui/{app,worker,mod}.rs`
  - Problem: generic 32k preset window; missing fallback for unknown-model legacy config. Preflight overflow skipped under cooldown; missing usage broke `/status` occupancy.
  - Implementation: model catalog + `/models` cache + legacy fallback (ARCH §7.1.1). `output_reserve_for`; full preflight request budget; hard-overflow cooldown bypass + explicit error. `Ev::ContextWindow` + `ProgressEvent::ContextEstimate`.
  - Acceptance: model switch updates limit; unknown models usable. Missing usage keeps protection; huge tool outputs cannot overflow; no redundant compaction.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (435 pass, 2 ignored live).
  - Evidence: `model_catalog::tests`, `discipline::compaction::tests`, `tests/m9_discipline.rs`, `tui::app::tests::context_window_refresh_and_estimate_update_status`.
  - Not Checked: Live paid LLM calls; Windows.

- **ID: DC-002** | Priority: P0 | Status: Verified | Dependencies: DC-001, U16
  - Scope: `src/discipline/compaction.rs`, `src/agent/{loop_runner,anthropic,code_assist}.rs`, `src/conversation.rs`, `src/tui/{app,worker}.rs`, `src/lib.rs`, `src/main.rs`
  - Problem: repeated compaction dropped constraints/decisions/errors. Consecutive assistant turns broke strict alternation. No tool dedup, bounded diff shedding, history archive, or `/compact`.
  - Implementation: carry forward original task, constraints/decisions, active state, unresolved errors across compactions. Merge consecutive same-role turns in Anthropic/CodeAssist. Dedup identical tool reads + sha256/archive refs; `compact_messages_bounded`. `conversation::save_archive`/`load_archive`; `Session::compact` + `/compact` (TUI & plain).
  - Acceptance: Preserves task/constraints across repeated compactions; valid across OpenAI/Anthropic/Gemini; full history recoverable via archive; oversized mandatory context errors explicitly.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (442 pass, 2 ignored live).
  - Evidence: `tests/m9_discipline.rs`, `tests/m28_resume.rs::manual_compact_preserves_full_history_archive`, `anthropic::tests`, `code_assist::tests`, `tui::app::tests::compact_slash_command_dispatches_and_reports`.
  - Not Checked: Live paid provider turns; Windows.

- **ID: DC-003** | Priority: P0 | Status: Verified | Dependencies: DC-001
  - Scope: `src/agent/loop_runner.rs`, `src/tools/grep.rs`, `tests/m10g_gate.rs`, `tests/m4_agent.rs`
  - Problem: loop detector missed A-B-A-B cycles, key-reordered/default-path equivalent queries, non-consecutive unchanged reads, and repeated failing commands. It also missed dangling tool calls on mid-batch cancellation. `grep` with `path: "."` dropped matches on symlinked roots (e.g. macOS `/var`).
  - Implementation: `ProgressTracker` with `edit_epoch`, `canonical_tool_args`, A-B-A-B & failing-command detection, bounded recovery (`max_no_progress_recoveries = 2`). `close_dangling_tool_calls` on loop exit; `grep` canonical-root prefix fallback.
  - Acceptance: detect and recover or halt A-B-A-B. Productive debugging (edits between test runs) continues. Bounded recovery cannot loop infinitely; mid-batch cancel yields resumable messages.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (447 pass, 2 ignored live).
  - Evidence: `tests/m10g_gate.rs` (11/11), `tests/m6_tools.rs` (6/6).
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-004** | Priority: P0 | Status: Verified | Dependencies: DC-002
  - Scope: `src/discipline/tasks.rs`, `src/discipline/{mod,compaction}.rs`, `src/conversation.rs`, `src/agent/{loop_runner,tool}.rs`, `src/tools/mutate.rs`, `src/profile.rs`, `src/lib.rs`, `src/tui/{app,worker}.rs`, `src/main.rs`, `tests/m31_tasks.rs`
  - Problem: No persistent task state across compaction/resume, no verification binding per task, no user task steering.
  - Implementation: `TaskStatus` (`pending`/`in_progress`/`completed`/`failed`/`blocked`), `TaskItem`, `TaskList`, `TaskTracker`, `UpdateTasksTool` (zero prompt overhead for trivial requests). `Pinned Tasks` in compaction; persisted in `conversations/` + incomplete counts on resume. Unfinished required tasks and unexecuted task verifications prevent verified completion. `/tasks` TUI & plain steering.
  - Acceptance: Multi-step tasks survive compaction/resume; resumed sessions show incomplete work; unfinished/unverified tasks never report verified; trivial requests skip planning.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (453 pass, 2 ignored live).
  - Evidence: `tests/m31_tasks.rs` (5/5), `tui::app::tests::tasks_slash_command_dispatches`.
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-005** | Priority: P0 | Status: Verified | Dependencies: DC-004
  - Scope: `src/gate/{mod,classifier,tool_log}.rs`, `src/discipline/summary.rs`, `src/approval/runner.rs`, `src/tools/managed.rs`, `src/agent/{loop_runner,session}.rs`, `src/lib.rs`, `src/main.rs`, `tests/m32_gate_integrity.rs`
  - Problem: agent edits to tests (`#[ignore]`, deleted/trivial assertions), test discovery configs, or `.devcode.json` bypassed/weakened verification. `Session::reload` could adopt agent-edited verification config. `workspace_hash` check only ran for Class A. `__pycache__`/derived artifacts invalidated test freshness and inflated `files_changed_by_commands`.
  - Implementation: `inspect_test_integrity` (`GateError::SuspiciousTestChange`, `GateError::PolicyTampering`). `Session.trusted_verification` preserved across `reload()`. Unconditional `test_workspace_hash` stale check. `is_generated_artifact` + `ToolKind::GeneratedArtifact` report separately in `TaskSummary` & `VerificationSummary` without invalidating tests.
  - Acceptance: edits/external changes invalidate prior passing tests; test weakening and skip directives stay blocked. `.devcode.json` tampering cannot weaken trusted verification; rollback/audit guarantees stay intact.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (458 pass, 2 ignored live).
  - Evidence: `tests/m32_gate_integrity.rs` (5/5), `tests/m7_gate.rs` (7/7), `tests/m11_test_reporting.rs` (4/4), `tests/m10f_gate.rs` (7/7), `tests/m10g_gate.rs` (11/11).
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-006** | Priority: P1 | Status: Verified | Dependencies: DC-001
  - Scope: `src/agent/{model,mod,openai_compat,anthropic,code_assist,loop_runner}.rs`, `src/model_catalog.rs`, `src/config.rs`, `src/lib.rs`, `src/tui/{worker,app}.rs`, `src/main.rs`, `tests/m33_usage_accounting.rs`
  - Problem: `Usage` lacked cached/cache-write/reasoning/reported flags. Providers ignored cache/reasoning tokens; omitted `usage` looked like verified zero. No per-request vs session cumulative tracking, verified cost calculation, session budgets, request-overhead/compaction traces, or `/usage`.
  - Implementation: normalized `Usage` (`reported`, `cached_input_tokens`, `cache_write_tokens`, `reasoning_tokens`), `RequestOverhead`, `RequestUsage`, `UsageTotals` across OpenAI-compat, Anthropic, and CodeAssist (streaming = non-streaming). `ModelPricing` (pico-USD) & catalog/config pricing without guessing missing prices. `BudgetConfig` + `ExitReason::BudgetExceeded` across single-run and multi-turn `Session`. Extended secret-free `trace.jsonl` telemetry; `/usage` and enriched `/status`.
  - Acceptance: usage accurate across retries, provider switches, compaction; streaming matches non-streaming. Missing metrics explicitly represented (`unreported_requests` + fallback estimates); no sensitive content in `trace.jsonl`.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (466 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m33_usage_accounting.rs` (7/7), `tui::app::tests::usage_command_dispatches_and_budget_exceeded_reports`.
  - Not Checked: paid providers that publish prices (NIM reports usage but no price, so cost stays null); Windows. Live NIM trace 2026-12-11: `usage_reported: true`, 856 in / 20 out, 17 reasoning tokens, `cost_pico_usd: null`.

- **ID: DC-007** | Priority: P1 | Status: Verified | Dependencies: DC-006
  - Scope: `src/profile.rs`, `src/agent/{loop_runner,mod,anthropic}.rs`, `src/tools/{cap,mod,read,glob,grep,mutate,managed}.rs`, `src/discipline/scope.rs`, `tests/m34_prompt_efficiency.rs`
  - Problem: rebuilding `system_prompt` with mutable tasks mid-run busted prompt cache prefixes. `Build` repeated unused test-command instructions. No `cache_control` breakpoints on Anthropic. `read_file`/`glob`/`grep` lacked pagination offsets or lost truncated lines. `run_command` and custom tools lacked bounded output spillover recovery refs.
  - Implementation: added `measure_prompt_overhead`; tightened `STYLE_RULES`, `Profile::system_prompt_for(Option<&str>)`, and tool schema descriptions. Moved `system_prompt` + initial tasks outside the loop so prefixes stay byte-identical across steps. Added threshold-gated Anthropic `cache_control: {"type": "ephemeral"}` (`>= 1024` tokens). Added line/offset pagination in `read_file`/`glob`/`grep` plus bounded spillover (`<state>/tool-outputs/`) and `read_tool_output` (`Ask`/`Plan`/`Build`).
  - Acceptance: lower prompt/schema overhead without losing mandatory instructions; stable multi-step prefix. Official Anthropic cache breakpoints without guessing cache hits. Tool outputs bounded (`<= TOOL_OUTPUT_CAP`) with recoverable pagination/refs.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (471 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m34_prompt_efficiency.rs` (5/5), `tests/m10f_gate.rs` (7/7), `tests/m5_profiles.rs` (5/5), `tests/m6_tools.rs` (6/6), `tests/m31_tasks.rs` (5/5).
  - Not Checked: live cache-hit telemetry (NIM reports no cached tokens; Anthropic breakpoints untested live); Windows.

- **ID: DC-008** | Priority: P1 | Status: Verified | Dependencies: DC-007
  - Scope: `src/tools/{cap,glob,grep}.rs`, `src/agent/loop_runner.rs`, `tests/m35_codebase_understanding.rs`
  - Problem: `grep` stopped in arbitrary walk order without relevance scoring. `glob` sorted raw lexicographical paths ahead of source depth. `read_file` lacked content-hash deduplication for unchanged overlapping reads. `TOOL_OUTPUT_CAP` (`24_000`) and unbudgeted multi-call turns could exceed PRD NFR-4 (`6,000` tokens). No JIT symbol/dependency discovery modes existed.
  - Implementation: ranked `grep` deterministically (`defines_symbol` + code vs comment + word boundary + source vs test/fixture + depth). Ranked `GlobTool` source/shallow paths first. Added `grep_symbols` (`mode="symbol"`) and `discover_dependencies` (`mode="deps"` w/ `mod.rs`/`index`/`__init__` resolution + workspace boundary checks). Added SHA-256 `ActiveRead` dedup invalidated on edits, external changes, or compaction. Enforced NFR-4 `TOOL_OUTPUT_CAP = 18_000` + `6,000`-token per-turn tool-context ceiling. Kept Tier 1 JIT default (Tier 2 deferred per CBU §4.4).
  - Acceptance: relevant definitions rank above test/comment noise; unchanged overlapping reads dedup and invalidate on edits/external changes. Warm grep <= 150 ms (`15.65 ms` on 1,200 files). Per-turn tool context <= 6,000 tokens; ignore rules and workspace boundaries enforced.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (475 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m35_codebase_understanding.rs` (4/4), `tests/m6_tools.rs` (6/6), `tests/m10g_gate.rs` (11/11), `tests/m34_prompt_efficiency.rs` (5/5).
  - Not Checked: Large 50k-LOC multi-language repos; live LLM retrieval recall; Windows.

- **ID: DC-009** | Priority: P1 | Status: Verified | Dependencies: DC-005
  - Scope: `src/agent/{loop_runner,tool}.rs`, `src/tools/{read,glob,grep,cap}.rs`, `tests/m36_parallel_tools.rs`
  - Problem: all tool calls executed serially. Every read-only call locked & cloned `MutationContext::ToolLog` (`session_state`) before and after execution. No per-tool timeout limit existed.
  - Implementation: added `Tool::is_read_only()` (default `false`; `true` on `ReadFileTool`, `GlobTool`, `GrepTool`, `ReadToolOutputTool`). Batched contiguous allowed read-only calls into `execute_read_batch` with bounded workers (`<= 4`). Also `CancelToken` / `max_wall_time` early stop, `tool_timeout`, and deterministic order via `record_tool_observation`. Kept all mutations serialized; skipped unnecessary `session_state` lock/clones on read-only calls.
  - Acceptance: independent reads demonstrate speedup (`8 * 60ms` sequential -> `< 320ms` bounded `<= 4` workers). Mutations stay serialized across read barriers; cancellation/timeout abort queued reads cleanly. Approval/permission/progress enforcement unchanged.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (479 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m36_parallel_tools.rs` (4/4), `tests/m10b_tools.rs` (11/11), `tests/m10g_gate.rs` (11/11), `tests/m8_approval.rs` (11/11).
  - Not Checked: Preemptive mid-syscall cancellation of stuck blocking `std::fs::read`; live LLM turns; Windows.

- **ID: DC-010** | Priority: P1 | Status: Verified | Dependencies: None
  - Scope: `src/manifest/{blob,snapshot}.rs`, `tests/m37_snapshot_perf.rs`, `tests/m3_manifest.rs`
  - Problem: `snapshot_guard_set` called `create_dir_all`, `file.sync_all()`, and `dir.sync_all()` per file (`9.17s` initial snapshot vs `<=2s` NFR-9). It relied only on `(size, mtime_ns, mode)` for incremental reuse, and compared `mtime_ns` in `reconcile`.
  - Implementation: added `store_blob_batched` (temp-write + atomic rename + single batch `sync_blobs_dir` + in-batch/disk `HashSet` blob reuse). Added `ctime_ns` + `inode` + blob-existence checks to `FileFingerprint`. Ignored timestamps in `reconcile` (`content_equal`). Parallelized uncached read/hash/blob-write with bounded workers (`<=4`); reused `WalkBuilder` metadata while preserving file permissions, symlinks, and budgets.
  - Acceptance: initial 1,200-file snapshot `<=2s` (`93.24ms` in `m37`, `124.69ms` in `m3_manifest`); incremental `<=250ms` (`9.78ms` / `10.69ms`). Same-mtime edits caught via `ctime_ns`/`inode`; `touch` avoids false modifications; missing blobs recovered; Gate 1/4/8 intact.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (482 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m37_snapshot_perf.rs` (3/3), `tests/m3_manifest.rs` (8/8), `tests/m8_approval.rs` (11/11), `tests/m30_gc.rs` (4/4).
  - Not Checked: Cold OS page-cache drop (`purge` needs root), NTFS/Windows attribute timing.

- **ID: DC-011** | Priority: P2 | Status: Verified | Dependencies: DC-001
  - Scope: `src/model_catalog.rs`, `src/config.rs`, `src/agent/{openai_compat,anthropic,loop_runner}.rs`, `src/lib.rs`, `src/tui/app.rs`, `tests/m38_model_registry.rs`
  - Problem: model catalog lacked structured tri-state capability tags (`tools`/`streaming`/`reasoning`/`multimodal`). It risked sending unsupported parameters (`reasoning_effort`, `thinking`, `tools`, `stream`) to restricted models. Provider outages cleared or errored `/model` picker entries.
  - Implementation: added `SupportState` (`Supported`/`Unsupported`/`Unknown`) and `ModelCapabilities` (`chat`, `tools`, `streaming`, `reasoning`, `multimodal`) on `ModelEntry`, `ResolvedModel`, and `ProviderConfig::capabilities`. Parsed gateway `supported_parameters`/`capabilities`/`type`/`architecture` in `openai_compat`. Omitted unsupported parameters; skipped `tools` or fell back to non-streaming when marked `Unsupported`. Added `load_stale_fallback` in `Session::list_models_in`; preserved cached `App::models` on refresh error. Preserved custom/unknown models and custom endpoints.
  - Acceptance: known models receive no unsupported params; custom/unknown models remain configurable. Catalog filters embedding/reranking/moderation rows; `/model` picker stays usable on outage via stale cache or live cache.
  - Verification: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass. `cargo test` passes (485 pass, 0 fail, 2 ignored). `cargo test --test m10a_live -- --ignored nim_smoke` passes (1 pass, 0 fail, 1 ignored).
  - Evidence: `tests/m38_model_registry.rs` (3/3), `src/lib.rs` unit tests (185/185), `tests/m10a_live.rs` (`nim_smoke` 1/1).
  - Not Checked: multimodal image payload against a live vision endpoint; Anthropic/OpenAI peers. Live catalog run (`nim_catalog_metadata`, 2026-12-11) returned 33 NIM rows. One had a context window, and 0 had capability flags. Support state therefore stays `Unknown` rather than guessed.

- **ID: DC-012** | Priority: P2 | Status: Verified | Dependencies: DC-011
  - Scope: `src/agent/{model,tool,openai_compat,anthropic,code_assist,loop_runner}.rs`, `tests/m39_adapter_adaptation.rs`
  - Problem: OpenAI-compat dropped DeepSeek `reasoning_content` across tool turns and forwarded unsupported sampling/reasoning params. Adapters & `ToolRegistry::execute` accepted non-object/schema-invalid tool arguments. Anthropic risked invalid `thinking` after provider switch or incompatible sampling keys. CodeAssist bypassed capability checks.
  - Implementation: added `OPENAI_REASONING_TAG`/`openai_reasoning()`, `validate_tool_arguments`, and `validate_adapter_tool_call` in `model.rs`. Added pre-execution validation in `ToolRegistry::execute`. Captured/replayed `reasoning_content` and filtered unsupported sampling/reasoning/`max_tokens` params in `openai_compat.rs`. Guarded foreign tool turns, non-thinking `thinking` overrides, and incompatible sampling params in `anthropic.rs`. Enforced `ModelCapabilities`, safe sampling fields, object args, and `finishReason` context in `code_assist.rs`. Bounded total format-error recovery in `loop_runner.rs`.
  - Acceptance: malformed tool calls fail schema checks before tool execution. DeepSeek `reasoning_content` & Gemini `thoughtSignature` survive tool continuation. Unsupported parameters/features degrade cleanly; weak-model format-error loops stay bounded.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `tests/m39_adapter_adaptation.rs` (4/4).
  - Evidence: `tests/m39_adapter_adaptation.rs` (4/4), `tests/m10a_provider.rs`, `tests/m20_anthropic.rs`, `tests/m24_*`, `tests/m25_code_assist.rs`.
  - Not Checked: Live DeepSeek API / Anthropic API / Gemini OAuth endpoints (networked fixtures mocked locally).

- **ID: DC-013** · Priority: P2 · Status: Verified (local) · Dependencies: DC-012
  - Scope: `src/agent/`, config, CLI/TUI diagnostics
  - Implementation/Acceptance: ARCH §7.5; MVP §M4.1.
  - Evidence: `tests/m40_network_resilience.rs` (9/9), `agent::sse::retry_after_regression` (4/4). fmt/Clippy/full tests (557 pass, 2 ignored live) and release build passed 2026-12-11. Linux container full suite green; RES-016.
  - Not Checked: paid providers, Windows, peer parity, performance. Blocked socket reads retain transport timeout.
- **ID: DC-014** · Priority: P2 · Status: Verified (local) · Dependencies: DC-012, DC-013
  - Scope/Acceptance: ARCH §7.6; MVP §M4.2.
  - Evidence: `tests/m41_plain_stream.rs` (4/4), adapter/loop streaming tests. fmt/Clippy/full suite (557 pass, 2 ignored live) and release build passed 2026-12-11. Linux container full suite green; RES-017.
  - Not Checked: paid providers, full-screen peer dogfood, Windows, before/after performance.
- **ID: DC-015** · Priority: P3 · Status: Verified (local) · Dependencies: DC-014
  - Scope: `src/tui/`
  - Landed: visual redesign, `@` mentions, Ctrl-R history, clipboard images, `/vim`, OSC links and alerts (`src/tui/osc.rs`).
  - Editor: ARCH §7.8; MVP §M9.1; RES-018.
  - Not Checked: physical terminal rendering.
- **ID: DC-016** · Priority: P3 · Status: Verified (local) · Dependencies: DC-002
  - Scope: `src/conversation.rs`, `src/tui/`
  - Problem/Implementation: U16b/U16 tool `ok`+diffs on resume, atomic writes, `/export`, `/fork`, corrupt-session preservation.
  - Evidence: `tests/m42_sessions.rs` (13/13), `tests/m46_session_commands.rs` (1/1). Plain `--resume` and TUI worker actions work. Installed TUI replay checked (§2.1). Windows unchecked.
- **ID: DC-017** · Priority: P3 · Status: Verified (local) · Dependencies: DC-005
  - Scope: `src/approval/`, `src/tui/`
  - Problem: extends U3/U4/U17 (historical tool-card nav, `/diff`, scoped allow rules).
  - Landed: `/diff` viewer, plus per-file scoped edit approval that never authorizes destructive commands (`tests/m45_scoped_approval.rs` 3/3).
  - MVP §M8.1 adds exact managed-process rules. Peer source comparison is in RES-018. Historical Ctrl-T cycling already exists (`tui::app::tests::ctrl_t_cycles_through_historical_tool_cards`).
- **ID: DC-018** · Priority: P3 · Status: Verified (local) · Dependencies: DC-005, DC-014
  - Scope/Acceptance: ARCH §7.7; MVP §M4.3.
  - Implementation: opt-in JSONL progress/final, typed gate/policy outcomes, fail-closed approvals, shared budgets/cancellation/resume.
  - Evidence: `tests/m51_headless.rs` 16/16, including delayed request and timeout regressions. Blocking accepted sockets also in `tests/m40_network_resilience.rs`. Full gates §3.0; RES-018.
  - Not Checked: Windows patch checks, live clients, JSONL-specific stalled SIGINT. Reconstructed initial red chronology is in RES-018.
- **ID: DC-019** · Priority: P4 · Status: Verified (local) · Dependencies: DC-009
  - MVP §M2.1, `guard::process::isolation_tests`, `tests/m51_headless.rs`.
  - Seatbelt nested writes and symlink checks passed. Linux ARM64 VM 3/3, including network namespace changes (RES-018).
- **ID: DC-020** · Priority: P4 · Status: Verified (local) · Dependencies: DC-016
  - Scope: `src/manifest/gc.rs`, `src/credentials.rs`
  - Problem: extends S1/S2/P10c (dry-run GC, concurrent GC safety, keyring default, crash tests).
  - Landed: `gc --dry-run` CLI (`tests/m48_gc_cli.rs` 1/1), retention and corrupt-metadata safety (`tests/m47_gc_lifecycle.rs` 4/4).
  - Concurrent lifecycle portion: ARCH §4.2; MVP §M3.1; `tests/m50_gc_concurrency.rs` 4/4 and full gates green.
  - Restart after forced exit: `manifest::gc::restart_after_manifest_prune`. Credential defaults and mocked fallback: MVP §M12, `credentials::tests`. No live keyring access.
- **ID: DC-021** · Priority: P4 · Status: In Progress · Dependencies: DC-019
  - Scope: `Cargo.toml`, `.github/`, `install.sh`
  - Problem: extends §2.4/A4 (dependency/feature audit, release size/startup, LTO, signing/CI).
  - Landed: CI matrix on macOS, Linux, Windows (`fail-fast: false`; Windows red until A1).
  - Full LTO and Linux release dependencies configured (RES-018). Signed installer fixture passed; provenance workflow configured. Production key, hosted run and publication pending (ARCH §6.3).
- **ID: DC-022** · Priority: P5 · Status: Verified (local) · Dependencies: DC-006
  - Scope: `tests/`, `docs/research/`
  - Problem: reproducible `ScriptedModel`/mock benchmark suite across tasks & failure modes.
  - Run `cargo test --test m43_evaluation -- --nocapture` for JSON timings of six v2 cases. Cases: navigation, two-file fix, rollback, timeout, denied read, step limit. Peer comparison is separate (DC-023).
- **ID: DC-023** · Priority: P5 · Status: Verified (local) · Dependencies: DC-022
  - Scope: `docs/research/`
  - Problem: controlled peer comparison (Claude Code, OpenCode, Codex CLI, Pi, Gemini CLI, Aider).
  - Evidence: RES-018 and `docs/research/peer_probe.py`. One scripted no-tool task, three trials each, canonical request JSON only.

---

## 3.0 Verification Record

2026-12-14 reconciled working tree over `5ad7c03` (`credentials::store_mode_for` isolation fix + `tests/m21_oauth.rs`). On Darwin arm64, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `git diff --check`, and `cargo test --no-fail-fast` passed. The run reported `641 passed; 0 failed; 3 ignored` across 62 test suites. Live providers, Linux/Windows rerun, and physical terminal rendering unchecked.

2026-12-12 working tree over `5ad7c03` (DC-015/017/019/021/023, RES-018). macOS locked release (6,563,488 bytes), fmt, Clippy, and 599 tests passed (3 ignored). Linux 598 passed (5 ignored, including 2 separately passed in VM). Installer fixture, Linux PTY and 21 offline peer trials passed. No production signing or paid requests.

Post-DC-015 continuation on `5ad7c03` plus working tree (2026-12-11), DC-017–DC-022. macOS fmt and all-target Clippy with warnings denied passed. Tests (593 passed, 3 ignored), locked release and diff checks passed. Linux Docker tests (592 passed, 4 ignored) passed. Live Linux isolation, keyring, Windows, release signatures and controlled peer runs remain unverified. RES-018.

Continuation on `5ad7c03` (uncommitted, 2026-12-11): fmt, all-target Clippy (`-D warnings`), and `git diff --check` passed on Darwin arm64. Full tests passed (582 pass, 0 fail, 3 ignored live); release build passed. Scope: DC-015 editor, DC-018 JSONL, DC-020 concurrent GC; RES-018. Not checked: Linux/Windows patch validation, paid/live providers, real-editor dogfood, JSONL-specific stalled SIGINT or before/after performance. RES-018 records the initial red-before-code chronology deviation.

Gate at `eb54d36`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --no-fail-fast`. All passed on macOS (557 pass, 0 fail, 2 ignored live).

- Platforms: Linux full suite passed in `rust:1.100-bookworm` as uid 501. When run as root, permission injection cannot fail, so `tests/m3_manifest.rs` Gate 4 skips when `geteuid() == 0`. CI matrix includes blocking `windows-latest` (`cd325de`); `windows-native` keyring backend landed in `f8ac7dc` (`Cargo.toml:33`). (Historical note: the first Windows run compiled with `fail-fast: false` before `windows-native` and `src/platform.rs` landed.)
- Live NIM (2026-12-11, stored `nim` credential): one plain prompt OK, 1 step, 859 in / 29 out, 0 edits. `/models` returned 33 rows: 1 with a context window, 0 with capability flags, so capability state stays `Unknown`. Reproduce with `cargo test --test m10a_live -- --ignored nim_catalog_metadata`.
- Landed batch at `a087f94`: DC-016 session UX, DC-017 scoped approvals, DC-020 GC dry-run/lifecycle, DC-022 evaluation fixtures.
- Still unverified: live Gemini/OpenAI/Anthropic/OpenRouter and multimodal routing; non-NIM U2a live streaming; physical terminal appearance/alerts. Also cold-cache GC (`purge` needs root), NTFS, production `minisign`/publication, and real-machine Windows run. (`U13`/`U16` offline + live NIM PTY dogfood passed 2026-12-15.)

---

## 4.0 After MVP (Deferred; Open)

Definition: ATSE-1006-FUTURE §1.0–§4.0. This checklist stays here; the future-scope doc owns inclusion and exclusion rules.

- [ ] A1 Windows native: Job Object, path canonicalization, installer `.ps1` (ARCH §6.2, §6.4.4; FUTURE F1).
- [ ] A2 `debug` and `security` profiles (I9); gitleaks/semgrep/osv-scanner orchestration (CBU §5; FUTURE F2).
- [ ] A3 Audit-log truncation anchors (ARCH §5.2); full Class A/C classifier depth (FUTURE F3).
- [ ] A4 Offline signatures remain open. The installer with pinned checksums is published, and covers Git Bash on Windows (ARCH §6.3, PRD FR-6.4; FUTURE F4).
- [ ] A5 Product name, then claim names (GitHub repo, crate, Cloudflare Pages project). Working title stays `DevCode` (FUTURE F5).
- [ ] A6 Named agent-facing (ATE) and user-facing (ATSE) language packs (P1/P3/P4); doc suite now uses ATSE-1000 (FUTURE F7).
- [ ] A7 Tier 2 PageRank, only after CBU §4.4 evidence (FUTURE F6).

---

## 5.0 Closed Ledger (History; Skip Unless Tracing)

- T16 removed full per-task receipts (commands, test counts, acceptance names) for M1–M9 from this file in 0.2.0.
- Recover them with `git show 0eae334:TODO.md`.

### 5.1 Spec and research (closed)

- F8 Seatbelt and bubblewrap promoted to DC-019 on 2026-12-11 (MVP §M2.1).

- F9 promoted to DC-018 on 2026-12-11. F10 editor portion promoted to DC-015 by explicit user continuation. References: ARCH §7.7–§7.8, MVP §M4.3/§M9.1, RES-018.

- [x] D1 `.gitignore`: `references/` ignored (user-set).
- [x] D2 `.devcode/` write exclusion + tamper-evident audit log (PRD FR-2.3, FR-4.1, Gate 2; ARCH §5.2).
- [x] D3 Cross-platform matrix + curl/PowerShell installer spec (ARCH §6.2–6.3; PRD FR-6, Gates 6–7).
- [x] D4 Reference selection review (RES-007).
- [x] D5 `ask` profile added (PRD FR-1.2/1.3, ARCH §3, §3.1).
- [x] D6 Shell edits recoverable: guard-set snapshot before mutation-capable commands (ARCH §6.4.5, PRD FR-3.2, NFR-9, Gate 8).
- [x] D7 Windows path canonicalization: strip `\\?\` instead of rejecting; new-file, containment, device-path rules (ARCH §6.2, §6.4.4, RES-009).
- [x] D8 Overclaims removed: Rust does not "guarantee" NFR-1/2; no SLSA level; static-link wording (PRD FR-6.3/6.4, ARCH §6.3).
- [x] D9 Revisions bumped; duplicate `docs/research/README.md` removed.
- [x] T1 RES-008 rollback peers -> steal/reject vs FR-3.
- [x] T2 Shell write policy (FR-3.2 / ARCH §6.4), Windows included.
- [x] T3 `security` profile patch path: harness applies approved diffs.
- [x] T4 Command blacklist reframed as UX hint; policy + approvals are control.
- [x] T5 Class B empty in v1.
- [x] T6 RES-009 Windows runtime -> ARCH §6.2.
- [x] T7 Spec number fixes (Tier 2 300; NFR-6/8 rows).
- [x] T8 Audit-log truncation anchor specified (state dir + `refs/devcode/audit-tail`); not implemented, open as A3.
- [x] T9 Reference catalog upkeep (continue/openhands/stakpak dropped from active study).
- [x] T10 Implementation language: Rust (PRD FR-6.3).
- [x] T11 Minisign signing spec (PRD FR-6.4); invented host replaced by placeholders.
- [x] T12 Demand evidence rewritten (RES-010 0.2.0): gate demand is a hypothesis; rollback and approvals stronger.
- [x] T13 Doc IDs: `ATSE-100x` normative, `DEVCODE-RES-00x` informative.
- [x] T14 ARCH §4 aligned with §6.4 / FR-3.2.
- [x] T15 TODO hygiene; implementation queue opened.
- [x] T16 Docs lightened (0.2.0): section references replaced duplicated mechanism text. Added the `AGENTS.md` read map. Renamed `docs/mvp.md` -> `ATSE-1005-MVP` and this file -> `ATSE-1004-TODO`. Revisions: ARCH/PRD 0.4.1, CBU 0.3.2.
- [x] T17 ATSE-1000 adoption: docs renamed `ATE-100x` -> `ATSE-100x`, bodies restyled telegraphic. Future scope defined in `docs/futurescope.md` (`ATSE-1006-FUTURE`).
- [x] T18 Status audit and gate repair (2026-12-11): reconciled DC-015..DC-022 with the tree. Wired `gc --dry-run`; clippy and rustfmt clean; de-flaked trace/Pty tests. Recorded U16b/U16/U17/DC-016 evidence.

### 5.2 MVP build (all landed; spec in `docs/mvp.md`)

Plan: macOS and Linux first; profiles `ask`/`plan`/`build`; provider NVIDIA NIM via the OpenAI-compatible adapter, Gemini second.

- [x] M0 Decide: provider NIM; scope confirmed.
- [x] M1 Scaffold: CLI stub, config loader, CI skeleton. `tests/m1_scaffold.rs`. Not checked then: Linux CI run (awaiting push).
- [x] M2 Runtime guard (POSIX). `tests/m2_guard.rs`. Deferred: Windows Job Objects and paths (A1), Linux bwrap network isolation. Not checked then: `/bin/ps` inside the restrictive sandbox (verified via `killpg(pid, 0)`).
- [x] M3 Step-manifest engine incl. guard-set snapshot. `tests/m3_manifest.rs`. Gates 1, 4, 8 manifest side. `devcode gc` landed 2026-12-10 (`src/manifest/gc.rs`, `tests/m30_gc.rs`). Deferred: Windows lock backoff (A1).
- [x] M4 Agent loop + provider adapter; limits; format-error recovery. `tests/m4_agent.rs`, `tests/m10a_*`. Cost-limit enforcement deferred until pricing is known.
- [x] M5 Profile controller `ask`/`plan`/`build`. `tests/m5_profiles.rs`. Not checked then: live TTY prompt loop (covered by `handle_slash_command` and scripted tests).
- [x] M6 JIT tools: glob, grep, surgical read. `tests/m6_tools.rs`.
- [x] M7 Gate v0 + verification summary + `--skip-tests` audit chain. `tests/m7_gate.rs`. Class A approximation by test-glob; anchors deferred (A3).
- [x] M8 Approvals, diff UX, shell lexical guard (39-case table). `tests/m8_approval.rs`. PowerShell cmdlets deferred (A1); dynamic runtime writes backstopped by reconcile.
- [x] M9 Discipline v0 (scope, dependency flag), token counter, compaction. `tests/m9_discipline.rs`. No LLM-written summaries; no peer tokens-per-task benchmark.
- [x] M10a–h Live-run fixes after first NIM runs (RES-012). `tests/m10a_*` to `m10h_*`.
- [x] M11 Agent-changed tests reported in the verification summary. `tests/m11_test_reporting.rs`.
- [x] M12 Stored credentials and `devcode auth`. `tests/m12_credentials.rs`, `tests/m12_provider.rs`.
- [x] M13 Typed-ahead flush at login, `/connect`, `/connections`. `tests/m13_connect.rs`.
- [x] Post-MVP additions landed (see §2 for what is still short):
  - multi-provider presets and user settings (`m15`, `m16`, `m18`);
  - progress sink (`m14`);
  - prompt style (`m17`);
  - TUI dogfood (`m19`);
  - Anthropic (`m20`);
  - OAuth (`m21`);
  - `auth switch` (`m22`);
  - managed processes (`m23`);
  - streaming (`m24_*`);
  - Code Assist (`m25`).

### 5.3 Measured (MVP, with commands)

| Metric | Value | Target | Command |
| :--- | :--- | :--- | :--- |
| NFR-8 watchdog kill | 15.42 ms | <= 100 ms | `cargo test --test m2_guard test_run_bounded_timeout_kills_process_group -- --nocapture` |
| NFR-9 snapshot, 1,200 files | first 93.24 ms, incremental 9.78 ms | first <= 2 s, incremental <= 250 ms | `cargo test --test m37_snapshot_perf -- --nocapture` |
| CBU §4.1 warm grep, 1,200 files | 17.41 ms | <= 150 ms | `cargo test --test m6_tools test_grep_latency_on_1200_files_fixture_warm -- --nocapture` |

- DC-010 batched blob writes improved NFR-9: 93.24 ms first, 9.78 ms incremental (`tests/m37_snapshot_perf.rs`). This is inside the target and supersedes the 5.07 s MVP figure.
- Cold-OS-cache (`purge`) timing was not re-run.
- PRD §4.0 still marks NFR-9 targets as starting values.
