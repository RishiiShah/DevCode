use devcode::manifest::record::{capture, record_post};
use devcode::manifest::rollback::rollback;
use devcode::manifest::snapshot::{reconcile, snapshot_guard_set, MAX_GUARD_SET_FILES};
use devcode::manifest::ManifestError;
use sha2::{Digest, Sha256};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[test]
fn snapshot_fails_when_workspace_cannot_be_walked() {
    let dir = tempfile::tempdir().unwrap();
    assert!(snapshot_guard_set(&dir.path().join("missing"), None).is_err());
}
use std::process::Command;

fn init_git_repo(path: &Path) {
    Command::new("git")
        .args(["init"])
        .current_dir(path)
        .output()
        .expect("git init failed");
    Command::new("git")
        .args(["config", "user.name", "DevCode Tester"])
        .current_dir(path)
        .output()
        .expect("git config user.name failed");
    Command::new("git")
        .args(["config", "user.email", "tester@devcode.local"])
        .current_dir(path)
        .output()
        .expect("git config user.email failed");
}

fn hash_file(path: &Path) -> String {
    let bytes = fs::read(path).expect("failed to read file for hash");
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    format!("{:x}", hasher.finalize())
}

fn git_status_porcelain(path: &Path) -> String {
    let output = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(path)
        .output()
        .expect("git status failed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Excluding harness metadata (.devcode/) per PRD Gate 1 spec
    stdout
        .lines()
        .filter(|line| !line.contains(".devcode"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn test_gate1_checkpoint_invariance_and_persistence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);

    fs::write(root.join("partially_staged.txt"), "initial part\n").unwrap();
    fs::write(root.join("dirty_unstaged.txt"), "initial dirty\n").unwrap();
    fs::write(root.join("unrelated_dirty.txt"), "initial unrelated\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(root)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial"])
        .current_dir(root)
        .output()
        .unwrap();

    fs::write(root.join("partially_staged.txt"), "partially staged v1\n").unwrap();
    Command::new("git")
        .args(["add", "partially_staged.txt"])
        .current_dir(root)
        .output()
        .unwrap();
    fs::write(
        root.join("partially_staged.txt"),
        "partially staged v2 (unstaged)\n",
    )
    .unwrap();

    fs::write(root.join("dirty_unstaged.txt"), "dirty unstaged modified\n").unwrap();

    fs::write(root.join("unrelated_dirty.txt"), "unrelated modified\n").unwrap();

    fs::write(root.join("untracked.txt"), "untracked initial\n").unwrap();

    let pre_partially_staged = fs::read(root.join("partially_staged.txt")).unwrap();
    let pre_dirty_unstaged = fs::read(root.join("dirty_unstaged.txt")).unwrap();
    let pre_untracked = fs::read(root.join("untracked.txt")).unwrap();
    let pre_unrelated = fs::read(root.join("unrelated_dirty.txt")).unwrap();
    let pre_index_hash = hash_file(&root.join(".git").join("index"));
    let pre_status = git_status_porcelain(root);

    let session = "session_gate1";
    let step = 1;

    let p_partially = Path::new("partially_staged.txt");
    let p_dirty = Path::new("dirty_unstaged.txt");
    let p_untracked = Path::new("untracked.txt");
    let p_created = Path::new("agent_created.txt");

    capture(
        root,
        session,
        step,
        &[p_partially, p_dirty, p_untracked, p_created],
    )
    .expect("capture failed");

    fs::write(root.join("partially_staged.txt"), "agent mutated part\n").unwrap();
    fs::write(root.join("dirty_unstaged.txt"), "agent mutated dirty\n").unwrap();
    fs::remove_file(root.join("untracked.txt")).unwrap();
    fs::write(root.join("agent_created.txt"), "agent created\n").unwrap();

    record_post(root, session, step).expect("record_post failed");

    let report = rollback(root, session, Some(step)).expect("rollback failed");
    assert_eq!(
        report.removed_paths,
        vec![PathBuf::from("agent_created.txt")]
    );

    assert_eq!(
        fs::read(root.join("partially_staged.txt")).unwrap(),
        pre_partially_staged
    );
    assert_eq!(
        fs::read(root.join("dirty_unstaged.txt")).unwrap(),
        pre_dirty_unstaged
    );
    assert_eq!(fs::read(root.join("untracked.txt")).unwrap(), pre_untracked);
    assert_eq!(
        fs::read(root.join("unrelated_dirty.txt")).unwrap(),
        pre_unrelated
    );

    assert!(!root.join("agent_created.txt").exists());

    let post_index_hash = hash_file(&root.join(".git").join("index"));
    assert_eq!(
        pre_index_hash, post_index_hash,
        "staged index must be bit-for-bit unchanged after rollback"
    );

    let post_status = git_status_porcelain(root);
    assert_eq!(
        pre_status, post_status,
        "git status --porcelain must match pre-step exactly"
    );
}

#[test]
fn test_gate1_in_repo_with_no_commits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root); // Repo has NO commits

    fs::write(root.join("file1.txt"), "hello initial\n").unwrap();
    let session = "no_commit_session";
    let step = 1;

    capture(
        root,
        session,
        step,
        &[Path::new("file1.txt"), Path::new("file2.txt")],
    )
    .unwrap();

    fs::write(root.join("file1.txt"), "hello mutated\n").unwrap();
    fs::write(root.join("file2.txt"), "created file2\n").unwrap();
    record_post(root, session, step).unwrap();

    rollback(root, session, Some(step)).unwrap();

    assert_eq!(
        fs::read_to_string(root.join("file1.txt")).unwrap(),
        "hello initial\n"
    );
    assert!(!root.join("file2.txt").exists());
}

#[cfg(unix)]
#[test]
fn test_gate4_external_edit_conflict_and_injected_failures() {
    // Permission-based failure injection is unobservable to root, which bypasses mode bits.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permission injection cannot fail as root");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    fs::write(root.join("file.txt"), "original\n").unwrap();
    let session = "session_gate4";
    let step = 1;

    capture(root, session, step, &[Path::new("file.txt")]).unwrap();

    fs::write(root.join("file.txt"), "v2 agent\n").unwrap();
    record_post(root, session, step).unwrap();

    fs::write(root.join("file.txt"), "v3 external user edit\n").unwrap();

    let err = rollback(root, session, Some(step)).unwrap_err();
    assert!(
        matches!(err, ManifestError::Conflict { .. }),
        "external edit must produce conflict error, got: {:?}",
        err
    );

    assert_eq!(
        fs::read_to_string(root.join("file.txt")).unwrap(),
        "v3 external user edit\n"
    );

    assert!(devcode::state::dir(root)
        .join("manifests")
        .join(session)
        .join("1.json")
        .exists());

    let blobs_dir = devcode::state::dir(root).join("blobs");
    fs::create_dir_all(&blobs_dir).unwrap();
    fs::set_permissions(&blobs_dir, fs::Permissions::from_mode(0o444)).unwrap();

    let capture_res = capture(root, "session_fail", 1, &[Path::new("file.txt")]);
    assert!(
        capture_res.is_err(),
        "capture must fail and refuse mutation when storage is read-only"
    );

    fs::set_permissions(&blobs_dir, fs::Permissions::from_mode(0o755)).unwrap();

    let temp_restore = tempfile::tempdir().unwrap();
    let r_root = temp_restore.path();
    fs::write(r_root.join("target.txt"), "pre-content\n").unwrap();

    capture(r_root, "session_r_fail", 1, &[Path::new("target.txt")]).unwrap();
    fs::write(r_root.join("target.txt"), "post-agent\n").unwrap();
    fs::set_permissions(r_root.join("target.txt"), fs::Permissions::from_mode(0o444)).unwrap();
    record_post(r_root, "session_r_fail", 1).unwrap();

    fs::set_permissions(r_root, fs::Permissions::from_mode(0o555)).unwrap();

    let rollback_res = rollback(r_root, "session_r_fail", Some(1));
    assert!(
        matches!(
            rollback_res,
            Err(ManifestError::PartialRecovery { .. })
                | Err(ManifestError::Storage { .. })
                | Err(ManifestError::Io { .. })
        ),
        "injected restore failure must report error, got: {:?}",
        rollback_res
    );
    assert!(devcode::state::dir(r_root)
        .join("manifests/session_r_fail/1.json")
        .exists());

    fs::set_permissions(r_root, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn test_gate8_shell_mutation_reconcile_and_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);

    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(root.join("a_tracked.txt"), "hello world\n").unwrap();
    fs::write(root.join("b_to_delete.txt"), "delete me\n").unwrap();
    fs::write(root.join("c_redirect.txt"), "old content\n").unwrap();
    fs::write(root.join("ignored.txt"), "secret ignored\n").unwrap();

    Command::new("git")
        .args(["add", "."])
        .current_dir(root)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(root)
        .output()
        .unwrap();

    let snap_before = snapshot_guard_set(root, None).expect("snapshot before failed");
    assert!(!snap_before.files.contains_key(Path::new("ignored.txt")));

    Command::new("sh")
        .args(["-c", "echo 'modified world' > a_tracked.txt"])
        .current_dir(root)
        .output()
        .unwrap();

    Command::new("sh")
        .args(["-c", "rm b_to_delete.txt"])
        .current_dir(root)
        .output()
        .unwrap();

    Command::new("sh")
        .args(["-c", "echo 'redirected' > c_redirect.txt"])
        .current_dir(root)
        .output()
        .unwrap();

    Command::new("sh")
        .args(["-c", "echo 'new file' > d_created.txt"])
        .current_dir(root)
        .output()
        .unwrap();

    Command::new("sh")
        .args(["-c", "echo 'modified secret' > ignored.txt"])
        .current_dir(root)
        .output()
        .unwrap();

    let snap_after = snapshot_guard_set(root, Some(&snap_before)).expect("snapshot after failed");

    let rec = reconcile(&snap_before, &snap_after);
    assert_eq!(rec.created, vec![PathBuf::from("d_created.txt")]);
    assert_eq!(rec.deleted, vec![PathBuf::from("b_to_delete.txt")]);
    assert_eq!(
        rec.modified,
        vec![
            PathBuf::from("a_tracked.txt"),
            PathBuf::from("c_redirect.txt")
        ]
    );

    assert!(!rec.created.contains(&PathBuf::from("ignored.txt")));
    assert!(!rec.modified.contains(&PathBuf::from("ignored.txt")));
    assert!(!rec.deleted.contains(&PathBuf::from("ignored.txt")));

    let session = "shell_session";
    let step = 1;

    let _touched: Vec<&Path> = vec![
        Path::new("a_tracked.txt"),
        Path::new("b_to_delete.txt"),
        Path::new("c_redirect.txt"),
        Path::new("d_created.txt"),
    ];

    let temp2 = tempfile::tempdir().unwrap();
    let root2 = temp2.path();
    fs::write(root2.join("a.txt"), "pre a\n").unwrap();
    fs::write(root2.join("b.txt"), "pre b\n").unwrap();
    fs::write(root2.join("c.txt"), "pre c\n").unwrap();

    capture(
        root2,
        session,
        step,
        &[
            Path::new("a.txt"),
            Path::new("b.txt"),
            Path::new("c.txt"),
            Path::new("d.txt"),
        ],
    )
    .unwrap();

    fs::write(root2.join("a.txt"), "post a\n").unwrap();
    fs::remove_file(root2.join("b.txt")).unwrap();
    fs::write(root2.join("c.txt"), "post c\n").unwrap();
    fs::write(root2.join("d.txt"), "post d\n").unwrap();
    record_post(root2, session, step).unwrap();

    rollback(root2, session, Some(step)).unwrap();
    assert_eq!(fs::read_to_string(root2.join("a.txt")).unwrap(), "pre a\n");
    assert_eq!(fs::read_to_string(root2.join("b.txt")).unwrap(), "pre b\n");
    assert_eq!(fs::read_to_string(root2.join("c.txt")).unwrap(), "pre c\n");
    assert!(!root2.join("d.txt").exists());
}

#[test]
fn test_gate8_in_non_git_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path(); // non-git directory

    fs::create_dir_all(root.join("target")).unwrap();
    fs::write(root.join("target").join("build.o"), "binary").unwrap();
    fs::write(root.join("src.rs"), "fn main() {}").unwrap();

    let snap = snapshot_guard_set(root, None).unwrap();
    assert!(!snap.files.contains_key(Path::new("target/build.o")));
    assert!(snap.files.contains_key(Path::new("src.rs")));
}

#[test]
fn test_budget_exceeded_returns_error() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let sub = root.join("files");
    fs::create_dir_all(&sub).unwrap();
    for i in 0..=MAX_GUARD_SET_FILES {
        fs::write(sub.join(format!("f_{}.txt", i)), "data").unwrap();
    }

    let res = snapshot_guard_set(root, None);
    assert!(
        matches!(res, Err(ManifestError::BudgetExceeded(_))),
        "over-budget fixture must return BudgetExceeded error, got: {:?}",
        res
    );
}

#[test]
fn rollback_rejects_absolute_and_parent_traversal_paths() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim.txt");
    fs::write(&victim, "current\n").unwrap();

    let blob = devcode::manifest::store_blob(ws.path(), b"orig\n").unwrap();
    let cur_sha = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"current\n"));
    let manifest_dir = devcode::state::dir(ws.path())
        .join("manifests")
        .join("tamper-abs");
    fs::create_dir_all(&manifest_dir).unwrap();
    let tampered = serde_json::json!({
        "session_id": "tamper-abs",
        "step_id": 1,
        "timestamp": 1,
        "pre_state": [{
            "path": victim,
            "exists": true,
            "file_type": "file",
            "symlink_target": null,
            "mode": 420,
            "sha256": blob,
            "blob_ref": blob
        }],
        "post_state": [{
            "path": victim,
            "exists": true,
            "file_type": "file",
            "symlink_target": null,
            "mode": 420,
            "sha256": cur_sha,
            "blob_ref": null
        }]
    });
    fs::write(
        manifest_dir.join("1.json"),
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();

    let res = rollback(ws.path(), "tamper-abs", None);
    assert!(
        res.is_err(),
        "rollback must reject absolute path outside root: {res:?}"
    );
    assert_eq!(fs::read_to_string(&victim).unwrap(), "current\n");
}

#[test]
fn read_blob_rejects_corrupted_content() {
    let ws = tempfile::tempdir().unwrap();
    let hash = devcode::manifest::store_blob(ws.path(), b"0123456789").unwrap();
    let blob_path = devcode::state::dir(ws.path()).join("blobs").join(&hash);
    fs::write(&blob_path, b"01234").unwrap();

    let res = devcode::manifest::read_blob(ws.path(), &hash);
    assert!(
        res.is_err(),
        "read_blob must reject corrupted/truncated blob: {res:?}"
    );
}

#[cfg(unix)]
#[test]
fn save_manifest_replaces_file_atomically() {
    use std::os::unix::fs::MetadataExt;
    let ws = tempfile::tempdir().unwrap();
    fs::write(ws.path().join("a.txt"), "before").unwrap();
    devcode::manifest::record::capture(ws.path(), "atomic-s", 1, &[Path::new("a.txt")]).unwrap();
    let manifest_path = devcode::state::dir(ws.path())
        .join("manifests")
        .join("atomic-s")
        .join("1.json");
    let inode_before = fs::metadata(&manifest_path).unwrap().ino();

    fs::write(ws.path().join("a.txt"), "after").unwrap();
    devcode::manifest::record::record_post(ws.path(), "atomic-s", 1).unwrap();
    let inode_after = fs::metadata(&manifest_path).unwrap().ino();

    assert_ne!(
        inode_before, inode_after,
        "save_manifest must write temp file and rename instead of truncating in place"
    );
}

#[test]
fn rollback_latest_picks_newest_manifest_timestamp_not_dir_mtime() {
    let ws = tempfile::tempdir().unwrap();
    let state = devcode::state::dir(ws.path()).join("manifests");
    fs::create_dir_all(state.join("older-session")).unwrap();
    fs::create_dir_all(state.join("newer-session")).unwrap();

    let pre_blob = devcode::manifest::store_blob(ws.path(), b"pre\n").unwrap();
    let post_sha = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"post\n"));
    fs::write(ws.path().join("old.txt"), "post\n").unwrap();
    fs::write(ws.path().join("new.txt"), "post\n").unwrap();

    let write_m = |session: &str, file: &str, ts: u64| {
        let m = serde_json::json!({
            "session_id": session,
            "step_id": 1,
            "timestamp": ts,
            "pre_state": [{
                "path": file, "exists": true, "file_type": "file",
                "symlink_target": null, "mode": 420,
                "sha256": pre_blob, "blob_ref": pre_blob
            }],
            "post_state": [{
                "path": file, "exists": true, "file_type": "file",
                "symlink_target": null, "mode": 420,
                "sha256": post_sha, "blob_ref": null
            }]
        });
        fs::write(
            state.join(session).join("1.json"),
            serde_json::to_string_pretty(&m).unwrap(),
        )
        .unwrap();
    };

    write_m("newer-session", "new.txt", 2000);
    std::thread::sleep(std::time::Duration::from_millis(50));
    write_m("older-session", "old.txt", 1000);
    // Touch older-session dir so its mtime is strictly newer than newer-session.
    fs::write(state.join("older-session").join(".keep"), "").unwrap();
    fs::remove_file(state.join("older-session").join(".keep")).unwrap();

    devcode::manifest::rollback_latest(ws.path(), None).unwrap();
    assert_eq!(
        fs::read_to_string(ws.path().join("new.txt")).unwrap(),
        "pre\n"
    );
    assert_eq!(
        fs::read_to_string(ws.path().join("old.txt")).unwrap(),
        "post\n"
    );
}

#[test]
fn rollback_rejects_target_pruned_by_gc() {
    let ws = tempfile::tempdir().unwrap();
    for step in 1..=25 {
        let name = format!("f{step}.txt");
        fs::write(ws.path().join(&name), format!("pre{step}\n")).unwrap();
        devcode::manifest::record::capture(ws.path(), "gap-s", step, &[Path::new(&name)]).unwrap();
        fs::write(ws.path().join(&name), format!("post{step}\n")).unwrap();
        devcode::manifest::record::record_post(ws.path(), "gap-s", step).unwrap();
    }

    let report =
        devcode::manifest::gc::gc_dir(&devcode::state::dir(ws.path()), u64::MAX, 0).unwrap();
    assert_eq!(report.manifests_removed, 5);

    let res = rollback(ws.path(), "gap-s", Some(2));
    assert!(
        res.is_err(),
        "rollback must error when target step was pruned by GC: {res:?}"
    );
    assert_eq!(
        fs::read_to_string(ws.path().join("f25.txt")).unwrap(),
        "post25\n"
    );
}

#[test]
fn snapshot_budget_counts_unique_blob_bytes_not_duplicates() {
    let ws = tempfile::tempdir().unwrap();
    let payload = vec![b'z'; 2 * 1024 * 1024]; // 2 MB
                                               // 26 identical 2 MB files = 52 MB raw, 2 MB unique.
    for i in 0..26 {
        fs::write(ws.path().join(format!("dup_{i}.bin")), &payload).unwrap();
    }
    let snap = snapshot_guard_set(ws.path(), None).unwrap();
    assert_eq!(snap.files.len(), 26);
    assert_eq!(snap.total_blob_bytes, payload.len() as u64);
}

#[test]
fn rollback_preserves_untracked_directory_contents() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path().join("newdir");
    devcode::manifest::record::capture(ws.path(), "dir-conflict", 1, &[Path::new("newdir")])
        .unwrap();
    fs::create_dir(&dir).unwrap();
    devcode::manifest::record::record_post(ws.path(), "dir-conflict", 1).unwrap();
    fs::write(dir.join("user.txt"), "keep").unwrap();
    assert!(rollback(ws.path(), "dir-conflict", Some(1)).is_err());
    assert_eq!(fs::read_to_string(dir.join("user.txt")).unwrap(), "keep");
}

#[cfg(unix)]
#[test]
fn rollback_preserves_external_permission_changes() {
    use std::os::unix::fs::PermissionsExt;
    let ws = tempfile::tempdir().unwrap();
    let file = ws.path().join("file.txt");
    fs::write(&file, "before").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    devcode::manifest::record::capture(ws.path(), "mode-conflict", 1, &[Path::new("file.txt")])
        .unwrap();
    fs::write(&file, "after").unwrap();
    devcode::manifest::record::record_post(ws.path(), "mode-conflict", 1).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(rollback(ws.path(), "mode-conflict", Some(1)).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "after");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn gc_preserves_manifests_if_pruning_marker_cannot_be_written() {
    let ws = tempfile::tempdir().unwrap();
    for step in 1..=21 {
        devcode::manifest::record::capture(ws.path(), "marker-failure", step, &[]).unwrap();
        devcode::manifest::record::record_post(ws.path(), "marker-failure", step).unwrap();
    }
    let state = devcode::state::dir(ws.path());
    let session = state.join("manifests").join("marker-failure");
    fs::create_dir(session.join(".pruned_through")).unwrap();
    assert!(devcode::manifest::gc::gc_dir(&state, u64::MAX, 0).is_err());
    assert!(session.join("1.json").is_file());
}

fn session_file(root: &Path, session: &str, name: &str) {
    fs::write(root.join(name), "before").unwrap();
    capture(root, session, 1, &[Path::new(name)]).unwrap();
    fs::write(root.join(name), "after").unwrap();
    record_post(root, session, 1).unwrap();
}

fn set_timestamp(root: &Path, session: &str, timestamp: u64) {
    let mut manifest = devcode::manifest::record::load_manifest(root, session, 1).unwrap();
    manifest.timestamp = timestamp;
    devcode::manifest::record::save_manifest(root, &manifest).unwrap();
}

#[test]
fn rollback_latest_orders_edit_and_command_sessions_by_one_time_unit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    session_file(root, "older-command", "command.txt");
    set_timestamp(root, "older-command", now_ms - 60_000);
    session_file(root, "newest-edit", "edit.txt");

    devcode::manifest::rollback_latest(root, None).unwrap();
    assert_eq!(fs::read_to_string(root.join("edit.txt")).unwrap(), "before");
    assert_eq!(
        fs::read_to_string(root.join("command.txt")).unwrap(),
        "after"
    );
}

#[test]
fn rollback_latest_orders_legacy_second_timestamps_with_milliseconds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Older releases stored seconds for file edits and milliseconds for commands.
    session_file(root, "older-command", "command.txt");
    set_timestamp(root, "older-command", 1_765_000_000_000);
    session_file(root, "legacy-edit", "edit.txt");
    set_timestamp(root, "legacy-edit", 1_765_000_060);

    devcode::manifest::rollback_latest(root, None).unwrap();
    assert_eq!(fs::read_to_string(root.join("edit.txt")).unwrap(), "before");
    assert_eq!(
        fs::read_to_string(root.join("command.txt")).unwrap(),
        "after"
    );
}

#[test]
fn a_rollback_to_a_step_does_not_block_the_next_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    session_file(root, "older", "other.txt");
    set_timestamp(root, "older", 1_765_000_000_000);

    let file = root.join("file.txt");
    let edit = |step: usize, content: &str| {
        capture(root, "latest", step, &[Path::new("file.txt")]).unwrap();
        fs::write(&file, content).unwrap();
        record_post(root, "latest", step).unwrap();
    };
    fs::write(&file, "zero").unwrap();
    edit(1, "one");
    edit(2, "two");
    let read = || fs::read_to_string(&file).unwrap();

    devcode::manifest::rollback_latest(root, Some(2)).unwrap();
    assert_eq!(read(), "one");
    // The session can go on after a rollback.
    edit(3, "three");
    devcode::manifest::rollback_latest(root, None).unwrap();
    assert_eq!(read(), "zero");

    // A repeated rollback must not continue into the session before this one.
    let report = devcode::manifest::rollback_latest(root, None).unwrap();
    assert!(report.restored_paths.is_empty(), "{report:?}");
    assert_eq!(fs::read_to_string(root.join("other.txt")).unwrap(), "after");
}

#[test]
fn a_repeated_rollback_to_a_step_stays_in_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let edit = |session: &str, step: usize, timestamp: u64| {
        let name = format!("{session}.txt");
        capture(root, session, step, &[Path::new(&name)]).unwrap();
        fs::write(root.join(&name), format!("{step}")).unwrap();
        let mut manifest = record_post(root, session, step).unwrap();
        manifest.timestamp = timestamp;
        devcode::manifest::record::save_manifest(root, &manifest).unwrap();
    };
    let start = 1_765_000_000_000;
    edit("a", 1, start);
    edit("b", 1, start + 1);
    edit("b", 2, start + 2);
    edit("a", 2, start + 3);
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();

    for _ in 0..2 {
        devcode::manifest::rollback_latest(root, Some(2)).unwrap();
        assert_eq!((read("a.txt"), read("b.txt")), ("1".into(), "2".into()));
    }
    devcode::manifest::rollback_latest(root, None).unwrap();
    assert!(!root.join("a.txt").exists());
    assert_eq!(read("b.txt"), "2");
}
