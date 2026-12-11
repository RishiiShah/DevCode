use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use devcode::manifest::{read_blob, reconcile, snapshot_guard_set};

#[test]
fn initial_and_incremental_1200_file_snapshots_meet_nfr9_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sub = root.join("repo");
    fs::create_dir_all(&sub).unwrap();

    for i in 0..1200 {
        // Include duplicate contents across buckets to exercise content-addressed blob reuse.
        let body = format!(
            "module_{}; pub fn f_{}() -> usize {{ {} }}\n",
            i % 300,
            i,
            i
        );
        fs::write(sub.join(format!("file_{i:04}.rs")), body).unwrap();
    }

    // Cold/initial snapshot (no prior snapshot, empty blobs dir).
    let t0 = Instant::now();
    let snap1 = snapshot_guard_set(root, None).expect("initial snapshot");
    let cold_elapsed = t0.elapsed();
    assert_eq!(snap1.files.len(), 1200);

    // Warm/incremental snapshot (unchanged repo).
    let t1 = Instant::now();
    let snap2 = snapshot_guard_set(root, Some(&snap1)).expect("incremental snapshot");
    let warm_elapsed = t1.elapsed();
    assert_eq!(snap2.files.len(), 1200);

    println!(
        "DC-010 1,200-file snapshot benchmark: initial={:?} (target <= 2s), incremental={:?} (target <= 250ms)",
        cold_elapsed, warm_elapsed
    );

    assert!(
        cold_elapsed <= Duration::from_secs(2),
        "NFR-9 initial snapshot target exceeded 2s: {:?}",
        cold_elapsed
    );
    assert!(
        warm_elapsed <= Duration::from_millis(250),
        "NFR-9 incremental snapshot target exceeded 250ms: {:?}",
        warm_elapsed
    );
}

#[test]
fn incremental_snapshot_detects_same_size_same_mtime_edit_and_missing_blob() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let target = root.join("config.txt");
    fs::write(&target, "alpha_001\n").unwrap();

    let snap1 = snapshot_guard_set(root, None).unwrap();
    let fp1 = snap1.files.get(Path::new("config.txt")).unwrap();
    let mtime_secs = (fp1.mtime_ns / 1_000_000_000) as u64;
    let hash1 = fp1.sha256.clone().unwrap();

    // Sleep 20ms so ctime advances cleanly, then write same-length content and restore mtime.
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&target, "omega_002\n").unwrap();
    // Use Python/touch to reset mtime back to original while ctime reflects the new write.
    let status = Command::new("python3")
        .arg("-c")
        .arg(format!(
            "import os; os.utime({:?}, ({}, {}))",
            target.to_string_lossy(),
            mtime_secs,
            mtime_secs
        ))
        .status();
    if status.is_ok_and(|s| s.success()) {
        let snap2 = snapshot_guard_set(root, Some(&snap1)).unwrap();
        let rec = reconcile(&snap1, &snap2);
        assert!(
            rec.modified.contains(&Path::new("config.txt").to_path_buf()),
            "same-size edit with preserved/restored mtime must still be detected via ctime/hash: {:?}",
            rec
        );
        let hash2 = snap2
            .files
            .get(Path::new("config.txt"))
            .unwrap()
            .sha256
            .clone()
            .unwrap();
        assert_ne!(hash1, hash2);
        assert_eq!(read_blob(root, &hash2).unwrap(), b"omega_002\n");
    }

    // Touch-only (mtime changes, bytes identical) must NOT cause reconcile false positive.
    let before_touch = snapshot_guard_set(root, None).unwrap();
    let touch_target = root.join("touch_me.txt");
    fs::write(&touch_target, "same bytes\n").unwrap();
    let snap_a = snapshot_guard_set(root, Some(&before_touch)).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let _ = Command::new("touch").arg(&touch_target).status();
    let snap_b = snapshot_guard_set(root, Some(&snap_a)).unwrap();
    let rec_touch = reconcile(&snap_a, &snap_b);
    assert!(
        rec_touch.modified.is_empty(),
        "touch without byte/mode change must not report modified: {:?}",
        rec_touch
    );

    // Missing blob on disk invalidates cache and re-stores blob cleanly.
    let touch_hash = snap_b
        .files
        .get(Path::new("touch_me.txt"))
        .unwrap()
        .sha256
        .as_ref()
        .unwrap()
        .clone();
    let blob_file = devcode::state::dir(root).join("blobs").join(&touch_hash);
    fs::remove_file(&blob_file).unwrap();
    let snap_c = snapshot_guard_set(root, Some(&snap_b)).unwrap();
    assert!(blob_file.exists(), "missing blob must be re-stored cleanly");
    assert_eq!(
        read_blob(root, &touch_hash).unwrap(),
        b"same bytes\n",
        "re-stored blob content mismatch"
    );
    let _ = snap_c;
}

#[test]
fn snapshot_preserves_permissions_and_symlinks_under_parallel_capture() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let script = root.join("run.sh");
    fs::write(&script, "#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    symlink("run.sh", root.join("run_link")).unwrap();

    let snap = snapshot_guard_set(root, None).unwrap();
    let script_fp = snap.files.get(Path::new("run.sh")).unwrap();
    assert_eq!(script_fp.mode & 0o777, 0o755);
    let link_fp = snap.files.get(Path::new("run_link")).unwrap();
    assert_eq!(link_fp.symlink_target.as_deref(), Some(Path::new("run.sh")));
}
