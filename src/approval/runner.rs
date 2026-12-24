use crate::approval::lexical::{check_shell_command, CommandCheck};
use crate::approval::prompt::ApprovalPrompt;
use crate::discipline::{
    has_dependency_addition, is_dependency_manifest, prompt_dependency_addition,
};
use crate::gate::tool_log::ToolLog;
use crate::guard::path::check_write_path;
use crate::guard::process::{run_command, DEFAULT_OUT_CAP};
use crate::guard::GuardError;
use crate::manifest::record::{capture, save_manifest, PathRecord, StepManifest};
use crate::manifest::snapshot::{
    reconcile, snapshot_after_command, snapshot_guard_set, GuardSetSnapshot, ReconcileResult,
};
use crate::manifest::ManifestError;
use std::fmt;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub stdout_stderr: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub reconciled: Option<ReconcileResult>,
}

#[derive(Debug)]
pub enum ExecutionError {
    ScopeRequired,
    Denied(String),
    Rejected(String),
    Snapshot(ManifestError),
    Process(GuardError),
    Manifest(ManifestError),
    Io(std::io::Error),
    Recovery { path: PathBuf, reason: String },
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecutionError::ScopeRequired => write!(f, "declare_scope must be called before editing"),
            ExecutionError::Denied(reason) => write!(f, "command denied: {}", reason),
            ExecutionError::Rejected(reason) => write!(f, "command rejected: {}", reason),
            ExecutionError::Snapshot(err) => write!(f, "snapshot error: {}", err),
            ExecutionError::Process(err) => write!(f, "process execution error: {}", err),
            ExecutionError::Manifest(err) => write!(f, "manifest error: {}", err),
            ExecutionError::Io(err) => write!(f, "I/O error: {}", err),
            ExecutionError::Recovery { path, reason } => write!(
                f,
                "{reason}; pre-command recovery snapshot retained at {} (file contents are in DevCode's state blobs)",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ExecutionError {}

/// Returns true if `cmd` is purely in the read-only allowlist with no redirections.
pub fn is_read_only_command(cmd: &str) -> bool {
    let stripped = crate::approval::lexical::strip_heredocs(cmd);
    if stripped.contains('>') {
        return false;
    }
    let parts: Vec<&str> = stripped.split_whitespace().collect();
    if parts.is_empty() {
        return true;
    }
    let first = Path::new(parts[0])
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(parts[0]);
    match first {
        "ls" | "cat" | "rg" | "grep" | "find" | "head" | "tail" => true,
        "git" => {
            if let Some(sub) = parts.iter().skip(1).find(|w| !w.starts_with('-')) {
                matches!(*sub, "status" | "diff" | "log" | "show" | "branch")
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Strict read-only check safe for skipping guard-set snapshots.
/// Rejects shell chaining, redirection, command substitution, and mutating flags.
fn is_strictly_read_only_command(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().any(|c| {
        matches!(
            c,
            ';' | '&' | '|' | '`' | '$' | '(' | ')' | '>' | '<' | '\n' | '\r' | '\'' | '"' | '\\'
        )
    }) {
        // Quotes and backslashes can hide mutating flags from the whitespace tokenizer.
        return false;
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    let Some((first_raw, rest)) = parts.split_first() else {
        return true;
    };
    let first = Path::new(first_raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first_raw);
    match first {
        "ls" | "cat" | "grep" | "head" | "tail" | "wc" | "pwd" | "echo" => true,
        "rg" => !rest
            .iter()
            .any(|w| *w == "--pre" || w.starts_with("--pre=")),
        "find" => !rest.iter().any(|w| {
            matches!(
                *w,
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
                    | "-fls"
            )
        }),
        "git" => {
            // Disallow config/dir overrides that could execute arbitrary pagers, hooks, or escape root.
            if rest.iter().any(|w| {
                matches!(
                    *w,
                    "-c" | "-C" | "--config-env" | "--exec-path" | "--git-dir" | "--work-tree"
                ) || w.starts_with("-c")
                    || w.starts_with("-C")
                    || w.starts_with("--config-env=")
                    || w.starts_with("--exec-path=")
                    || w.starts_with("--git-dir=")
                    || w.starts_with("--work-tree=")
                    || *w == "--output"
                    || w.starts_with("--output=")
                    || matches!(*w, "--ext-diff" | "--textconv")
            }) {
                return false;
            }
            let Some(sub) = rest.iter().find(|w| !w.starts_with('-')) else {
                return false;
            };
            match *sub {
                "status" | "diff" | "log" | "show" => true,
                "branch" => {
                    let after_sub = rest.iter().skip_while(|w| **w != *sub).skip(1);
                    after_sub.into_iter().all(|w| {
                        matches!(
                            *w,
                            "-a" | "--all"
                                | "-r"
                                | "--remotes"
                                | "-v"
                                | "-vv"
                                | "--verbose"
                                | "--list"
                                | "--show-current"
                        )
                    })
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Only budget overruns and unreadable files may be overridden without rollback protection
/// (ARCH §6.4.5). Storage and workspace-walk failures always fail closed.
fn snapshot_override_eligible(err: &ManifestError) -> bool {
    matches!(
        err,
        ManifestError::BudgetExceeded(_) | ManifestError::UnreadableFile { .. }
    )
}

/// Executes a shell command guarded by lexical analysis, snapshot checkpointing,
/// and post-command reconciliation.
pub fn execute_guarded_command<R: BufRead, W: Write>(
    root: &Path,
    cmd_str: &str,
    session_id: &str,
    step_id: usize,
    timeout_secs: u64,
    prompt: &mut ApprovalPrompt<R, W>,
    tool_log: &mut ToolLog,
) -> Result<CommandOutput, ExecutionError> {
    execute_guarded_command_cancellable(
        root,
        cmd_str,
        session_id,
        step_id,
        timeout_secs,
        prompt,
        tool_log,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_guarded_command_cancellable<R: BufRead, W: Write>(
    root: &Path,
    cmd_str: &str,
    session_id: &str,
    step_id: usize,
    timeout_secs: u64,
    prompt: &mut ApprovalPrompt<R, W>,
    tool_log: &mut ToolLog,
    cancel: Option<&crate::agent::CancelToken>,
) -> Result<CommandOutput, ExecutionError> {
    let sandbox = crate::SandboxConfig {
        timeout_seconds: timeout_secs,
        ..Default::default()
    };
    execute_configured_command(
        root, cmd_str, session_id, step_id, &sandbox, prompt, tool_log, cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_configured_command<R: BufRead, W: Write>(
    root: &Path,
    cmd_str: &str,
    session_id: &str,
    step_id: usize,
    sandbox: &crate::SandboxConfig,
    prompt: &mut ApprovalPrompt<R, W>,
    tool_log: &mut ToolLog,
    cancel: Option<&crate::agent::CancelToken>,
) -> Result<CommandOutput, ExecutionError> {
    crate::manifest::validate_session_id(session_id).map_err(ExecutionError::Manifest)?;
    let guard_set_paths: Vec<PathBuf> = ignore::WalkBuilder::new(root)
        .hidden(false)
        .build()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .collect();

    let check = check_shell_command(cmd_str, root, &guard_set_paths);
    match check {
        CommandCheck::Denied(reason) => return Err(ExecutionError::Denied(reason)),
        CommandCheck::Ask(reason) => {
            let approved = prompt
                .request_command(cmd_str, &reason)
                .map_err(ExecutionError::Io)?;
            if !approved {
                return Err(ExecutionError::Rejected(format!(
                    "Destructive command '{}' rejected: {}",
                    cmd_str, reason
                )));
            }
        }
        CommandCheck::Allowed => {}
    }

    let mut command = sandbox.command(root, "sh").map_err(ExecutionError::Io)?;
    command.args(["-c", cmd_str]);
    let timeout = Duration::from_secs(sandbox.timeout_seconds);
    if is_strictly_read_only_command(cmd_str) {
        let res = run_command(command, timeout, DEFAULT_OUT_CAP, cancel)
            .map_err(ExecutionError::Process)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        tool_log.record_command(
            cmd_str,
            if res.timed_out { None } else { res.exit_code },
            ts,
        );
        return Ok(CommandOutput {
            stdout_stderr: res.output_text(),
            exit_code: res.exit_code,
            timed_out: res.timed_out,
            reconciled: None,
        });
    }

    let before_lock = crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
    let snap_before = match snapshot_guard_set(root, None) {
        Ok(snap) => snap,
        Err(snap_err) => {
            drop(before_lock);
            if !snapshot_override_eligible(&snap_err) {
                return Err(ExecutionError::Snapshot(snap_err));
            }
            let unprotected_paths = match crate::manifest::snapshot::list_guard_set_paths(root) {
                Ok(paths) => paths,
                Err(_) => return Err(ExecutionError::Snapshot(snap_err)),
            };
            let reason = snap_err.to_string();
            let approved = prompt
                .request_snapshot_override(cmd_str, &reason)
                .map_err(ExecutionError::Io)?;
            if !approved {
                return Err(ExecutionError::Snapshot(snap_err));
            }
            crate::gate::audit::append_override_no_snapshot_audit(
                root,
                "user",
                cmd_str,
                &unprotected_paths,
                &reason,
            )
            .map_err(ExecutionError::Io)?;
            let ts_pre = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let lock =
                crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
            save_manifest(
                root,
                &StepManifest {
                    session_id: session_id.to_string(),
                    step_id,
                    timestamp: ts_pre,
                    pre_state: Vec::new(),
                    post_state: Some(Vec::new()),
                    rollback: Some("unavailable".to_string()),
                },
            )
            .map_err(ExecutionError::Manifest)?;
            drop(lock);

            let res = run_command(command, timeout, DEFAULT_OUT_CAP, cancel)
                .map_err(ExecutionError::Process)?;
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            tool_log.record_command_file_change("<OVERRIDE_NO_SNAPSHOT>", ts);
            tool_log.record_command(
                cmd_str,
                if res.timed_out { None } else { res.exit_code },
                ts,
            );
            return Ok(CommandOutput {
                stdout_stderr: res.output_text(),
                exit_code: res.exit_code,
                timed_out: res.timed_out,
                reconciled: None,
            });
        }
    };
    let recovery_dir = crate::state::dir(root).join("recovery").join(session_id);
    fs::create_dir_all(&recovery_dir).map_err(ExecutionError::Io)?;
    let recovery_path = recovery_dir.join(format!("{step_id}.json"));
    let mut recovery = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&recovery_path)
        .map_err(ExecutionError::Io)?;
    serde_json::to_writer(&mut recovery, &snap_before)
        .map_err(|e| ExecutionError::Io(std::io::Error::other(e)))?;
    recovery.sync_all().map_err(ExecutionError::Io)?;
    crate::conversation::sync_directory(&recovery_dir).map_err(ExecutionError::Io)?;
    drop(before_lock);

    let res = run_command(command, timeout, DEFAULT_OUT_CAP, cancel).map_err(|e| {
        ExecutionError::Recovery {
            path: recovery_path.clone(),
            reason: e.to_string(),
        }
    })?;

    let after_lock = crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let reconciled = snapshot_after_command(root, &snap_before).and_then(|snap_after| {
        let rec = reconcile(&snap_before, &snap_after);
        save_reconciled_changes(
            root,
            session_id,
            step_id,
            &snap_before,
            &snap_after,
            &rec,
            ts,
            tool_log,
        )?;
        Ok(rec)
    });
    let rec = match reconciled {
        Ok(rec) => rec,
        Err(e) => {
            return Err(save_unreconciled(
                root,
                session_id,
                step_id,
                ts,
                tool_log,
                &recovery_path,
                &e,
            ))
        }
    };
    fs::remove_file(&recovery_path).map_err(ExecutionError::Io)?;
    drop(after_lock);

    if let Err(reason) =
        approve_dependency_additions(root, &snap_before, &rec, prompt, tool_log, ts)
    {
        let undone = crate::manifest::rollback(root, session_id, Some(step_id))
            .map_err(ExecutionError::Manifest)
            .and_then(|_| discard_manifest(root, session_id, step_id));
        return Err(ExecutionError::Rejected(match undone {
            Ok(()) => format!("{reason}; the command's file changes were undone"),
            Err(e) => format!("{reason}; undoing the command's file changes failed: {e}"),
        }));
    }
    tool_log.record_command(
        cmd_str,
        if res.timed_out { None } else { res.exit_code },
        ts,
    );

    Ok(CommandOutput {
        stdout_stderr: res.output_text(),
        exit_code: res.exit_code,
        timed_out: res.timed_out,
        reconciled: Some(rec),
    })
}

/// A command can add dependencies without the edit tools (`cargo add`, `npm install`). Asks for the
/// same justification as an edit, for every manifest that gained one, and logs them all or none.
fn approve_dependency_additions<R: BufRead, W: Write>(
    root: &Path,
    snap_before: &GuardSetSnapshot,
    rec: &ReconcileResult,
    prompt: &mut ApprovalPrompt<R, W>,
    tool_log: &mut ToolLog,
    ts: u64,
) -> Result<(), String> {
    let mut justifications = Vec::new();
    for path in rec.created.iter().chain(&rec.modified) {
        // Installed packages carry manifests of their own.
        if !is_dependency_manifest(path)
            || path.components().any(|c| c.as_os_str() == "node_modules")
        {
            continue;
        }
        let name = path.to_string_lossy();
        // An unreadable old version counts as empty, which asks rather than allows.
        let old = snap_before
            .files
            .get(path)
            .and_then(|f| f.sha256.as_deref())
            .and_then(|hash| crate::manifest::read_blob(root, hash).ok())
            .unwrap_or_default();
        let new = fs::read(root.join(path)).map_err(|e| format!("cannot read '{name}': {e}"))?;
        if !has_dependency_addition(
            path,
            &String::from_utf8_lossy(&old),
            &String::from_utf8_lossy(&new),
        ) {
            continue;
        }
        let justification = prompt_dependency_addition(
            &name,
            &mut prompt.reader,
            &mut prompt.writer,
            prompt.is_tty,
        )
        .map_err(|e| format!("dependency addition to '{name}' not approved: {e}"))?
        .ok_or_else(|| format!("dependency addition to '{name}' not approved"))?;
        justifications.push((name.into_owned(), justification));
    }
    for (name, justification) in justifications {
        tool_log.record_dependency_justification(&name, &justification, ts);
    }
    Ok(())
}

/// Marks a step whose changes could not be recorded, so rollback refuses it instead of reporting
/// success. The pre-command snapshot stays available to `devcode recover`.
fn save_unreconciled(
    root: &Path,
    session_id: &str,
    step_id: usize,
    ts: u64,
    tool_log: &mut ToolLog,
    recovery_path: &Path,
    error: &ManifestError,
) -> ExecutionError {
    tool_log.record_command_file_change("<UNRECONCILED>", ts);
    let saved = save_manifest(
        root,
        &StepManifest {
            session_id: session_id.to_string(),
            step_id,
            timestamp: ts,
            pre_state: Vec::new(),
            post_state: Some(Vec::new()),
            rollback: Some("unavailable".to_string()),
        },
    );
    ExecutionError::Recovery {
        path: recovery_path.to_path_buf(),
        reason: match saved {
            Ok(()) => error.to_string(),
            Err(e) => format!("{error}; step record not saved: {e}"),
        },
    }
}

/// Shared by guarded commands and managed processes. Writes nothing when no path changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_reconciled_changes(
    root: &Path,
    session_id: &str,
    step_id: usize,
    snap_before: &GuardSetSnapshot,
    snap_after: &GuardSetSnapshot,
    rec: &ReconcileResult,
    ts: u64,
    tool_log: &mut ToolLog,
) -> Result<(), ManifestError> {
    let changed: Vec<&PathBuf> = rec
        .created
        .iter()
        .chain(&rec.modified)
        .chain(&rec.deleted)
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let artifacts = crate::gate::ArtifactFilter::new(root);
    for p in &changed {
        if artifacts.is_artifact(p) {
            tool_log.record_generated_artifact(&p.to_string_lossy(), ts);
        } else {
            tool_log.record_command_file_change(&p.to_string_lossy(), ts);
        }
    }
    let records = |snapshot: &GuardSetSnapshot| {
        changed
            .iter()
            .map(|p| snapshot_record(snapshot, p))
            .collect()
    };
    save_manifest(
        root,
        &StepManifest {
            session_id: session_id.to_string(),
            step_id,
            timestamp: ts,
            pre_state: records(snap_before),
            post_state: Some(records(snap_after)),
            rollback: None,
        },
    )
}

fn snapshot_record(snapshot: &GuardSetSnapshot, path: &Path) -> PathRecord {
    let fp = snapshot.files.get(path);
    PathRecord {
        path: path.to_path_buf(),
        exists: fp.is_some(),
        file_type: fp.map(|f| f.file_type),
        symlink_target: fp.and_then(|f| f.symlink_target.clone()),
        mode: fp.map(|f| f.mode),
        sha256: fp.and_then(|f| f.sha256.clone()),
        blob_ref: fp.and_then(|f| f.sha256.clone()),
    }
}

pub fn apply_guarded_file_edit<R: BufRead, W: Write>(
    root: &Path,
    rel_path: &Path,
    new_content: &str,
    session_id: &str,
    step_id: usize,
    prompt: &mut ApprovalPrompt<R, W>,
    tool_log: &mut ToolLog,
) -> Result<bool, ExecutionError> {
    let full_path = check_write_path(root, rel_path).map_err(ExecutionError::Process)?;

    let old_content = match fs::read_to_string(&full_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(ExecutionError::Io(e)),
    };

    if old_content == new_content {
        return Ok(true);
    }

    let canonical_root = root.canonicalize().map_err(ExecutionError::Io)?;
    let relative = full_path
        .strip_prefix(&canonical_root)
        .map_err(|e| ExecutionError::Denied(e.to_string()))?;
    capture(root, session_id, step_id, &[relative]).map_err(ExecutionError::Manifest)?;

    let approval = confirm_edit(
        root,
        rel_path,
        &full_path,
        &old_content,
        new_content,
        prompt,
    );
    if !matches!(approval, Ok(true)) {
        // Nothing was written: an incomplete record would block later steps and rollback.
        let discarded = discard_manifest(root, session_id, step_id);
        return approval.and_then(|approved| discarded.map(|()| approved));
    }

    if let Err(source) =
        crate::guard::write_workspace_file(root, relative, new_content.as_bytes(), None)
    {
        // The write replaces the file atomically, so the target kept its old bytes.
        discard_manifest(root, session_id, step_id)?;
        return Err(ExecutionError::Io(std::io::Error::new(
            source.kind(),
            format!("workspace write failed; file left unchanged: {source}"),
        )));
    }

    crate::manifest::record::record_post(root, session_id, step_id)
        .map_err(ExecutionError::Manifest)?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    tool_log.record_file_edit(&rel_path.to_string_lossy(), ts);

    Ok(true)
}

/// Asks for approval, then confirms that the file did not change while the prompt was open.
fn confirm_edit<R: BufRead, W: Write>(
    root: &Path,
    rel_path: &Path,
    full_path: &Path,
    old_content: &str,
    new_content: &str,
    prompt: &mut ApprovalPrompt<R, W>,
) -> Result<bool, ExecutionError> {
    let approved = prompt
        .request_edit(&rel_path.to_string_lossy(), old_content, new_content)
        .map_err(ExecutionError::Io)?;
    if !approved {
        return Ok(false);
    }

    let path_after_prompt = check_write_path(root, rel_path).map_err(ExecutionError::Process)?;
    let current_after_prompt = match fs::read_to_string(&path_after_prompt) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(ExecutionError::Io(e)),
    };
    if path_after_prompt != full_path || current_after_prompt != old_content {
        return Err(ExecutionError::Manifest(ManifestError::Conflict {
            path: rel_path.to_path_buf(),
            reason: "file changed externally during approval prompt".to_string(),
        }));
    }
    Ok(true)
}

/// Removes the record of a step that changed nothing.
fn discard_manifest(root: &Path, session_id: &str, step_id: usize) -> Result<(), ExecutionError> {
    let _lock = crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
    let path = crate::state::dir(root)
        .join("manifests")
        .join(session_id)
        .join(format!("{step_id}.json"));
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ExecutionError::Io(e)),
        _ => Ok(()),
    }
}
