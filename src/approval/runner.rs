use crate::approval::lexical::{check_shell_command, CommandCheck};
use crate::approval::prompt::ApprovalPrompt;
use crate::discipline::{added_dependencies, is_dependency_manifest, prompt_dependency_addition};
use crate::gate::tool_log::{ToolLog, UNREADABLE_MANIFEST};
use crate::guard::path::check_write_path;
use crate::guard::process::{run_command, RunResult, DEFAULT_OUT_CAP};
use crate::guard::GuardError;
use crate::manifest::record::{capture, save_manifest, FileType, PathRecord, StepManifest};
use crate::manifest::snapshot::{
    reconcile, snapshot_after_command, snapshot_guard_set, FileFingerprint, GuardSetSnapshot,
    ReconcileResult,
};
use crate::manifest::ManifestError;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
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
    let Some((first, rest)) = parts.split_first() else {
        return true;
    };
    // The whole word: a path such as `./cat` can name a workspace script.
    match *first {
        "ls" | "cat" | "grep" | "head" | "tail" | "wc" | "pwd" | "echo" => true,
        // These options run a program.
        "rg" => !rest
            .iter()
            .any(|w| matches!(w.split('=').next(), Some("--pre" | "--hostname-bin"))),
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
    let sandbox = crate::SandboxConfig {
        timeout_seconds: timeout_secs,
        ..Default::default()
    };
    execute_configured_command(
        root, cmd_str, session_id, step_id, &sandbox, prompt, tool_log, None,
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
        return Ok(finish_command(cmd_str, &res, None, now_ms(), tool_log));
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
            let ts_pre = now_ms();
            let lock =
                crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
            let before = snapshot_dependency_manifests(root, &unprotected_paths);
            let mut step = StepManifest {
                session_id: session_id.to_string(),
                step_id,
                timestamp: ts_pre,
                pre_state: Vec::new(),
                post_state: Some(Vec::new()),
                rollback: Some("unavailable".to_string()),
                unprotected: Vec::new(),
            };
            save_manifest(root, &step).map_err(ExecutionError::Manifest)?;
            drop(lock);

            let res = run_command(command, timeout, DEFAULT_OUT_CAP, cancel)
                .map_err(ExecutionError::Process)?;
            let ts = now_ms();
            tool_log.record_command_file_change("<OVERRIDE_NO_SNAPSHOT>", ts);
            let mut manifests = crate::manifest::snapshot::list_guard_set_paths(root)
                .unwrap_or_else(|_| unprotected_paths.clone());
            manifests.retain(|path| {
                // A manifest that was already unreadable, and still is, is not an addition.
                is_dependency_manifest(path)
                    && (before.files.contains_key(path)
                        || !unprotected_paths.contains(path)
                        || fs::read(root.join(path)).is_ok())
            });
            let additions = dependency_additions(root, &before, manifests.iter(), tool_log);
            if !additions.is_empty() {
                // The gate finds a refused addition through the records of the session.
                let readable = additions.iter().filter(|a| !a.unreadable());
                let names = readable.map(|a| Path::new(&a.name));
                step.pre_state = names.map(|p| snapshot_record(&before, p)).collect();
                let _lock =
                    crate::manifest::StateLock::shared(root).map_err(ExecutionError::Manifest)?;
                save_manifest(root, &step).map_err(ExecutionError::Manifest)?;
            }
            let approval = approve_additions(&additions, Some(prompt), tool_log, ts);
            let output = finish_command(cmd_str, &res, None, ts, tool_log);
            return with_approval(output, approval);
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
    let ts = now_ms();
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

    let approval =
        approve_dependency_additions(root, &snap_before, &rec, Some(prompt), tool_log, ts);
    let output = finish_command(cmd_str, &res, Some(rec), ts, tool_log);
    with_approval(output, approval)
}

/// The command ran, so a refused dependency still reports what it printed and how it ended.
fn with_approval(
    output: CommandOutput,
    approval: Result<(), String>,
) -> Result<CommandOutput, ExecutionError> {
    match approval {
        Ok(()) => Ok(output),
        Err(reason) => Err(ExecutionError::Rejected(format!(
            "{reason}\n{}\nexit code: {:?}; timed out: {}",
            output.stdout_stderr, output.exit_code, output.timed_out
        ))),
    }
}

/// Stores only the dependency manifests, so that a command without a snapshot still gets the
/// dependency check. A manifest that cannot be stored is left out.
fn snapshot_dependency_manifests(root: &Path, paths: &[PathBuf]) -> GuardSetSnapshot {
    let mut snapshot = GuardSetSnapshot::default();
    for path in paths.iter().filter(|path| is_dependency_manifest(path)) {
        let stored = fs::read(root.join(path))
            .ok()
            .and_then(|bytes| Some((bytes.len(), crate::manifest::store_blob(root, &bytes).ok()?)));
        if let Some((size, hash)) = stored {
            let fingerprint = FileFingerprint {
                file_type: FileType::File,
                size: size as u64,
                mtime_ns: 0,
                ctime_ns: 0,
                inode: 0,
                mode: 0,
                sha256: Some(hash),
                symlink_target: None,
            };
            snapshot.files.insert(path.clone(), fingerprint);
        }
    }
    snapshot
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn finish_command(
    cmd_str: &str,
    res: &RunResult,
    reconciled: Option<ReconcileResult>,
    ts: u64,
    tool_log: &mut ToolLog,
) -> CommandOutput {
    let exit_code = if res.timed_out { None } else { res.exit_code };
    tool_log.record_command(cmd_str, exit_code, ts);
    let mut stdout_stderr = res.output_text();
    if let Some(note) = reconciled.as_ref().and_then(|rec| rec.unprotected_note()) {
        stdout_stderr.push_str(&format!("\n{note}"));
    }
    CommandOutput {
        stdout_stderr,
        exit_code: res.exit_code,
        timed_out: res.timed_out,
        reconciled,
    }
}

/// A manifest that gained dependency entries, with its text before and after the change.
pub(crate) struct DependencyAddition {
    pub(crate) name: String,
    /// Only `UNREADABLE_MANIFEST` when the manifest could not be read.
    pub(crate) added: Vec<String>,
    pub(crate) old: String,
    pub(crate) new: String,
}

impl DependencyAddition {
    pub(crate) fn unapproved(&self, tool_log: &ToolLog) -> bool {
        self.added.iter().any(|dep| {
            let key = (self.name.clone(), dep.clone());
            tool_log.unapproved_dependencies.contains(&key)
        })
    }

    fn unreadable(&self) -> bool {
        self.added.iter().any(|dep| dep == UNREADABLE_MANIFEST)
    }
}

/// A command can add dependencies without the edit tools (`cargo add`, `npm install`). Asks once for
/// the same justification as an edit; without a prompt, the addition is refused. A refused addition stays in the workspace, and the gate blocks
/// completion until it is gone: an automatic undo would also revert the command's other changes.
pub(crate) fn approve_dependency_additions<R: BufRead, W: Write>(
    root: &Path,
    snap_before: &GuardSetSnapshot,
    rec: &ReconcileResult,
    prompt: Option<&mut ApprovalPrompt<R, W>>,
    tool_log: &mut ToolLog,
    ts: u64,
) -> Result<(), String> {
    let present = |p: &&PathBuf| root.join(p).symlink_metadata().is_ok();
    let unprotected = rec.unprotected.iter().filter(present);
    let changed = rec.created.iter().chain(&rec.modified).chain(unprotected);
    let additions = dependency_additions(root, snap_before, changed, tool_log);
    let undo = if additions.iter().any(|addition| {
        let mut unprotected = rec.unprotected.iter();
        unprotected.any(|path| crate::platform::slashed(path) == addition.name)
    }) {
        "remove the entry, because rollback does not cover every listed file"
    } else {
        "`devcode rollback` undoes the run"
    };
    approve_additions(&additions, prompt, tool_log, ts)
        .map_err(|reason| format!("{reason}; {undo}"))
}

/// The entries that the `changed` manifests gained since `snap_before` and that nobody approved yet.
pub(crate) fn dependency_additions<'a>(
    root: &Path,
    snap_before: &GuardSetSnapshot,
    changed: impl Iterator<Item = &'a PathBuf>,
    tool_log: &mut ToolLog,
) -> Vec<DependencyAddition> {
    let mut additions = Vec::new();
    for path in changed {
        // Installed and vendored packages carry manifests of their own.
        let installed = |c: Component| {
            ["node_modules", "vendor", "target"]
                .iter()
                .any(|dir| c.as_os_str() == *dir)
        };
        if !is_dependency_manifest(path) || path.components().any(installed) {
            continue;
        }
        let name = crate::platform::slashed(path);
        // A new manifest has no old version. An unreadable one counts as empty, which asks
        // rather than allows.
        let old = snap_before
            .files
            .get(path)
            .and_then(|f| f.sha256.as_deref())
            .and_then(|hash| crate::manifest::read_blob(root, hash).ok())
            .unwrap_or_default();
        let old = String::from_utf8_lossy(&old).into_owned();
        let (new, added) = match fs::read(root.join(path)) {
            Ok(new) => {
                let new = String::from_utf8_lossy(&new).into_owned();
                let unread = (name.clone(), UNREADABLE_MANIFEST.to_string());
                tool_log.unapproved_dependencies.remove(&unread);
                let mut added = added_dependencies(path, &old, &new);
                added.retain(|dep| {
                    let key = (name.clone(), dep.clone());
                    !tool_log.approved_dependencies.contains(&key)
                });
                (new, added)
            }
            Err(_) => (String::new(), vec![UNREADABLE_MANIFEST.to_string()]),
        };
        if !added.is_empty() {
            additions.push(DependencyAddition {
                name,
                added,
                old,
                new,
            });
        }
    }
    additions
}

pub(crate) fn approve_additions<R: BufRead, W: Write>(
    additions: &[DependencyAddition],
    prompt: Option<&mut ApprovalPrompt<R, W>>,
    tool_log: &mut ToolLog,
    ts: u64,
) -> Result<(), String> {
    // Nobody can approve what cannot be read.
    let readable = additions.iter().filter(|a| !a.unreadable());
    let names: Vec<&str> = readable.map(|a| a.name.as_str()).collect();
    let answer = prompt.filter(|_| !names.is_empty()).map(|prompt| {
        prompt_dependency_addition(
            &names.join("', '"),
            &mut prompt.reader,
            &mut prompt.writer,
            prompt.is_tty,
        )
    });
    // An unreadable answer is not an approval.
    let justification = match answer {
        Some(Ok(answer)) => answer,
        _ => None,
    };
    let mut listed = Vec::new();
    for addition in additions {
        let (name, added) = (&addition.name, &addition.added);
        match &justification {
            Some(justification) if !addition.unreadable() => {
                tool_log.record_dependency_justification(name, added, justification, ts);
            }
            _ => {
                listed.push(format!("'{name}' ({})", added.join(", ")));
                let keys = added.iter().map(|dep| (name.clone(), dep.clone()));
                tool_log.unapproved_dependencies.extend(keys);
            }
        }
    }
    if listed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "dependency addition to {} not approved. The command ran and its changes were kept",
        listed.join(", ")
    ))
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
            unprotected: Vec::new(),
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
/// An unprotected change is saved too, so that rollback can name it.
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
    // The gate must see these changes, but their earlier content, if any, is unknown.
    let unknown_before: HashSet<&PathBuf> = rec
        .unprotected
        .iter()
        .filter(|p| snap_after.files.contains_key(*p))
        .collect();
    let changed: Vec<&PathBuf> = rec
        .created
        .iter()
        .chain(&rec.modified)
        .chain(&rec.deleted)
        .chain(unknown_before.iter().copied())
        .collect();
    if changed.is_empty() && rec.unprotected.is_empty() {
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
    let records = |snapshot: &GuardSetSnapshot| -> Vec<PathRecord> {
        changed
            .iter()
            .map(|p| snapshot_record(snapshot, p))
            .collect()
    };
    let mut pre_state = records(snap_before);
    for record in &mut pre_state {
        if unknown_before.contains(&record.path) {
            record.exists = true;
            record.file_type = Some(FileType::File);
        }
    }
    save_manifest(
        root,
        &StepManifest {
            session_id: session_id.to_string(),
            step_id,
            timestamp: ts,
            pre_state,
            post_state: Some(records(snap_after)),
            rollback: None,
            unprotected: rec.unprotected.clone(),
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

    if old_content == new_content && full_path.exists() {
        return Ok(true);
    }

    let canonical_root = root.canonicalize().map_err(ExecutionError::Io)?;
    let relative = full_path
        .strip_prefix(&canonical_root)
        .map_err(|e| ExecutionError::Denied(e.to_string()))?;
    let captured =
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

    if let Err(error) = crate::manifest::record::record_post(root, session_id, step_id) {
        // Without a post-state, the record would block later steps and rollback.
        let existed = captured.pre_state.iter().any(|record| record.exists);
        let old = existed.then_some(old_content.as_str());
        if undo_edit(root, relative, &full_path, old, new_content).is_err() {
            return Err(ExecutionError::Manifest(error));
        }
        discard_manifest(root, session_id, step_id)?;
        return Err(ExecutionError::Io(std::io::Error::other(format!(
            "edit undone because its record could not be saved: {error}"
        ))));
    }

    let ts = now_ms();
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

/// Restores the content from before an edit; `None` means that the edit created the file.
fn undo_edit(
    root: &Path,
    relative: &Path,
    full_path: &Path,
    old_content: Option<&str>,
    new_content: &str,
) -> std::io::Result<()> {
    if fs::read(full_path)? != new_content.as_bytes() {
        return Err(std::io::Error::other("file changed after the edit"));
    }
    match old_content {
        Some(old) => crate::guard::write_workspace_file(root, relative, old.as_bytes(), None),
        None => fs::remove_file(full_path),
    }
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
