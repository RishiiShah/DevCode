//! H9k: Audited `OVERRIDE_NO_SNAPSHOT` regression tests (ARCH §6.4.5, PRD FR-3.2).

use devcode::approval::runner::execute_guarded_command;
use devcode::approval::{ApprovalPrompt, ExecutionError};
use devcode::gate::audit::{verify_audit_chain, AuditEntry};
use devcode::gate::tool_log::ToolKind;
use devcode::gate::{CheckStatus, ToolLog};
use devcode::manifest::record::{capture, load_manifest, record_post};
use devcode::manifest::rollback::rollback;
use devcode::manifest::snapshot::MAX_GUARD_SET_FILES;
use devcode::manifest::ManifestError;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn seed_over_budget(root: &std::path::Path) {
    fs::create_dir_all(root.join("many")).unwrap();
    for i in 0..=MAX_GUARD_SET_FILES {
        fs::write(root.join(format!("many/f_{i:04}.txt")), "x").unwrap();
    }
}

#[test]
fn h9k_non_interactive_denies_snapshot_override_even_with_auto_approve() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    let sink = Sink::default();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), sink, false, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch created_by_cmd.txt",
        "h9k-non-tty",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(matches!(res, Err(ExecutionError::Snapshot(_))));
    assert!(!dir.path().join("created_by_cmd.txt").exists());
}

#[test]
fn h9k_denied_interactive_override_blocks_command() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    let sink = Sink::default();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"n\n".to_vec()), sink, true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch should_not_exist.txt",
        "h9k-denied",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(matches!(res, Err(ExecutionError::Snapshot(_))));
    assert!(!dir.path().join("should_not_exist.txt").exists());
}

#[test]
fn h9k_approved_override_audits_marks_manifest_invalidates_and_blocks_rollback() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    let sink = Sink::default();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), sink, true, false);
    let mut log = ToolLog::new();
    // Simulate a passing test recorded prior to the unprotected command.
    log.record_command("echo test-ok", Some(0), 1);

    let out = execute_guarded_command(
        dir.path(),
        "echo ran_override > marker.txt",
        "h9k-approved",
        1,
        30,
        &mut prompt,
        &mut log,
    )
    .expect("explicitly approved snapshot override should run");
    assert_eq!(out.exit_code, Some(0));
    assert!(dir.path().join("marker.txt").exists());
    assert!(out.reconciled.is_none());

    // Audit chain contains OVERRIDE_NO_SNAPSHOT and lists the real unprotected guard-set paths.
    verify_audit_chain(dir.path()).unwrap();
    let audit_path = devcode::state::dir(dir.path()).join("audit.log");
    let raw = fs::read_to_string(audit_path).unwrap();
    let entry: AuditEntry = serde_json::from_str(raw.lines().last().unwrap()).unwrap();
    assert_eq!(entry.action, "OVERRIDE_NO_SNAPSHOT");
    assert!(
        !entry
            .files
            .iter()
            .any(|p| p.to_string_lossy().contains("<guard-set>")),
        "audit must not record a placeholder path: {:?}",
        entry.files
    );
    assert!(
        entry
            .files
            .iter()
            .any(|p| p == Path::new("many/f_0000.txt")),
        "audit must list actual unprotected paths: {:?}",
        &entry.files[..entry.files.len().min(4)]
    );
    assert!(
        entry
            .files
            .iter()
            .any(|p| p == Path::new("many/f_5000.txt")),
        "audit must list every guard-set path"
    );
    assert_eq!(entry.files.len(), MAX_GUARD_SET_FILES + 1);

    // Manifest records rollback: unavailable.
    let manifest = load_manifest(dir.path(), "h9k-approved", 1).unwrap();
    assert_eq!(manifest.rollback.as_deref(), Some("unavailable"));

    // Rollback across unprotected step must refuse.
    let rb = rollback(dir.path(), "h9k-approved", Some(1));
    assert!(rb.is_err());

    // Prior verification invalidated (command file change recorded after test timestamp 1).
    assert!(log
        .entries
        .iter()
        .any(|e| e.kind == ToolKind::CommandFileChange && e.timestamp >= 1));
    assert_eq!(
        log.check_status_for_command("echo test-ok"),
        CheckStatus::Stale
    );
}

#[test]
fn h9k_audit_write_failure_fails_closed_before_command() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    // Replace audit.log with a directory so appending fails.
    let audit_dir = devcode::state::dir(dir.path());
    fs::create_dir_all(audit_dir.join("audit.log")).unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch audit_fail_marker.txt",
        "h9k-audit-fail",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(res.is_err());
    assert!(!dir.path().join("audit_fail_marker.txt").exists());
}

#[test]
fn h9k_manifest_write_failure_fails_closed_before_command() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    let state = devcode::state::dir(dir.path());
    fs::create_dir_all(&state).unwrap();
    // Block manifest directory creation with a regular file.
    fs::write(state.join("manifests"), "block").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch manifest_fail_marker.txt",
        "h9k-manifest-fail",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(
        matches!(res, Err(ExecutionError::Manifest(_))),
        "manifest persistence failure must fail closed before command: {res:?}"
    );
    assert!(!dir.path().join("manifest_fail_marker.txt").exists());
    assert!(log.entries.is_empty());
}

#[test]
fn h9k_non_eligible_snapshot_failure_never_offers_override() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "content").unwrap();
    let state = devcode::state::dir(dir.path());
    fs::create_dir_all(&state).unwrap();
    // Storage failure (blobs path is a file) is not an override-eligible budget/unreadable error.
    fs::write(state.join("blobs"), "block").unwrap();
    let sink = Sink::default();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), sink.clone(), true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch should_not_run.txt",
        "h9k-storage-fail",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(
        matches!(
            res,
            Err(ExecutionError::Snapshot(ManifestError::Storage(_)))
        ),
        "storage failure must not be override-eligible: {res:?}"
    );
    assert!(!dir.path().join("should_not_run.txt").exists());
    assert!(log.entries.is_empty());
    let transcript = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(
        !transcript.contains("WITHOUT rollback protection"),
        "override prompt must not be offered for non-eligible failure: {transcript}"
    );
    assert!(!state.join("audit.log").exists());
}

#[cfg(unix)]
#[test]
fn h9k_unreadable_file_is_override_eligible_and_audited() {
    use std::os::unix::fs::PermissionsExt;
    // Root bypasses mode bits, so permission injection cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("secret.txt"), "content").unwrap();
    fs::set_permissions(
        dir.path().join("secret.txt"),
        fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "touch unreadable_override_marker.txt",
        "h9k-unreadable",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    // Restore permissions so the temp dir can always be cleaned up.
    let _ = fs::set_permissions(
        dir.path().join("secret.txt"),
        fs::Permissions::from_mode(0o600),
    );
    assert!(
        res.is_ok(),
        "unreadable file is an override-eligible failure: {res:?}"
    );
    assert!(dir.path().join("unreadable_override_marker.txt").exists());
    let audit_path = devcode::state::dir(dir.path()).join("audit.log");
    let raw = fs::read_to_string(audit_path).unwrap();
    let entry: AuditEntry = serde_json::from_str(raw.lines().last().unwrap()).unwrap();
    assert!(entry.files.iter().any(|p| p == Path::new("secret.txt")));
}

#[test]
fn h9k_override_is_per_command_and_ignores_session_edit_approval() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    let mut prompt =
        ApprovalPrompt::new(Cursor::new(b"y\nn\n".to_vec()), Sink::default(), true, true);
    prompt.always_approved = true;
    let mut log = ToolLog::new();
    let first = execute_guarded_command(
        dir.path(),
        "touch first_override.txt",
        "h9k-per-command",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(
        first.is_ok(),
        "first explicit approval should run: {first:?}"
    );
    assert!(dir.path().join("first_override.txt").exists());

    let second = execute_guarded_command(
        dir.path(),
        "touch second_override.txt",
        "h9k-per-command",
        2,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(
        matches!(second, Err(ExecutionError::Snapshot(_))),
        "prior approval must not authorize a later snapshot bypass: {second:?}"
    );
    assert!(!dir.path().join("second_override.txt").exists());
}

#[test]
fn h9k_destructive_command_approval_does_not_authorize_snapshot_bypass() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    // Only one answer is provided: it approves the destructive `rm`, not the snapshot override.
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, true);
    let mut log = ToolLog::new();
    let res = execute_guarded_command(
        dir.path(),
        "rm -f never_created.txt",
        "h9k-destructive",
        1,
        30,
        &mut prompt,
        &mut log,
    );
    assert!(
        matches!(res, Err(ExecutionError::Snapshot(_))),
        "destructive approval must not double as snapshot override: {res:?}"
    );
    assert!(log.entries.is_empty());
}

#[cfg(unix)]
#[test]
fn h9k_quoted_and_escaped_mutating_find_args_do_not_skip_snapshot() {
    for (idx, cmd) in [
        r#"find victim.txt "-exec" rm {} +"#,
        r"find victim.txt \-exec rm {} +",
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("victim.txt"), "keep\n").unwrap();
        let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Sink::default(), true, true);
        let mut log = ToolLog::new();
        let session = format!("h9k-quoted-find-{idx}");
        let out = execute_guarded_command(dir.path(), cmd, &session, 1, 30, &mut prompt, &mut log)
            .unwrap_or_else(|e| panic!("command `{cmd}` failed: {e}"));
        assert!(
            out.reconciled.is_some(),
            "quoted/escaped find mutation must be snapshotted: `{cmd}`"
        );
        assert!(!dir.path().join("victim.txt").exists());
        rollback(dir.path(), &session, None).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("victim.txt")).unwrap(),
            "keep\n",
            "rollback must restore victim deleted by `{cmd}`"
        );
    }
}

#[test]
fn h9k_rollback_refuses_crossing_unprotected_step_without_partial_restore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let session = "h9k-crossing";
    fs::write(root.join("a.txt"), "pre1\n").unwrap();
    capture(root, session, 1, &[Path::new("a.txt")]).unwrap();
    fs::write(root.join("a.txt"), "post1\n").unwrap();
    record_post(root, session, 1).unwrap();

    // Seed over-budget files after step 1 so step 2 runs via an approved override.
    seed_over_budget(root);
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, true);
    let mut log = ToolLog::new();
    execute_guarded_command(
        root,
        "python3 -c 'from pathlib import Path; Path(\"a.txt\").write_bytes(b\"override\\n\")'",
        session,
        2,
        30,
        &mut prompt,
        &mut log,
    )
    .expect("approved override step 2 should run");
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "override\n"
    );

    // Add a protected step after the unprotected step.
    fs::write(root.join("b.txt"), "pre3\n").unwrap();
    capture(root, session, 3, &[Path::new("b.txt")]).unwrap();
    fs::write(root.join("b.txt"), "post3\n").unwrap();
    record_post(root, session, 3).unwrap();

    // Rollback ranges crossing step 2 must fail before touching any file.
    for target in [Some(1), Some(2), None] {
        let res = rollback(root, session, target);
        assert!(
            matches!(res, Err(ManifestError::Conflict { .. })),
            "rollback to {target:?} must refuse crossing unprotected step: {res:?}"
        );
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            "override\n"
        );
        assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "post3\n");
    }

    // Rolling back only the later protected step does not cross the unprotected step.
    rollback(root, session, Some(3)).unwrap();
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "pre3\n");
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "override\n"
    );
    let m = load_manifest(root, session, 2).unwrap();
    assert_eq!(m.rollback.as_deref(), Some("unavailable"));
}

#[test]
fn override_without_a_snapshot_still_checks_added_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    seed_over_budget(dir.path());
    fs::write(dir.path().join("Cargo.toml"), "[dependencies]\n").unwrap();
    fs::write(dir.path().join("requirements.txt"), "requests\n").unwrap();
    let mut log = ToolLog::new();
    let mut run = |input: &'static [u8], command: &str, step| {
        let mut prompt =
            ApprovalPrompt::new(Cursor::new(input.to_vec()), Sink::default(), true, false);
        execute_guarded_command(dir.path(), command, "dep", step, 30, &mut prompt, &mut log)
    };
    let add =
        |name: &str| format!(r#"python3 -c 'open("Cargo.toml", "a").write("{name} = \"1\"\n")'"#);
    run(b"y\n", "touch other.txt", 1).unwrap();
    let error = run(b"y\n", &add("serde"), 2).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("Cargo.toml"), "{error}");
    assert!(!error.contains("requirements.txt"), "{error}");
    run(b"y\nneeded for http\n", &add("ureq"), 3).unwrap();
    assert_eq!(log.unapproved_dependencies.len(), 1);
    assert_eq!(log.approved_dependencies.len(), 1);
}

#[test]
fn gate_blocks_a_dependency_refused_after_an_override() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    seed_over_budget(root);
    let prompt = ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), Sink::default(), true, false);
    let tools = devcode::tools::registry_with_context(devcode::tools::MutationContext::new(
        root.to_path_buf(),
        devcode::tools::new_session_id(),
        prompt,
    ));
    let command = r#"python3 -c 'open("requirements.txt", "w").write("requests\n")'"#;
    let refused = tools.execute(&devcode::agent::ToolCall {
        id: "c1".into(),
        name: "run_command".into(),
        arguments: serde_json::json!({ "command": command }).to_string(),
        thought_signature: None,
    });
    assert!(refused.unwrap_err().contains("requirements.txt"));
    let state = devcode::agent::session::session_state(&tools).unwrap();
    let config = devcode::config::Config::default();
    let gate = |changes: &[_]| {
        devcode::gate::evaluate_gate(root, &config, &state.log, changes, true, None, "sha")
    };
    let error = gate(&state.changes).unwrap_err().to_string();
    assert!(error.contains("unapproved dependency"), "{error}");
}
