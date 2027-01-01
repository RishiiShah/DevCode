# [ATSE-1001] Product Requirements Document: DevCode Harness

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1001-PRD
REVISION       : 0.4.8-draft
STATUS         : Working Draft (Engineering Specification)
AUTHOR         : DevCode Product Architecture Group
OWNS           : Requirements (what): FR-1..6, NFR-1..9, Gates 1..8.
                 Mechanisms (how) live in ATSE-1000-ARCH; cited, not repeated.
SECTIONS       : 3 FR | 4 NFR | 5 Gates (acceptance tests)
RELATED DOCS   : [docs/devcode.md](devcode.md), [docs/codebaseunderstanding.md](codebaseunderstanding.md)
================================================================================
```

---

## 1.0 Product Vision & Purpose

Answer: a CLI harness whose gate, not its chat, is the product.

- **DevCode**: developer-centric agentic CLI harness.
- **Core**: one responsive agent loop; dynamic permission profiles (`ask`, `plan`, `build`, `debug`, `security`); deterministic verification gates.
- **Differentiator**: uncompromising gate enforcement before finalization, not conversational output.
- **Edit state**: edits are provisional on disk while checks run.
- **Outside enforcement**: external Git operations.

---

## 2.0 User Personas & Core Workflows

| Persona | Core Pain Point | DevCode Solution |
| :--- | :--- | :--- |
| **Full-Stack Engineer** | AI tools ship untested code that breaks builds. Behavior changes silently. | Class-based test gates, atomic diff reviews, compiler pass verification. |
| **Systems / Platform Engineer** | Index overwrites and destructive edits destroy local work. | Non-destructive Step Manifest rollbacks; strict filesystem allowlists. |
| **Security Engineer** | AI models introduce subtle flaws and hardcoded credentials. | SAST and secret scanner orchestration (`semgrep`, `gitleaks`). |

---

## 3.0 Functional Requirements (FR)

### FR-1: Unified CLI Loop with Dynamic Policy Profiles

- **FR-1.1**: one continuous agent loop; accept user instructions without forced state transitions.
- **FR-1.2**: mode profiles are permission and prompt lenses; definitions in ARCH §3.1.
  - `ask`: read-only.
    - Write tools and mutating shell disabled at the tool schema level.
    - No artifact, no gate.
    - A change request gets the suggested profile switch, never execution.
  - `plan`: read-only.
    - Write tools disabled.
    - Output is a structured specification.
  - `build`: scoped workspace writes; verification gates enabled.
  - `debug`: hypothesis-driven prompting; reproducer assertion required.
  - `security`: read-only plus scanner execution.
    - The harness, not the agent, applies user-approved remediation diffs (FR-5.4).
- **FR-1.3**: the developer may switch profile at any time via `/ask`, `/plan`, `/build`, `/debug`, `/security`, or CLI flags.
- **FR-1.4**: CLI startup selects the project directory and prompt input.
  - `-C DIR` / `--cd DIR` changes directory before session setup; failure exits 2.
  - Direct prompt `-` reads one UTF-8 prompt from stdin (1 MiB max; empty input exits 2).

### FR-2: Class-Based Test Enforcement Policy

- **FR-2.1 (Rule-Based Classification)**:
  - Apply ARCH §5.1 using trusted pre-step policy.
  - Class A (behavior/API/configuration) is the default.
  - Class B is empty in v1.
  - Class C is strictly inert content.
  - Unknown formats, parse failures, and ambiguous impact are Class A.
  - Mixed batches use the strictest class.
  - No extension or directory grants blanket exemption.
- **FR-2.2 (Enforcement Rule)**:
  - Class A: block finalization until a new or updated behavior assertion executes successfully. Applicable tests, builds, and validators also apply.
  - Configuration changes may use fixture assertions or dry-run checks; syntax/schema validation alone is insufficient.
  - Class B (empty in v1): a future AST-proven refactor requires all applicable existing tests green.
  - Class C: formatting/lint checks suffice.
  - Only an explicit user flag or instruction identifying the bypass authorizes an audited exception.
  - Run all remaining gates; a warning or model instruction is not authorization.
  - Bind results to the checked diff hash; invalidate affected checks after later edits.
- **FR-2.3 (Audit Ledger & Truncation Anchor)**:
  - Record each bypass in the append-only `audit.log` in the project state dir (ARCH §4.3).
  - Fields: timestamp, user authorization, skipped checks, reason, diff SHA, `prev_entry_sha`.
  - Anchor the tail outside the workspace: user state dir and, with Git, `refs/devcode/audit-tail`.
  - Validate chain, count, and anchor at session start and before finalization.
  - Deletion, truncation, or mismatch blocks finalization.
  - Mechanism and error codes: ARCH §5.2.
  - Status: the anchor is deferred (FUTURE F3). Today only the hash chain is checked. It detects a changed or removed entry that has a later entry, not truncation at the end, a changed last entry or a deleted log.
- **FR-2.4 (Policy Integrity)**:
  - Check proposed changes to gate commands, test discovery, or classification rules against user-approved pre-step policy.
  - They cannot exempt themselves or take effect before explicit user acceptance.

### FR-3: Safe Step-Manifest Checkpointing & Rollback

- Mechanism: ARCH §4 (rollback), §6.4 (shell).

- **FR-3.1**:
  - Before any path mutation, persist: pre-step existence, type, exact bytes or symlink target, permissions, hash.
  - A hash alone is insufficient.
  - `HEAD` is optional diagnostic metadata.
  - Block the write if capture fails.
- **FR-3.2 (Mutation Manifests & Shell Write Policy)**:
  - Publish mutation records under `<state>/manifests/<session_id>/<step_id>.json` (ARCH §4.3) before any file-tool write; record post-step state for conflict detection.
  - Dedicated file tools (`write_file`, `edit_file`, `patch`) are the sole authorized path for agent source and configuration edits.
  - Shell subprocesses (`run_command`) may write derived build artifacts, compiler outputs, and temp files in the workspace.
    - Blocking them would freeze `cargo build`, `npm test`, `pytest`, `make`, `dotnet`.
    - Rationale: ARCH §6.4.1.
  - Lexical guarding strips heredocs and denies shell writes before execution. Targets include `.devcode/` and tracked source files (ARCH §6.4.3).
  - Before any mutation-capable shell command, snapshot the guard set incrementally and publish the pre-step record first.
    - Guard set: non-ignored workspace files except `.devcode/`; 10 MB per-file cap.
    - Afterwards record created, modified, and deleted paths.
    - Rollback restores shell-changed guard-set paths under the FR-3.4 preflight (ARCH §6.4.5).
  - Destructive patterns always require user approval: `rm`, `mv`, `sed -i`, `git clean`.
    - The list also covers `git checkout` of a path or with `--force`, `git switch` with `--force` or `--discard-changes`, `git restore`, `git reset --hard`, `git stash`.
  - If the guard set exceeds its budget or a file is unreadable, block the command.
    - Only explicit user approval may run it without rollback protection.
    - Record `OVERRIDE_NO_SNAPSHOT` with the unprotected paths in the audit log.
  - A subprocess write to source or configuration invalidates prior gate results and forces Class A re-evaluation.
  - Gitignored files, oversize files, and paths outside the workspace are not rollback-protected.
  - Clean ignored build artifacts via build-tool commands, never `git clean -fd`.
- **FR-3.3**:
  - Never mutate the staged index or unrelated paths.
  - Preserve pre-existing unstaged and untracked content on touched paths.
- **FR-3.4**:
  - Roll back steps in reverse order from persisted pre-step content, never `HEAD` or the index.
  - Before any restore, preflight every touched path against recorded post-step state.
  - Abort on concurrent edits or incomplete records.
  - Remove only unchanged agent-created files.
  - Restore modified/deleted files with original type and permissions.
  - Revalidate workspace boundaries during recovery.
- **FR-3.5**:
  - Keep active and unresolved recovery checkpoints out of retention pruning.
  - On storage exhaustion, block new writes.
  - On recovery I/O failure, retain backups and report partial recovery.
  - Verify restored state before reporting success.

### FR-4: Practical Runtime Boundaries & Honest Security Claims

- Mechanism: ARCH §6.

- **FR-4.1 (Filesystem)**:
  - Check all writes against a canonicalized (`realpath`) allowlist limited to the repository root.
  - Exclude `.devcode/` in every profile; only the harness writes `audit.log` and `manifests/`.
  - Detect shell tampering on macOS and Windows; do not prevent it (ARCH §5.2).
- **FR-4.2 (Network)**:
  - Strip child variables starting with `AWS_` or `SSH_`.
  - Strip exact or `_`-suffixed `API_KEY`, `TOKEN`, `SECRET`, `PASSWORD`, and `PRIVATE_KEY` names.
  - Linux: `bwrap --unshare-net` is configurable.
  - macOS and Windows: children have standard socket access.
- **FR-4.3 (Process Lifecycle)**:
  - Run tool processes in an isolated process tree. POSIX uses a process group; Windows uses a Job Object. Apply a configurable watchdog timeout (default 30 s; 600 s for the configured test command).
  - Abort terminates all children (`SIGKILL` on POSIX, job termination on Windows).

### FR-5: Orchestrated Security Auditing

- Tool details: ATSE-1002-CBU §5.0.

- **FR-5.1**: orchestrate industry-standard tools, not custom taint analysis.
  - Secrets: `gitleaks`.
  - Static rules: `semgrep` (OWASP Top 10 rulesets).
  - Dependency CVEs: `osv-scanner` or `trivy`.
- **FR-5.2 (Offline-First DB)**:
  - Scans use locally cached vulnerability databases.
  - Syncs happen out-of-band via `devcode security --update-db`.
- **FR-5.3 (Missing Tool Policy)**: ARCH §7.3.
  - Interactive mode: block pending install, abort, or audited bypass.
  - `--strict` blocks the gate.
- **FR-5.4 (Remediation Diff Application)**:
  - The `security` profile emits remediation patches as structured unified diffs without modifying the workspace.
  - On acceptance, the harness applies the patch under FR-3.1 capture, then runs the security gate.
  - The model never applies diffs in this profile.

### FR-6: Cross-Platform Support & One-Line Installation

- Mechanism and hosting decisions: ARCH §6.2–6.3.

- **FR-6.1 (Platforms)**:
  - Tier 1: macOS (arm64, x86_64); Linux (x86_64, aarch64; glibc for release binaries); Windows 11 native (x86_64).
  - WSL2 counts as Linux.
  - FR-1 to FR-5 hold on every Tier 1 platform.
  - List any OS-specific limit in ARCH §6.2; never silently relax it.
- **FR-6.2 (Primary Install)**:
  - `curl -fsSL https://<install-host>/install.sh | sh` (macOS/Linux/WSL2).
  - `irm https://<install-host>/install.ps1 | iex` (Windows).
  - During beta: `<install-host>` is a free Cloudflare Pages subdomain with assets in GitHub Releases on a personal account.
  - Document a custom domain only once owned.
  - Installer follows ARCH §6.3: POSIX `sh`, platform detection, checksum verification before extraction, no `sudo`, idempotent re-run, version pinning, `--no-modify-path`.
  - Linux archives require glibc and `libdbus-1.so.3`; refuse non-glibc with a source-install message.
  - Detect Darwin Rosetta shells as arm64.
  - Stage replacement beside the destination; verify `--version`; replace atomically.
- **FR-6.3 (Implementation Language & Single Binary)**:
  - Implement in **Rust**.
  - One self-contained native binary per Tier 1 target (Linux release binaries require glibc).
  - No external runtime.
  - Rust alone does not meet NFR-1 or NFR-2. Benchmark both; both remain unmeasured.
- **FR-6.4 (Release Integrity & Signing)**:
  - Every release publishes `SHA256SUMS` signed via **minisign** (`SHA256SUMS.minisig`).
  - Embed the pinned Ed25519 public key in the installers.
  - CI adds Sigstore/cosign provenance attestations.
  - The tag workflow stages one draft release; publish only after offline signing and verification.
  - Claim no SLSA level until an audit passes.
  - Validate checksums and signatures before extraction.

---

## 4.0 Non-Functional Requirements (NFR) & Benchmark Recipes

Answer: every NFR has a reproducible recipe; NFR-1/2/5 are still unmeasured.

Rules:
- NFR-5 applies only after Tier 2 enablement.
- Rollback and gate acceptance tests are release prerequisites.
- Active recovery data takes precedence over NFR-7: block new mutations rather than evict needed backups.

| ID | Metric | Target | Recipe |
| :--- | :--- | :--- | :--- |
| NFR-1 | Startup, cold | <= 600 ms | Time-to-first-prompt on a 50k LOC repo, cold cache. |
| NFR-2 | Startup, warm | <= 150 ms | Time-to-first-prompt on the same repo, warm cache. |
| NFR-3 | System prompt baseline | <= 2,500 tokens (Tier 1 = 0, Tier 2 = 2.5k) | Tokens in prompt + repo map before the user query. |
| NFR-4 | Tool context per turn | <= 6,000 tokens | Ceiling on file slices and ripgrep results per turn. |
| NFR-5 | Tier 2 PageRank | <= 2.0 s | Wall-clock to parse 500 files and compute Personalized PageRank. |
| NFR-6 | Rollback fidelity | 100% bit-for-bit parity on captured paths | SHA-256 comparison of touched uncommitted files before and after rollback. Covers bytes, type, and POSIX mode or Windows attributes. ACLs are out of scope. |
| NFR-7 | Checkpoint disk ceiling | <= 50 MB (auto-pruned at 7 days) | Measure `<state>/manifests` and `<state>/blobs` over 50 consecutive runs. |
| NFR-8 | Sandbox kill watchdog | <= 100 ms to kill runaway children | Launch a runaway child. Verify `kill(-pgid)` on POSIX or Job Object close on Windows leaves 0 orphans. |
| NFR-9 | Shell snapshot overhead | Incremental <= 250 ms; first <= 2 s | Run a no-op mutation-capable command on the reference repo. Time snapshot and reconcile, warm and cold. |

**Reference environment**: 50,000 LOC mixed TypeScript/Python repository (1,200 files); 8-core CPU, 16 GB RAM, Apple Silicon or modern x86 Linux.

---

## 5.0 Acceptance Criteria & Verification Protocol

Answer: gates 1–8 are the release contract; each is executable.

Flow:

```text
task ──▶ apply profile ──▶ manifest pre-run blobs ──▶ allowlisted edits
     ──▶ classifier (ARCH §5) ──▶ failure? ──yes──▶ auto-debug loop
                                  │ no
                                  ▼
              Class A without new assertion? ──yes──▶ --skip-tests? ──yes──▶ audit log
                                  │ no                        │ no                │
                                  ▼                           ▼                   │
                     all checks pass ──▶ unified diff    refuse completion       │
                                  │                             ▲                 │
                                  │                             └─────────────────┘
                                  ├── reject ──▶ rollback (zero index mutation)
                                  └── accept ──▶ manifest joins session history
```

- `--skip-tests` writes `.devcode/audit.log` and then proceeds.

1. **Gate 1 (Checkpoint Invariance)**:
   - Setup: a partially staged file, a dirty unstaged file, an existing untracked file, and an unrelated dirty file.
   - Record: content hashes, file types, permissions, staged index state.
   - Action: modify the partially staged, unstaged, and untracked files; delete a captured file; create a new file; roll back.
   - Repeat after restarting the harness to verify persisted recovery data.
   - Verify: all captured paths match pre-step bytes, type, and permissions. Only agent-created paths disappear. Staged index and unrelated files remain identical.
   - Excluding harness metadata, `git status --porcelain` matches pre-step state.
   - Repeat without an existing `HEAD`.
2. **Gate 2 (Test Requirement Enforcement)**:
   - Editing a Class A source file without adding or modifying tests triggers an automated refusal. `--skip-tests` overrides the refusal.
   - Every override appends a verifiable JSON entry in `.devcode/audit.log`.
   - Deny every agent write to `.devcode/` through a file tool.
   - A broken hash chain blocks finalization. Truncation and deletion block it only once the FR-2.3 anchor ships.
3. **Gate 3 (Process Tree Cleanup)**:
   - A command with background sub-processes that exceeds timeout kills the entire process tree. No orphaned daemons remain, on every Tier 1 platform.
4. **Gate 4 (Concurrent Edit and Recovery Failure)**:
   - Change an agent-modified or agent-created path externally before rollback.
   - Preflight reports a conflict without altering any path and retains backups.
   - Inject capture failure: verify no write occurs.
   - Inject restore failure. Verify the harness reports partial recovery and retains backups.
5. **Gate 5 (Configuration Gate Integrity)**:
   - Change a dependency manifest, compiler setting, CI workflow, and `.devcode.json` test command.
   - Verify Class A applies and pre-step gate commands remain active.
   - Attempt to disable test discovery. Label behavior changes as refactoring. Place executable content under `docs/`. None receives automatic exemption.
   - Classify inert documentation as Class C.
   - Default unknown formats to Class A.
   - A non-discovered assertion blocks completion.
   - Later edits invalidate prior results.
   - Explicit bypasses identify skipped checks in the audit ledger.
6. **Gate 6 (Installer Acceptance)**:
   - Run the installer in a clean environment per Tier 1 target. Include an Alpine/musl container to verify the glibc refusal, and test a Rosetta shell where available.
   - Run under `dash`, `bash`, and `zsh`.
   - Verify:
     - correct binary selected;
     - `devcode --version` runs;
     - re-run is idempotent and does not duplicate PATH entries;
     - `--version` pins and a version mismatch keeps the existing binary;
     - a tampered asset aborts before extraction, leaving no binary or temp files;
     - a truncated script download executes nothing;
     - no `sudo`;
     - `devcode uninstall` removes the binary and PATH edit only.
7. **Gate 7 (Platform Parity)**:
   - CI runs Gates 1 to 5 and 8 on macOS, Linux, and Windows.
   - Include case-variant paths (`.DEVCODE/`, mixed-case workspace paths) to confirm allowlist and `.devcode/` deny rules hold on case-insensitive filesystems.
   - A platform failing any gate is not Tier 1.
8. **Gate 8 (Shell Mutation Recovery)**:
   - Setup: a dirty tracked file, a partially staged file, an untracked non-ignored file, and a gitignored file.
   - Repeat in a non-Git directory.
   - Action: run shell commands that edit in place, delete, and create files. Edit-in-place examples: `sed -i`, a script writing via `open().write`, `>` redirect. Then roll back.
   - Verify:
     - changed non-ignored files match pre-step bytes, type, and mode;
     - the harness removes shell-created files;
     - the staged index stays untouched;
     - the harness reports the gitignored file as unprotected and does not restore it;
     - the harness blocks a command over budget unless approved;
     - approval appends `OVERRIDE_NO_SNAPSHOT`;
     - a user edit to the same path during the command yields a conflict, not an overwrite.

---

## 6.0 Normative References & Traceability

- **System Architecture**: [docs/devcode.md](devcode.md) (ATSE-1000-ARCH)
- **Codebase Understanding**: [docs/codebaseunderstanding.md](codebaseunderstanding.md) (ATSE-1002-CBU)
- **Reference Catalog**: [references/README.md](../references/README.md) (ATSE-1003-REF)
- **Future Scope**: [docs/futurescope.md](futurescope.md) (ATSE-1006-FUTURE)
- **Empirical Research Series**: [docs/research/](research/) (informative)
