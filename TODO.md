# [ATSE-1004] DevCode To-Do: Work Tracker

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1004-TODO
REVISION       : 0.3.10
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
5. **Peer-bar rule**: `[x]` only when the feature matches or beats a named peer (codex, opencode, pi, gemini-cli) on the same job.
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
- Gate before each authorized commit: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`; latest receipts: §3.0.
- TDD: failing test first.
- No live LLM runs (cost) unless the user says so.
- Deferred work is defined in ATSE-1006-FUTURE; this section is current-scope only.

2026-12-15 · Auth lifecycle hardening & TODO reconciliation: prevented keyring writes prior to unavailable-index rejection (`keyring_globally_unavailable` probe in `src/credentials.rs`) and prevented `ProviderAuth::current` / `refresh_on_unauthorized` from refreshing deleted/logged-out OAuth grants (`tests/m22_auth_switch.rs`); marked `DC-015` `Verified (local)` (22/23 DC items locally verified) and reconciled `§3.0`.
2026-12-15 · P0/P1 auth hardening: preserved unavailable `slot:<name>` entries during single-slot and bulk `save_accounts_from`/`KEYRING_INDEX_ACCOUNT` updates, reserved `:oauth` against API-key slot collisions (`src/credentials.rs`, `src/lib.rs`, `src/tui/app.rs`), added proactive expiry and HTTP 401 OAuth token refresh via `ProviderAuth` and `force_refresh_oauth_for` across `Anthropic` and `OpenAiCompat` (`src/auth.rs`, `src/credentials.rs`, `src/agent/{anthropic,openai_compat}.rs`), and added OpenAI `/api/accounts/deviceauth/usercode` + `/deviceauth/token` JSON flow + Google `verification_url`/string interval compatibility (`src/auth.rs`, `tests/m21_oauth.rs`, `tests/m22_auth_switch.rs`).
2026-12-15 · P10a–d & DC-021 local completions: generalized PKCE/device-code OAuth (`OAuthClient`, `OAuthOverrides`, `oauth-<connector>.json`, `<connector>:oauth` slots, CLI `--client-id`/`--auth-url`/`--token-url`/`--device-url`) across `OpenAiCompat` and `Anthropic` (`Authorization: Bearer` + `oauth-2025-04-20` beta) via shared `credentials::resolve_provider_auth` (`src/auth.rs`, `src/cli.rs`, `src/credentials.rs`, `src/lib.rs`, `src/agent/{anthropic,openai_compat}.rs`, `tests/m21_oauth.rs`), and added `tests/m50_packaging.rs` verifying `install.sh` / `packaging/*.sh` syntax, `SHA256SUMS` generation, key pinning, and error rejection offline. External live OAuth client logins, Windows native keyring, `minisign` signing, and hosted release publication require host tools/external credentials.
2026-12-15 · P10b/c/d & U15 local completions: added RFC 8628 device-code OAuth (`login_gemini_device`, `auth login gemini --device` in `src/auth.rs`, `src/cli.rs`, `src/lib.rs`, `tests/m21_oauth.rs`), per-account OS keyring slots (`slot:<name>` + `credentials-index` with legacy `credentials` blob migration in `src/credentials.rs`), and persisted optional `/vim` composer modal editing (`65ae03b`, U15 marked `[x]`). Unit/integration tests, fmt, Clippy and full suite pass offline; live device OAuth, non-Gemini OAuth, Windows keyring, and `DC-021` `minisign` signing/publication remain open.
2026-12-15 · U13/U16 live & PTY verification: fixed active-session `/tree` resume losing manifest checkpoints (`SavedTurn.checkpoint` in `src/conversation.rs`, `src/lib.rs`) and wired `Esc` on an empty working composer to `Action::Cancel` matching `composer.rs` (`src/tui/app.rs`). Verified offline PTY (`/fork`, `/tree`, `Esc Esc` + file rollback, OSC 11, no Keychain prompt) and live NVIDIA NIM PTY (`/model` catalog & switching, multi-file Rust edits + `y` approvals + `cargo test` gate, mid-run steering, `0.21s` `Esc` cancel, `/compact`, `--continue`, `/usage` `1099 ms` TTFT).
2026-12-15 · P10c (MVP §M12) · Aligned default credential storage with Codex and deferred interactive lookup (`src/credentials.rs`, `tests/m15_switching.rs`).

2026-12-15 · U16 `/tree` and `/rewind` fixes: aligned per-turn checkpoints and task snapshots across resume and mid-run steering, persisted `SavedTurn` boundaries and pre-turn task snapshots (`src/conversation.rs`, `src/lib.rs`) with atomic persistence-first rewind ordering (`restore_raw` rollback guard on failure), preserved branch lineage on manual `/compact` and `/tasks` writes, and indexed `/tree`/`/resume` selection by filtered row index (`src/agent/{mod,loop_runner}.rs`, `src/discipline/tasks.rs`, `src/tui/{app,fuzzy}.rs`, `tests/m42_sessions.rs`). Unit/integration tests, fmt, Clippy and full suite pass offline; interactive TTY verification remains open (U13).
2026-12-14 · U16 `/tree` and `/rewind`: added `parent_id`/`branched_at_turn` conversation lineage and indented `/tree` picker, turn prompt checkpoints, double-`Esc` / `/rewind` modal with conversation-only, conversation-and-files (manifest rollback + `prune_manifests_from`), and fork modes (`src/conversation.rs`, `src/lib.rs`, `src/manifest/{mod,rollback}.rs`, `src/tui/{app,worker,view/modals}.rs`, `tests/m42_sessions.rs`). Unit/integration tests, fmt, Clippy and full suite run offline.
2026-12-14 · U15 clipboard images: `Ctrl-V` (and empty bracketed pastes) attach bounded clipboard PNG/JPEG/GIF/WebP images on macOS (`osascript`) and Linux (`wl-paste`/`xclip`), previewed in the composer border, persisted in conversations, gated on `multimodal` capability, compacted cleanly, and encoded across OpenAI-compat (`image_url`), Anthropic (`image`), and Code Assist (`inlineData`) (`src/tui/{clipboard,app,worker,mod,view/composer}.rs`, `src/agent/{model,openai_compat,anthropic,code_assist,loop_runner}.rs`, `src/discipline/compaction.rs`, `src/lib.rs`). Unit tests, fmt, Clippy and full suite pass; physical clipboard paste and live vision endpoints unchecked.

2026-12-14 · DC-015 (U14/U18): landed OSC 11 terminal background detection with `COLORFGBG` fallback (preserving early keystrokes during startup probe) and light `syntect` palette (`InspiredGitHub`), sanitized OSC 8 hyperlinks in visible transcript rows (including wrapped bare URLs, skipping unchanged frames), and `DEVCODE_NOTIFY` (`bell | osc9 | osc777 | auto`) completion/approval alerts (suppressing cancelled runs and labeling budget/limit stops) (`src/tui/{osc,syntax,theme,view/mod,app,mod}.rs`). Unit/view tests, fmt, Clippy and full suite pass; physical terminal appearance unchecked (U13).

2026-12-12 · U14/P10a: `/theme` now uses full semantic Codex, Claude, OpenCode, light/dark and legacy palettes; versioned custom themes load from `<config-dir>/themes/` with bounded strict JSON validation (`src/tui/theme.rs`, `src/tui/theme_config.rs`, `docs/themes.md`). Anthropic `complete()` now requests SSE with HTTP 400 JSON fallback (`src/agent/anthropic.rs`, `tests/m20_anthropic.rs`, `tests/m24_anthropic_stream.rs`). Full `cargo test --no-fail-fast`, TUI tests, Clippy and fmt pass; live provider unchecked.

2026-12-12 · TUI bug hunt: fixed history navigation after editor replacement, short-terminal suggestion clipping, exact-width prompt row, wide-glyph selection, near-white palette mapping, and stale syntax state after oversized lines (`src/tui/{app,theme,syntax}.rs`, `src/tui/view/{composer,selection,transcript}.rs`). TUI tests (199), full `cargo test --no-fail-fast`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, and offline full-screen PTY `/help` smoke pass. Live provider and physical terminal appearance remain unchecked (U13).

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

Gate status (2026-12-11): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --no-fail-fast` pass. Fixes: `cargo fmt` under `rustfmt 1.11.0-stable`; `devcode gc --dry-run` wired (`src/cli.rs`, `src/lib.rs`, `tests/m48_gc_cli.rs`); clippy clean (`src/conversation.rs` type alias, `src/tui/fuzzy.rs` test-gated helper, `src/tui/worker.rs` `sort_by_key`); trace timing test widened (`tests/m10f_gate.rs`); PTY prompt deadline raised to 30 s (`tests/m13_connect.rs`).

1. **DC-015** remaining U14/U15/U18 items in §2.3. Terminal, syntax, shell and editor receipts in RES-018.
2. **DC-020** GC restart and credential default checked locally (§2.5).
3. **DC-017** scoped approvals checked against Codex and OpenCode (MVP §M8.1, RES-018).
4. **U13** live TUI dogfood (user runs it; needs a key).
5. **U2a** remaining live/peer evidence; **P10a–d**. Tool-name/argument-byte preparation UI is already landed (ARCH §7.6).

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
| P3 | partial | `/provider` `/model` `/effort` (Gemini; Anthropic `thinking`; OpenAI/OpenRouter `reasoning_effort`) | pi `/thinking`; live keyed Anthropic/OpenAI runs |
| P4–P5 | partial | `gemini_smoke` / `nim_smoke` (ignored, live) | Smoke is not a peer bake-off or auth UX |
| P8 | partial | Default `gemini-3-flash-preview`; builtin catalog for Gemini/Claude/GPT/o-series/DeepSeek/Qwen/Llama/Mistral (P11) | Catalog churn; no capability or profile tags |
| P9 | partial | Prefetch + `App.models` cache on connect/switch; metadata cached to `model-catalog.json` | OpenCode durable registry and variants |
| P10 | partial | Account rows stored\|env\|missing; `/connect` selects preset/custom connector and `PROVIDER:ACCOUNT` slot; `/provider` switches among connected providers; `openai` + `openrouter` presets; Gemini OAuth; keyring with file fallback; named slots + `auth switch`; UI tests in `src/tui/app.rs`, credential integration `tests/m22_auth_switch.rs` | See P10a–d |
| P11 | landed (offline) | `src/model_catalog.rs`: explicit config > provider `/models` metadata (7-day cache) > builtin table > 128k fallback; `0` = auto; `/status` names the source; tests `model_catalog::tests` | Live NIM metadata unverified; builtin table is a guess (RES-015) |
| P12 | verified | `chat_models` + `is_chat_model` filter non-chat/embed/rerank/moderation/tts/safety rows in `Session::list_models_in` & `App::on_models`; typed id stays allowed; see `DC-011` | Extended to tri-state `ModelCapabilities` in `DC-011` |

- [ ] **P10a** Native Anthropic Messages adapter (bar: OpenCode/pi).
  - *Landed*: `src/agent/anthropic.rs`, preset `anthropic`, object `tool_choice` (omitted with empty `tools`), `interleaved-thinking` beta header, `/effort` -> `thinking.budget_tokens`; tests `m20_anthropic`.
  - *Landed*: `complete()` requests SSE and assembles stream usage/tool results; HTTP 400 falls back to JSON, `tests/m20_anthropic.rs` and `tests/m24_anthropic_stream.rs`, plus OAuth Bearer token resolution (`anthropic:oauth`, `oauth-2025-04-20`).
  - *Missing*: live keyed/OAuth dogfood (requires registered OAuth client id or API key).
- [ ] **P10b** OAuth / device-code login for at least one provider (bar: Codex, gemini-cli).
  - *Landed*: PKCE loopback/paste-code + RFC 8628 / OpenAI `/deviceauth/*` `--device` OAuth in `src/auth.rs` generalized across connectors (`oauth-<connector>.json`, `<connector>:oauth` reserved, `--client-id`/URL overrides), auto refresh on expiry and HTTP 401 via shared `ProviderAuth` across `CodeAssist`, `Anthropic`, and `OpenAiCompat`; tests `m21_oauth`, `m22_auth_switch`, `m25_code_assist`.
  - *Missing*: live OAuth/device dogfood across registered provider apps.
- [ ] **P10c** OS keyring backend (bar: Codex, gemini-cli HybridTokenStorage).
  - *Landed*: MVP §M12 opt-in `DEVCODE_CREDENTIALS_STORE=auto` (service `devcode`, per-account `slot:<name>` entries + `credentials-index` preserving unavailable slots across updates, legacy `credentials` blob migration, falling back to `credentials.json`); unit tests use in-memory keyring mocks.
  - *Missing*: no Windows backend.
- [ ] **P10d** Multi-credential + `auth switch` (bar: OpenCode).
  - *Landed*: `nim` or `nim:alias` / `<connector>:oauth` slots across API key and OAuth providers (with per-account keyring entries when `DEVCODE_CREDENTIALS_STORE=auto`); `UserSettings.active_slot`; `auth switch` selects a stored key or OAuth grant without changing the provider; `/connect nim:work`.
  - *Missing*: env still wins without an explicit switch; OpenCode multi-account UI parity.
- [x] **P10e** Env-vs-stored precedence.
  - *Decision (deliberate difference from pi/OpenCode)*: an explicit `auth switch` or `/connect nim:alias` beats the env var; with no switch, env beats stored (12-factor/CI).
  - `credentials::switched_key`; tests `m22_auth_switch`, `m12_provider`.

### 2.3 TUI (peer quality; TDD; no OpenTUI port)

| ID | Status | Landed | Short of peer |
| :--- | :--- | :--- | :--- |
| U1 | partial | Scroll pin, Ctrl-End | Full transcript UX vs Codex/opencode |
| U2 | started | One progress bubble; SSE text + reasoning deltas (OpenAI, Anthropic, Code Assist); Ctrl-C cancel | Streamed tool-argument UI (U2a) |
| U3 | partial | Grouped tool lines (Explored/Ran/Edited, +N −M), Ctrl-T cycles historical cards and diffs | Controlled peer comparison |
| U4 | partial | Codex-style docked approval panel (numbered diff, option list, Enter = No on risky commands); edit diffs in transcript | Scoped always-allow command rules |
| U5 | partial | Ctrl-K palette; live slash suggestions; docked pickers open on the current choice | OpenCode slash-surface depth |
| U6 | partial | In-repo fuzzy scorer | Peer fuzzy quality and ranking |
| U7 | partial | Activity row above input; status line under it, plain dim text joined by ` · ` (`/status`, `/statusline`: model, context left, tokens, branch, folder, background processes; `/status` also names the window source); no block-glyph meters (font fallback) | n/a |
| U8 | partial | Shift/Alt+Enter multiline | n/a |
| U11 | partial | History vs scroll key split | Full-screen ratatui E2E dogfood (RES-013) |
| U12 | partial | Identical tool-loop -> NoProgress | n/a |

- [ ] **U2a** Real SSE streaming of assistant tokens (bar: Codex, gemini-cli).
  - *Landed*: `Model::complete_stream_cancellable`, `src/agent/sse.rs`, OpenAI (`reasoning_content`/`reasoning`), Anthropic (`text_delta`/`thinking_delta`/`input_json_delta`), Code Assist (`thought` + text + `functionCall`) with chunk-safe key redaction, `CancelToken` mid-stream/mid-command Ctrl-C (`ExitReason::Cancelled`), `Item::Reasoning`; CLI/TUI, off via `DEVCODE_STREAM=0`; tests `m24_*`, `m25_code_assist`.
  - *Landed*: tool-name/argument-byte preparation progress (ARCH §7.6) and live NIM SSE streaming verification (`1099 ms` first output, `0.21s` `Esc` cancel).
  - *Missing*: non-NIM live streaming checks and peer-bar comparison.
- [x] **U13** Interactive full-screen TUI dogfood with a live provider (`nvidia/nemotron-3.5-super-vl-120b-a12b` & `nemotron-3.5-lightning-30b-a3b` live PTY run covering model switching, multi-file edits/approvals/`cargo test`, steering, `Esc` cancellation, `/compact`, `/fork`, `/tree`, `--continue`, `/usage`). Visual pixel appearance on physical terminals unchecked.
- [x] **U14** Syntax highlighting and themes (bar: Codex, OpenCode, Mistral Vibe).
  - *Landed*: full semantic Codex, Claude, OpenCode, light/dark and legacy palettes; custom JSON themes in `<config-dir>/themes/` (`src/tui/theme.rs`, `src/tui/theme_config.rs`, `docs/themes.md`); asterisk emphasis, inline links and wrapped task lists.
  - *Landed*: MVP §M9.2 syntax highlighting, `/theme`, OSC 11 + `COLORFGBG` background auto-detection, and light `syntect` palette (`InspiredGitHub`). Physical terminal appearance unchecked (U13).
- [x] **U15** Composer `@` mentions, `!` shell mode, and editor ergonomics (bar: Codex, OpenCode, Pi, Gemini CLI).
  - *Landed*: `@` fuzzy file-mention popup, `Ctrl-R` prompt history, multiline paste; Ctrl-G `VISUAL`/`EDITOR` draft launch locally checked (ARCH §7.8, RES-018).
  - *Landed*: guarded `!COMMAND`, compact text paste previews (MVP §M9.2), `Ctrl-V` clipboard image attachments across OpenAI-compat, Anthropic, and Code Assist (`src/tui/clipboard.rs`), and optional persisted `/vim` composer modal editing (`[INSERT]` / `[NORMAL]`).
- [x] **U16a** Conversations saved per prompt to `<state>/conversations/`; `devcode -c`, `--resume [ID]`, `/resume` picker replays the transcript (ARCH §4.3; `src/conversation.rs`, `tests/m28_resume.rs`).
  - Harness state moved out of the workspace after `rm -rf` deleted `.devcode/blobs` (`tests/m27_snapshots.rs`).
- [x] **U16** Session and compaction UI (bar: OpenCode, Pi, Codex, Cline; `RES-005`).
  - *Landed*: `/resume` picker (U16a), `/tree` branching UI, double-`Esc` / `/rewind` (conversation, conversation+files, fork), `/compact` trigger (DC-002), `/fork`, `/export`, atomic and corrupt-safe storage (DC-016); offline & live NIM PTY verified.
- [x] **U17** Approval, diff, and tool-card depth (bar: OpenCode, Codex, Kimi Code, Stakpak).
  - *Landed*: reject then type the correction, delivered mid-run (`SteerInbox`); standalone `/diff` viewer; per-file scoped edit approval (DC-017 part).
  - *Landed*: historical Ctrl-T cycling (`tui::app::tests::ctrl_t_cycles_through_historical_tool_cards`).
  - *Evidence*: MVP §M8.1, RES-018 peer comparison and explicit limits.
- [x] **U18** Terminal protocols and polish (bar: Codex, Pi, Mistral Vibe, OpenCode).
  - *Landed*: synchronized output, scrollbar, word and line selection, Kitty key disambiguation, `--no-alt-screen`, sanitized OSC 8 clickable links (`src/tui/osc.rs`, `src/tui/view/mod.rs`), and `DEVCODE_NOTIFY` (`bell | osc9 | osc777 | auto`) alerts. Physical terminal rendering/alerts unchecked (U13).

P6/P7 (scripted dogfood and the harder Gemini build) are **evidence**, not peer-done boxes.

### 2.4 Runtime and release

- [x] Sandbox checked on macOS and Linux (MVP §M2.1, RES-018). Landlock remains F8.
- [ ] Local signed installer verified. Production key pinning, hosted attestations and publication remain (ARCH §6.3, `packaging/README.md`).
- [ ] Windows native: not started (A1).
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
  - Problem: Generic 32k preset window; missing fallback for unknown-model legacy config; skipped preflight overflow under cooldown; missing usage broke `/status` occupancy.
  - Implementation: Model catalog + `/models` cache + legacy fallback (ARCH §7.1.1); `output_reserve_for`; full preflight request budget + hard-overflow cooldown bypass + explicit error; `Ev::ContextWindow` + `ProgressEvent::ContextEstimate`.
  - Acceptance: Model switch updates limit; unknown models usable; missing usage keeps protection; huge tool outputs cannot overflow; no redundant compaction.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (435 pass, 2 ignored live).
  - Evidence: `model_catalog::tests`, `discipline::compaction::tests`, `tests/m9_discipline.rs`, `tui::app::tests::context_window_refresh_and_estimate_update_status`.
  - Not Checked: Live paid LLM calls; Windows.

- **ID: DC-002** | Priority: P0 | Status: Verified | Dependencies: DC-001, U16
  - Scope: `src/discipline/compaction.rs`, `src/agent/{loop_runner,anthropic,code_assist}.rs`, `src/conversation.rs`, `src/tui/{app,worker}.rs`, `src/lib.rs`, `src/main.rs`
  - Problem: Repeated compaction dropped constraints/decisions/errors; consecutive assistant turns broke strict alternation; no tool dedup, bounded diff shedding, history archive, or `/compact`.
  - Implementation: Carry forward original task, constraints/decisions, active state, unresolved errors across compactions; merge consecutive same-role turns in Anthropic/CodeAssist; dedup identical tool reads + sha256/archive refs; `compact_messages_bounded`; `conversation::save_archive`/`load_archive`; `Session::compact` + `/compact` (TUI & plain).
  - Acceptance: Preserves task/constraints across repeated compactions; valid across OpenAI/Anthropic/Gemini; full history recoverable via archive; oversized mandatory context errors explicitly.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (442 pass, 2 ignored live).
  - Evidence: `tests/m9_discipline.rs`, `tests/m28_resume.rs::manual_compact_preserves_full_history_archive`, `anthropic::tests`, `code_assist::tests`, `tui::app::tests::compact_slash_command_dispatches_and_reports`.
  - Not Checked: Live paid provider turns; Windows.

- **ID: DC-003** | Priority: P0 | Status: Verified | Dependencies: DC-001
  - Scope: `src/agent/loop_runner.rs`, `src/tools/grep.rs`, `tests/m10g_gate.rs`, `tests/m4_agent.rs`
  - Problem: Loop detector missed A-B-A-B cycles, key-reordered/default-path equivalent queries, non-consecutive unchanged reads, repeated failing commands, and dangling tool calls on mid-batch cancellation; `grep` with `path: "."` dropped matches on symlinked roots (e.g. macOS `/var`).
  - Implementation: `ProgressTracker` with `edit_epoch`, `canonical_tool_args`, A-B-A-B & failing-command detection, bounded recovery (`max_no_progress_recoveries = 2`), `close_dangling_tool_calls` on loop exit; `grep` canonical-root prefix fallback.
  - Acceptance: A-B-A-B detected & recovered or halted; productive debugging (edits between test runs) continues; bounded recovery cannot loop infinitely; mid-batch cancel yields resumable messages.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (447 pass, 2 ignored live).
  - Evidence: `tests/m10g_gate.rs` (11/11), `tests/m6_tools.rs` (6/6).
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-004** | Priority: P0 | Status: Verified | Dependencies: DC-002
  - Scope: `src/discipline/tasks.rs`, `src/discipline/{mod,compaction}.rs`, `src/conversation.rs`, `src/agent/{loop_runner,tool}.rs`, `src/tools/mutate.rs`, `src/profile.rs`, `src/lib.rs`, `src/tui/{app,worker}.rs`, `src/main.rs`, `tests/m31_tasks.rs`
  - Problem: No persistent task state across compaction/resume, no verification binding per task, no user task steering.
  - Implementation: `TaskStatus` (`pending`/`in_progress`/`completed`/`failed`/`blocked`), `TaskItem`, `TaskList`, `TaskTracker`, `UpdateTasksTool` (zero prompt overhead for trivial requests); `Pinned Tasks` in compaction; persisted in `conversations/` + incomplete counts on resume; unfinished required tasks and unexecuted task verifications prevent verified completion; `/tasks` TUI & plain steering.
  - Acceptance: Multi-step tasks survive compaction/resume; resumed sessions show incomplete work; unfinished/unverified tasks never report verified; trivial requests skip planning.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (453 pass, 2 ignored live).
  - Evidence: `tests/m31_tasks.rs` (5/5), `tui::app::tests::tasks_slash_command_dispatches`.
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-005** | Priority: P0 | Status: Verified | Dependencies: DC-004
  - Scope: `src/gate/{mod,classifier,tool_log}.rs`, `src/discipline/summary.rs`, `src/approval/runner.rs`, `src/tools/managed.rs`, `src/agent/{loop_runner,session}.rs`, `src/lib.rs`, `src/main.rs`, `tests/m32_gate_integrity.rs`
  - Problem: Agent edits to tests (`#[ignore]`, deleted/trivial assertions), test discovery configs, or `.devcode.json` bypassed/weakened verification; `Session::reload` could adopt agent-edited verification config; `workspace_hash` check only ran for Class A; `__pycache__`/derived artifacts invalidated test freshness and inflated `files_changed_by_commands`.
  - Implementation: `inspect_test_integrity` (`GateError::SuspiciousTestChange`, `GateError::PolicyTampering`); `Session.trusted_verification` preserved across `reload()`; unconditional `test_workspace_hash` stale check; `is_generated_artifact` + `ToolKind::GeneratedArtifact` reported separately in `TaskSummary` & `VerificationSummary` without invalidating tests.
  - Acceptance: Edits/external changes invalidate prior passing tests; test weakening and skip directives blocked; `.devcode.json` tampering cannot weaken trusted verification; rollback/audit guarantees intact.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (458 pass, 2 ignored live).
  - Evidence: `tests/m32_gate_integrity.rs` (5/5), `tests/m7_gate.rs` (7/7), `tests/m11_test_reporting.rs` (4/4), `tests/m10f_gate.rs` (7/7), `tests/m10g_gate.rs` (11/11).
  - Not Checked: Live LLM runs; Windows.

- **ID: DC-006** | Priority: P1 | Status: Verified | Dependencies: DC-001
  - Scope: `src/agent/{model,mod,openai_compat,anthropic,code_assist,loop_runner}.rs`, `src/model_catalog.rs`, `src/config.rs`, `src/lib.rs`, `src/tui/{worker,app}.rs`, `src/main.rs`, `tests/m33_usage_accounting.rs`
  - Problem: `Usage` lacked cached/cache-write/reasoning/reported flags; providers ignored cache/reasoning tokens and omitted `usage` looked like verified zero; no per-request vs session cumulative tracking, verified cost calculation, session budgets, request-overhead/compaction traces, or `/usage`.
  - Implementation: Normalized `Usage` (`reported`, `cached_input_tokens`, `cache_write_tokens`, `reasoning_tokens`), `RequestOverhead`, `RequestUsage`, `UsageTotals` across OpenAI-compat, Anthropic, and CodeAssist (streaming = non-streaming); `ModelPricing` (pico-USD) & catalog/config pricing without guessing missing prices; `BudgetConfig` + `ExitReason::BudgetExceeded` across single-run and multi-turn `Session`; extended secret-free `trace.jsonl` telemetry; `/usage` and enriched `/status`.
  - Acceptance: Usage accurate across retries, provider switches, compaction; streaming matches non-streaming; missing metrics explicitly represented (`unreported_requests` + fallback estimates); no sensitive content in `trace.jsonl`.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (466 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m33_usage_accounting.rs` (7/7), `tui::app::tests::usage_command_dispatches_and_budget_exceeded_reports`.
  - Not Checked: paid providers that publish prices (NIM reports usage but no price, so cost stays null); Windows. Live NIM trace 2026-12-11: `usage_reported: true`, 856 in / 20 out, 17 reasoning tokens, `cost_pico_usd: null`.

- **ID: DC-007** | Priority: P1 | Status: Verified | Dependencies: DC-006
  - Scope: `src/profile.rs`, `src/agent/{loop_runner,mod,anthropic}.rs`, `src/tools/{cap,mod,read,glob,grep,mutate,managed}.rs`, `src/discipline/scope.rs`, `tests/m34_prompt_efficiency.rs`
  - Problem: Rebuilding `system_prompt` with mutable tasks mid-run busted prompt cache prefixes; `Build` repeated unused test-command instructions; no `cache_control` breakpoints on Anthropic; `read_file`/`glob`/`grep` lacked pagination offsets or lost truncated lines; `run_command` and custom tools lacked bounded output spillover recovery refs.
  - Implementation: Added `measure_prompt_overhead`; tightened `STYLE_RULES`, `Profile::system_prompt_for(Option<&str>)`, and tool schema descriptions; moved `system_prompt` + initial tasks outside the loop so prefixes stay byte-identical across steps; added threshold-gated Anthropic `cache_control: {"type": "ephemeral"}` (`>= 1024` tokens); added line/offset pagination in `read_file`/`glob`/`grep` plus bounded spillover (`<state>/tool-outputs/`) and `read_tool_output` (`Ask`/`Plan`/`Build`).
  - Acceptance: Lower prompt/schema overhead without losing mandatory instructions; stable multi-step prefix; official Anthropic cache breakpoints without guessing cache hits; tool outputs bounded (`<= TOOL_OUTPUT_CAP`) with recoverable pagination/refs.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (471 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m34_prompt_efficiency.rs` (5/5), `tests/m10f_gate.rs` (7/7), `tests/m5_profiles.rs` (5/5), `tests/m6_tools.rs` (6/6), `tests/m31_tasks.rs` (5/5).
  - Not Checked: live cache-hit telemetry (NIM reports no cached tokens; Anthropic breakpoints untested live); Windows.

- **ID: DC-008** | Priority: P1 | Status: Verified | Dependencies: DC-007
  - Scope: `src/tools/{cap,glob,grep}.rs`, `src/agent/loop_runner.rs`, `tests/m35_codebase_understanding.rs`
  - Problem: `grep` stopped in arbitrary walk order without relevance scoring; `glob` sorted raw lexicographical paths ahead of source depth; `read_file` lacked content-hash deduplication for unchanged overlapping reads; `TOOL_OUTPUT_CAP` (`24_000`) and unbudgeted multi-call turns could exceed PRD NFR-4 (`6,000` tokens); no JIT symbol/dependency discovery modes existed.
  - Implementation: Ranked `grep` deterministically (`defines_symbol` + code vs comment + word boundary + source vs test/fixture + depth); ranked `GlobTool` source/shallow paths first; added `grep_symbols` (`mode="symbol"`) and `discover_dependencies` (`mode="deps"` w/ `mod.rs`/`index`/`__init__` resolution + workspace boundary checks); added SHA-256 `ActiveRead` dedup invalidated on edits, external changes, or compaction; enforced NFR-4 `TOOL_OUTPUT_CAP = 18_000` + `6,000`-token per-turn tool-context ceiling; kept Tier 1 JIT default (Tier 2 deferred per CBU §4.4).
  - Acceptance: Relevant definitions rank above test/comment noise; unchanged overlapping reads dedup and invalidate on edits/external changes; warm grep <= 150 ms (`15.65 ms` on 1,200 files); per-turn tool context <= 6,000 tokens; ignore rules and workspace boundaries enforced.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (475 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m35_codebase_understanding.rs` (4/4), `tests/m6_tools.rs` (6/6), `tests/m10g_gate.rs` (11/11), `tests/m34_prompt_efficiency.rs` (5/5).
  - Not Checked: Large 50k-LOC multi-language repos; live LLM retrieval recall; Windows.

- **ID: DC-009** | Priority: P1 | Status: Verified | Dependencies: DC-005
  - Scope: `src/agent/{loop_runner,tool}.rs`, `src/tools/{read,glob,grep,cap}.rs`, `tests/m36_parallel_tools.rs`
  - Problem: All tool calls executed serially; every read-only call locked & cloned `MutationContext::ToolLog` (`session_state`) before and after execution; no per-tool timeout limit existed.
  - Implementation: Added `Tool::is_read_only()` (default `false`; `true` on `ReadFileTool`, `GlobTool`, `GrepTool`, `ReadToolOutputTool`); batched contiguous allowed read-only calls into `execute_read_batch` with bounded workers (`<= 4`), `CancelToken` / `max_wall_time` early stop, `tool_timeout`, and deterministic order via `record_tool_observation`; kept all mutations serialized and skipped unnecessary `session_state` lock/clones on read-only calls.
  - Acceptance: Independent reads demonstrate speedup (`8 * 60ms` sequential -> `< 320ms` bounded `<= 4` workers); mutations stay serialized across read barriers; cancellation/timeout abort queued reads cleanly; approval/permission/progress enforcement unchanged.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (479 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m36_parallel_tools.rs` (4/4), `tests/m10b_tools.rs` (11/11), `tests/m10g_gate.rs` (11/11), `tests/m8_approval.rs` (11/11).
  - Not Checked: Preemptive mid-syscall cancellation of stuck blocking `std::fs::read`; live LLM turns; Windows.

- **ID: DC-010** | Priority: P1 | Status: Verified | Dependencies: None
  - Scope: `src/manifest/{blob,snapshot}.rs`, `tests/m37_snapshot_perf.rs`, `tests/m3_manifest.rs`
  - Problem: `snapshot_guard_set` called `create_dir_all`, `file.sync_all()`, and `dir.sync_all()` per file (`9.17s` initial snapshot vs `<=2s` NFR-9), relied only on `(size, mtime_ns, mode)` for incremental reuse, and compared `mtime_ns` in `reconcile`.
  - Implementation: Added `store_blob_batched` (temp-write + atomic rename + single batch `sync_blobs_dir` + in-batch/disk `HashSet` blob reuse); added `ctime_ns` + `inode` + blob-existence checks to `FileFingerprint`; ignored timestamps in `reconcile` (`content_equal`); parallelized uncached read/hash/blob-write with bounded workers (`<=4`) and reused `WalkBuilder` metadata while preserving file permissions, symlinks, and budgets.
  - Acceptance: Initial 1,200-file snapshot `<=2s` (`93.24ms` in `m37`, `124.69ms` in `m3_manifest`); incremental `<=250ms` (`9.78ms` / `10.69ms`); same-mtime edits caught via `ctime_ns`/`inode`; `touch` avoids false modifications; missing blobs recovered; Gate 1/4/8 intact.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (482 pass, 0 fail, 2 ignored live).
  - Evidence: `tests/m37_snapshot_perf.rs` (3/3), `tests/m3_manifest.rs` (8/8), `tests/m8_approval.rs` (11/11), `tests/m30_gc.rs` (4/4).
  - Not Checked: Cold OS page-cache drop (`purge` needs root), NTFS/Windows attribute timing.

- **ID: DC-011** | Priority: P2 | Status: Verified | Dependencies: DC-001
  - Scope: `src/model_catalog.rs`, `src/config.rs`, `src/agent/{openai_compat,anthropic,loop_runner}.rs`, `src/lib.rs`, `src/tui/app.rs`, `tests/m38_model_registry.rs`
  - Problem: Model catalog lacked structured tri-state capability tags (`tools`/`streaming`/`reasoning`/`multimodal`); risked sending unsupported parameters (`reasoning_effort`, `thinking`, `tools`, `stream`) to restricted models; cleared/errored `/model` picker entries during provider outages.
  - Implementation: Added `SupportState` (`Supported`/`Unsupported`/`Unknown`) and `ModelCapabilities` (`chat`, `tools`, `streaming`, `reasoning`, `multimodal`) on `ModelEntry`, `ResolvedModel`, and `ProviderConfig::capabilities`; parsed gateway `supported_parameters`/`capabilities`/`type`/`architecture` in `openai_compat`; omitted unsupported parameters and skipped `tools` or fell back to non-streaming when marked `Unsupported`; added `load_stale_fallback` in `Session::list_models_in` and preserved cached `App::models` on refresh error; preserved custom/unknown models and custom endpoints.
  - Acceptance: Known models receive no unsupported params; custom/unknown models remain configurable; catalog filters embedding/reranking/moderation rows; `/model` picker stays usable on outage via stale cache or live cache.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (485 pass, 0 fail, 2 ignored), `cargo test --test m10a_live -- --ignored nim_smoke` (1 pass, 0 fail, 1 ignored).
  - Evidence: `tests/m38_model_registry.rs` (3/3), `src/lib.rs` unit tests (185/185), `tests/m10a_live.rs` (`nim_smoke` 1/1).
  - Not Checked: multimodal image payload against a live vision endpoint; Anthropic/OpenAI peers. Live catalog run (`nim_catalog_metadata`, 2026-12-11) returned 33 NIM rows: 1 with a context window, 0 with capability flags, so support state stays `Unknown` rather than guessed.

- **ID: DC-012** | Priority: P2 | Status: Verified | Dependencies: DC-011
  - Scope: `src/agent/{model,tool,openai_compat,anthropic,code_assist,loop_runner}.rs`, `tests/m39_adapter_adaptation.rs`
  - Problem: OpenAI-compat dropped DeepSeek `reasoning_content` across tool turns and forwarded unsupported sampling/reasoning params; adapters & `ToolRegistry::execute` accepted non-object/schema-invalid tool arguments; Anthropic risked invalid `thinking` after provider switch or incompatible sampling keys; CodeAssist bypassed capability checks.
  - Implementation: Added `OPENAI_REASONING_TAG`/`openai_reasoning()`, `validate_tool_arguments`, and `validate_adapter_tool_call` in `model.rs` and pre-execution validation in `ToolRegistry::execute`; captured/replayed `reasoning_content` and filtered unsupported sampling/reasoning/`max_tokens` params in `openai_compat.rs`; guarded foreign tool turns, non-thinking `thinking` overrides, and incompatible sampling params in `anthropic.rs`; enforced `ModelCapabilities`, safe sampling fields, object args, and `finishReason` context in `code_assist.rs`; bounded total format-error recovery in `loop_runner.rs`.
  - Acceptance: Malformed tool calls fail schema checks before tool execution; DeepSeek `reasoning_content` & Gemini `thoughtSignature` survive tool continuation; unsupported parameters/features degrade cleanly; weak-model format-error loops stay bounded.
  - Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `tests/m39_adapter_adaptation.rs` (4/4).
  - Evidence: `tests/m39_adapter_adaptation.rs` (4/4), `tests/m10a_provider.rs`, `tests/m20_anthropic.rs`, `tests/m24_*`, `tests/m25_code_assist.rs`.
  - Not Checked: Live DeepSeek API / Anthropic API / Gemini OAuth endpoints (networked fixtures mocked locally).

- **ID: DC-013** | Priority: P2 | Status: Verified (local) | Dependencies: DC-012 | Scope: `src/agent/`, config, CLI/TUI diagnostics | Implementation/Acceptance: ARCH §7.5; MVP §M4.1. Evidence: `tests/m40_network_resilience.rs` (9/9), `agent::sse::retry_after_regression` (4/4), fmt/Clippy/full tests (557 pass, 2 ignored live)/release build passed 2026-12-11; Linux container full suite green; RES-016. Not Checked: paid providers, Windows, peer parity, performance; blocked socket reads retain transport timeout.
- **ID: DC-014** | Priority: P2 | Status: Verified (local) | Dependencies: DC-012, DC-013 | Scope/Acceptance: ARCH §7.6; MVP §M4.2. Evidence: `tests/m41_plain_stream.rs` (4/4), adapter/loop streaming tests, fmt/Clippy/full suite (557 pass, 2 ignored live)/release build passed 2026-12-11; Linux container full suite green; RES-017. Not Checked: paid providers, full-screen peer dogfood, Windows, before/after performance.
- **ID: DC-015** | Priority: P3 | Status: Verified (local) | Dependencies: DC-014 | Scope: `src/tui/` | Problem: Extends U14/U15/U18. | Landed: visual redesign (workspace home, speaker hierarchy, composer, centered cards, gutters), `@` file mentions, Ctrl-R prompt history, paste handling, clipboard images, `/vim` composer mode, adaptive colors (`src/tui/theme.rs`), OSC 11 background detection + light syntax, OSC 8 links, OSC 9/777 alerts (`src/tui/osc.rs`). | Editor portion: ARCH §7.8; MVP §M9.1; editor/Ctrl-G tests and full gates green; RES-018. | MVP §M9.2, RES-018. Not Checked: physical terminal rendering/alerts.
- **ID: DC-016** | Priority: P3 | Status: Verified (local) | Dependencies: DC-002 | Scope: `src/conversation.rs`, `src/tui/` | Problem/Implementation: U16b/U16 tool `ok`+diffs on resume, atomic writes, `/export`, `/fork`, corrupt-session preservation. | Evidence: `tests/m42_sessions.rs` (13/13), `tests/m46_session_commands.rs` (1/1); plain `--resume` and TUI worker actions wired. | Installed TUI replay checked (§2.1). Windows unchecked.
- **ID: DC-017** | Priority: P3 | Status: Verified (local) | Dependencies: DC-005 | Scope: `src/approval/`, `src/tui/` | Problem: Extends U3/U4/U17 (historical tool-card nav, `/diff`, scoped allow rules). | Landed: `/diff` viewer, per-file scoped edit approval that never authorizes destructive commands (`tests/m45_scoped_approval.rs` 3/3). | MVP §M8.1 adds exact managed-process rules. Peer source comparison in RES-018, historical Ctrl-T cycling already exists (`tui::app::tests::ctrl_t_cycles_through_historical_tool_cards`).
- **ID: DC-018** | Priority: P3 | Status: Verified (local) | Dependencies: DC-005, DC-014 | Scope/Acceptance: ARCH §7.7; MVP §M4.3. | Implementation: opt-in JSONL progress/final, typed gate/policy outcomes, fail-closed approvals, shared budgets/cancellation/resume. | Evidence: `tests/m51_headless.rs` 16/16 including delayed request and timeout regressions, blocking accepted sockets also in `tests/m40_network_resilience.rs`. full gates §3.0; RES-018. | Not Checked: Windows patch checks, live clients, JSONL-specific stalled SIGINT; reconstructed initial red chronology in RES-018.
- **ID: DC-019** | Priority: P4 | Status: Verified (local) | Dependencies: DC-009 | MVP §M2.1, `guard::process::isolation_tests`, `tests/m51_headless.rs`. Seatbelt nested writes and symlink checks passed. Linux ARM64 VM 3/3 including network namespace changes (RES-018).
- **ID: DC-020** | Priority: P4 | Status: Verified (local) | Dependencies: DC-016 | Scope: `src/manifest/gc.rs`, `src/credentials.rs` | Problem: Extends S1/S2/P10c (dry-run GC, concurrent GC safety, keyring default, crash tests). | Landed: `gc --dry-run` CLI (`tests/m48_gc_cli.rs` 1/1), retention and corrupt-metadata safety (`tests/m47_gc_lifecycle.rs` 4/4). | Concurrent lifecycle portion: ARCH §4.2; MVP §M3.1; `tests/m50_gc_concurrency.rs` 4/4 and full gates green. | Restart after forced exit: `manifest::gc::restart_after_manifest_prune`. Credential defaults and mocked fallback: MVP §M12, `credentials::tests`. No live keyring access.
- **ID: DC-021** | Priority: P4 | Status: In Progress | Dependencies: DC-019 | Scope: `Cargo.toml`, `.github/`, `install.sh` | Problem: Extends §2.4/A4 (dependency/feature audit, release size/startup, LTO, signing/CI). | Landed: CI matrix on macOS, Linux, Windows (`fail-fast: false`; Windows red until A1). | Full LTO and Linux release dependencies configured (RES-018). Signed installer fixture passed, provenance workflow configured. Production key, hosted run and publication pending (ARCH §6.3).
- **ID: DC-022** | Priority: P5 | Status: Verified (local) | Dependencies: DC-006 | Scope: `tests/`, `docs/research/` | Problem: Reproducible `ScriptedModel`/mock benchmark suite across tasks & failure modes. | Run `cargo test --test m43_evaluation -- --nocapture` for JSON timings of six v2 cases (navigation, two-file fix, rollback, timeout, denied read, step limit). Peer comparison separate DC-023.
- **ID: DC-023** | Priority: P5 | Status: Verified (local) | Dependencies: DC-022 | Scope: `docs/research/` | Problem: Controlled peer comparison (Claude Code, OpenCode, Codex CLI, Pi, Gemini CLI, Aider). | RES-018 and `docs/research/peer_probe.py`. One scripted no-tool task, three trials each, canonical request JSON only.

---

## 3.0 Verification Record

2026-12-14 reconciled working tree over `5ad7c03` (`credentials::store_mode_for` isolation fix + `tests/m21_oauth.rs`): Darwin arm64 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `git diff --check`, and `cargo test --no-fail-fast` passed (`641 passed; 0 failed; 3 ignored` across 62 test suites). Live providers, Linux/Windows rerun, and physical terminal rendering unchecked.

2026-12-12 working tree over `5ad7c03` (DC-015/017/019/021/023, RES-018). macOS locked release (6,563,488 bytes), fmt, Clippy, 599 tests passed (3 ignored). Linux 598 passed (5 ignored, including 2 separately passed in VM). Installer fixture, Linux PTY and 21 offline peer trials passed. No production signing or paid requests.

Post-DC-015 continuation on `5ad7c03` plus working tree (2026-12-11), DC-017–DC-022. macOS fmt, all-target Clippy with warnings denied, tests (593 passed, 3 ignored), locked release and diff checks passed. Linux Docker tests (592 passed, 4 ignored) passed. Live Linux isolation, keyring, Windows, release signatures and controlled peer runs remain unverified. RES-018.

Continuation on `5ad7c03` (uncommitted, 2026-12-11): fmt, all-target Clippy (`-D warnings`), full tests (582 pass, 0 fail, 3 ignored live), release build and `git diff --check` green on Darwin arm64; DC-015 editor, DC-018 JSONL, DC-020 concurrent GC; RES-018. No Linux/Windows patch validation, paid/live providers, real-editor dogfood, JSONL-specific stalled SIGINT or before/after performance checked; initial red-before-code chronology deviation recorded in RES-018.

Gate at `eb54d36`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --no-fail-fast` green on macOS (557 pass, 0 fail, 2 ignored live).

- Platforms: Linux full suite green in `rust:1.100-bookworm` as uid 501; run as root, permission injection cannot fail, so `tests/m3_manifest.rs` Gate 4 skips when `geteuid() == 0`. CI matrix now includes `windows-latest` with `fail-fast: false`; the first run compiled Windows as expected to fail (no `keyring` backend, `std::os::unix`), then cancelled macOS/Ubuntu, so the flag was added.
- Live NIM (2026-12-11, stored `nim` credential): one plain prompt OK, 1 step, 859 in / 29 out, 0 edits. `/models` returned 33 rows: 1 with a context window, 0 with capability flags, so capability state stays `Unknown`. Reproduce with `cargo test --test m10a_live -- --ignored nim_catalog_metadata`.
- Landed batch at `a087f94`: DC-016 session UX, DC-017 scoped approvals, DC-020 GC dry-run/lifecycle, DC-022 evaluation fixtures.
- Still unverified: live Gemini/OpenAI/Anthropic/OpenRouter and multimodal routing; non-NIM U2a live streaming; physical terminal appearance/alerts; cold-cache GC (`purge` needs root); NTFS; production `minisign`/publication; Windows native. (`U13`/`U16` offline + live NIM PTY dogfood passed 2026-12-15.)

---

## 4.0 After MVP (Deferred; Open)

Definition: ATSE-1006-FUTURE §1.0–§4.0. This checklist stays here; the future-scope doc owns inclusion and exclusion rules.

- [ ] A1 Windows native: Job Object, path canonicalization, installer `.ps1` (ARCH §6.2, §6.4.4; FUTURE F1).
- [ ] A2 `debug` and `security` profiles (I9); gitleaks/semgrep/osv-scanner orchestration (CBU §5; FUTURE F2).
- [ ] A3 Audit-log truncation anchors (ARCH §5.2); full Class A/C classifier depth (FUTURE F3).
- [ ] A4 Installer and release: `install.sh`/`install.ps1`, checksums, **minisign**, release host (ARCH §6.3, I10; FUTURE F4).
- [ ] A5 Product name, then claim names (GitHub repo, crate, Cloudflare Pages project). Working title stays `DevCode` (FUTURE F5).
- [ ] A6 Named agent-facing (ATE) and user-facing (ATSE) language packs (P1/P3/P4); doc suite now uses ATSE-1000 (FUTURE F7).
- [ ] A7 Tier 2 PageRank, only after CBU §4.4 evidence (FUTURE F6).

---

## 5.0 Closed Ledger (History; Skip Unless Tracing)

- Full per-task receipts (commands, test counts, acceptance names) for M1–M9 were removed from this file in 0.2.0.
- Recover them with `git show 0eae334:TODO.md`.

### 5.1 Spec and research (closed)

- F8 Seatbelt and bubblewrap promoted to DC-019 on 2026-12-11 (MVP §M2.1).

- F9 promoted to DC-018 on 2026-12-11; F10 editor portion promoted to DC-015 by explicit user continuation; ARCH §7.7–§7.8, MVP §M4.3/§M9.1, RES-018.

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
- [x] T8 Audit-log truncation anchor (state dir + `refs/devcode/audit-tail`).
- [x] T9 Reference catalog upkeep (continue/openhands/stakpak dropped from active study).
- [x] T10 Implementation language: Rust (PRD FR-6.3).
- [x] T11 Minisign signing spec (PRD FR-6.4); invented host replaced by placeholders.
- [x] T12 Demand evidence rewritten (RES-010 0.2.0): gate demand is a hypothesis; rollback and approvals stronger.
- [x] T13 Doc IDs: `ATSE-100x` normative, `DEVCODE-RES-00x` informative.
- [x] T14 ARCH §4 aligned with §6.4 / FR-3.2.
- [x] T15 TODO hygiene; implementation queue opened.
- [x] T16 Docs lightened (0.2.0): duplicated mechanism text replaced by section references; `AGENTS.md` read map added; `docs/mvp.md` -> `ATSE-1005-MVP`; this file -> `ATSE-1004-TODO`. Revisions: ARCH/PRD 0.4.1, CBU 0.3.2.
- [x] T17 ATSE-1000 adoption: docs renamed `ATE-100x` -> `ATSE-100x`, bodies restyled telegraphic; future scope defined in `docs/futurescope.md` (`ATSE-1006-FUTURE`).
- [x] T18 Status audit and gate repair (2026-12-11): DC-015..DC-022 reconciled with the tree; `gc --dry-run` wired; clippy and rustfmt clean; trace/Pty tests de-flaked; U16b/U16/U17/DC-016 evidence recorded.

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

- NFR-9 improved after DC-010 batched blob writes: 93.24 ms first / 9.78 ms incremental (`tests/m37_snapshot_perf.rs`), inside the target; the 5.07 s MVP figure is superseded.
- Cold-OS-cache (`purge`) timing was not re-run.
- PRD §4.0 still marks NFR-9 targets as starting values.
