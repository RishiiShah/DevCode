//! S1/NFR-7: state-directory garbage collection.
//! Tests operate on an explicit state directory so the developer's real state is untouched.

use devcode::manifest::gc::{gc_dir, GcReport, RETENTION_SECS};
use devcode::manifest::record::{FileType, PathRecord, StepManifest};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const DAY: u64 = 24 * 60 * 60;
const NOW: u64 = 1_800_000_000;

fn record(blob: &str) -> PathRecord {
    PathRecord {
        path: PathBuf::from("src/lib.rs"),
        exists: true,
        file_type: Some(FileType::File),
        symlink_target: None,
        mode: Some(0o644),
        sha256: Some(blob.to_string()),
        blob_ref: Some(blob.to_string()),
    }
}

fn write_manifest(
    state: &Path,
    session: &str,
    step: usize,
    completed: bool,
    blob: &str,
    age_secs: u64,
) {
    let dir = state.join("manifests").join(session);
    fs::create_dir_all(&dir).unwrap();
    let manifest = StepManifest {
        session_id: session.into(),
        step_id: step,
        timestamp: NOW,
        pre_state: vec![record(blob)],
        post_state: completed.then(Vec::new),
    };
    let path = dir.join(format!("{step}.json"));
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    age(&path, age_secs);
}

fn write_blob(state: &Path, hash: &str, age_secs: u64) {
    let dir = state.join("blobs");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(hash);
    fs::write(&path, b"content").unwrap();
    age(&path, age_secs);
}

fn age(path: &Path, age_secs: u64) {
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(NOW - age_secs);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn gc_prunes_completed_steps_outside_last_twenty_and_keeps_incomplete() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    for step in 1..=21 {
        let hash = format!("blob-{step}");
        write_manifest(state, "s", step, true, &hash, 30 * DAY);
        write_blob(state, &hash, 30 * DAY);
    }
    write_manifest(state, "s", 22, false, "blob-incomplete", 30 * DAY);
    write_blob(state, "blob-incomplete", 30 * DAY);

    let report = gc_dir(state, NOW, RETENTION_SECS).unwrap();
    assert_eq!(
        report,
        GcReport {
            dry_run: false,
            manifests_removed: 1,
            manifests_kept: 21,
            recovery_removed: 0,
            blobs_removed: 1,
            blobs_kept: 21,
        }
    );
    assert!(!state.join("manifests/s/1.json").exists());
    for step in 2..=22 {
        assert!(state.join(format!("manifests/s/{step}.json")).exists());
    }
    assert!(!state.join("blobs/blob-1").exists());
    for step in 2..=21 {
        assert!(state.join(format!("blobs/blob-{step}")).exists());
    }
    assert!(state.join("blobs/blob-incomplete").exists());
}

#[test]
fn gc_keeps_fresh_unreferenced_blobs_against_a_concurrent_writer() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    write_blob(state, "just-written", 60);
    let report = gc_dir(state, NOW, RETENTION_SECS).unwrap();
    assert_eq!(report.blobs_removed, 0);
    assert_eq!(report.blobs_kept, 1);
    assert!(state.join("blobs/just-written").exists());
}

#[test]
fn gc_keeps_aged_unresolved_recovery_snapshots_and_their_blobs() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    write_blob(state, "recovery-blob", 30 * DAY);
    let dir = state.join("recovery/session-1");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("1.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "files": {"src/lib.rs": {
                "file_type": "file", "size": 7, "mtime_ns": 0, "mode": 33188,
                "sha256": "recovery-blob", "symlink_target": null
            }},
            "total_blob_bytes": 7
        }))
        .unwrap(),
    )
    .unwrap();
    age(&path, 30 * DAY);

    let report = gc_dir(state, NOW, RETENTION_SECS).unwrap();
    assert_eq!(report.recovery_removed, 0);
    assert_eq!(report.blobs_removed, 0);
    assert_eq!(report.blobs_kept, 1);
    assert!(path.exists());
    assert!(state.join("blobs/recovery-blob").exists());
}

#[test]
fn gc_is_a_noop_when_the_state_directory_is_empty() {
    let state = tempfile::tempdir().unwrap();
    let report = gc_dir(state.path(), NOW, RETENTION_SECS).unwrap();
    assert_eq!(report, GcReport::default());
    assert!(report.summary().contains("gc: removed 0 manifests"));
}
