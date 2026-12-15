use crate::approval::lexical::{check_shell_command, CommandCheck};
use crate::approval::prompt::ApprovalPrompt;
use crate::gate::tool_log::ToolLog;
use crate::guard::path::check_write_path;
use crate::guard::process::{run_command, DEFAULT_OUT_CAP};
use crate::guard::GuardError;
use crate::manifest::record::{capture, record_path, save_manifest, PathRecord, StepManifest};
use crate::manifest::snapshot::{reconcile, snapshot_guard_set, GuardSetSnapshot, ReconcileResult};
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
    let guard_set_paths: Vec<PathBuf> = ignore::WalkBuilder::new(root)
        .hidden(false)
        .build()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .collect();

    // 2. Lexical check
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
    let before_lock = crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
    let snap_before = snapshot_guard_set(root, None).map_err(ExecutionError::Snapshot)?;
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
    fs::File::open(&recovery_dir)
        .and_then(|d| d.sync_all())
        .map_err(ExecutionError::Io)?;
    drop(before_lock);

    let timeout = Duration::from_secs(sandbox.timeout_seconds);
    let res = run_command(command, timeout, DEFAULT_OUT_CAP, cancel).map_err(|e| {
        ExecutionError::Recovery {
            path: recovery_path.clone(),
            reason: e.to_string(),
        }
    })?;

    let after_lock = crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
    let snap_after =
        snapshot_guard_set(root, Some(&snap_before)).map_err(|e| ExecutionError::Recovery {
            path: recovery_path.clone(),
            reason: e.to_string(),
        })?;
    let rec = reconcile(&snap_before, &snap_after);

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    save_reconciled_changes(
        root,
        session_id,
        step_id,
        &snap_before,
        &rec,
        ts,
        tool_log,
        &recovery_path,
    )?;
    fs::remove_file(&recovery_path).map_err(ExecutionError::Io)?;
    drop(after_lock);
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

/// Saves the step manifest for changes found by a post-run reconciliation.
/// Shared by guarded commands and managed processes. Writes nothing when no path changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_reconciled_changes(
    root: &Path,
    session_id: &str,
    step_id: usize,
    snap_before: &GuardSetSnapshot,
    rec: &ReconcileResult,
    ts: u64,
    tool_log: &mut ToolLog,
    recovery_path: &Path,
) -> Result<(), ExecutionError> {
    let has_mutations =
        !rec.created.is_empty() || !rec.modified.is_empty() || !rec.deleted.is_empty();
    if has_mutations {
        let mut pre_state = Vec::new();
        let mut post_state = Vec::new();

        for p in &rec.created {
            pre_state.push(PathRecord {
                path: p.clone(),
                exists: false,
                file_type: None,
                symlink_target: None,
                mode: None,
                sha256: None,
                blob_ref: None,
            });
            post_state.push(record_path(root, p).map_err(|e| ExecutionError::Recovery {
                path: recovery_path.to_path_buf(),
                reason: e.to_string(),
            })?);
            if crate::gate::is_generated_artifact(p) {
                tool_log.record_generated_artifact(&p.to_string_lossy(), ts);
            } else {
                tool_log.record_command_file_change(&p.to_string_lossy(), ts);
            }
        }

        for p in &rec.modified {
            let fp = snap_before.files.get(p);
            pre_state.push(PathRecord {
                path: p.clone(),
                exists: true,
                file_type: fp.map(|f| f.file_type),
                symlink_target: fp.and_then(|f| f.symlink_target.clone()),
                mode: fp.map(|f| f.mode),
                sha256: fp.and_then(|f| f.sha256.clone()),
                blob_ref: fp.and_then(|f| f.sha256.clone()),
            });
            post_state.push(record_path(root, p).map_err(|e| ExecutionError::Recovery {
                path: recovery_path.to_path_buf(),
                reason: e.to_string(),
            })?);
            if crate::gate::is_generated_artifact(p) {
                tool_log.record_generated_artifact(&p.to_string_lossy(), ts);
            } else {
                tool_log.record_command_file_change(&p.to_string_lossy(), ts);
            }
        }

        for p in &rec.deleted {
            let fp = snap_before.files.get(p);
            pre_state.push(PathRecord {
                path: p.clone(),
                exists: true,
                file_type: fp.map(|f| f.file_type),
                symlink_target: fp.and_then(|f| f.symlink_target.clone()),
                mode: fp.map(|f| f.mode),
                sha256: fp.and_then(|f| f.sha256.clone()),
                blob_ref: fp.and_then(|f| f.sha256.clone()),
            });
            post_state.push(PathRecord {
                path: p.clone(),
                exists: false,
                file_type: None,
                symlink_target: None,
                mode: None,
                sha256: None,
                blob_ref: None,
            });
            if crate::gate::is_generated_artifact(p) {
                tool_log.record_generated_artifact(&p.to_string_lossy(), ts);
            } else {
                tool_log.record_command_file_change(&p.to_string_lossy(), ts);
            }
        }

        let manifest = StepManifest {
            session_id: session_id.to_string(),
            step_id,
            timestamp: ts,
            pre_state,
            post_state: Some(post_state),
        };
        save_manifest(root, &manifest).map_err(|e| ExecutionError::Recovery {
            path: recovery_path.to_path_buf(),
            reason: e.to_string(),
        })?;
    }

    Ok(())
}

/// Applies a file edit guarded by boundary checks, unified diff approval,
/// and step-manifest capture.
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

    let approved = prompt
        .request_edit(&rel_path.to_string_lossy(), &old_content, new_content)
        .map_err(ExecutionError::Io)?;

    if !approved {
        let path = crate::state::dir(root)
            .join("manifests")
            .join(session_id)
            .join(format!("{}.json", step_id));
        fs::remove_file(path).map_err(ExecutionError::Io)?;
        return Ok(false);
    }

    if let Some(parent) = full_path.parent() {
        fs::create_dir_all(parent).map_err(ExecutionError::Io)?;
    }
    fs::write(&full_path, new_content.as_bytes()).map_err(ExecutionError::Io)?;

    // Record post-mutation state
    crate::manifest::record::record_post(root, session_id, step_id)
        .map_err(ExecutionError::Manifest)?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    tool_log.record_file_edit(&rel_path.to_string_lossy(), ts);

    Ok(true)
}
