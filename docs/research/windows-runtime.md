# Research Note: Windows Runtime Pitfalls & Architecture (Pass 9)

DOCUMENT ID: DEVCODE-RES-009
REVISION: 0.1.1
SOURCES: references/codex/codex-rs/windows-sandbox-rs, references/pi/packages/coding-agent (issue #7547, paths.ts), references/kimi-code (packages/agent-core-v2/src/_base/text/encoding.ts)
RELATED: docs/devcode.md §6.2, §6.4, docs/prd.md FR-6.1, TODO.md T6

## Question

What does native Windows 11 (x86_64) as a Tier 1 target need, without elevation and without overstated security claims? What to steal or reject from Codex `windows-sandbox-rs`, Pi path normalization (#7547) and Kimi Code BOM/EOL handling?

## Method and limits

- Labels: **code** (local peer clone), **prod data** (GitHub issues, changelogs).
- Files read: `windows-sandbox-rs`; `references/pi/packages/coding-agent/src/utils/paths.ts` and changelog #7547; Kimi `encoding.ts`, `fileEditService.ts`.

## Peer Findings

### 1. Codex `windows-sandbox-rs`

- **Architecture**: AppContainer tokens, capability SIDs, desktop isolation (`desktop.rs`), ACLs (`acl.rs`, `deny_read_acl.rs`). Setup binary needs `requireAdministrator` (`codex-windows-sandbox-setup.manifest`) plus the `windows-sandbox-service` background service. Process trees end via Job Objects (`job_object.rs`).
- **Reject**: elevated setup and AppContainer. DevCode runs without elevation (`FR-6.2`, arch §6.3); UAC or service registration breaks the one-line install.
- **Steal**: unprivileged Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK` via `SetInformationJobObject`. Closing the handle kills all `run_command` descendants on timeout or abort (NFR-8).

### 2. Pi Issue #7547 (`paths.ts`)

- **The Problem**: under Git Bash, MSYS2, Cygwin or WSL, models emit `/c/...`, `/mnt/c/...` or `/cygdrive/c/...`. Win32 APIs read `/c` as `C:\c\...`: false `ENOENT` or unintended traversal.
- **Pi's Solution (`normalizeWindowsShellPath`)**: match `/^/(?:mnt/|cygdrive/)?([a-z])(?:/(.*))?$/i` and rewrite to `C:\path\...`.
- **Steal**: normalize shell drive paths to drive letters before `realpath` and allowlist checks.

### 3. Kimi Code (BOM, EOL & Encoding)

- **The Problem**: Windows tools write UTF-8 BOM (`0xEF, 0xBB, 0xBF`), UTF-16 LE (`0xFF, 0xFE`) or UTF-16 BE (`0xFE, 0xFF`). Naive tools treat UTF-16 as binary (NUL bytes), strip the BOM on edit, or rewrite CRLF as LF (whole-file diffs).
- **Kimi Code Solution**: `encoding.ts` checks `UTF8_BOM`, `UTF16LE_BOM`, `UTF16BE_BOM`; transcodes UTF-16 to UTF-8 for the model with `preserveBOM: true`; restores the BOM on write; keeps per-file line endings.
- **Steal**: step manifests (FR-3.1) store raw bytes without conversion; file tools keep the BOM and CRLF.

## Windows Path Pitfalls Summary

| Pitfall | Threat / Defect | DevCode Resolution |
| :--- | :--- | :--- |
| **8.3 Short Names** (`PROGRA~1`, `DEVCOD~1`) | Bypass string prefix filters (e.g. `.devcode/` denylist) | Resolve all paths using `GetFinalPathNameByHandle` to obtain canonical long paths before allowlist/denylist checks. |
| **Shell Drive Paths** (`/c/repo`) | Parsed by Windows as `C:\c\repo` -> false ENOENT or path escape | Normalize via `normalizeWindowsShellPath` (`/c/` -> `C:\`) prior to canonicalization. |
| **Reserved Names** (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`) | Win32 legacy device hangs or system errors | Reject any path segment matching Win32 reserved device names. |
| **Case Insensitivity** (`.DEVCODE/`, `src/App.ts`) | Denylist or allowlist mismatch on case variant | Compare platform-normalized lowercase/canonical paths for policy enforcement. |
| **Mandatory File Locks** (`ERROR_SHARING_VIOLATION`) | Subprocess holds file lock; rollback or replace crashes | Exponential backoff retry (up to 1.5s); report partial rollback per FR-3.5 rather than corrupting disk. |
| **Process Tree Orphans** | Subprocess spawns background daemons | Win32 Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` ensures atomic tree termination. |

## Architectural Feed into `devcode.md` §6.2

Arch §6.2 must mandate:
1. **Unprivileged Win32 Job Objects** for the process-tree watchdog.
2. **Path normalization**: `/c/` -> `C:\` translation, then `GetFinalPathNameByHandle` long-name resolution.
3. **BOM & EOL invariance**: raw bytes in manifests; file tools keep UTF-8/UTF-16 BOMs and CRLF.
4. **Reserved device rejection**: `CON`, `NUL`, etc. and device-namespace paths. The `\\?\` prefix is stripped during canonicalization, not rejected (arch §6.4.4).
