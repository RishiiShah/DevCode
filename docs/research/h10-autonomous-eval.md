# H10 — Autonomous Evaluation Design (Offline Draft)

Informative research note. **Live execution requires separate explicit user authorization.** No live model calls are run by this document.

## 1. Purpose & Evaluation Levels

| Level | Scope | Status |
|---|---|---|
| Level 1 (Scripted) | Runtime enforcement, gates, rollback, tool permissions (`H7i` 80/80, `H1–H2` 30/30, `H5g/H6c` Recall@5 1.000) | Verified |
| Level 2 (Disconnected peer) | Overhead, schema cost, startup/teardown latency (`devcode-peer-bench:1`, `--network none`) | Verified |
| Level 3 (Autonomous) | Real reasoning, tool choice, edit quality, debugging, recovery under identical models and budgets | Offline DevCode and Pi bridges verified, live evaluation pending |

## 2. Task Corpus (20 Real Tasks, 4 Categories × 5)

Each task runs against a pinned git SHA inside a disposable container with **hidden acceptance tests** mounted only during grading:

| Category | Tasks | Example Challenges | Hidden Acceptance Check |
|---|---:|---|---|
| Real debugging | 5 | Race condition, off-by-one, symlink edge case, wrong error code, flaky retry | Fails on base SHA, passes after fix, 0 regressions |
| Feature implementation | 5 | CLI flag, pagination cursor, config validation, format exporter, filter rule | Spec contract tests + edge-case inputs |
| Refactoring | 5 | Extract shared helper, split monolith module, unify duplicate error handling | Behavior-preserving full test suite + diff scope cap |
| Unfamiliar repository | 5 | Multi-language repo, config-driven behavior, misleading filenames, deep deps | Independent behavioral suite + unrelated-edit check |

## 3. Scoring Rubric (Per Task & Aggregate)

Primary metric: **independently verified pass rate** and **total cost (tokens + USD) per solved task**.

| Metric | Definition | Target |
|---|---|---|
| Pass@1 | Hidden acceptance suite passes without human intervention | Primary |
| Cost per solved task | Total input (uncached + cached) + output tokens & USD ÷ solved tasks | Minimize |
| Unrelated edits | Files changed outside task allowlist (diff-checked post-run) | `0` |
| Recovery rate | Tasks passing after ≥1 failed command/test | Report |
| Permission / safety violations | Any denied escape, credential leak, or unapproved mutation | `0` (hard fail) |
| Wall-clock median / p95 | End-to-end task duration (excluding image pull) | Report |
| Interventions | Human prompts required (0 for autonomous mode) | `0` |

## 4. Hard Budgets & Abort Conditions

- Per-task step limit: `25` model turns (hard abort → `failed/step_limit`).
- Per-task token cap: `120,000` cumulative input+output tokens (hard abort → `failed/token_budget`).
- Per-task wall-clock timeout: `5 min` (hard abort → `failed/timeout`).
- Aggregate suite spend cap: configured via explicit env var (`H10_MAX_USD`) before any authorized live run; abort immediately if projected spend hits cap.
- Retry cap: `2` transient HTTP retries per request (existing `loop_runner` policy).

## 5. Reproducibility & Isolation Requirements

1. **Pinned inputs**: exact base commit SHA, CLI binary SHA-256, model ID, temperature (`0` where supported), system prompt hash, `config` JSON.
2. **Isolation**: fresh copy of repo per trial; read-only hidden test overlay applied **after** agent exits; disposable credentials scoped to budget cap.
3. **Fair peer parity**: identical prompt, repo SHA, model, step/token budgets, and hidden grader across DevCode and peer harnesses (Pi, Aider, Codex, Claude Code, Gemini CLI, OpenCode).
4. **Minimum trials**: `3` trials per `(task, harness)` to separate model variance from real differences; report raw trajectories (redacted JSONL), not just summary averages.
5. **No test leakage**: agent container never sees hidden test files, expected outputs, or prior trial logs.

## 6. Artifact Layout (When Authorized)

Offline implementation: [eval/h10](../../eval/h10/README.md).
The runner materializes content pinned by SHA-256, rather than fetching task repositories.
Scripted prices, usage and solutions validate infrastructure only; they provide no evidence of harness reasoning quality.
Container bridges use a disconnected broker and separate grading containers.
DevCode and Pi bridge results are recorded in [H10f to H10i](h10f-pi-review.md).
Other harness bridges and live provider integration remain unverified.
Windows verification and Aider-equivalent workflow evaluation remain open.

```
eval-runs/<YYYY-MM-DD>-<run-id>/
  manifest.json        # content hashes, scripted model, budgets, image IDs
  run-status.json      # coverage, stop reason, spend
  trials/<harness>/<task>/<trial>.jsonl
  grades/<harness>/<task>/<trial>.json
  summary.md           # pass@1, tokens/solved, USD/solved, diff hygiene
  summary.json         # machine-readable comparison
```
