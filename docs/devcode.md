# [ATSE-1000] System Architecture Specification: DevCode Harness

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1000-ARCH
REVISION       : 0.4.28-draft
STATUS         : Working Draft (Engineering Specification)
AUTHOR         : DevCode Architecture Group
OWNS           : Design mechanisms (how). Requirements, NFRs, gates: ATSE-1001-PRD
SECTIONS       : 3 profiles | 4 rollback | 5 gates + audit | 6 runtime, shell,
                 install | 7 loop + config | 8 non-goals
RELATED DOCS   : [docs/prd.md](prd.md), [docs/codebaseunderstanding.md](codebaseunderstanding.md)
================================================================================
```

---

## 1.0 System Overview & Engineering Philosophy

Answer: one agent loop, profile lenses, deterministic gates, explicit boundaries.

- **DevCode**: developer-centric agentic CLI harness.
- **Core**: single agent loop; dynamic policy profiles; deterministic verification gates; transparent security boundaries.
- **Components**: CLI/TUI (diff inspector, profile switch, rollback) over one agent core (context assembler, compaction).
- **Context assembler**: ATSE-1002-CBU.
- **Bounds**: runtime guard §6; gatekeeper §5.
- **Vision and personas**: PRD §1.0–2.0.

### Core Architecture Tenets
1. **Profiles are policy lenses, not control flow**: `ask`, `plan`, `build`, `debug`, `security` change prompting emphasis and tool permissions. One fluid execution loop remains.
2. **The gate is the differentiator**: finalization blocks until required checks pass or the user authorizes an audited override. Edits stay provisional on disk during verification. External Git commands are outside the gate.
3. **No self-grading gates**: the model cannot classify its own edits as exempt. Deterministic path rules and AST heuristics classify files.
4. **Honest boundaries**: no claim of air-tight process isolation where the OS lacks it. Controls are path allowlists, credential stripping, process timeouts, and opt-in Linux namespaces.
5. **Zero mutation of user state**: Step Manifests plus selective working-tree restores. Pre-step content survives in touched files. The staged index is never modified. Concurrent edits cause conflicts, never silent overwrites.

---

## 2.0 Subsystem Decomposition

| Subsystem | Architectural Responsibility |
| :--- | :--- |
| 1. Profile Controller | Injects mode-specific system prompts, tool allowlists, and gate rules (§3). |
| 2. Context Engine | Dual-Tier Graph: JIT ripgrep plus threshold-gated AST PageRank (ATSE-1002-CBU). |
| 3. Step Manifest Engine | Tracks file mutations (created, modified, deleted) for safe rollback (§4). |
| 4. Runtime Guard | Enforces FS allowlists, credential env stripping, and tree timeouts (§6). |
| 5. Gatekeeper & Auditing | Evaluates file classifications, runs linters/tests, logs overrides (§5). |
| 6. Configuration Loader | Parses `.devcode.json` for build/test/lint commands (§7.4). |

---

## 3.0 Modes as UX & Permission Profiles

Answer: profiles set permission and verification rigor; they do not force a state graph.

| Mode Profile | FS Permissions | Network Access | Enforced Verification Gate |
| :--- | :--- | :--- | :--- |
| `ask` | Strictly Read-Only | Unrestricted (env stripped) | None (answers only) |
| `plan` | Strictly Read-Only | Unrestricted (env stripped) | Structured task specification output |
| `build` (default) | Scoped Read/Write | Unrestricted (env stripped)* | Typecheck + Linter + Test Gate (TDD) |
| `debug` | Scoped Read/Write | Unrestricted (env stripped)* | Minimal Reproducer Test (Red -> Green) |
| `security` | Read-Only (agent)* | Unrestricted (local DBs cached) | Secret scan (Gitleaks) + SAST (Semgrep) |

- \*Linux: `bwrap --unshare-net` is opt-in via `.devcode.json`.
- \*macOS and Windows: the OS does not restrain socket creation. The harness strips credentials and tokens from the process environment.
- \*`security`: the harness applies remediation patches after explicit user approval; the agent never applies them.

### 3.1 Profile Definitions

- **`ask`**:
  - Read-only tools only: `Glob`, `Grep`, `FileRead`, `RepoMap`.
  - Disable write and mutating shell tools at the tool schema level.
  - No specification, no gate.
  - A change request gets an answer plus the profile to switch to (`/build`, `/debug`, `/plan`). The agent never switches itself.
- **`plan`**:
  - Read-only tools only: `Glob`, `Grep`, `FileRead`, `RepoMap`.
  - Disable write and shell mutation tools at the tool schema level.
- **`build`**:
  - Unlocks surgical file edits.
  - The Verification Gate runs on completion of any file batch.
- **`debug`**:
  - Prompt attention goes to hypothesis testing and minimal reproduction scripts before target-code edits.
- **`security`**:
  - Orchestrates local scanners: Gitleaks, Semgrep, osv-scanner (ATSE-1002-CBU §5.0).
  - Filesystem access is read-only.
  - Disable file-modification and mutating shell tools at the tool schema level.
  - Findings become structured unified-diff patches.
  - The harness shows the diff. On explicit acceptance it applies the patch under step-manifest capture and runs the security gate.
  - Complex changes and test additions need `/build`.

---

## 4.0 Step Manifest Checkpointing & Safe Rollback

Answer: a manifest-driven snapshot engine preserves staged, unstaged, and untracked work independently of Git history.

Step lifecycle:
1. **Before first mutation**: persist pre-step state; publish the manifest. `HEAD` is diagnostic metadata only. Index and working tree stay untouched.
2. **During edits**: record post-step state in `<session_id>/<step_id>.json` (`created`, `modified`, `deleted` path lists).
3. **After checks**: accept keeps changes. Failure or rejection runs the §4.1 rollback.

### 4.1 Rollback Algorithm

Capture, per path, before the batch's first mutation:
- existence;
- file type;
- exact bytes or symlink target;
- permission bits;
- content hash.

Rules:
- A hash alone is not a recoverable backup.
- Publish the manifest before allowing the mutation.
- Capture failure blocks the write.

Rollback triggers: `devcode rollback`, or gate failure rejection.

1. **Conflict preflight**:
   - Compare every affected path with its recorded post-step state: existence, type, content, permissions.
   - Any difference stops restoration before it touches any path.
   - Retain the checkpoint; report the conflict.
   - Never overwrite or delete concurrent user edits.
   - Unknown writes or incomplete post-step records require recovery review, not automatic rollback.
2. **Created files**:
   - Remove only if absent before the step and still matching the recorded agent-created state.
   - Existing untracked files count as modified, not created.
   - When a step replaced a file with a folder, remove the folder only if it holds nothing but files that the undone steps created. Otherwise report a conflict before any change.
3. **Modified and deleted files**:
   - Restore exact pre-step bytes, file type, symlink target, and permissions from persisted records.
   - Never restore from `HEAD` or the staged index.
   - Treat a rename as a captured deletion plus creation.
4. **Guarantee**:
   - Touched paths return to pre-step state.
   - Preserve unrelated paths.
   - Leave the staged index untouched.
   - Restore in reverse order; older steps cannot overwrite later changes.
5. **Recovery failure**:
   - Revalidate paths against the workspace boundary before restore.
   - Do not follow symlinks outside it.
   - Retain checkpoint data after any I/O failure.
   - Report partial recovery explicitly.
   - Verify the restored state before reporting success.

Tool coverage:
- Harness file tools (`write_file`, `edit_file`, `patch`) capture every mutation before write.
- Shell writes follow §6.4: every mutation-capable command runs after a guard-set snapshot (§6.4.5).
- Shell changes to non-ignored workspace files are restorable.
- Not restorable, and never advertised as such: gitignored files, oversize files, paths outside the workspace.

### 4.2 Checkpoint Retention & Garbage Collection

- Manifests: `<state>/manifests/<session_id>/`.
- Blobs: `<state>/blobs/` (§4.3).
- **Retention**: last 20 completed steps per session plus active or unresolved recovery steps.
- **Expiration**: prune completed, inactive manifests older than 7 days at session initialization.
- **Manual cleanup**: `devcode gc` purges eligible stale manifests and unreferenced blobs.
- Never evict a required backup to meet the disk budget. Block new mutations if safe checkpoint storage fails.
- Writers hold a shared OS file lock on stable `<state>/gc.lock`. The lock covers blob reuse/creation through durable manifest or recovery-reference publication. Rollback/recovery readers hold it while consuming referenced state. Release the lock during shell/background-process execution after publishing its baseline.
- Destructive GC obtains the exclusive lock nonblockingly before scanning references. Busy or unsupported locking fails without pruning. Never remove the lockfile. References include managed-process `.before.json` baselines, including unresolved ones.
- `devcode gc --dry-run` is advisory. It performs the same metadata validation and retention calculation without creating a lockfile or deleting artifacts. Concurrent activity may invalidate its preview.

---

### 4.3 Harness State Location

- `<state>` = `$DEVCODE_STATE_DIR`, else `$XDG_DATA_HOME/devcode`, else `~/.local/share/devcode`, then `projects/<folder>-<sha256(canonical root)[..12]>/`.
- No home directory: `<root>/.devcode/`.
- Contents: `blobs/`, `manifests/`, `recovery/`, `recovered/`, `managed/`, `audit.log`, `trace.jsonl`, `conversations/` (saved conversations for `--continue`, `--resume`, `/resume`).
- Saved conversation and archive files use mode `0600`. Atomic writes create private temp files and rename them.
- On Unix, reads open files with `O_NOFOLLOW` and `O_NONBLOCK`.
- Reject symlinks, non-regular files, and files with a hard-link count other than one.
- Reading a legacy chat repairs group/other permission bits to `0600`; never modify a link target.
- State lives outside the workspace, so `rm -rf .*` or `find -delete` cannot delete rollback checkpoints.
- Peer equivalents: gemini-cli `~/.gemini/history/<project>`; Codex `~/.codex/sessions`.
- `.devcode/` deny rules (§5.2, §6.4) remain for the fallback location and older workspaces.
- A missing blob loses that path's diff and rollback only; the run continues.

## 5.0 Deterministic Gatekeeper & Classification Protocol

Answer: a rule-based path and AST classifier prevents the "Gate Grades Itself" vulnerability.

- Threat: the generating model labels its own breaking code "Class C: Docs/Exempt".
- Control: deterministic classification, never model text.

Flow:
1. Classify the batch: A, B, or C per §5.1.
2. Class A needs an added or updated behavior assertion plus required tests, builds, and validators.
3. A missing assertion blocks finalization unless the user explicitly overrides.
4. Audit overrides (§5.2); remaining gates still run.
5. Acceptance flow: PRD §5.0.

### 5.1 Classification Rules

1. **Class A (Behavior / API / Configuration)**:
   - Covers executable behavior, interfaces, dependencies, compiler settings, build scripts, CI workflows, permissions, deployment, and verification policy.
   - Requires a new or updated assertion of the changed behavior plus applicable tests, build checks, and validators.
   - Configuration assertions may be fixture checks or dry-run validation.
   - A parser/schema check alone does not establish behavior.
2. **Class B (Invariance/Refactor, declared empty in v1)**:
   - No transformation qualifies automatically.
   - Without deterministic AST equivalence provers, agent-claimed "refactors" become a self-grading loophole.
   - In v1 all code changes default to Class A unless they meet Class C.
   - Reserve Class B for releases backed by formal AST verification.
   - Qualifying changes: Tree-sitter-verified type annotations with zero runtime emit diff; LSP-verified local renames; deterministic import sorting.
   - v1 behavior-preserving refactors must touch or update an existing assertion, or take an audited `--skip-tests` bypass.
3. **Class C (Inert Content)**:
   - The current classifier accepts unchanged text only. Changed text defaults to Class A until an impact verifier can establish inert content.
   - Checks: format and lint only.
   - File extensions and `docs/**` placement never establish exemption.
   - Executable examples, ignore rules, and embedded configuration require impact classification.
4. **Conservative default**:
   - Unknown formats, unsupported parsers, parse failures, mixed changes, and ambiguous impact default to Class A.
   - Apply the strictest class in the batch.
   - Missing validators block finalization unless the user explicitly bypasses them. Audit every bypass.
5. **Trusted policy baseline**:
   - Load gate commands and classification policy from the user-approved pre-step configuration.
   - Changes to `.devcode.json`, test discovery, CI policy, or gate scripts cannot weaken their own checks.
   - Validate proposed policy changes against the baseline; activate only after explicit user acceptance.
   - Model text and repository content cannot authorize an override.
6. **Bound verification results**:
   - Record the checked diff hash, commands, and outcomes.
   - Any later source, configuration, or test change invalidates affected results.
   - A new test file alone is insufficient: the configured runner must discover and execute the behavior assertion successfully.
7. **Definition integrity**:
   - A Python file with one top-level definition of a name must not gain a second top-level definition of that name.
   - Decorated `@overload` declarations and generated artifacts are exempt.

### 5.2 Append-Only, Tamper-Evident Audit Log

- Each bypass (`--skip-tests` or an explicit user instruction naming the bypass) appends one non-interactive record to `<state>/audit.log` (§4.3).
- Record fields: `timestamp`, `action`, `actor`, `modified_files`, `diff_sha`, `prev_entry_sha`, `reason`.

```json
{
  "timestamp": "2026-11-23T15:25:00Z",
  "action": "OVERRIDE_SKIP_TESTS",
  "actor": "user_cli_flag",
  "modified_files": ["src/payment/processor.ts"],
  "diff_sha": "a1b2c3d4...",
  "prev_entry_sha": "9f8e7d6c...",
  "reason": "Hotfix emergency bypass"
}
```

Harness state protection:
- Only the harness process writes `.devcode/` (`audit.log`, `manifests/`).
- The runtime guard (§6) denies every agent file-tool write, edit, delete, and rename under `.devcode/` in all profiles. This includes symlinks resolved by `realpath`.
- Each entry carries `prev_entry_sha`, the SHA-256 of the preceding entry.

Status: only the `prev_entry_sha` chain is implemented. It is checked at session start and before finalization. The anchors are deferred (FUTURE F3), so truncation at the end, a changed last entry and a deleted log are not detected yet.

Truncation anchors, planned (outside the agent-writable tree):
1. **User local state**: `~/.local/state/devcode/anchors/<repo_uuid>.json` on Linux/macOS; `%LOCALAPPDATA%\devcode\anchors\<repo_uuid>.json` on Windows. Fields: `{"repo_uuid", "entry_count", "last_entry_sha", "updated_at"}`.
2. **Private Git ref**: in a Git workspace, write the latest tail SHA and count to `refs/devcode/audit-tail`. Outside the working tree and index; never touched by agent file tools.

Tamper detection, planned with the anchors, runs at session startup and before finalizing any gate:
- Log absent or empty while the anchor records `entry_count > 0`: block (`AUDIT_LOG_DELETED`).
- Entries fewer than `entry_count`: block (`AUDIT_LOG_TRUNCATED`).
- Any `prev_entry_sha` mismatch, or a final record mismatch with `last_entry_sha`: block (`AUDIT_CHAIN_BROKEN`).

Limits:
- macOS and Windows have no OS-level filesystem isolation (§6.1).
- A shell subprocess can still modify `.devcode/`.
- The guarantee is tamper-evident, not tamper-proof.
- A broken chain prevents further automated completions. Truncation and deletion do so only once the anchors ship.
- Shell write policy: §6.4.

---

## 6.0 Pragmatic Runtime Boundaries & Threat Model

Answer: every tool invocation passes path canonicalization, policy/approval, then stripped subprocess execution.

Stages, in order:
1. **Path canonicalization (`realpath`)**:
   - All writes stay inside the workspace root.
   - Block symlink escapes and paths such as `~/.ssh`.
2. **Policy Engine & Approval Bus**:
   - Authoritative control is profile policy plus user approvals.
   - The command blacklist (`rm -rf /`, `dd`, `shutdown`, `mkfs`) is an advisory UX rail only (§6.1).
3. **Subprocess execution**:
   - Strip variables starting with `AWS_` or `SSH_`.
   - Strip names equal to or ending in `_` plus `API_KEY`, `TOKEN`, `SECRET`, `PASSWORD`, or `PRIVATE_KEY`.
   - Dedicated process tree.
   - Wall-clock watchdog, default 30 s, or 600 s for `verification.test_command`. An explicit `sandbox.timeout_seconds` applies to both.
   - Abort kills the whole tree (SIGKILL or Job Object).

### 6.1 Honest Security Claims

- **Network**:
  - No kernel-level network isolation claim on macOS or Windows.
  - Child processes can open sockets.
  - Protection is environment stripping of API tokens and cloud credentials.
  - Linux: enable `bwrap --unshare-net` when `bubblewrap` exists.
- **Command blacklist is a UX rail, not hard security**:
  - String concatenation, base64, script evaluation, subshells, and aliases trivially bypass pattern matching.
  - Real controls: profile permissions (mutating tools disabled in `ask`/`plan`/`security`), `realpath` canonicalization, environment stripping, Policy Engine & Approval Bus.
- **Threat model**:
  - *Addressed*: accidental destructive commands (`rm -rf`); runaway CPU processes. Directory traversal outside the workspace; accidental leakage of local environment tokens into child processes.
  - *Not addressed*: zero-day kernel exploits, hostile root users, hardware side channels.
  - Scope: developer tool, not an untrusted multi-tenant container.

### 6.2 Cross-Platform Runtime Matrix

Tier 1 targets:
- macOS: arm64, x86_64.
- Linux: x86_64, aarch64. Release binaries require glibc; source installs use a Rust toolchain.
- Linux release archives link `libdbus-1.so.3` for Secret Service. Builds need `pkg-config` and `libdbus-1-dev`.
- Windows 11 native: x86_64.
- Windows arm64: x86_64 build under emulation until a native build has justification.
- Treat WSL2 as Linux.

Rules:
- One platform abstraction holds every OS-specific behavior.
- The agent loop, gates, and classifier contain no OS branches.

| Concern | macOS / Linux | Windows | Spec rule |
| :--- | :--- | :--- | :--- |
| Process tree kill | `setpgid` + `killpg` (SIGTERM, then SIGKILL) | Unprivileged Win32 Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | FR-4.3 / NFR-8 hold on every Tier 1 OS. Administrators need no elevation |
| Path canonicalization | `realpath`; APFS is case-insensitive by default and normalizes Unicode | Normalize shell drive paths (`/c/` -> `C:\`). Resolve to the final long path (8.3 names, junctions, symlinks) per §6.4.4. Reject device names (`CON`, `NUL`) | Compare platform-normalized canonical paths. The `.devcode/` deny rule and workspace allowlist share this normalization |
| Symlinks | Native | Creation may need privilege; junctions differ | Manifest records link type and target. Report restore failure per FR-3.5; never skip silently |
| Permission capture | POSIX mode bits | Read-only and hidden attributes; ACLs not captured | NFR-6 parity covers bytes, type, and POSIX mode or Windows attributes. ACLs are out of scope and documented |
| Line endings & BOM | Bytes preserved; preserve file EOL | Bytes preserved; preserve UTF-8/UTF-16 BOM and CRLF | Manifests store raw bytes. File tools preserve existing BOM and CRLF |
| File replace | Atomic `rename` | Replace retries with backoff on locked files (`ERROR_SHARING_VIOLATION`) | A locked-file failure blocks the write or reports partial rollback per FR-3.5. Never overwrite blind |
| Env stripping | Case-sensitive names | Case-insensitive names | Match credential patterns case-insensitively on Windows |
| Command execution | `sh -c` or argv | PowerShell or `cmd`; argv preferred | Prefer argv spawn over shell strings everywhere |
| Network isolation | Linux: opt-in `bwrap`; macOS: none | None | Unchanged (§6.1) |
| Config and cache | XDG dirs; `~/Library` on macOS | `%APPDATA%` / `%LOCALAPPDATA%` | Per-OS user dirs. Harness state lives in the per-project state dir (§4.3) |

Open items:
- Verify native Windows availability of `semgrep`, `gitleaks`, `osv-scanner`. The §7.3 missing-tool policy applies until then.
- Windows runtime detail: `DEVCODE-RES-009`.

### 6.3 Distribution & Installation

Answer: use a one-line installer as the primary channel. Defer Homebrew, winget, npm, and source build.

```sh
curl -fsSL https://<install-host>/install.sh | sh        # macOS, Linux, WSL2
irm https://<install-host>/install.ps1 | iex             # Windows (PowerShell)
```

Hosting and release integrity:
- **Beta (current decision)**:
  - `<install-host>` is `<project>.pages.dev` on **Cloudflare Pages**.
  - No purchased domain; no GitHub organization.
  - Cloudflare over Vercel: Vercel Hobby restricts use to non-commercial personal use. Cloudflare Pages documents unlimited static requests and bandwidth on the free plan with a 20,000-file limit [vendor claim, checked 2026-11-24].
  - The site serves only `install.sh`, `install.ps1`, and the public key fingerprint.
  - Release archives, `SHA256SUMS`, and `SHA256SUMS.minisig` stay in GitHub Releases on the maintainer's personal account (`https://github.com/<github-user>/<repo>/releases/download/v<version>/...`).
  - A `v*` tag matching the `Cargo.toml` version builds archives, wheels, and sdist.
  - The workflow stages one draft release after all builds and checksum checks succeed.
  - Keep the draft unpublished through offline signing; see `packaging/README.md`.
  - Binaries are never hosted on the site [guess: keeps it within free-tier limits].
- **Subdomain names are first come**:
  - As of 2026-11-23, `devcode.pages.dev`, `devcode.vercel.app`, `assay.pages.dev`, and `assay.vercel.app` were in use.
  - Create a project before claiming a name. Reserve the subdomain before documenting it.
- **After beta**:
  - A custom domain may point at the same site.
  - Never document a live `curl | sh` URL for a host DevCode does not control.
  - As of 2026-11-23, `devcode.tools` had no DNS answer; GitHub organizations `devcode` and `devcode-ai` belong to unrelated accounts.
- **Account risk**:
  - Whoever controls the site controls the installer script and any embedded key.
  - The pinned minisign key protects against a tampered release mirror, not site or account compromise.
  - Beta mitigations: hardware-key 2FA on both accounts; signed tags; minisign secret key kept off CI runners. Serve the script only from a repository-built deploy (no dashboard edits). Publish the key fingerprint in the README and in a second place.
- **Signing standard**: PRD FR-6.4. Embed the pinned key in `install.sh` and `install.ps1`.

Requirements:
1. **Rust, self-contained binary**:
   - One native binary per target.
   - No Node, Python, or other runtime on the user machine.
   - Rust gives direct access to Win32 Job Objects and POSIX process groups.
   - Startup: PRD FR-6.3.
2. **POSIX `sh` only**:
   - Runs under `dash`, `bash`, and `zsh` when piped to `sh`.
   - No bashisms.
   - Wrap the body in a function invoked on the last line. A truncated download then cannot execute a partial script.
3. **Detection**:
   - Detect OS and CPU architecture.
   - Linux release binaries require glibc; check `getconf GNU_LIBC_VERSION` and refuse others with a source-install message.
   - On Darwin, `sysctl -n sysctl.proc_translated` = 1 maps Rosetta shells to `arm64`.
   - Windows-on-ARM shell detection remains future.
4. **Integrity & verification**:
   - Download the asset, `SHA256SUMS`, and `SHA256SUMS.minisig`.
   - Verify checksum and signature with the embedded key before extraction.
   - Abort and delete all artifacts on mismatch.
   - Run the staged binary's `--version` before replacement; a pinned tag must match `devcode <version>`.
5. **No privilege**:
   - Install to a user-writable directory: default `~/.local/bin`; `%LOCALAPPDATA%\Programs\devcode` on Windows.
   - Never call `sudo`.
6. **Idempotent and reversible**:
   - Re-running upgrades in place.
   - Stage the replacement beside the destination, then replace atomically after verification.
   - Failure leaves the existing binary untouched. Refuse a destination that is a directory.
   - `--version <v>` pins a release and checks the reported version.
   - `--no-modify-path` skips shell-profile edits.
   - Otherwise append to the profile once, only when the directory is absent from `PATH`.
   - `devcode uninstall` removes the binary and PATH edit; never touches `.devcode/` in any repository.
7. **Hygiene**:
   - Remove temp files and the staging directory on exit or failure.
   - The installer executes no downloaded code other than the verified binary's `--version` smoke test.
   - No telemetry.
8. **Upgrade path**:
   - `devcode upgrade` reuses the same download and verification code.

Implementation status follows [packaging](../packaging/README.md).
The current POSIX installer uses `--rollback` and `--uninstall`, leaves shell profiles unchanged and preserves project state.
CLI upgrade/uninstall commands and the Windows installer remain planned.

Reference evidence:
- codex ships `install.sh`/`install.ps1` with a `SHA256SUMS` check.
- goose ships download scripts with no checksum and bash-only syntax.
- opencode's installer handles Rosetta, musl, and AVX2 baseline builds.

### 6.4 Shell Write Policy & Subprocess Mutation Model

#### 1. The Core Tension

- Step-manifest rollback (PRD FR-3) needs pre-step bytes, permissions, and hashes before a mutation.
- Harness file tools (`write_file`, `edit_file`, `replace`): capture is exact and synchronous.
- Shell subprocesses (`run_command`): written paths are unknown ahead of time.
- Per-path capture is impossible without kernel filesystem redirection (overlayfs, fanotify).
- §6.4.5 closes the gap by snapshotting the whole guard set before the command.
- Blocking all uncapturable shell writes would freeze build and test tools on macOS and Windows. `cargo build`, `npm test`, `pytest`, `go test`, `dotnet build`, and `make` emit artifacts, caches, and temp files.

#### 2. Separation of Tools

1. **Agent file tools (sanctioned mutation path)**:
   - Agent changes to source, tests, configs (`.devcode.json`, CI scripts, lockfiles), and documentation must use harness file tools.
   - The guard canonicalizes paths (`realpath`), checks workspace boundaries, excludes `.devcode/` and `.git`, and persists pre-step bytes in `.devcode/manifests/<session_id>/<step_id>.json` before the edit.
2. **Shell subprocesses (`run_command`)**:
   - Authorized for reading, compiling, building, and running test suites.
   - May write derived build directories (`target/`, `build/`, `dist/`, `.cache/`, `node_modules/`, `__pycache__/`) and system temp locations (`/tmp`, `%TEMP%`).
   - Monitored so the shell cannot bypass source tracking or harness state protection.

#### 3. Lexical Guarding against Shell Evasion

1. **Heredoc stripping**:
   - Following Qwen Code PR #9417 / `daemon-git-worktree-guard.ts`, strip heredocs (`<<[-]WORD ... WORD`) before lexical analysis.
   - Script bodies or delimiter text cannot mask redirection operators or command chains.
2. **Redirection blocking**:
   - Block POSIX operators (`>`, `>>`, `&>`, `>|`) targeting `.devcode/` or tracked source files before spawn.
   - Deny direct writers (`cat <<EOF >`, `tee`, `cp`, `mv`) targeting protected paths or source files. Tell the agent to use file tools.
   - Match the command after shell keywords, subshell parentheses, braces, `VAR=` assignments, a leading backslash, and wrappers (`sudo`, `doas`, `env`, `time`, `nohup`, `command`, `builtin`, `exec`, `xargs`, `nice`, `timeout`). This applies to every command pattern in §6.4.
   - Check nested scripts by the same rules: the `-c` argument of a shell, the `env -S` value, the arguments of `eval`, backticks, and `$(...)`, also in double quotes and in the body of an unquoted heredoc. Ask for each `eval` and `env -S`, for a here-string that feeds a shell, for a `$'...'` string with a `\c` or Unicode escape, for `case` in a quoted `$(...)`, and when a command holds too many nested scripts to check.
   - Ask when the checker cannot tell what a `<<` is: a heredoc without an end, a heredoc that shells can end at different lines (`EOF)` in `$(...)` with a later `EOF` line), or a `<<` in `((...))`, arithmetic shifts included. Check each line as a command too, so a denial still wins. Extend this rule to other unclear syntax instead of parsing more of it.
3. **Canonicalization**:
   - Canonicalize redirection targets against the workspace root to defeat symlink traversal and `../` tricks.
4. **Stored credentials**:
   - Deny a command that names the DevCode config directory or a path in it, also through `~`, a variable, `..`, a glob, or an earlier `cd`. Ask before a recursive search, copy, or archive of a directory that holds it. The message of a Git commit, the patterns of a search, and the arguments of `echo` or `printf` without a pipe are text, not paths.
5. **Git metadata**:
   - File tools and shell redirection, `tee`, `cp`, and `mv` cannot write to `.git`, because its hooks and config run code later. The match ignores case.
   - Ask before a `git config` write, a `cd` into `.git`, a hooks path or template option of Git, and any other command that can write to the `.git` hooks or config that it names, also through a glob, a variable, or the output of `git rev-parse`. Other Git commands do not ask.

#### 4. Windows-Specific Shell Write Policy

Windows 11 native (x86_64) rules:

1. **Shell variant coverage**:
   - Parse PowerShell (`pwsh.exe`, `powershell.exe`) and `cmd.exe` shapes.
   - Block PowerShell redirection (`>`, `>>`, `2>&1`, `*>&1`) and cmdlets (`Out-File`, `Set-Content`, `Add-Content`, `Tee-Object`, `Export-Clixml`) targeting `.devcode/` or tracked sources.
   - Strip PowerShell heredocs/herestrings (`@" ... "@`, `@' ... '@`) before parsing cmdlet pipelines.
2. **Case insensitivity and short names**:
   - `.devcode/` checks match case-insensitively (`.DEVCODE`, `.DevCode`).
   - **Canonical form**: resolve with `GetFinalPathNameByHandle` (flag `VOLUME_NAME_DOS`), which expands 8.3 short names (`DEVCOD~1`), junctions, and symlinks.
   - Strip the `\\?\` prefix from `\\?\C:\...`; rewrite `\\?\UNC\server\share\...` to `\\server\share\...`.
   - Compare canonical forms only after this normalization; the prefix is never a reason to reject a path.
   - **Nonexistent targets**: canonicalize the nearest existing parent the same way, check the rule, then append the validated final component.
   - **Containment**: canonicalize the workspace root with the same function. Allow only when the canonical root is a case-insensitive path-component prefix of the canonical target. The `.devcode/` deny rule uses the same comparison.
   - **Rejected**: Win32 device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`). Device-namespace paths (`\\.\`, `\\?\GLOBALROOT`, `\\?\Volume{...}` not resolving to a drive letter). Any network UNC path, unless the canonical workspace root is on that share.
3. **Locked files**:
   - Windows enforces mandatory locking (`ERROR_SHARING_VIOLATION` / `ERROR_LOCK_VIOLATION`).
   - Rollback retries with exponential backoff up to 1.5 s.
   - Report partial recovery per FR-3.5 if the file stays locked.
4. **Process tree eradication**:
   - Win32 Job Objects with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
   - When the watchdog trips or a command aborts, closing the handle kills all descendants without POSIX signals.

#### 5. Pre-Command Workspace Snapshot & Post-Command Reconciliation

- Capture the whole **guard set** before any command that can write. This solves unknown write sets.

**Command classes** (argv-parsed, then lexical analysis for shell strings):
1. **Read-only allowlist** (`ls`, `cat`, `rg`, `git status`, `git diff`, `git log`): no snapshot. Any redirection, unknown flag, or pipe into a non-allowlisted command moves it to class 2.
2. **Mutation-capable** (everything else, including build and test): snapshot before, reconcile after.
3. **Destructive patterns** (`rm`, `mv`, `sed -i`, `git clean`) always route to the Policy Engine as ASK. So do `git checkout` of a path or with `--force`, `git switch` with `--force` or `--discard-changes`, `git restore`, `git reset --hard`, and `git stash`. This holds whatever the profile or prior approvals. The prompt states whether the target set lies inside the guard set.

**Guard set**:
- Every non-ignored file in the workspace root, tracked or untracked, excluding `.devcode/`.
- Ignore rules: `.gitignore` and nested ignore files. Without Git: the derived-directory list in §6.4.2.
- Per-file cap: 10 MB; larger files are outside the guard set and reported as unprotected.
- Sockets, pipes, and devices have no content to restore, so they are outside the guard set. One that replaces a guard-set file is a conflict.

**Snapshot procedure**:
1. Fingerprint each guard-set path: type, size, mtime (ns), mode or Windows attributes.
2. Hash and store bytes only for paths whose fingerprint differs from the session's last snapshot. First snapshot reads every file; later ones are incremental.
3. Blobs are content-addressed under `<state>/blobs/` (§4.3) and shared with step manifests, so disk use stays under the NFR-7 ceiling.
4. Publish the pre-step record in the step manifest before spawning the command (FR-3.1 applies unchanged).

**Budget**:
- At most 5,000 guard-set files and unique blob bytes within the NFR-7 ceiling (shared with manifests).
- Tests: file cap (`tests/m3_manifest.rs` `test_budget_exceeded_returns_error`, `tests/m48_snapshot_override.rs`), unique blob bytes (`tests/m3_manifest.rs` `snapshot_budget_counts_unique_blob_bytes_not_duplicates`). The 5,000-file cap is a starting value [guess]; NFR-9 sets the time limit.
- If either limit exceeds or a file is unreadable (for example a Windows sharing violation), block the command (FR-3.5).
- The user may approve running it **without rollback protection**. The harness appends `OVERRIDE_NO_SNAPSHOT` to the audit log (§5.2), listing the unprotected paths. The step manifest marks the step `rollback: unavailable`.

**Post-command reconciliation**:
1. Re-fingerprint the guard set; hash only changed paths. Record created, modified, and deleted paths as the step's post-state.
   - A file that a new ignore rule hides still exists: compare it as before, never record it as deleted.
   - The blob budget does not stop this step, because the command already ran. Hash new content over the budget without storing it; rollback needs only the post-state hash.
   - If reconciliation still fails (file cap, unreadable file), save the step as `rollback: unavailable` and keep its recovery snapshot. Rollback refuses the step and names `devcode recover`.
2. If any tracked or guard-set source or configuration file changed, invalidate all prior verification results (PRD Gates 1–5). Assign the batch to Class A and re-run gates.
3. Rollback restores shell-changed paths from the stored blobs under the FR-3.4 preflight. This uses post-state comparison and reverse order, never `HEAD` or the index. Remove shell-created files only if they remain unchanged since the command.
   - A file that first appears in the guard set can be older than the command: an ignore rule hid it, it was over the per-file cap, or the command moved it from an ignored or outside path. Report it as unprotected, show it to the gate, and never delete or restore it. `devcode rollback` and `/rollback` list it as left as is.
   - It counts as older if it, or a folder above it, was on disk but outside the guard set before the command, or if its creation or modification time is before the snapshot. The second test also keeps unpacked files that carry an old time. It does not apply to a moved guard-set file, because the snapshot holds its content.
4. If a created or changed dependency manifest gained a dependency, ask once for the MVP M9 approval and justification after the command. Skip manifests under `node_modules/`, `vendor/`, and `target/`; they belong to other packages.
   - Without approval or a TTY, report the command as rejected and name the dependency and `devcode rollback`, or tell the user to remove the entry when rollback does not cover the file. Keep the changes and the step manifest: an undo would also revert the command's other changes, such as a branch switch.
   - The gate refuses completion while the unapproved dependency remains in its manifest. `--skip-tests` does not bypass this check.
   - Managed processes follow the same rule when they stop and reconcile. A stop without a prompt (TUI `/stop`) records the dependency as unapproved.
   - Before the gate runs, check the manifests against the pre-start snapshot of each process that still runs. Do not stop the process.
5. Rollback does not restore derived artifacts in ignored paths. Clean them with project commands (`cargo clean`, `npm run clean`), never `git clean -fd`.

**Not protected, stated plainly**:
- Gitignored files (including `.env`, local databases, `node_modules`, build outputs).
- Files over the size cap.
- Any path outside the workspace root.
- External effects: network calls, remote Git operations, databases, other processes.
- Guard-set writes the harness cannot attribute because the user edited the same path during the command. Report these as a conflict; never overwrite them.

Limits:
- On macOS and Windows the harness cannot prevent a shell command from writing outside the workspace.
- Policy Engine approval and environment stripping are the only controls (§6.1).

---

## 7.0 Agent Loop Internals & Configuration Schema

### 7.1 Context Window Compaction & Overflow Management

- Trigger: conversation history exceeds 75% of the model's active context window.

1. **Compaction**:
   - Previous turn pairs (user instruction + raw tool output) become a structured summary.
   - Summary keeps: goals attempted, files modified, key test/compiler output.
   - Drop verbose logs.
2. **Fidelity**:
   - Keep the current request verbatim.
   - Keep a bounded copy of the original task (first request).
   - Keep the verification status of the configured test command: fresh, stale, not run, or failed.
   - Add a synthetic result for every dropped tool call. Providers reject an assistant turn that ends on unanswered tool calls.
3. **Cooldown**:
   - At most one compaction per two steps.
   - A summary plus pinned state is not smaller than itself; repeating next step only burns tokens.
4. **Working-set priority**:
   - Pin and never evict: the active Step Manifest, current file diffs, project configuration.

### 7.1.1 Context Window Resolution

Resolution order:
1. Explicit `provider.context_window` (any non-zero value, except the legacy preset default `32000` when model metadata is known).
2. Provider `/models` metadata cache.
3. Built-in table.
4. Legacy configured value.
5. `128000`.

Rules:
- `0` means auto.
- Cache: `<config dir>/model-catalog.json`; versioned; keyed by `connector|base_url`; refreshed when older than 7 days.
- `/status` names the source.
- Mechanism and acceptance: RES-015.

### 7.2 Diff Rejection Workflow

- **Option A (Rollback)**: revert the working tree via the Step Manifest to pre-step state.
- **Option B (Refine)**: keep current file state, ingest corrective feedback, re-enter the loop.

### 7.3 Missing Tool Policy

- Trigger: a gate tool (`semgrep`, `gitleaks`, `pytest`, `eslint`) is missing from `$PATH`.
- **Interactive mode**: offer installation, abort, or an explicit audited bypass naming the missing check. A warning alone never counts as a passed gate.
- **Strict CI mode (`--strict`)**: block the gate with exit code 1.

### 7.4 Configuration Schema (`.devcode.json`)

- Project-root file defining build, test, and verification commands.

```json
{
  "$schema": "<schema-url>",
  "project_name": "my-service",
  "verification": {
    "test_command": "npm test -- --bail",
    "lint_command": "npm run lint",
    "format_command": "npm run format:check",
    "typecheck_command": "npx tsc --noEmit"
  },
  "security": {
    "sast_tool": "semgrep",
    "secret_tool": "gitleaks",
    "dependency_tool": "osv-scanner",
    "strict_mode": false
  },
  "sandbox": {
    "timeout_seconds": 600,
    "linux_unshare_network": false
  }
}
```

- Provider block and implemented fields: `docs/mvp.md` M4 and M12.
- `provider.context_window` is in tokens; `0` (what new configs and presets emit) resolves per §7.1.1.

---

### 7.5 Provider Resilience and Explicit Fallbacks

Answer: bounded retries, deadline-bound waits, and opt-in same-provider fallback.

Pacing:
- Optional `provider.max_rpm` spaces requests through one per-adapter `RequestPacer`; `0` rejects at startup.
- The pacer applies to retries and OAuth refresh attempts.
- Pacing waits obey cancellation and the run deadline.

Retries:
- At most 5 retries for 429; 2 for transient 408/500/502/503/504/529 per completion.
- Permanent HTTP errors, including 401/403 and 501, fail immediately.
- Gemini OAuth keeps its single authorized refresh on 401.
- Missing `Retry-After`: capped exponential backoff with jitter.
- Accept delay-seconds and HTTP dates (RFC 9110 §10.2.3); waits over 120 s fail without retrying early.
- HTTP status/body diagnostics remain available after credential redaction.

Error classes remain distinct: authentication, HTTP, timeout, transport, format, cancellation, interrupted stream.

Deadline:
- The run's remaining wall time bounds provider-channel receives, pacing, and retry waits through a deadline-bearing cancellation token.
- Expiry leaves the parent cancellation token reusable and produces `TimeLimitExceeded`; user cancellation produces `Cancelled`.
- Blocking socket workers retain transport timeouts; closing a receiver does not preempt a blocked OS read.
- Transport retries happen before tool execution and stop once response output starts.
- An interrupted stream cannot replay automatically; mutations from earlier completed steps are not re-executed.

Fallback:
- Optional root-level `fallback_models` lists at most 3 nonempty model IDs on the configured provider endpoint and account.
- An empty list disables fallback.
- Only an exhausted transient failure before streamed output permits fallback of the current request.
- Authentication and format errors never trigger fallback.
- Each candidate gets its own catalog/builtin context/output resolution and capability check before transmission.
- Skip candidates that cannot fit the complete request, cannot use required tools, or lack pricing under a cost budget.
- Primary-model pricing, capabilities, context overrides, and reasoning options are not inherited as candidate metadata.
- Fallback does not change the session's selected model or provider; later requests start with that selection.
- Runtime events, CLI completion diagnostics, request usage, and traces identify attempted/used fallback models.
- Acceptance: MVP §M4.1; receipts: RES-016.

### 7.6 Streaming Runtime and Frontends

Answer: CLI and TUI share one cancellable model loop; write text once; coalesce progress.

Loop and cancellation:
- `run_with_runtime` adds an optional progress sink and shared cancellation token; `run` keeps its existing API.
- Plain direct prompts and REPL turns stream by default; `DEVCODE_STREAM=0` disables SSE for both frontends.
- Assistant text goes to stdout once; reasoning and preparation diagnostics go to stderr.
- A scoped SIGINT bridge cancels provider waits and tools through the same token.
- Direct-prompt cancellation exits 130; REPL cancellation preserves the session for the next turn.

Tool-argument progress:
- Carries only a declared tool name and accumulated argument byte count.
- Partial argument values never enter progress events and cannot trigger execution.
- OpenAI-compatible and Anthropic streams require their completion marker before returning a response. A terminal OpenAI `finish_reason` also counts. Clean EOF alone cannot finalize their tool calls.
- Gemini Code Assist retains HTTP-delimited streaming behavior.
- Existing complete-response schema validation and chunk-safe credential redaction remain mandatory.

Progress snapshots:
- Coalesce before entering frontend queues. Emit the first update immediately, later updates at most once per 32 ms, and always flush pending final output.
- This bounds token-driven queue/redraw pressure without dropping generated text.
- Request usage and local traces carry optional `first_output_ms` and measured `stream_callback_us`. `first_output_ms` marks the first content/preparation callback after request start. Missing callbacks stay unavailable, not zero token latency.
- Callback timing covers harness callback/coalescing work, not provider generation or all SSE parsing.
- `/usage` displays available timing.
- Acceptance: MVP §M4.2; receipts: RES-017.

### 7.7 Headless Execution (DC-018)

- `-C DIR` / `--cd DIR` changes directory before session setup; failure exits 2.
- A direct prompt of `-` reads one UTF-8 prompt from stdin (1 MiB max; empty input exits 2).
- `--output jsonl PROMPT` opts a direct prompt into versioned JSON Lines on stdout; ordinary CLI/TUI output remains unchanged. Reuse the existing session, runtime, cancellation, budgets, gates, and resume path.
- Each record has `version: 1` and `type: "progress"` or `type: "final"`. Progress adds an `event` discriminator and the existing runtime event's fields; it exposes no partial tool arguments.
- Emit exactly one final record for every parsed direct invocation, including setup/provider failures. Include status, exit reason, steps, usage availability, and a typed verification outcome; model prose cannot establish verification. On errors where partial counters are unavailable, use `null`, never invented zero consumption.
- Status/exit mapping for every direct prompt. Plain output uses the same exit codes without the status record:

  | Status | Exit code |
  | :--- | :--- |
  | `verified` or `readonly` | 0 |
  | `failed` | 1 |
  | CLI usage errors | 2 |
  | `unverified` | 3 |
  | `policy_rejected` | 4 |
  | `limit_exceeded` | 124 |
  | `cancelled` | 130 |

- CLI parser errors remain stderr diagnostics without a runtime record.
- Only a successful deterministic gate with non-artifact net changes yields `verified`. Retain Class C test exemptions from §5.1 and expose their summary; do not claim tests ran. Completion without declared scope or meaningful mutations yields `readonly`. A declared mutation scope with no meaningful net changes must not succeed; bounded completion nudges end in `failed` (`incomplete`). Repeated identical unsuccessful read/search calls halt as `no_progress`. Bounded verification or gate rejection recovery ends in `failed` (`verification_failed`). Unfinished required tasks and Class A untested edits cannot yield success. Distinguish typed tool/policy denial from ordinary command failure. A missing scope declaration is recoverable only after explicit declaration, a successful logged edit on each affected path and verified completion. Other policy denials remain binding.
- JSONL mode never waits for approval or conversation-selection input. Require an explicit resume ID or `--continue`; absent explicit edit authorization, fail closed. `--yes` cannot authorize destructive shell operations or bypass profile/guard restrictions.
- SIGINT and configured limits use the shared runtime; persist the same recoverable conversation state. JSON output is a local client transport, not telemetry; consumers must treat content/previews as workspace data.
- Disable path: omit `--output jsonl`. Acceptance: MVP §M4.3.

### 7.8 External Prompt Editor (DC-015)

- Idle TUI Ctrl-G opens the draft with nonblank `VISUAL`, otherwise `EDITOR`. Parse quoted executable/arguments and invoke directly without shell expansion.
- Suspend raw mode, alternate screen, paste, and mouse capture for the editor. Restore terminal state before continuing. Restoration failure exits the event loop rather than continuing in a broken terminal mode.
- Use a create-new private temporary file (0600 on POSIX). Strip sensitive environment variables with the existing guard. Remove the temporary draft on every return path.
- Limit both input and returned UTF-8 draft to 1 MiB. Failure, invalid encoding, or oversized output preserves the original draft and reports an error; never truncate silently or send automatically.
- Active runs/approvals do not launch the editor. Disable path: leave `VISUAL`/`EDITOR` unset or do not use Ctrl-G. Acceptance: MVP §M9.1.

## 8.0 Non-Goals

1. **Not a general-purpose chatbot**: every interaction maps to engineering tasks and actionable diffs.
2. **Not a multi-tenant cloud sandbox**: runs locally with developer privileges; does not replace Docker or microVMs for untrusted code.
3. **Not an IDE replacement**: works in the terminal and integrates with existing editors via file interfaces.

---

## 9.0 Normative References & Traceability

- **Product Requirements**: [docs/prd.md](prd.md) (ATSE-1001-PRD)
- **Codebase Understanding**: [docs/codebaseunderstanding.md](codebaseunderstanding.md) (ATSE-1002-CBU)
- **Reference Catalog**: [references/README.md](../references/README.md) (ATSE-1003-REF)
- **Future Scope**: [docs/futurescope.md](futurescope.md) (ATSE-1006-FUTURE)
- **Empirical Research Series**: [docs/research/](research/) (informative)
