# [ATSE-1006] Future Scope Definition: DevCode Harness

```
================================================================================
STANDARD       : ATSE-1000 (Automated Technical Software Engineering Standard Series)
DOCUMENT ID    : ATSE-1006-FUTURE
REVISION       : 0.1.3
STATUS         : Working definition (non-normative; TODO.md owns status)
AUTHOR         : DevCode Product Architecture Group
OWNS           : What future scope means, which items are explicitly in it,
                 which items are explicitly out, and how an item is admitted
SECTIONS       : 1 definition | 2 current boundary | 3 future register |
                 4 admission and promotion | 5 exclusions
RELATED DOCS   : [TODO.md](../TODO.md) §4, [docs/prd.md](prd.md),
                 [docs/devcode.md](devcode.md),
                 [docs/codebaseunderstanding.md](codebaseunderstanding.md)
================================================================================
```

---

## 1.0 Definition

Answer: future scope is deliberate deferral, not rejection and not current work.

Three distinct states:

| State | Meaning | Owner |
| :--- | :--- | :--- |
| **Current scope** | Committed for the present release line; may be landed, in progress, or open. | `TODO.md` §2 |
| **Future scope** | Deliberately deferred. Admissible later under §4. Not committed to a release. | This document (`F*` items) |
| **Out of scope** | Rejected. Not planned under this product definition. | This document §5.0 |

Rules:
- Future scope is explicit: every deferred item has an `F*` ID and one-line intent here.
- Future scope is not a backlog: an `F*` item has no status, no owner, and no acceptance test until promoted (§4.0).
- Current work never appears here. It stays in `TODO.md` §2.
- Rejected ideas never appear as `F*` items. They appear in §5.0.
- A research note may recommend an item; it never admits it.
- The specs remain normative. This document never overrides `ATSE-1001-PRD` or `ATSE-1000-ARCH`.

---

## 2.0 Current Boundary

Answer: the present release line is the macOS/Linux CLI and TUI with verified edits.

In current scope today:
- macOS and Linux targets; one self-contained Rust binary.
- Profiles `ask`, `plan`, `build`; `debug` and `security` are future (F2).
- One agent loop with provider adapters: OpenAI-compatible, Anthropic Messages, Gemini Code Assist.
- JIT retrieval only (Tier 1); Tier 2 is future (F6).
- Step Manifest rollback, gate classification, audit log, approvals, compaction, tasks, streaming.
- Path allowlist, environment stripping, process-group kill; opt-in OS write restrictions per MVP §M2.1.
- Prepared but unpublished installers; signed release channel is future (F4).
- Direct-prompt JSONL automation and idle external-editor integration (ARCH §7.7–§7.8; TODO DC-018/DC-015).

Not current scope, even when code exists:
- Peer parity gaps tracked as partial in `TODO.md` §2.2–§2.4.
- Windows behavior beyond the platform abstraction.
- Any `debug` or `security` profile execution.

---

## 3.0 Future Scope Register

Each deferred item cites its checklist and owner; promoted entries preserve their identifiers.

| ID | Deferred item | Checklist | Owner spec |
| :--- | :--- | :--- | :--- |
| **F1** | Windows 11 native: Job Object lifecycle, path canonicalization, PowerShell/cmd write policy, `.ps1` installer, native scanner availability. | A1 | ARCH §6.2, §6.4.4 |
| **F2** | `debug` and `security` profiles; `gitleaks`/`semgrep`/`osv-scanner` orchestration and remediation-diff application. | A2 | PRD FR-1.2, FR-5; CBU §5.0 |
| **F3** | Audit-log truncation anchors (user state dir, `refs/devcode/audit-tail`) and full Class A/C classifier depth. | A3 | ARCH §5.1–5.2 |
| **F4** | Signed release channel: published `install.sh`/`install.ps1`, checksums, minisign, release host, custom domain. | A4 | ARCH §6.3; PRD FR-6 |
| **F5** | Product name and claim names: GitHub repo, crate name, Cloudflare Pages project, domain. Working title stays `DevCode`. | A5 | ARCH §6.3 |
| **F6** | Tier 2 topological graph and Personalized PageRank, only after CBU §4.4 evidence. | A7 | CBU §4.2–4.4 |
| **F7** | Named agent-facing (ATE) and user-facing (ATSE) language packs beyond the current document standard. | A6 | ATSE-1000 series |
| **F8** | Seatbelt and bubblewrap promoted to MVP §M2.1. Landlock and broader isolation remain deferred. | DC-019 | ARCH §6.1, §6.4 |
| **F9** | Promoted to current scope on 2026-12-11 by user instruction; status owned by TODO DC-018. | DC-018 | ARCH §7.7; MVP §M4.3 |
| **F10** | Remaining peer-parity depth: themes, full syntax highlighting, shell mode, terminal protocols and controlled dogfood. Current editor/navigation/session surfaces live only in TODO §2.3/§2.5. | U13–U18, DC-015–DC-017 | ARCH §7.8; `TODO.md` §2.3 |
| **F11** | Account parity: device-code OAuth, non-Gemini OAuth and multi-account map. Keyring default tracked by DC-020. | P10a–P10d | `TODO.md` §2.2; RES-014 |
| **F12** | Controlled peer comparison. Deterministic task and failure timings tracked by DC-022. | DC-022, DC-023 | PRD NFR recipes |
| **F13** | Distribution breadth: Homebrew, winget, npm, source-build channel, beyond the one-line installer. | — | ARCH §6.3 |

Item notes:
- **F1 is the gate for F4's Windows asset**: do not claim Windows Tier 1 before Gate 7 passes natively.
- **F2 depends on F1 only for native scanner availability**; the profiles themselves can land on macOS/Linux first.
- **F4 depends on F5**: never publish an installer URL for a host or name DevCode does not control.
- **F6 is evidence-gated**, not schedule-gated (CBU §4.4).
- **F7 is optional**: the doc suite adopted ATSE-1000 now; language packs are a separate product surface.

---

## 4.0 Admission and Promotion

Answer: an item enters future scope by naming what would make it worth building; it becomes current scope only with a spec section, a task ID, and a test.

Admission criteria (all required to add an `F*` item):
1. **Evidence**: demand evidence (RES-010, RES-011) or named peer parity (codex, opencode, pi, gemini-cli).
2. **Boundary**: a one-line statement of what is deferred and what is not.
3. **Owner document**: the normative spec that would own the change.
4. **Acceptance shape**: the gate or benchmark that would prove it.
5. **No current-scope violation**: it does not require shipping future code before current gates pass.

Promotion criteria (all required to move `F*` to `TODO.md` §2):
1. Explicit user or maintainer decision to schedule it.
2. Normative text added to `ATSE-1001-PRD` and/or `ATSE-1000-ARCH` first.
3. A task ID and acceptance test path assigned.
4. Dependencies resolved or listed.
5. A rollback or disable path for the new surface.

Promotion record:
- Add one line to `TODO.md` §5.1: `F<n> promoted to <task ID> on <date>`.
- Remove the item from §3.0 or mark it `promoted`; do not keep two statuses.
- Never mark an `F*` item landed in this document.

---

## 5.0 Explicit Exclusions

Answer: these are out of scope, not deferred. They do not become `F*` items by demand alone.

1. **Multi-tenant cloud sandbox**: DevCode runs locally with developer privileges; it does not replace Docker or microVMs for untrusted code (ARCH §8.0).
2. **General-purpose chatbot**: every interaction maps to an engineering task and an actionable diff (ARCH §8.0).
3. **IDE replacement**: terminal-first; editor integration stays through file interfaces (ARCH §8.0).
4. **Persistent vector database or ingestion daemon**: rejected for startup cost; retrieval stays JIT-first (CBU §1.0).
5. **Custom AST taint engine**: rejected in favor of orchestrating proven scanners (CBU §5.0).
6. **Git index mutation or external Git enforcement**: rollback preserves the staged index; external Git operations stay outside the gate (PRD FR-3.3; ARCH §1.0).
7. **Tamper-proof harness state**: the guarantee is tamper-evident only; no claim of OS-level isolation where the platform lacks it (ARCH §5.2, §6.1).
8. **SLSA level claim without audit**: Sigstore/cosign attestations may ship, but no SLSA level is claimed until the pipeline is audited (ARCH §6.3; PRD FR-6.4).
9. **Hosted model service**: DevCode is a client harness; it does not serve models.
10. **Blanket file-extension or `docs/**` gate exemption**: classification is impact-based (ARCH §5.1).

---

## 6.0 Relation to Other Documents

- **Status and ordering**: `TODO.md` §2 for current work; `TODO.md` §4 for the deferred checklist.
- **Requirements**: `ATSE-1001-PRD` (FR, NFR, Gates).
- **Mechanisms**: `ATSE-1000-ARCH`.
- **Retrieval and scanners**: `ATSE-1002-CBU`.
- **Peer evidence and demand**: `docs/research/` (informative).
- **Research note IDs**: RES-001 through RES-018; continuation evidence in RES-018, remaining-task status in `TODO.md` §2.5.

---

## 7.0 Normative References & Traceability

- **Product Requirements**: [docs/prd.md](prd.md) (ATSE-1001-PRD)
- **System Architecture**: [docs/devcode.md](devcode.md) (ATSE-1000-ARCH)
- **Codebase Understanding**: [docs/codebaseunderstanding.md](codebaseunderstanding.md) (ATSE-1002-CBU)
- **Reference Catalog**: [references/README.md](../references/README.md) (ATSE-1003-REF)
- **Work Tracker**: [TODO.md](../TODO.md) (ATSE-1004-TODO)
