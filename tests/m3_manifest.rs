use devcode::manifest::record::{capture, record_post};
use devcode::manifest::rollback::rollback;
use devcode::manifest::snapshot::{reconcile, snapshot_guard_set, MAX_GUARD_SET_FILES};
use devcode::manifest::ManifestError;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[test]
fn snapshot_fails_when_workspace_cannot_be_walked() {
    let dir = tempfile::tempdir().unwrap();
    assert!(snapshot_guard_set(&dir.path().join("missing"), None).is_err());
}
use std::process::Command;
use std::time::Instant;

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
    record_post(r_root, "session_r_fail", 1).unwrap();

    fs::set_permissions(r_root.join("target.txt"), fs::Permissions::from_mode(0o444)).unwrap();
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
fn test_measured_snapshot_time_1200_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let sub = root.join("repo");
    fs::create_dir_all(&sub).unwrap();

    for i in 0..1200 {
        fs::write(
            sub.join(format!("file_{:04}.txt", i)),
            format!("content for file number {}\n", i),
        )
        .unwrap();
    }

    let t_start_first = Instant::now();
    let snap1 = snapshot_guard_set(root, None).expect("first snapshot failed");
    let t_first = t_start_first.elapsed();
    assert_eq!(snap1.files.len(), 1200);

    let t_start_inc = Instant::now();
    let snap2 = snapshot_guard_set(root, Some(&snap1)).expect("incremental snapshot failed");
    let t_incremental = t_start_inc.elapsed();
    assert_eq!(snap2.files.len(), 1200);

    println!(
        "NFR-9 measurement on 1,200-file fixture: first run = {:?}, incremental = {:?}",
        t_first, t_incremental
    );
}
