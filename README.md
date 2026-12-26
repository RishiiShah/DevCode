# DevCode

DevCode is a terminal coding agent. Ask questions about a repository, review proposed edits, run tests, and roll back changes.

[Latest beta](https://github.com/RishiiShah/DevCode/releases/tag/v0.1.0-beta.2) · [Try it](#quickstart) · [Configure tests](#configuration) · [Report a problem](https://github.com/RishiiShah/DevCode/issues/new)

## Install

**v0.1.0-beta.2 builds from source** on Apple Silicon macOS and ARM64 Linux with glibc. You don’t need to clone this repository. Install [stable Rust and Cargo](https://www.rust-lang.org/tools/install) with rustup, and Git, first. rustup puts Cargo's `bin` directory on your `PATH`.

- **macOS** — Run `xcode-select --install` if you don’t have the Command Line Tools.
- **Debian or Ubuntu** — Run `sudo apt install build-essential git pkg-config libdbus-1-dev`. Other Linux distributions need equivalent D-Bus development headers and build tools.

```sh
cargo install --locked --git https://github.com/RishiiShah/DevCode.git --tag v0.1.0-beta.2 devcode
devcode --version
```

Expect `devcode 0.1.0-beta.2`. The build takes a few minutes. To upgrade, rerun the command with the newer tag.

If you installed an earlier beta with `--root "$HOME/.local/share/devcode-beta"`, remove it with `cargo uninstall --root "$HOME/.local/share/devcode-beta" devcode` and delete its `PATH` line.

## Quickstart

Start in **read-only mode**. DevCode can search and read files in this mode, but it can’t edit them or run shell commands. Prompts and tool output may reach your model provider, which may charge for usage. Open a terminal in a project folder without secrets.

```sh
devcode --profile ask
```

1. **Connect a model.** Type `/connect`, choose a provider, and enter your key at the masked prompt. NVIDIA NIM is the default. If you already set `NVIDIA_API_KEY` or saved a key, skip this step. To start on another provider, run `devcode --provider anthropic --profile ask` (or `openai`, `gemini`, `openrouter`) with its API key variable set. See [Accounts and keys](#accounts-and-keys) for storage options.
2. **Ask a question.** Try `Where does this project start? Show me the entry point and the command to run its tests.` Check the answer against the files DevCode names.
3. **Explore the controls.** Use `/model` to choose a model, `/help` for shortcuts, or `/exit` to quit.

Prefer a single command after connecting? Run this from your project directory.

```sh
devcode --profile ask "Explain the test setup and cite the relevant files."
```

**Ready to edit?** Start on a clean Git branch. Switch to `/build`, run `/init` to create [test settings](#configuration), and review the suggested command. Review proposed edits and commands before approving them.

### Troubleshooting and removal

- **Command not found** — Run `"$HOME/.cargo/bin/devcode" --version`. If that works, add `$HOME/.cargo/bin` to your `PATH`.
- **No model connected** — Use `/connections` to list saved providers, `/connect` to add one, and `/provider` to switch between them.
- **Uninstall** — Run `cargo uninstall devcode`.
- **Found a bug?** [Open an issue](https://github.com/RishiiShah/DevCode/issues/new) with your OS, DevCode version, steps to reproduce, and sanitized output. Omit API keys and private code.

### Terminal workflows

```sh
devcode -C ~/projects/app                    # Start in another directory
devcode -c                                   # Continue latest chat in current directory
{ printf 'Review this diff for regressions.\n'; git diff; } | devcode --profile ask -
```

Use `-` for one UTF-8 prompt from stdin (up to 1 MiB). Add `--output jsonl` for structured progress. Review input for secrets before sending it to your provider.

### Interactive controls

Show a compact line count for multiline pastes and lines of 256 or more characters. Paste the same text again to expand it. Backspace deletes the collapsed block. Enter sends the full draft. Local commands stay visible.

Use Ctrl-G while idle to edit the draft with `VISUAL` or `EDITOR` (1 MiB limit; draft retained on error).

For Python projects, create or reuse a virtual environment before installing packages. Run `.venv/bin/python -m pip install` with the required packages and use the same interpreter for checks. DevCode flags pipelines and shell fallbacks that can hide failures.

Scroll `/help`, `/diff`, and approval details with the wheel or PgUp/PgDn. In approvals, arrow keys change the selected answer.

Use `/fork ID` to continue a copy of a saved chat. The original stays intact.

Use `/tools` for a local inventory of profile tools, detected shell programs and network policy. This checks executable metadata without running programs or testing connectivity.

Use `/help` for shortcuts, `/model` to pick a model, and Shift+Tab to cycle profiles. Use `/init` to scaffold optional project settings. Build prompts the model to simplify affected logic and add or update tests for behavior changes. Without a configured test command, changes remain UNVERIFIED even if individual checks ran.

## Technical Documentation Suite (ATSE-1000 Series)

Specifications live under [`docs/`](docs/) in the **ATSE-1000 series**. Each fact has one owning document and the others cite it by section. Agents: start at [`AGENTS.md`](AGENTS.md), which maps tasks to the sections worth reading.

| Document | Identifier | Owns |
| :--- | :--- | :--- |
| [Architecture](docs/devcode.md) | `ATSE-1000-ARCH` | Design mechanisms |
| [Requirements](docs/prd.md) | `ATSE-1001-PRD` | FR, NFR, gates |
| [Codebase understanding](docs/codebaseunderstanding.md) | `ATSE-1002-CBU` | Retrieval, security tools |
| [MVP plan](docs/mvp.md) | `ATSE-1005-MVP` | Per-task deliverables and acceptance |
| [Work tracker](TODO.md) | `ATSE-1004-TODO` | Status and open work |
| [Future scope](docs/futurescope.md) | `ATSE-1006-FUTURE` | Deferred and excluded scope |
| [Harness comparison](docs/research/harness-comparison.md) | Research | Peer workflows and benchmark results |

## Dynamic Policy Profiles

| Profile | Purpose | Tool Permissions | Enforced Gate |
| :--- | :--- | :--- | :--- |
| **`ask`** | Codebase Q&A: explain, locate, compare | Strictly Read-Only | None (answers only; no edits, no artifact) |
| **`plan`** | Architectural discovery; task breakdown; dependency mapping | Strictly Read-Only | Structured Technical Specification |
| **`build`** | Test-driven implementation; surgical edits; verification | Scoped Read/Write | Class-Based Test Gate (configured `test_command`) |
| **`debug`** (not built) | Root-cause isolation; regression-free resolution | Scoped Read/Write | Reproducer Test (Red $\rightarrow$ Green) |
| **`security`** (not built) | Audit; secrets; CVE scan | Read-Only (Local DBs) | Gitleaks + Semgrep (SAST) |

## CLI and diagnostics

Pass a prompt directly, for example `devcode --profile ask "where is the retry logic?"`. Use `devcode --plain` for the line-based REPL. Use `devcode rollback` to undo the latest run. DevCode saves each conversation per folder with mode `0600`. `devcode -c` continues the latest; `devcode --resume` (or `/resume` in the TUI) picks one.

For scripts/CI, run `devcode --output jsonl --profile ask "where is the retry logic?"`. Stdout contains version-1 progress records and one final record. Use `type` and `event` to dispatch them. Final status distinguishes verified changes, read-only completion, unverified changes, policy rejection, cancellation and limits. Exit-code contract: [ARCH §7.7](docs/devcode.md#77-headless-execution-dc-018). Set execution/time/token budgets in project configuration. JSONL never prompts for approval or session selection; resume with `--continue` or `--resume ID`. Grant edit approval explicitly with `--yes` when appropriate. `--skip-tests` lets a build run finish without fresh tests; the bypass is audited and the result stays `unverified`. Destructive shell operations remain denied.

For a custom OpenAI-compatible endpoint, set `base_url`, `api_key_env`, and a tool-capable `model` under `provider` in user settings (`~/.config/devcode/settings.json`; repo `.devcode.json` only accepts built-in presets). `context_window: 0` (what presets and `/init` write) resolves the window from provider `/models` metadata, then a built-in table, then 128k. `/status` names the source.

Provider APIs include OpenAI-compatible chat completions, native Anthropic Messages (SSE with JSON fallback), and Gemini Code Assist. Built-in connectors include NIM, OpenAI, OpenRouter, Anthropic, and Gemini.

`--trace` writes per-step timing and token counts (no file contents) to `trace.jsonl` in the project's state dir (`~/.local/share/devcode/projects/<folder>-<hash>/`, ARCH §4.3). CLI and TUI stream by default; set `DEVCODE_STREAM=0` to disable streaming. Plain mode writes assistant text to stdout and reasoning/tool progress to stderr. Ctrl-C cancels the active turn. A direct prompt exits nonzero when the run is cancelled (130), stops early, or ends unverified; see the exit codes in [ARCH §7.7](docs/devcode.md). `/usage` includes first-output and callback timing when available. Live results and limits: [`docs/research/first-live-runs.md`](docs/research/first-live-runs.md).

## Terminal shortcuts

- `/theme` selects complete Codex, Claude, OpenCode, light/dark, and legacy palettes for this session. Add custom semantic palettes under `<config-dir>/themes/`; see [custom themes](docs/themes.md). Fenced code and diffs use bundled syntax highlighting.
- `!COMMAND` runs a guarded local command in idle Build mode. Output stays in the terminal and out of model history. Command effects can still change workspace files.
- Double-click a word or triple-click a displayed line to copy it. `Ctrl-V` attaches a clipboard image (PNG/JPEG/GIF/WebP) to the next prompt for multimodal models.
- `/tree` browses and switches across branched conversations. `Esc Esc` (double-`Esc` on an empty idle composer) or `/rewind [TURN]` restores an earlier prompt. Options cover conversation-only, conversation+files, or fork. `/vim [on|off]` enables optional Vim composer keybindings (`[INSERT]` / `[NORMAL]`).
- `devcode --no-alt-screen` draws in an inline viewport. OSC 11 (with `COLORFGBG` fallback) selects the light theme on light terminals. Transcript URLs/links emit OSC 8 hyperlinks. `DEVCODE_NOTIFY` (`bell`, `osc9`, `osc777`, or `auto`) enables completion and approval alerts.

## Shell and process controls

Shell commands use `sandbox.timeout_seconds` (default 30). Long-running servers use the `start_process` / `stop_process` tools. These snapshot first, run in their own process group, and reconcile file changes on stop. If reconciliation fails, the error names a retained `recovery/<session>/<step>.json` snapshot in the state dir. Run `devcode recover <session> <step>` to extract original files into `recovered/<session>/<step>` there. This never overwrites your working tree. Compare before restoring. The snapshot does not distinguish command changes from concurrent user changes or capture newly created paths. `devcode gc --dry-run` previews checkpoint and blob pruning; `devcode gc` performs it (ARCH §4.2).

To restrict writes by shell commands and managed processes, add this block to `.devcode.json` and start a new session.

```json
{"sandbox":{"workspace_write":true,"timeout_seconds":30}}
```

macOS uses Seatbelt through `/usr/bin/sandbox-exec`. Linux uses `/usr/bin/bwrap` and requires working namespaces. On Linux, `"linux_unshare_network":true` also enables workspace restrictions and isolates networking. This includes access to development servers from the host. Unsupported requests fail closed. Both options default to false.

The workspace remains writable, including project scripts. External caches and temporary directories may become unwritable. Host files remain readable. Sockets remain available by default. Review project configuration before launch. These controls do not isolate untrusted code.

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
devcode auth list
devcode auth logout NAME
```

DevCode defaults to private plaintext files (mode `0600`) in its config directory. API keys use `credentials.json` and Gemini OAuth uses `oauth-gemini.json`. Interactive startup uses the cached model catalog.

Your login may exist only in Keychain. Run `/connect` or `devcode auth login NAME` once to save it in the new default store. Existing Keychain entries stay untouched. To keep using them, launch with `DEVCODE_CREDENTIALS_STORE=auto devcode`. This mode tries the OS keyring first (Keychain on macOS, Secret Service on Linux). A key in the fallback file is newer and takes precedence. The next successful keyring save moves it to the keyring and removes the file.

On Debian 13, KeePassXC 2.7.10 can [crash during startup with `--pw-stdin`](https://github.com/keepassxreboot/keepassxc/issues/13521). Unlock the database in KeePassXC before starting DevCode. For automated unlock, enable **Show a system tray icon** in KeePassXC and use `--minimized` together with `--pw-stdin`. DevCode connects to the running Secret Service and never needs the database password.

An explicit `auth switch` or `/connect NAME:alias` wins over the environment variable named by `api_key_env`. The stored default key comes next.

## Building a local checkout

Contributors can run `cargo install --locked --path .` from the repository root. For the published beta, use the [tagged installation](#install) above.

Signed binaries, Homebrew, Python packages, Windows and x86_64 releases are deferred. See [packaging](packaging/README.md) for details.

DevCode is licensed under [Apache-2.0](LICENSE). See [third-party notices](devcode-THIRD-PARTY-NOTICES.txt).

## Configuration

Run `devcode auth login nim` for the masked credential prompt, then `devcode --provider nim --profile ask "Explain the test setup"`.
Use `/init` in the interactive interface to scaffold project settings.
Set `verification.test_command` in `.devcode.json` to your project's test command.
Interactive `/init` suggests a command from root project files and writes it into a new configuration when detected.
Review the command before running it. Existing configurations are never overwritten.
For monorepos without a root test target, set the command explicitly.
For example, use `{"verification":{"test_command":"cargo test --locked"}}` for a Rust project.
For Class A changes, add or update a test, or record a failing configured test before editing.
Run the configured test again after the edit.
Verification errors identify the configured command when a fresh run is needed.
Fix failing tests before retrying. Policy or test-integrity rejections require addressing the reported issue.
Project provider settings take precedence over user settings, then `--provider` applies the selected preset.
User settings live under `DEVCODE_CONFIG_DIR`, then `XDG_CONFIG_HOME/devcode`, then the platform config directory.
An explicit account switch takes precedence over the provider's environment key.
See [configuration](docs/devcode.md#74-configuration-schema-devcodejson) and [account handling](docs/research/account-connect.md).

## Delivery Priorities

Remaining roadmap work and dependencies: [TODO §2.5](TODO.md#25-optimization-roadmap-dc-001dc-023). Next work order: [TODO §2.1](TODO.md#21-next-work-order). Local verification receipts and unchecked platforms/performance: [TODO §3.0](TODO.md#30-verification-record); detailed continuation evidence: [RES-018](docs/research/engineering-continuation.md). Release order and the Tier 2 PageRank evidence gate: `ATSE-1002-CBU` §4.4.
