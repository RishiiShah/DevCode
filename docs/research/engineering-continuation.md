# Research Note: Engineering Continuation

DOCUMENT ID: DEVCODE-RES-018
REVISION: 0.1.3
DATE: 2026-12-12
RELATED: ARCH §4.2, §7.7–§7.8; MVP §M3.1, §M4.3, §M9.1; TODO DC-015/DC-018/DC-020

## Scope and baseline

User explicitly requested Luna subagents at medium effort. Three independent scopes were assigned: editor, headless client transport, and GC publication safety. No commits, staging, paid model requests, credential inspection, dependency additions, repository copies, or worktrees were authorized or performed by this team. Starting revision: `5ad7c03827dc2c58fea044f4cfe87c99a4d2c858`. Existing `TODO.md` edits were preserved. Earlier roadmap implementations were already committed by other work; they were not reimplemented.

Tracker audit found eight unfinished DC items: DC-015, DC-017–DC-023. Ctrl-T historical tool-card cycling already existed; its missing-feature entries were stale. DC-016 session behavior was checked with existing `m42_sessions` tests (11 passing). Baseline targeted GC/session suites (`m42`, `m30`, `m47`, `m48`) passed 20 tests before these changes. Historical full-suite/platform/live receipts remain attributed to their earlier revisions in TODO §3.0; they are not evidence for this patch.

## DC-015 editor portion

**Root cause:** no external-editor action or process/terminal handoff existed. `src/tui/editor.rs` now parses quoted executable/arguments without shell expansion, strips sensitive environment variables through the existing guard, and exchanges a bounded UTF-8 draft through a private create-new temporary file. Ctrl-G is idle-only; editor failure preserves the existing draft. Normal terminal restoration errors propagate; Drop supplies a best-effort restoration fallback. Parent review added the 1 MiB input/output ceiling and explicit restoration-error handling before acceptance.

**Acceptance/evidence:** `tui::editor::tests` (4), idle Ctrl-G test (1), historical Ctrl-T test (1) pass. Mock executable tests cover quoted paths, private permissions, environment stripping, editor failure, oversized/invalid output, and temporary-file cleanup. No real editor/PTY terminal transition was tested. Themes, shell mode, full syntax highlighting and peer parity remain open. Performance: not measured. Initial editor tests were added after the implementation; this deviated from the required red-before-code sequence. Reconstructed red: temporarily disabling only Ctrl-G dispatch failed the `[Action::EditDraft]` assertion (0 passed/1 failed); restoring it passed 1/1. This validates the regression without claiming original TDD chronology.

## DC-020 GC portion

**Root cause:** mtime protection covered new blobs but not reuse of an aged unreferenced blob between the GC reference scan and a writer's manifest publication. GC also omitted managed-process `.before.json` references. Snapshot/rollback code existed; replacing it was unnecessary.

**Implementation:** standard-library shared file locks span writer blob publication and durable reference publication, and protect rollback/recovery readers. GC takes the same stable file's exclusive lock nonblockingly before scanning/deleting. Foreground/background processes retain baseline references rather than holding the lock for their runtime. Dry-run stays advisory and creates no lockfile. Malformed metadata remains fail-closed.

**Acceptance/evidence:** actual cross-process writer paused inside `capture` after aged-blob reuse and before manifest publication; concurrent GC must report busy, then preserve the published blob after the writer proceeds. Managed-baseline retention and dry-run lockfile absence are independently tested. Existing retention/corruption/rollback suites remain required. Final GC-focused tests: `m50_gc_concurrency` 4/4; `m23_managed` 10/10; `m8_approval` 11/11. The killed-writer case confirms lock release and subsequent orphan cleanup. Managed baseline publication fsyncs both its file and parent directory before releasing the shared lock. Full-gate receipts appear below. The race regression was confirmed red with only the new writer lock disabled, then restored before green verification; this reconstructed check directly exercised unsafe aged-blob reuse. Forced process kill during the deletion phase and power-loss durability remain untested. Snapshot target checks are regression limits, not evidence of a measured speedup.

## DC-018 headless portion

**Root cause:** direct CLI output mixed human-readable text/progress and lacked a stable machine-readable completion contract. Gate outcomes existed as prose, while tool dispatch flattened policy errors into strings.

**Implementation:** opt-in JSONL shares the current Session and runtime. Typed verification comes from the deterministic gate; typed policy failures preserve execution-boundary evidence. Unknown provider usage retains existing availability/estimate metadata. Noninteractive approvals and resume selection fail closed; `--yes` does not override destructive-shell restrictions. Ordinary CLI/TUI behavior stays available by omitting the flag.

**Acceptance/evidence:** `tests/m51_headless.rs` uses loopback mocked responses, isolated project/state/config directories, and no live providers. `m51_headless` passes 14/14: Class A source fix with an unchanged behavioral test failing then passing, Class C exemption, unverified edits, no-change completion, typed policy/read-batch denial, ordinary command failure, budget exhaustion, setup errors with unavailable counters, no-ID resume rejection and stdout framing. Binary unit coverage checks cancellation/limit exit mapping; existing `m41_plain_stream` SIGINT integration also passes. JSONL-specific stalled SIGINT is not separately tested. No ACP/network service or second execution loop was introduced. Peer parity and live-client dogfood remain untested. Performance: not measured.

## Verification and continuation

Environment: Darwin arm64; `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.100.0 (3acc79c0c 2026-11-05)`.

Final commands: `cargo fmt --check`; `cargo clippy --offline --locked --all-targets -- -D warnings`; `cargo test --offline --locked`; `cargo build --release --offline --locked`; `git diff --check`: all passed. Full suite: 582 passed, zero failed, three ignored live tests across 62 result groups. Test state/config were isolated in a task-owned temporary directory and removed after recording these receipts. Verification logs remain at `/private/tmp/devcode-medium-verify.9tuaBB/tests.log` and `/private/tmp/devcode-medium-verify.9tuaBB/final-tests.log` under the seven-day log-retention rule; no runtime/test state remains there. Cargo cache writes required approved sandbox escalation; existing target/cache configuration was preserved. Latest release build took 9.24 s; this is compilation time, not runtime performance.

`m37_snapshot_perf` passes 3/3, including the 1,200-file initial/incremental target assertions; no before/after snapshot or harness-overhead speedup was measured. `m41_plain_stream` passes 4/4. No Linux/Windows checks, paid/live model requests, peer comparisons or real external-editor terminal dogfood were performed for this patch.

Chronology limitation: initial editor/headless implementations and the GC race fix lacked an observed valid red-before-code run. Reconstructed checks temporarily disabled only the relevant new behavior and observed the expected regression before restoring it: Ctrl-G dispatch (0/1), CLI `--output` flag (exit 2 instead of 0), and capture publication lock (unsafe aged-blob deletion). These validate the tests without retroactively claiming the required original TDD order. Parent's final diagnostic compatibility fix followed actual red-before-code: an integration assertion failed because typed errors had lost `command rejected:`; implementation then preserved original `ExecutionError` display text while retaining typed classification, and all 14 headless cases passed before the final full gates.

Per-task report:

| Field | DC-015 editor portion | DC-018 headless | DC-020 GC portion |
| :--- | :--- | :--- | :--- |
| Status | Locally checked; overall task partial | Verified locally; no peer-parity claim | Locally checked; overall task partial |
| Root cause | Missing editor/terminal handoff | Human output lacked a client contract; policy types flattened | Aged-blob reuse could race the GC scan/sweep |
| Changes | `src/tui/{app,mod,editor}.rs` | CLI/main/lib, agent result/dispatch, typed tool adapters | Manifest locks/GC/readers, guarded command and managed publication |
| Regression/integration | Editor 4, Ctrl-G 1, Ctrl-T 1 | m51 14; exit-map unit test; m41 4 | m50 4; m23 10; m8 11; existing retention/corruption/rollback suites |
| Formatting / Clippy / full suite / release | All passed, shared receipt above | All passed, shared receipt above | All passed, shared receipt above |
| Performance before / after / difference | Not measured / Not measured / Not measured | Not measured / Not measured / Not measured | Not measured / Not measured / Not measured |
| Environment | Darwin arm64, toolchain above | Darwin arm64, toolchain above | Darwin arm64, toolchain above |
| Not checked | Real-editor PTY dogfood; remaining themes/shell/protocol depth; peer parity | Linux/Windows; live clients/providers; JSONL-specific stalled SIGINT | Forced mid-GC kill/power loss; credential/keyring lifecycle; general concurrent mutation isolation |
| Next eligible task | TODO §2.1 | TODO §2.1 | TODO §2.1 |

Current remaining-task counts, statuses and dependencies belong to [TODO §2.5](../../TODO.md#25-optimization-roadmap-dc-001dc-023); execution order belongs to [TODO §2.1](../../TODO.md#21-next-work-order). Earlier Verified labels are local receipts, not peer-parity claims. Tier 2 retrieval remains evidence-gated under CBU §4.4.

## Post-DC-015 runtime checks

Separate continuation on `5ad7c03827dc` plus working tree. No new dependencies.

- DC-017. MVP §M8.1 tests cover workspace selection, in-project settings, changed arguments, command chaining, destructive commands and no TTY. Only exact managed process commands qualify. No peer parity measurement.
- DC-019. MVP §M2.1 isolation test passed under macOS Seatbelt. Linux command construction passed. Docker refused bubblewrap namespace creation with `Operation not permitted`. CI checks availability before running the ignored live test. No Landlock, host read isolation or macOS network isolation claim.
- DC-020. Child exited with code 77 while holding GC lock after durable manifest pruning. Restart kept 20 references and their shared blob, collected one orphan. Credential tests used file storage and mocked backend responses. No real keyring interaction.
- DC-021. `cargo tree --offline --duplicates --depth 1` showed separate getrandom versions for ring and test-only tempfile, syn versions for proc macros and webpki-roots compatibility dependencies. No dependency changes. Workflow YAML parsed locally. No hosted runner, signing or publication.
- DC-022. See TODO §2.5 for command. Timing covers local fixture setup and execution, including compiler and intentional delay. Git revision identifies base commit only. Fixture results do not measure live model latency, task success rates or token usage.

macOS arm64, `cargo build --release --locked -j 4`, identical tree with release profile overrides. Timed 10 sequential `devcode --help` invocations after one warmup using Python monotonic time and suppressed stdout.

| Profile | Binary bytes | Median ms |
| --- | ---: | ---: |
| Original | 7,177,440 | 9.29 |
| Thin LTO | 7,290,944 | 8.06 |
| Full LTO, one codegen unit | 5,819,664 | 10.05 |

Selected full LTO for size. Repeat using Cargo.toml defaults yielded 5,819,664 bytes and 12.52 ms. Concurrent builds and filesystem cache affect timing. NFR-1/2 require time to prompt and remain unmeasured.

Full local suite used `DEVCODE_CREDENTIALS_STORE=file` and `cargo test --quiet --no-fail-fast`. Linux used disposable Rust 1.100 Bookworm container, read-only source mounts and base commit ID for revision metadata. Initial Linux run exposed permission-based failure injection bypassed by container root. `tests/m10b_tools.rs` now obstructs blob-directory creation with a regular file. Final counts in TODO §3.0.

## 2026-12-12 local verification

Working tree over `5ad7c03827dc`. No live provider requests. Final gate counts in TODO §3.0.

### DC-015 terminal

User approved `syntect` for bundled language grammars. Selected the Rust regex backend with bundled syntax and theme data. Lines over 4,096 bytes fall back to plain text. Rust wrapping, diff backgrounds, theme isolation, mouse selection, profile checks, rejection, timeout and unchanged model history have regression tests in `src/tui/` and `src/lib.rs`.

Two Linux PTY runs used isolated temporary homes and the default alternate screen or `--no-alt-screen`. Both selected a theme, evaluated `!echo $((183+368))`, invoked Ctrl-G with a scripted sed editor, returned to the composer and exited. Checked terminal output for the expected result, edited draft, synchronized drawing, bell, and keyboard push/pop. Only the alternate-screen run emitted alternate-screen transitions. Final Darwin arm64 locked release with syntax data measured 6,563,488 bytes and reported devcode 0.1.0. Physical terminal rendering and provider-backed dogfood remain unverified.

### DC-017 approval evidence

Named source checks against local peer revisions, independent of the CLI versions below.

| Surface | Source observation | DevCode check |
| --- | --- | --- |
| Persistent approval | Codex `dc32e51ed0ea`, `codex-rs/execpolicy/src/amend.rs` and `tests/basic.rs` store an allow prefix and test token prefix matching and deduplication. | MVP §M8.1 requires an exact interactive managed command. Adding arguments requires fresh approval. |
| Wildcards and review | OpenCode `e9b6e19e117a`, `packages/core/src/permission/policy.ts` resolves the last matching action and resource rule. `packages/tui/test/mini/permission.shared.test.ts` covers explicit patterns, wildcards, confirmation and edit diffs. | `tests/m45_scoped_approval.rs` covers file scope and destructive rejection. `tui::app` and `tui::view` cover historical cards and diffs. |

No wildcard expansion or permission to skip destructive prompts. This comparison establishes scope differences. It does not measure interactive usability.

### DC-019 kernel tests

Ran the Linux unit-test executable and bubblewrap 0.8.0 inside an ephemeral ARM64 Linux 6.1.0-58 guest under QEMU software emulation. No extra container capabilities were granted. `guard::process::isolation_tests --include-ignored` passed 3/3. Verified a local write, refused parent and symlink writes from nested shells, and compared network namespace IDs with isolation disabled and enabled. The earlier Docker namespace denial applies to that container environment. macOS Seatbelt reran in the Darwin suite.

### DC-021 release checks

`sh packaging/test-installer.sh` passed on Linux with a disposable pair. It exercised signed installation, a verified binary version check, a forged manifest, duplicate checksum records, changed archives, missing signature and preservation of an existing installation after rejection. Workflow files parsed locally. Release attestation step follows [GitHub artifact attestation instructions](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations). No production keys, hosted CI runs or release uploads.

### DC-023 controlled request-size comparison

[Fixture runner](peer_probe.py) used an empty project and a fresh home per client in a disconnected Linux ARM64 container. Each CLI received the same Python rectangle-area correction prompt, with instructions to return just the expression and use no tools. A local server supplied `w * h` over the client's supported API. All 21 runs exited successfully and printed the scripted result.

Counted canonical JSON of each generation POST using `tiktoken 0.12.0`, `cl100k_base`. Summed requests per invocation, including auxiliary generation calls. OpenCode made two, the others one. Excluded HTTP headers, token-count endpoints and response bytes. Profiles, model identifiers, default tool sets and API protocols vary by client.

| Client | Version | Trial 1 | Trial 2 | Trial 3 | Median |
| --- | --- | ---: | ---: | ---: | ---: |
| DevCode | 0.1.0 + working tree | 1031 | 1031 | 1031 | 1031 |
| Pi | 0.73.1 | 1232 | 1232 | 1232 | 1232 |
| Aider | 0.86.2 | 2643 | 2643 | 2643 | 2643 |
| Gemini CLI | 0.73.0 | 6524 | 6520 | 6520 | 6520 |
| OpenCode | 1.19.6 | 8050 | 8049 | 8049 | 8049 |
| Codex CLI | 0.177.3 | 11080 | 11129 | 11088 | 11088 |
| Claude Code | 2.1.346 | 11293 | 11285 | 11284 | 11285 |

To repeat, prepare these CLI versions on PATH with Node 22.24.0, Python 3.11 and a populated tokenizer cache in a disposable Linux environment. Disconnect networking, then run `python docs/research/peer_probe.py` three times as an unprivileged user. A fourth smoke run after formatting also succeeded. IDs and temporary paths can change token counts.

Scope limited to request size for this one no-tool task. The stub supplies the answer. Results cannot establish live reasoning quality, provider charges, latency or tokens consumed on repository edits.
