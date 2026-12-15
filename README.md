# DevCode

**DevCode** is an autonomous, developer-centric agentic software engineering harness (in the class of Claude Code, Google Antigravity/AGY, and OpenCode) engineered with a unified execution loop, dynamic policy profiles, and deterministic verification gates to enforce disciplined software development practices.

---

## Quickstart

On macOS or Linux, install from this checkout with `cargo install --path .`.

1. Open your project directory and run `devcode`.
2. Run `/connect` and paste an API key into the masked prompt. New installs default to NVIDIA NIM. To use another provider, run `/provider`, choose one, then run `/connect`. Existing keys from supported environment variables or saved accounts work automatically.
3. Type a prompt and press Enter. Try `/ask` followed by `Where is the retry logic?` for a read-only first run.

Multiline pastes and single lines of 256 or more characters show a compact line count. Paste the same text again to expand it. Backspace deletes the collapsed block. Enter sends the full draft. Local commands stay visible.

Use Ctrl-G while idle to edit the draft with `VISUAL` or `EDITOR` (1 MiB limit; draft retained on error).

For Python projects, create or reuse a virtual environment before installing packages. Run `.venv/bin/python -m pip install` with the required packages and use the same interpreter for checks. DevCode flags pipelines and shell fallbacks that can hide failures.

Scroll `/help`, `/diff`, and approval details with the wheel or PgUp/PgDn. In approvals, arrow keys change the selected answer.

Use `/fork ID` to continue a copy of a saved chat. The original stays intact.

Use `/tools` for a local inventory of profile tools, detected shell programs and network policy. This checks executable metadata without running programs or testing connectivity.

Use `/help` for shortcuts, `/model` to pick a model, and Shift+Tab to cycle profiles. Use `/init` to scaffold optional project settings. Build prompts the model to simplify affected logic and add or update tests for behavior changes. Without a configured test command, changes remain UNVERIFIED even if individual checks ran.

## Technical Documentation Suite (ATSE-1000 Series)

Specifications live under [`docs/`](docs/) in the **ATSE-1000 series**. Each fact has one owning document and the others cite it by section. Agents: start at [`AGENTS.md`](AGENTS.md), which maps tasks to the sections worth reading.

| Document | Identifier | Revision | Owns |
| :--- | :--- | :--- | :--- |
| [Architecture](docs/devcode.md) | `ATSE-1000-ARCH` | 0.4.7-draft | Design mechanisms |
| [Requirements](docs/prd.md) | `ATSE-1001-PRD` | 0.4.4-draft | FR, NFR, gates |
| [Codebase understanding](docs/codebaseunderstanding.md) | `ATSE-1002-CBU` | 0.3.3-draft | Retrieval, security tools |
| [MVP plan](docs/mvp.md) | `ATSE-1005-MVP` | 0.2.10 | Per-task deliverables and acceptance |
| [Work tracker](TODO.md) | `ATSE-1004-TODO` | 0.3.10 | Status and open work |
| [Future scope](docs/futurescope.md) | `ATSE-1006-FUTURE` | 0.1.3 | Deferred and excluded scope |
| [Peer catalog](references/README.md) | `ATSE-1003-REF` | — | Peer source locations and licenses |

## Dynamic Policy Profiles

| Profile | Purpose | Tool Permissions | Enforced Gate |
| :--- | :--- | :--- | :--- |
| **`ask`** | Questions about the codebase: explain, locate, compare | Strictly Read-Only | None (answers only; no edits, no artifact) |
| **`plan`** | Architectural discovery, task breakdown, dependency mapping | Strictly Read-Only | Structured Technical Specification |
| **`build`** | Test-driven implementation, surgical code edits, verification | Scoped Workspace Read/Write | Class-Based Test Gate + Linters + Compilers |
| **`debug`** (not built) | Scientific root-cause isolation and regression-free resolution | Scoped Workspace Read/Write | Minimal Reproducer Test (Red $\rightarrow$ Green) |
| **`security`** (not built) | Vulnerability auditing, secret detection, dependency CVE scan | Read-Only (Local DBs) | Gitleaks (Secrets) + Semgrep (SAST) |

## CLI and diagnostics

Pass a prompt directly, for example `devcode --profile ask "where is the retry logic?"`. Use `devcode --plain` for the line-based REPL or `devcode rollback` to undo the latest run. Each conversation is saved per folder: `devcode -c` continues the latest, `devcode --resume` (or `/resume` in the TUI) picks one.

For scripts/CI, run `devcode --output jsonl --profile ask "where is the retry logic?"`. Stdout contains version-1 progress records and one final record; use `type` and `event` to dispatch them. Final status distinguishes verified changes, read-only completion, unverified changes, policy rejection, cancellation and limits; exit-code contract: [ARCH §7.7](docs/devcode.md#77-headless-execution-dc-018). Set execution/time/token budgets in project configuration. JSONL never prompts for approval or session selection; resume with `--continue` or `--resume ID`. Grant edit approval explicitly with `--yes` when appropriate; destructive shell operations remain denied.

For a custom OpenAI-compatible endpoint, set `base_url`, `api_key_env`, and a tool-capable `model` under `provider` in `.devcode.json`. `context_window: 0` (what presets and `/init` write) resolves the window from the provider's `/models` metadata, then a built-in table, then 128k; `/status` names the source.

Provider APIs include OpenAI-compatible chat completions, native Anthropic Messages (SSE with JSON fallback), and Gemini Code Assist. Built-in connectors include NIM, OpenAI, OpenRouter, Anthropic, and Gemini.

`--trace` writes per-step timing and token counts (no file contents) to `trace.jsonl` in the project's state dir (`~/.local/share/devcode/projects/<folder>-<hash>/`, ARCH §4.3). CLI and TUI stream by default; set `DEVCODE_STREAM=0` to disable streaming. Plain mode writes assistant text to stdout and reasoning/tool progress to stderr. Ctrl-C cancels the active turn; a cancelled direct prompt exits 130. `/usage` includes first-output and callback timing when available. Live results and limits: [`docs/research/first-live-runs.md`](docs/research/first-live-runs.md).

## Terminal shortcuts

- `/theme` selects complete Codex, Claude, OpenCode, light/dark, and legacy palettes for this session. Add custom semantic palettes under `<config-dir>/themes/`; see [custom themes](docs/themes.md). Fenced code and diffs use bundled syntax highlighting.
- `!COMMAND` runs a guarded local command in idle Build mode. Output stays in the terminal and out of model history. Command effects can still change workspace files.
- Double-click a word or triple-click a displayed line to copy it. `Ctrl-V` attaches a clipboard image (PNG/JPEG/GIF/WebP) to the next prompt for multimodal models.
- `/tree` browses and switches across branched conversations; `Esc Esc` (double-`Esc` on an empty idle composer) or `/rewind [TURN]` restores an earlier prompt with conversation-only, conversation+files, or fork options. `/vim [on|off]` enables optional Vim composer keybindings (`[INSERT]` / `[NORMAL]`).
- `devcode --no-alt-screen` draws in an inline viewport. OSC 11 (with `COLORFGBG` fallback) selects the light theme on light terminals, transcript URLs/links emit OSC 8 hyperlinks, and `DEVCODE_NOTIFY` (`bell`, `osc9`, `osc777`, or `auto`) enables completion and approval alerts.

## Shell and process controls

Shell commands use `sandbox.timeout_seconds` (default 30). Long-running servers use the `start_process` / `stop_process` tools, which snapshot first, run in their own process group, and reconcile file changes on stop. If a command cannot be reconciled, its error names a retained `recovery/<session>/<step>.json` snapshot in the state dir. Run `devcode recover <session> <step>` to extract original files into `recovered/<session>/<step>` there without overwriting your working tree. Compare before restoring; the snapshot does not distinguish command changes from concurrent user changes or capture newly created paths. `devcode gc --dry-run` previews checkpoint and blob pruning; `devcode gc` performs it (ARCH §4.2).

To restrict writes by shell commands and managed processes, add this block to `.devcode.json` and start a new session.

```json
{"sandbox":{"workspace_write":true,"timeout_seconds":30}}
```

macOS uses Seatbelt through `/usr/bin/sandbox-exec`. Linux uses `/usr/bin/bwrap` and requires working namespaces. On Linux, `"linux_unshare_network":true` also enables workspace restrictions and isolates networking, including access to development servers from the host. Unsupported requests fail closed. Both options default to false.

The workspace remains writable, including project scripts. External caches and temporary directories may become unwritable. Host files remain readable and sockets remain available by default. Review project configuration before launch. These controls do not isolate untrusted code.

For a trusted development server, add an exact command under its canonical project path in user `settings.json` outside the project. Restart after changes. Remove the entry to revoke approval.

```json
{"approved_processes":{"/absolute/project/path":["npm run dev"]}}
```

Only interactive `start_process` accepts these rules. Extra arguments, shell operators, destructive commands and headless requests receive no automatic approval. Review project scripts before granting persistent access.

## Accounts and keys

```sh
devcode auth login nim            # hidden prompt; or --with-stdin
devcode auth login nim:work       # named slot (one colon, alias [A-Za-z0-9_-]+)
devcode auth switch nim:work      # select the stored key; beats the env var for that connector
devcode auth login gemini --oauth # Google browser/loopback OAuth (or NO_BROWSER=1 paste-code) -> oauth-gemini.json (Code Assist)
devcode auth list | logout NAME
```

DevCode defaults to private plaintext files (mode `0600`) in its config directory. API keys use `credentials.json` and Gemini OAuth uses `oauth-gemini.json`. Interactive startup uses the cached model catalog.

If your login was stored only in Keychain, use `/connect` or `devcode auth login NAME` once to save it in the new default store. Existing Keychain entries stay untouched. To keep using them, launch with `DEVCODE_CREDENTIALS_STORE=auto devcode`. This mode tries the OS keyring first and removes the matching fallback file after a successful keyring save.

An explicit `auth switch` or `/connect NAME:alias` wins over the environment variable named by `api_key_env`, followed by the stored default key.

## Install

Works today (needs a Rust toolchain; no release has been published yet):

```sh
cargo install --git https://github.com/RishiiShah/DevCode
```

Prepared but not yet published, see [`packaging/README.md`](packaging/README.md): `install.sh` for release binaries, a Homebrew formula, and `pip`/`pipx` wheels built with maturin.

## Platforms & Install (planned)

Tier 1: macOS, Linux (glibc/musl), Windows 11; one self-contained Rust binary per target. The POSIX installer is a template requiring an offline-pinned public key. Windows installation and release hosting remain pending. Hosting, signing, and installer requirements: `ATSE-1000-ARCH` §6.3 and `ATSE-1001-PRD` FR-6. Deferred items: `ATSE-1006-FUTURE`.

## Delivery Priorities

Remaining roadmap work and dependencies: [TODO §2.5](TODO.md#25-optimization-roadmap-dc-001dc-023). Next work order: [TODO §2.1](TODO.md#21-next-work-order). Local verification receipts and unchecked platforms/performance: [TODO §3.0](TODO.md#30-verification-record); detailed continuation evidence: [RES-018](docs/research/engineering-continuation.md).

1. **Initial Release**: Unified loop, JIT search, persisted pre-step rollback with conflict detection, and trusted behavior-based gates covering configuration changes.
2. **Release Evidence**: Pass rollback and gate-integrity acceptance tests in `ATSE-1001-PRD` before extending retrieval.
3. **Deferred Extension**: Enable Tier 2 PageRank only after comparative retrieval results satisfy `ATSE-1002-CBU` §4.4.
