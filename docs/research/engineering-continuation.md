# Research Note: Engineering Continuation

DOCUMENT ID: DEVCODE-RES-018
REVISION: 0.1.4
DATE: 2026-12-12
RELATED: ARCH §4.2, §7.7–§7.8; MVP §M3.1, §M4.3, §M9.1; TODO DC-015/DC-018/DC-020

## Scope and baseline

Base revision: `5ad7c03827dc2c58fea044f4cfe87c99a4d2c858`. Three scopes: external editor (DC-015), headless JSONL (DC-018), GC publication safety (DC-020). No paid model requests, credential inspection or dependency additions. Ctrl-T historical tool-card cycling already existed. DC-016 sessions: `m42_sessions` 11 passing. Baseline GC/session suites (`m42`, `m30`, `m47`, `m48`): 20 passing before these changes. Earlier receipts belong to their revisions in TODO §3.0.

## DC-015 editor portion

**Root cause:** no external-editor action or terminal handoff existed. Changes: `src/tui/{app,mod,editor}.rs`. `src/tui/editor.rs` parses quoted executable and arguments without shell expansion, strips sensitive environment variables through the existing guard, and exchanges a UTF-8 draft (1 MiB limit) through a private create-new temporary file. Ctrl-G is idle-only; editor failure preserves the draft. Terminal restoration errors propagate; Drop is a best-effort fallback.

**Evidence:** `tui::editor::tests` (4), idle Ctrl-G test (1), historical Ctrl-T test (1) pass. Mock executables cover quoted paths, private permissions, environment stripping, editor failure, oversized or invalid output, and temporary-file cleanup. Tests came after the code; a reconstructed red (Ctrl-G dispatch disabled) failed the `[Action::EditDraft]` assertion 0/1, then passed 1/1. Not checked: real-editor PTY transition, performance.

## DC-020 GC portion

**Root cause:** mtime protection covered new blobs, not reuse of an aged unreferenced blob between the GC reference scan and a writer's manifest publication. GC also omitted managed-process `.before.json` references.

**Implementation:** standard-library shared file locks span writer blob publication and durable reference publication, and protect rollback and recovery readers. GC takes the same file's exclusive lock nonblockingly before scanning or deleting. Background processes keep baseline references instead of holding the lock. Managed baseline publication fsyncs the file and parent directory before releasing the shared lock. Dry-run creates no lockfile. Malformed metadata fails closed.

**Evidence:** a cross-process writer paused inside `capture` after aged-blob reuse; concurrent GC reports busy, then keeps the published blob. A killed writer releases the lock and later orphan cleanup works. `m50_gc_concurrency` 4/4; `m23_managed` 10/10; `m8_approval` 11/11. Reconstructed red: with only the writer lock disabled, GC deleted the reused blob. Not checked: forced kill during deletion, power loss.

## DC-018 headless portion

**Root cause:** CLI output mixed human text and progress, with no machine-readable completion contract. Tool dispatch flattened policy errors into strings.

**Implementation:** opt-in JSONL shares the current Session and runtime. Typed verification comes from the deterministic gate; typed policy failures keep execution-boundary evidence and the original `ExecutionError` display text (`command rejected:`). Unknown usage keeps availability/estimate metadata. Noninteractive approvals and resume selection fail closed; `--yes` does not override destructive-shell restrictions. No ACP or second execution loop.

**Evidence:** `tests/m51_headless.rs` 14/14 with loopback mocks and isolated directories: Class A fix (test red then green), Class C exemption, unverified edits, no-change completion, typed policy and read-batch denial, command failure, budget exhaustion, setup errors with unavailable counters, no-ID resume rejection, stdout framing. Binary unit test maps cancellation and limit exits; `m41_plain_stream` SIGINT passes. Reconstructed red: `--output` flag removed gave exit 2 instead of 0. Not checked: JSONL-specific stalled SIGINT, live clients, Linux/Windows, performance.

## Verification and continuation

Darwin arm64; `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.100.0 (3acc79c0c 2026-11-05)`. `cargo fmt --check`; `cargo clippy --offline --locked --all-targets -- -D warnings`; `cargo test --offline --locked`; `cargo build --release --offline --locked`; `git diff --check`: all passed. Full suite: 582 passed, zero failed, three ignored live tests across 62 result groups. Logs: `/private/tmp/devcode-medium-verify.9tuaBB/{tests,final-tests}.log`. `m37_snapshot_perf` 3/3 (1,200-file targets are regression limits, not a measured speedup); `m41_plain_stream` 4/4. Release build: 9.24 s compile time. Not checked: Linux/Windows, live models, peer comparisons.

Status and order: [TODO §2.5](../../TODO.md#25-optimization-roadmap-dc-001dc-023), [TODO §2.1](../../TODO.md#21-next-work-order). Tier 2 retrieval stays evidence-gated (CBU §4.4).

## Post-DC-015 runtime checks

Base `5ad7c03827dc` plus working tree. No new dependencies.

- DC-017. MVP §M8.1 tests cover workspace selection, in-project settings, changed arguments, command chaining, destructive commands and no TTY. Only exact managed process commands qualify.
- DC-019. MVP §M2.1 isolation test passed under macOS Seatbelt. Linux command construction passed. Docker refused bubblewrap namespace creation with `Operation not permitted`. CI checks availability before running the ignored live test. No Landlock, host read isolation or macOS network isolation claim.
- DC-020. Child exited with code 77 while holding GC lock after durable manifest pruning. Restart kept 20 references and their shared blob, collected one orphan. Credential tests used file storage and mocked backends; no real keyring.
- DC-021. `cargo tree --offline --duplicates --depth 1` showed separate getrandom versions for ring and test-only tempfile, syn versions for proc macros and webpki-roots compatibility dependencies. No dependency changes. Workflow YAML parsed locally; no hosted runner, signing or publication.
- DC-022. Command in TODO §2.5. Timing covers local fixture setup and execution, including compiler and intentional delay. Fixture results do not measure live model latency, task success or token usage.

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
