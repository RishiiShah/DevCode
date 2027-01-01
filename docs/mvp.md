# [ATSE-1005] MVP Implementation Plan

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1005-MVP
REVISION       : 0.2.14
STATUS         : Working plan (implementers: agents; verifier: maintainer).
                 Status lives in TODO.md, not here.
OWNS           : Per-task deliverables and acceptance (M1-M13), implementer
                 rules, dependency allowlist, report template
SECTIONS       : 2 rules | 3 layout + deps | 4 common acceptance | 5 report |
                 6 tasks (M4 = provider adapter, M12 = key resolution)
SPEC           : ATSE-1001-PRD (FR/NFR/Gates), ATSE-1000-ARCH (design)
NOTES          : docs/research/*.md are informative; the specs are normative
================================================================================
```

Read only your current task plus §2, §4, §5. Each task cites its spec sections. Open those, not the whole spec.

## 1. Goal

Answer: a minimal, verified, reversible change at low token cost, runnable on a real repository.

- Scope: macOS and Linux only.
- Thesis: the harness proves the change, not the chat.
- Deferred: Windows, `debug`/`security` profiles, installer, naming (TODO.md §4; ATSE-1006-FUTURE).

## 2. Rules for implementers

1. One task at a time, in order. Do not start the next until the current one passes §4.
2. Smallest complete change. No speculative options or abstractions. No code for post-MVP items.
3. Standard library first. Add a dependency only when it clearly beats writing it (§3). Justify every dependency in the task report; unlisted ones need approval.
4. Tests never call a paid or networked LLM and never touch real credentials. Use `ScriptedModel` (M4). A manual smoke test against a real provider needs maintainer approval first.
5. Never read real `.env*` files. Never log API keys.
6. Do not edit `docs/prd.md` or `docs/devcode.md` while implementing. If the spec is wrong or silent, stop and report under "Spec questions".
7. No commits unless asked. Keep generated or large files out of the repo.
8. Write the §5 report only after every acceptance item passes.

## 3. Layout and dependencies

- One Cargo package `devcode` (library + binary).
- Use modules, not crates, until a split has justification.
- Layout is the `src/` tree itself.
- Task ownership by directory:
  - `guard/` M2
  - `manifest/` M3
  - `agent/` M4
  - `profile.rs` M5
  - `tools/` M6
  - `gate/` M7
  - `approval/` M8
  - `discipline/` M9
  - `credentials/` + `guard/tty.rs` M12–M13
- One test file per task in `tests/`.

Starting dependency list (edition 2021, stable Rust):

| Need | Use | Why not std |
| :--- | :--- | :--- |
| CLI args | `clap` (derive) | Subcommands, help, exit codes |
| JSON | `serde`, `serde_json` | No JSON in std |
| Hashing | `sha2` | No SHA-256 in std |
| Ignore rules and walking | `ignore` | Correct `.gitignore` semantics |
| Regex | `regex` | No regex in std |
| Unified diff | `similar` | Diff algorithm |
| Process group kill | `libc` (`killpg`) | Std has `process_group` but no group kill |
| HTTP (M4 adapter only) | `ureq` (blocking) | No HTTP client in std; avoids an async runtime |
| HTTP dates | `httpdate` | RFC 9110 date formats |
| Tests | `tempfile` (dev) | Temp dirs |

Not allowed without approval: async runtimes, `anyhow`/`thiserror` (use a plain error enum), logging frameworks (use `eprintln!`), tokenizers (use provider-reported usage).

## 4. Common acceptance (every task)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass on macOS and Linux (CI matrix).
- Each acceptance bullet has a deterministic test that runs in temp directories.
- No `unsafe` except calls into `libc` in `guard/`, each with a comment stating why it is sound.
- Public functions return `Result`; no `unwrap`/`expect` outside tests.

## 5. Task report

Paste into the PR or TODO.md under the task:

```
Task: Mx
Changed: <files>
Dependencies added: <crate: reason>   (or "none")
Commands run: <fmt/clippy/test summary>
Acceptance: <each bullet: pass/fail + test name>
Measured: <numbers, with the command that produced them>
Not done / limits: <explicit>
Spec questions: <explicit>
Not checked: <explicit>
```

## 6. Tasks

Tests: `tests/mN_*.rs`. Each task lists only what is not obvious from the spec or the code.

### M0. Decisions (maintainer)

- First provider: **NVIDIA NIM** through one OpenAI-compatible chat-completions adapter (`kind = "openai_compat"`).
- The same adapter serves any endpoint with that API shape by configuration only. Examples: NIM hosted or self-hosted, OpenAI, OpenRouter, vLLM, Ollama.
- Native adapters for different API shapes (Anthropic Messages, Gemini) plug into the same `Model` trait.
- Open: pick the NIM model (M4).

### M1. Scaffold

- Spec: ARCH §7.4, PRD FR-1.3, FR-6.1.
- Package `devcode`, lib + bin, CI (macOS and Linux: fmt, clippy, test).
- CLI: `devcode [-C DIR] [--profile ask|plan|build] [PROMPT]`, `devcode rollback [--step N]`, `--version`, `--help`. Unimplemented bodies return "not implemented", exit 1.
- `-C DIR` / `--cd DIR` selects the project directory before setup.
- `PROMPT` `-` reads one UTF-8 prompt from stdin (1 MiB max; empty input exits 2).
- `.devcode.json` loader: `verification.test_command`, `verification.test_globs`, `sandbox.timeout_seconds` (default: PRD FR-4.3). Unknown fields are an error naming the field; missing file gives defaults.
- Acceptance: `--version` exits 0; unknown flag exits 2; config tests for valid, missing, unknown field, wrong type.

### M2. Runtime guard (POSIX)

- Spec: PRD FR-4.1–4.3, NFR-8; ARCH §6, §6.4.
- `canonicalize(root, path)`: resolves symlinks and `..`. For a missing path, canonicalize the nearest existing parent, then append the checked remainder. A path outside the canonical root is an error.
- `.devcode/` deny: deny agent writes to any canonical path inside `<root>/.devcode`. Compare case-insensitively on every OS.
- `strip_env`: removes `AWS_*` and `SSH_*`. It also removes exact or `_`-suffixed `API_KEY`, `TOKEN`, `SECRET`, `PASSWORD`, and `PRIVATE_KEY`. It keeps `PATH`, `HOME`.
- `run_bounded(argv, cwd, timeout, out_cap)`: `process_group(0)`, stripped env, merged stdout/stderr. A timeout sends SIGTERM to the group then SIGKILL after a grace period. Output beyond `out_cap` keeps head and tail with a marker. Default cap 24,000 bytes (about NFR-4's 6,000 tokens) [guess; configurable].
- Acceptance: deny symlink-out, `../`, and `.DevCode/x`. Allow a new file in an existing subdir. `sh -c 'sleep 1000 & sleep 1000 & wait'` with a 1 s timeout leaves no process. Report time to all-dead. Report NFR-8 target 100 ms without asserting it. 1 MB output returns at most the cap.
- Non-goals: Windows Job Object, network isolation, command policy.

#### M2.1 Optional workspace write restrictions (DC-019)

- PRD FR-4, ARCH §6.1 and §6.4. Apply session-start sandbox configuration to foreground and managed shell commands. Foreground commands honor the configured timeout.
- `sandbox.workspace_write` defaults to false. When enabled, use macOS Seatbelt or Linux bubblewrap to restrict filesystem writes to the canonical project. This includes nested shells and symlink targets. Allow device I/O. Make no host read isolation claim.
- `sandbox.linux_unshare_network` defaults to false. Enabling it requests Linux network isolation with workspace restrictions. Never retry an unavailable or rejected sandbox without restrictions.
- Evidence in `guard::process::isolation_tests` and `tests/m51_headless.rs`.

### M3. Step-manifest engine

- Spec: PRD FR-3.1–3.5, NFR-6/7/9, Gates 1, 4, 8; ARCH §4, §6.4.5; RES-008.
- Storage: `.devcode/manifests/<session_id>/<step_id>.json`; blobs content-addressed under `.devcode/blobs/<sha256>`. Write blobs and manifest, flush, fsync file and directory before the mutation proceeds; capture failure refuses the mutation.
- Per path: existence, type, symlink target, mode bits, SHA-256, blob reference; post-step state after the mutation.
- `capture`, `record_post`, `rollback(session, step)`: reverse order. Preflight against post-state and abort unchanged on any mismatch or incomplete record. Restore bytes, type, mode. Remove an agent-created path only if unchanged. Never read `HEAD` or the index; never run index-mutating Git.
- Guard-set snapshot: `ignore` enumerates non-ignored files, excluding `.devcode/`. Without Git, use the derived-directory list `target`, `node_modules`, `dist`, `build`, `__pycache__`, `.cache`. Cap files at 10 MB. Fingerprint type, size, mtime ns, mode. Store only changed paths. Budget 5,000 files and 50 MB blobs (NFR-7); over budget returns `BudgetExceeded`. `reconcile(before)` returns `{created, modified, deleted}`.
- Acceptance: Gates 1, 4, and 8 (manifest side) per PRD §5.0. Cover fresh-process persistence, no-commit repo, non-Git directory, injected capture and restore failures. Report snapshot time on a 1,200-file fixture (first and incremental; report NFR-9, do not assert it).
- Non-goals: audit log (M7), `gc`, Windows.

#### M3.1 Concurrent Checkpoint Lifecycle (DC-020)

- **ID:** DC-020 (GC portion). **Priority:** P4. **Dependencies:** DC-016; M3.
- **Where:** `src/manifest/{mod,gc,record,rollback}.rs`, `src/approval/runner.rs`, `src/tools/managed.rs`.
- **Change:** ARCH §4.2; shared writer/reader locks and nonblocking exclusive GC, without additional dependencies.
- **Acceptance:** pause an actual writer after reusing an aged blob and before reference publication. Concurrent GC refuses deletion; later GC retains its published backup. Managed baselines retain blobs; process termination releases locks; dry-run creates no lockfile. Existing retention, corrupt-state and rollback checks stay green.
- **Evidence:** `tests/m50_gc_concurrency.rs`, `tests/m{3,30,47,48}_*.rs`; receipts/limitations in RES-018. DC-020 restart evidence in `manifest::gc::restart_after_manifest_prune`.

### M4. Agent loop and provider trait

- Spec: PRD FR-1.1; ARCH §7.1; RES-001.
- `trait Model { fn complete(&self, req: &Request) -> Result<Response, ModelError>; }`.
  - `Request`: system prompt, messages, tool schemas.
  - `Response`: text, tool calls, `usage { input_tokens, output_tokens }`.
  - `ScriptedModel` replays a JSON script for tests.
- Loop: query, parse tool calls, execute via the registry, append observations. Repeat until no tool call or a limit trips.
  - Defaults are guesses: 50 steps, 30 min wall time, 3 consecutive format errors.
  - Cost not enforced until pricing is known.
  - Each limit ends the run with a distinct exit reason.
- Token accounting: sum provider-reported usage; one end line (steps, input/output tokens).
- **Provider config** (also settable in a user-level file; project values win):
  ```json
  { "provider": { "kind": "openai_compat",
                  "base_url": "https://integrate.api.nvidia.com/v1",
                  "api_key_env": "NVIDIA_API_KEY",
                  "model": "<model id from the provider's catalog>",
                  "context_window": 128000 } }
  ```
  - `kind` accepts `openai_compat` and `anthropic` (native Messages API, preset `anthropic`); other values error with the supported list.
  - `--provider nim` is a preset filling `base_url` and `api_key_env`.
  - `model` and `context_window` have no default (catalogs and limits change).
  - `api_key_env` names a variable (may be empty for a keyless local endpoint). Reject a key value in config.
  - Unknown fields inside `provider` are an error.
- **OpenAI-compatible adapter** (`src/agent/openai_compat.rs`, `ureq`):
  - Request: `POST {base_url}/chat/completions`, `Authorization: Bearer <key>` (omitted when `api_key_env` is empty). Body: `{ model, messages, tools, tool_choice: "auto", stream: false }`; tools use `{"type":"function","function":{name,description,parameters}}`.
  - With a progress sink (TUI) and `DEVCODE_STREAM` not in `0/false/off/no`, `complete_stream` sends `stream: true`. It sets `stream_options.include_usage` and parses SSE deltas. Non-SSE replies and HTTP 400 fall back to `complete`.
  - Response: `choices[0].message.content` and `tool_calls[].function.{name, arguments}` (`arguments` is a JSON **string**); `usage.prompt_tokens`/`completion_tokens` map to input/output tokens; read `finish_reason`.
  - Failures and retry limits: ARCH §7.5; connect timeout 10 s, read timeout 120 s.
  - A format error covers invalid `arguments` JSON or an unknown tool name. It also covers a response with neither text nor tool calls. Three in a row end the run.
  - A model that never returns tool calls gets a message that it may lack tool-calling support.
  - Keys: read the env var at startup; never read `.env` files; never log or print the key. Redact it from error text; `strip_env` keeps it out of child processes.
  - Rate limits: hosted NIM trial accounts report about 40 requests/minute and 1,000 credits (forum posts, unconfirmed). Optional `provider.max_rpm` spaces requests through one per-adapter pacer; `0` rejects at startup. 429 handling is the backstop.
  - Tests use a fake server on `std::net::TcpListener` (no new dependency). A live NIM smoke test needs maintainer approval first.
  - Other OpenAI-shaped providers are config-only (untested, confirm against docs). NIM self-hosted `http://localhost:8000/v1` (no key); OpenAI `https://api.openai.com/v1` (`OPENAI_API_KEY`); OpenRouter `https://openrouter.ai/api/v1` (`OPENROUTER_API_KEY`); Ollama `http://localhost:11434/v1` (no key).
- Acceptance (`ScriptedModel`): check request body and tool schema fields. The key appears only in the header, in no log or error text. 200 with tool calls parses. Non-JSON `arguments` is a format error. A 429 with `Retry-After` retries then succeeds. A 429 over the cap fails clearly. A 401 fails at once. Connect timeout fails cleanly. Unsupported `kind` rejects at startup. A no-tool response ends the run. Step, wall-time, and format-error limits end the run with matching reasons. Tool errors become observations. Token totals equal scripted usage.
- Non-goals at M4: streaming, non-OpenAI-shaped adapters, cost enforcement (streaming and Anthropic landed later; see TODO.md).

#### M4.1 Network resilience (DC-013)

- **ID:** DC-013. **Priority:** P2. **Dependencies:** DC-012.
- **Where:** `src/agent/{model,sse,loop_runner,request,openai_compat,anthropic,code_assist}.rs`, `src/config.rs`; frontend diagnostics in `src/session/mod.rs`, `src/main.rs` and `src/tui/app/events.rs`.
- **Change:** ARCH §7.5, reusing pooled `ureq::Agent`, existing backoff, and cancellation channels.
- **Acceptance:** return a typed 401 once; never retry 501. HTTP retry caps terminate; dates and extreme headers are safe; partial output cannot replay. Retry, pacing, and receive waits obey the run deadline without cancelling the parent. Fallback is opt-in and bounded. It preserves earlier mutation outcomes, respects candidate context/capabilities, and identifies its model without borrowing primary pricing.
- **Evidence:** `tests/m40_network_resilience.rs`, `agent::sse::retry_after_regression`; command receipts and limitations in RES-016; status in TODO §2.5.

#### M4.2 End-to-end streaming (DC-014)

- **ID:** DC-014. **Priority:** P2. **Dependencies:** DC-012, DC-013.
- **Where:** `src/session/mod.rs`, `src/main.rs`, `src/agent/{model,loop_runner,request,openai_compat,anthropic,code_assist}.rs`, `src/guard/interrupt.rs`, TUI progress handling.
- **Change:** ARCH §7.6; direct prompt `-` reads stdin; `-C DIR` selects the project. Reuse the existing runtime and provider parsers.
- **Acceptance:** Direct CLI and plain REPL flush text before response completion; final text prints once. `DEVCODE_STREAM=0` remains non-streaming; SIGINT cancels a stalled stream with exit 130. Tool preparation never exposes argument values or executes partial calls. Missing completion markers fail safely. A 5,000-chunk burst preserves output with bounded progress snapshots; stream timing is optional and measurable. `-C DIR` selects the project; `-` reads a multiline UTF-8 prompt from stdin; empty stdin exits 2.
- **Evidence:** `tests/m41_plain_stream.rs`, `tests/m24_{stream_loop,openai_stream,anthropic_stream}.rs`, `tests/m25_code_assist.rs`; receipts/limits in RES-017; status in TODO §2.5.

#### M4.3 Headless Automation (DC-018)

- **ID:** DC-018. **Priority:** P3. **Dependencies:** DC-005, DC-014.
- **Where:** `src/{cli,main}.rs`, `src/session/mod.rs`, typed loop result/tool dispatch in `src/agent/` and `src/tools/`.
- **Change:** ARCH §7.7; reuse the unified runtime, explicit approval policy, and gate evidence.
- **Acceptance:** mocked direct prompts produce JSON-only stdout and exactly one final record. Actual verification, unverified edits, policy rejection, ordinary failures, limits and cancellation have distinct tested outcomes. Setup failures remain structured. A missing resume ID cannot prompt. Destructive commands stay denied under `--yes`; unknown usage remains unknown.
- **Evidence:** `tests/m51_headless.rs`; receipts/limitations in RES-018; status in TODO §2.5.

### M5. Profiles

- Spec: PRD FR-1.2, FR-1.3; ARCH §3, §3.1; RES-004.
- `Profile::{Ask, Plan, Build}` each with a tool allowlist. Tools outside it are absent from the schema and rejected at execution if called anyway.
- `ask` and `plan`: read-only tools only (`read_file`, `glob`, `grep`). `plan` prompt requires Goal, Files, Steps, Risks, Proof. `ask` has no artifact and names the profile to switch to; it never switches itself.
- `build`: all tools; gate and approvals apply. REPL `/ask`, `/plan`, `/build`; default `build`.
- Build prompts require scoped simplification, proactive regression coverage, checks against intended behavior and disclosure of verification gaps. Capability guidance follows request tools and sandbox policy. CLI availability and external connectivity require evidence. Resolve `/tools` and standalone tool inventory questions locally from filtered schemas and a partial executable lookup. Leave mixed requests to the model.
- Acceptance: the `ask`/`plan` request contains no mutating tool. A forced `write_file` in `ask` returns an error observation and changes nothing. Slash commands switch.
- Non-goals: `debug`, `security`.

### M6. JIT context tools

- Spec: PRD NFR-3/4; CBU §4.1.
- `glob(pattern)`, `grep(pattern, path?, max_results)` (`ignore` + `regex`), `read_file(path, start_line?, end_line?)`, all through `guard::canonicalize`. Per-call cap 24,000 bytes with a truncation marker; binary files reported, not dumped.
- Acceptance: respect `.gitignore`; deny outside-root; enforce caps; keep slicing exact (1-based, inclusive). Report warm grep latency on the 1,200-file fixture (target 150 ms, report only).
- Non-goals: PageRank, vector search, repo map.

### M7. Gate v0, verification summary, audit chain

- Spec: PRD FR-2.1–2.3, Gate 2; ARCH §5; RES-010 (gate demand is a hypothesis; ship the summary first).
- Tool log: every `run_command` and file edit with order, command, exit code, timestamp.
- Classifier v0: **Class C** only when equal after stripping whitespace. Everything else is Class A; Class B is empty; unknown is A.
- Build mode runs the configured test command at least once before the first `write_file`/`edit_file`. Record a failing baseline as red.
- Class A rule v0: the test command must pass after the last edit. Either the diff touches a test glob, or that command failed, an edit occurred, then it passed this session. Test globs default to `tests/**`, `**/*_test.*`, `**/*.spec.*`, `**/test_*.*`. Passing results bind to a SHA-256 workspace fingerprint checked at finish. A file returning to content seen twice earlier stops the run with no progress.
- Summary lists agent-edited test paths and net added/removed lines with a review notice. Red-edit-green without agent test edits names the existing tests. Print from the tool log, never from model text: each check is fresh, stale (edits after it), or not run.
- `--skip-tests`: runs remaining checks and appends one JSON entry to `.devcode/audit.log` (timestamp, actor, files, diff SHA, reason, `prev_entry_sha`). Chain verified at start and before finalizing; a broken chain blocks. Anchors are post-MVP (TODO A3).
- Acceptance: block a source edit with no test change and give a reason. Allow a source plus test edit with a passing command after the last edit. Block an edit after a passing run (stale); block a test command not run. Whitespace-only is Class C. `--skip-tests` appends a valid entry; editing or deleting an earlier line blocks the next run. Summary marks stale and not-run correctly.
- Non-goals: language-aware refactor detection, Class B, anchors, semgrep/gitleaks.

### M8. Approvals, diff UX, shell guard

- Spec: PRD FR-3.2; ARCH §6.4 (all); RES-003, RES-005.
- Before every edit-tool write: unified diff (`similar`), prompt once / always (this session) / reject. `--yes` auto-approves edits only; no TTY and no `--yes` rejects edits.
- Destructive patterns (list in ARCH §6.4.5) always ask, even with `--yes`; denied with no TTY.
- Lexical guard before every `run_command`: strip heredoc bodies (several per line). Deny `>`, `>>`, `&>`, `>|` and `tee`/`cp`/`mv` whose target resolves into `.devcode/` or a guard-set file. Tell the agent to use file tools. Post-command reconcile (M3) backstops known gaps (for example `python -c "open(...).write"`).
- Guarded children set `PIP_REQUIRE_VIRTUALENV=1`. Reject direct pip installs using `--break-system-packages`, `--user`, `--isolated` or a following pipeline or OR fallback. See ARCH §6.1 for lexical limitations.
- Every mutation-capable `run_command`: snapshot (M3), run (M2), reconcile (M3), invalidate gates if tracked or guard-set source changed.
- Acceptance: table test of >= 25 command strings (allowed, denied, ask). Include heredocs containing `>`, multiple heredocs, quoted `>`, and redirects into `.devcode/`. A `python -c` edit to a tracked file passes the lexical guard. Reconcile detects it, invalidates the gate, and `devcode rollback` rolls it back. Approval flow with piped stdin (once, always, reject).
- Non-goals: policy files, per-command allowlists beyond the lists above.

#### M8.1 Scoped process approvals (DC-017)

- Only interactive managed process starts can use persistent command rules. At session start, load exact command strings from the canonical workspace entry of `approved_processes` in external user settings.
- Require an allowed lexical verdict and simple arguments. Reject automatic approval for changed arguments, shell syntax, other roots, in-project settings, and noninteractive sessions. Preserve M8 destructive approval requirements.
- Evidence in `settings::process_rules_are_external_and_workspace_specific` and `tools::managed::scoped_process_approval_requires_exact_safe_command_and_tty`.

### M9. Discipline v0 and token frugality v0

- Spec: new; RES-011 (demand is real for token burn and false completion; overbuilding weakly evidenced).
- Scope contract: in `build`, after the baseline command and before the first edit the model calls `declare_scope(files[], reason)`. Edits to undeclared paths prompt with "outside declared scope".
- Dependency flag: a diff that adds a dependency to `Cargo.toml`, `package.json`, `pyproject.toml`, `requirements*.txt`, or `go.mod` needs approval. It also needs a one-line justification in the tool log. Additions made by `run_command` follow ARCH §6.4.5.
- End-of-task line: steps, tokens in/out, files edited, files outside scope, dependencies added.
- Compaction: above 75% of the configured context window, replace old tool outputs with a deterministic harness-built summary. The summary holds goals, files modified, and the last test result; it keeps head and tail of long outputs. No extra model call. Pin active manifest, current diff, config (ARCH §7.1).
- Acceptance: out-of-scope edits prompt; in-scope edits do not. Dependency adds prompt and log justification. Compaction triggers at the threshold, keeps pinned items, preserves the last test result verbatim. End-of-task numbers match the scripted run.
- Non-goals: LLM-written summaries, peer tokens-per-task benchmark, "better than std" judgment (human decides at the prompt).

#### M9.1 External Prompt Editor (DC-015)

- **ID:** DC-015 (editor portion). **Priority:** P3. **Dependencies:** DC-014.
- **Where:** `src/tui/app/composer.rs`, `src/tui/{mod,editor}.rs`.
- **Change:** ARCH §7.8; idle Ctrl-G opens a bounded private draft, preserving it on failure.
- **Acceptance:** quoted executable paths and flags work without shell expansion. The mock editor sees private permissions and stripped environment. Failed/invalid/oversized output preserves the draft; the editor removes temporary files. Ctrl-G stays inactive during execution/approval.
- **Evidence:** `tui::editor::tests`, `tui::app::tests::ctrl_g_opens_editor_only_while_idle`; receipts/limitations in RES-018. Real-editor terminal dogfood and remaining TUI depth stay open.

#### M9.2 Terminal controls (DC-015)

- Collapse multiline and long (≥256 characters) bracketed pastes in the composer. Show a line count and repeat-paste hint. Repeating the same paste at its end expands it once. Backspace removes a folded block. Preserve the normalized draft for submission, steering and editing. Keep local commands and modal inputs outside this behavior.
- Measure composer height at its rendered width and reserve space for the insertion cursor. Flag potentially masked exit status in collapsed shell summaries.
- Use `syntect` for fenced source and file-aware diffs. Preserve indentation, wrap styles and diff row backgrounds. Unknown languages remain readable.
- `/theme` applies a palette to this session. Double and triple clicks copy a word and a displayed line. `--no-alt-screen` selects inline mode.
- Probe terminal background via OSC 11 (falling back to `COLORFGBG`) at TUI startup. Select `light` when appropriate and switch `syntect` to a light palette (`InspiredGitHub`). Emit sanitized OSC 8 hyperlinks for visible transcript links/URLs when no modal covers them. Support `DEVCODE_NOTIFY` (`bell`, `osc9`, `osc777`, `auto`) alerts on completion, failure, shell exit, and approval prompts.
- Platform clipboard helpers run in a private process group. A deadline kills the group, including descendants that hold stdout open. Attachment encoding uses padded standard base64.
- Only idle Build accepts `!COMMAND`. Execute with M2.1 and M8 protections, never send command or result to the model. Do not turn a busy shell request into steering input.
- Evidence in RES-018, `src/tui/{osc,syntax,theme,view/mod,app/mod,mod}.rs` and `src/session/mod.rs`.

### M10–M11. Live-run fixes and test reporting

- Landed after first live runs (RES-012) and the Gemini harder task (RES-013).
- Evidence and findings are in those notes.
- `tests/m10a_*` to `m10h_*` and `tests/m11_test_reporting.rs` pin the behavior. M11 lists agent-changed tests in the verification summary.

### M12. Stored credentials and `devcode auth`

- Spec: new.
- Reference practice (code): Codex credentials file or OS keyring behind a backend switch (`codex-rs/login`); OpenCode `auth` command. Neither copied.
- Goal: use a provider without an exported env var or `.env` file.
- `devcode auth login [NAME]`: NAME defaults to the config preset. On a TTY, hidden prompt. Without a TTY `--with-stdin` reads one line; otherwise fail. The key is never accepted as an argument (shell history, `ps`).
- `auth list`: names and "stored", nothing from the key. `auth logout NAME`: idempotent.
- Storage: `credentials.json` in `$DEVCODE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/devcode`, else `~/.config/devcode`. Directory 0700, file 0600, atomic write (temp file in the same directory, then rename). Refuse a group- or world-readable file with a fix message. Never inside a workspace.
- Linux keyring access uses Secret Service (`dbus-secret-service-keyring-store`). `packaging/test-linux-keyring.sh` exercises isolated GNOME Keyring behavior.
- Config: provider block gets optional `"connector": "<name>"`; `--provider nim` sets `connector = "nim"`; `api_key_env` stays optional.
- **Key resolution order**:
  - (0) an explicit `auth switch` or `/connect NAME:alias` for this connector wins over env (P10e);
  - (1) env var named by `api_key_env`, when set and non-empty;
  - (2) stored credential named by `connector`;
  - (3) fail naming both: "run `devcode auth login <name>` or set <ENV>".
  - An endpoint with empty `api_key_env` and no `connector` needs no key.
- The key never appears in output, logs, traces, summaries, error text, manifests, or the audit log.
- Agent exposure: the lexical guard denies the credentials path pattern (`devcode/credentials`, `DEVCODE_CONFIG_DIR`). This is an advisory rail, not isolation; M2.1 also leaves host files readable.
- TTY no-echo needs termios: `unsafe` lives in `src/guard/tty.rs` with a soundness comment; no new crate.
- Acceptance (tests set `DEVCODE_CONFIG_DIR` to a temp dir, never the real home): stdin login stores the key at 0600/0700. `list` shows no key characters; a second `logout` succeeds; the harness refuses a group-readable file. Env beats stored; unset env uses stored; neither fails with the two-way message. The key appears nowhere across login, list, a scripted run, and a 401 whose body echoes the key. The guard denies `cat` of the credentials path; reject a key as an argument.
- Superseded in part (still partial vs peers; TODO.md P10): OAuth is now Gemini only. API keys and OAuth tokens default to private files. Only explicit `DEVCODE_CREDENTIALS_STORE=auto` enables OS keyring access with private-file fallback. Existing keyring entries remain in place on upgrade. Named slots `nim:alias` plus `auth switch` exist. Still non-goals: Windows ACLs, encryption at rest.

### M13. Safer login input and `/connect`

- Spec: new. Live bug: the terminal echoed a key pasted with the command before the hidden prompt started.
- `auth login` on a TTY discards typed-ahead input before printing "Paste the key now. Input is hidden." Use `tcflush(TCIFLUSH)` in `src/guard/tty.rs`. `--help` warns not to paste the key with the command.
- REPL `/connect [NAME]` runs the same hidden prompt (TTY required). It stores the key, rebuilds the provider from current config, and continues. Name a missing `provider.model`; do not defer it. `/connections` lists stored names (same as `auth list`).
- Acceptance: discard typed-ahead bytes. Use a PTY test via `openpty` with SAFETY comments, or state plainly that a PTY test was impractical. `/connect` with non-TTY stdin refuses clearly. With a TTY seam, it stores the key and the next scripted request carries it. `/connections` shows no key characters; the key appears in no output, trace, or error.
- Non-goals: TUI modal, OAuth, keyring.

## 7. What the verifier checks

1. Run the three §4 commands on macOS and read the Linux CI result.
2. Re-run each task's tests; read them for weak spots. Check for assertions that cannot fail, mocks of the guard, and rollback not exercised in a separate process.
3. Manually: temp repo with staged, dirty, and untracked files; scripted `build` session; roll back; compare hashes.
4. Grep for `unwrap(`, `unsafe`, `println!` of secrets, and dependencies absent from §3.
5. Confirm the report lists measured numbers with commands and a non-empty "Not checked".

## 8. Open items

- NIM model choice: tool-calling support and context window are per model; record the chosen `context_window` (M4, M9).
- Whether the gate's test-file heuristic (M7) is acceptable.
- Cost limits per provider (not enforced).
- Non-OpenAI-shaped adapters: Anthropic native and Gemini Code Assist exist; others post-MVP.
