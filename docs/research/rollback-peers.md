# Research Note: Rollback Peers (Pass 8)

DOCUMENT ID: DEVCODE-RES-008
REVISION: 0.1.1
SOURCES: references/cline, references/gemini-cli, references/kimi-code, references/qwen-code, references/codex, references/pi
RELATED: docs/prd.md FR-3, docs/devcode.md §5.1, TODO.md T1/T2

## Question

How do peer harnesses checkpoint and roll back? What should DevCode steal or reject against `ATSE-1001-PRD` FR-3? What feeds the shell write policy (T2)?

## Method and limits

- Labels: **code** (local clone), **prod data** (design doc, PR, issue), **guess**.
- Not checked: large-tree performance of shadow-repo `git add .`; submodules and symlink loops.

## Peer Findings

### 1. Cline

- **Locations**: `sdk/packages/core/src/session/checkpoint-restore.ts`, `checkpoint-diff.ts`; `apps/vscode/src/core/controller/checkpoints/checkpointRestore.ts`; `docs/core-workflows/checkpoints.mdx`.
- **Mechanism**: VS Code commits snapshots to a per-task shadow Git repo after each tool use. SDK `beginWorktreeRestoreTransaction(cwd)` runs `git stash push --include-untracked`, points private ref `refs/cline/restore-transactions/<uuid>` at `refs/stash`, drops `stash@{0}`. Commit deletes the ref. Rollback runs `git reset --hard HEAD`, `git clean -fd`, `git stash apply --index <privateRef>`.
- **Verdict**: violates FR-3.3 and FR-3.4: `git clean -fd` and `reset --hard` delete user files added outside the stash.

### 2. Gemini CLI

- **Locations**: `packages/core/src/services/gitService.ts`, `packages/core/src/utils/checkpointUtils.ts`, `docs/cli/checkpointing.md`.
- **Mechanism**: shadow repo under `~/.gemini/history/<project_hash>` with `GIT_DIR` there and `GIT_WORK_TREE` at the project. Isolated `.gitconfig` and empty `.gitconfig_system_empty` via `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM` strip hooks, aliases and signing (`gpgsign = false`). Snapshot (`createFileSnapshot`): `repo.add('.')`, then `commit --no-verify` if dirty. Restore (`restoreProjectFromSnapshot`): `git restore --source <hash> .`, then `clean -fd`.
- **Verdict**: violates FR-3.1 and FR-3.3: whole-tree snapshot captures unrelated user edits; restore and clean overwrite or delete them.

### 3. Kimi Code

- **Locations**: `packages/agent-core-v2/src/agent/undo/undoService.ts`, `turnUndo.ts`, `agent/contextMemory/conversationUndoParticipants.ts`.
- **Mechanism**: in-memory conversation and wire-record undo (`cutTurnUndo`, `isUndoAnchorOrigin`). Participant registry (`IAgentConversationUndoParticipantRegistry`) calls `reconcileAfterUndo()`. No filesystem snapshot.
- **Verdict**: violates FR-3.1–3.4: history rewinds while disk changes stay (split-brain).

### 4. Qwen Code

- **Locations**: `packages/core/src/managed-runtime/managed-harness-checkpoint.ts`, `original-receipt-checkpoint.ts`; `packages/cli/src/serve/daemon-git-worktree-guard.ts`.
- **Mechanism**: journal checkpoint `HarnessCheckpointV1` (sequence numbers, action receipts, SHA-256 event digests) for durable execution. Worktree guard parses shell lexically: `stripHeredocBodies` removes `<<[-]WORD ... WORD` bodies before splitting; `cd` is tracked across compound commands to stop worktree escapes.
- **Verdict**: event receipts only; no file rollback.

### 5. Codex `git-utils`

- **Locations**: `codex-rs/git-utils/src/baseline.rs`, `apply.rs`, `operations.rs`.
- **Mechanism**: `gix` in-memory baseline computes `GitBaselineDiff` and `GitBaselineChangeStatus` without touching the user repo. `apply.rs` runs `git apply --3way`; preflight uses `git apply --check` to report affected, skipped and conflicting paths. Revert (`req.revert`) calls `stage_paths(&git_root, &req.diff)` before `git apply --3way -R`.
- **Verdict**: violates FR-3.3: revert mutates the user's index.

### 6. Pi `git-checkpoint.ts`

- **Locations**: `packages/coding-agent/examples/extensions/git-checkpoint.ts`.
- **Mechanism**: hooks `turn_start` and `session_before_fork`. On `turn_start`, `git stash create` and record the hash per turn; on fork or restore, `git stash apply <ref>`; on `agent_settled`, clear the map.
- **Verdict**: violates FR-3.1–3.4: no untracked files; apply conflicts with concurrent edits; needs git.

## Steal / Reject Summary vs FR-3

| Peer | Mechanism | Steal | Reject |
| :--- | :--- | :--- | :--- |
| **cline** | Shadow git repo + stash transaction guard | Transaction guard before destructive restore (private ref safety net) | `git clean -fd` and `reset --hard` (destroys untracked & dirty user files) |
| **gemini-cli** | Shadow repo with isolated gitconfig; `add .` | Isolated `.gitconfig` and empty system config (`GIT_CONFIG_*`) | Monolithic `git add .`, whole-repo `git restore .` + `git clean -fd` |
| **kimi-code** | Wire-protocol / memory turn undo | Participant lifecycle hook registry (`reconcileAfterUndo`) | Memory-only undo without workspace/file rollback (split-brain) |
| **qwen-code** | Journal receipt sequences + worktree guard | Lexical `stripHeredocBodies` and cwd tracking for shell commands | Protocol-only receipts without file byte capture |
| **codex** | `gix` baseline + `git apply --3way` | Dry-run preflight validation prior to applying changes; `gix` usage | `stage_paths` (mutating staged index during revert) |
| **pi** | `git stash create` turn extension | Hook event lifecycle (`turn_start` pre-step capture trigger) | `git stash create` (omits untracked files; conflicts on apply) |

## Architecture Input Feeding T2 (Shell Write Policy)

PRD FR-3.2: "Capture subprocess writes too, or block commands whose mutations cannot be captured."

### The Problem

Linux can intercept or sandbox writes (`ptrace`, `fanotify`, `overlayfs`, `bwrap`). macOS and Windows (Tier 1, FR-6.1) have no unprivileged filesystem redirection or namespace sandbox (arch §6.1–6.2). Build and test commands (`cargo build`, `npm test`, `pytest`, `go build`, `tsc`) write to `target/`, `node_modules/`, `__pycache__/` and temp paths outside harness tools. Blocking them all makes the harness unusable there.

### Lessons from Peers for T2

1. **Tool edits vs subprocesses**: file tools (`write_file`, `edit_file`, `replace_lines`) MUST capture pre-step bytes, permissions and hashes before writing (FR-3.1). Shell commands cannot, because target paths are unknown in advance.
2. **Lexical guarding** (Qwen Code PR #9417, worktree guard): `stripHeredocBodies` and separator parsing stop redirection (`>`, `>>`) into protected areas such as `.devcode/`.
3. **Workspace bounds**: allow build commands to write artifacts and temp paths inside working-directory bounds; record touched paths with post-command change detection instead of blocking.
