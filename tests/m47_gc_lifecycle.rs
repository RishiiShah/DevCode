use devcode::manifest::gc::{gc_dir, gc_dir_dry_run, GcReport, RETENTION_SECS};
use devcode::manifest::record::{FileType, PathRecord, StepManifest};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

fn record(blob: &str) -> PathRecord {
    PathRecord {
        path: PathBuf::from("src/lib.rs"),
        exists: true,
        file_type: Some(FileType::File),
        symlink_target: None,
        mode: Some(0o644),
        sha256: Some(blob.into()),
        blob_ref: Some(blob.into()),
    }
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

fn manifest(state: &Path, session: &str, step: usize, blob: &str, complete: bool) -> PathBuf {
    let dir = state.join("manifests").join(session);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{step}.json"));
    fs::write(
        &path,
        serde_json::to_vec(&StepManifest {
            session_id: session.into(),
            step_id: step,
            timestamp: NOW,
            pre_state: vec![record(blob)],
            post_state: complete.then(Vec::new),
            rollback: None,
            unprotected: Vec::new(),
        })
        .unwrap(),
    )
    .unwrap();
    age(&path, 30 * DAY);
    path
}

fn blob(state: &Path, hash: &str) -> PathBuf {
    let dir = state.join("blobs");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(hash);
    fs::write(&path, hash).unwrap();
    age(&path, 30 * DAY);
    path
}

fn recovery(state: &Path, hash: &str) -> PathBuf {
    let dir = state.join("recovery/session");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("1.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "files": {"src/lib.rs": {
                "file_type": "file", "size": 7, "mtime_ns": 0, "mode": 33188,
                "sha256": hash, "symlink_target": null
            }},
            "total_blob_bytes": 7
        }))
        .unwrap(),
    )
    .unwrap();
    age(&path, 30 * DAY);
    path
}

#[test]
fn dry_run_reports_identical_pruning_without_mutating_state() {
    let state = tempfile::tempdir().unwrap();
    let mut manifests = Vec::new();
    let mut blobs = Vec::new();
    for step in 1..=21 {
        let hash = format!("blob-{step}");
        manifests.push(manifest(state.path(), "one", step, &hash, true));
        blobs.push(blob(state.path(), &hash));
    }
    let recovery_file = recovery(state.path(), "recovery");
    let recovery_blob = blob(state.path(), "recovery");

    let preview = gc_dir_dry_run(state.path(), NOW, RETENTION_SECS).unwrap();

    assert_eq!(
        preview,
        GcReport {
            dry_run: true,
            manifests_removed: 1,
            manifests_kept: 20,
            blobs_removed: 1,
            blobs_kept: 21,
        }
    );
    assert!(preview
        .summary()
        .contains("would remove 1 manifests and 1 blobs"));
    assert!(manifests.iter().all(|path| path.exists()) && recovery_file.exists());
    assert!(blobs.iter().all(|path| path.exists()) && recovery_blob.exists());

    let applied = gc_dir(state.path(), NOW, RETENTION_SECS).unwrap();
    assert_eq!(
        applied,
        GcReport {
            dry_run: false,
            ..preview
        }
    );
    assert!(!manifests[0].exists() && manifests[1..].iter().all(|path| path.exists()));
    assert!(recovery_file.exists() && recovery_blob.exists());
    assert!(!blobs[0].exists() && blobs[1..].iter().all(|path| path.exists()));
}

#[test]
fn each_session_keeps_latest_manifest_and_shared_blob() {
    let state = tempfile::tempdir().unwrap();
    let a_old = manifest(state.path(), "session-a", 1, "old-a", true);
    let b_old = manifest(state.path(), "session-b", 1, "old-b", true);
    let mut retained = Vec::new();
    let mut retained_blobs = Vec::new();
    for step in 2..=21 {
        let a_hash = if step == 21 {
            "shared".into()
        } else {
            format!("a-{step}")
        };
        let b_hash = if step == 21 {
            "shared".into()
        } else {
            format!("b-{step}")
        };
        retained.push(manifest(state.path(), "session-a", step, &a_hash, true));
        retained.push(manifest(state.path(), "session-b", step, &b_hash, true));
        retained_blobs.push(blob(state.path(), &a_hash));
        if a_hash != b_hash {
            retained_blobs.push(blob(state.path(), &b_hash));
        }
    }
    let old_a_blob = blob(state.path(), "old-a");
    let old_b_blob = blob(state.path(), "old-b");
    let shared_blob = state.path().join("blobs/shared");

    let report = gc_dir(state.path(), NOW, RETENTION_SECS).unwrap();

    assert_eq!(report.manifests_removed, 2);
    assert_eq!(report.manifests_kept, 40);
    assert_eq!(report.blobs_removed, 2);
    assert_eq!(report.blobs_kept, 39);
    assert!(!a_old.exists() && !b_old.exists());
    assert!(retained.iter().all(|path| path.exists()) && shared_blob.exists());
    assert!(retained_blobs.iter().all(|path| path.exists()));
    assert!(!old_a_blob.exists() && !old_b_blob.exists());
}

#[test]
fn keeps_last_twenty_completed_steps_per_session() {
    let state = tempfile::tempdir().unwrap();
    let mut manifests = Vec::new();
    let mut blobs = Vec::new();
    for step in 1..=25 {
        let hash = format!("blob-{step}");
        manifests.push(manifest(state.path(), "session", step, &hash, true));
        blobs.push(blob(state.path(), &hash));
    }

    let report = gc_dir(state.path(), NOW, RETENTION_SECS).unwrap();

    assert_eq!(report.manifests_removed, 5);
    assert_eq!(report.manifests_kept, 20);
    assert_eq!(report.blobs_removed, 5);
    assert_eq!(report.blobs_kept, 20);
    for index in 0..25 {
        assert_eq!(manifests[index].exists(), index >= 5);
        assert_eq!(blobs[index].exists(), index >= 5);
    }
}

#[test]
fn corrupt_metadata_blocks_gc_before_any_manifest_or_blob_removal() {
    for corrupt in ["manifest", "recovery"] {
        let state = tempfile::tempdir().unwrap();
        let candidate = manifest(state.path(), "session", 1, "candidate", true);
        let candidate_blob = blob(state.path(), "candidate");
        let latest = manifest(state.path(), "session", 2, "latest", true);
        let latest_blob = blob(state.path(), "latest");
        let bad_dir = state.path().join(if corrupt == "manifest" {
            "manifests/bad"
        } else {
            "recovery/bad"
        });
        fs::create_dir_all(&bad_dir).unwrap();
        let bad_file = bad_dir.join("2.json");
        fs::write(&bad_file, b"{ definitely not json").unwrap();
        age(&bad_file, 30 * DAY);

        assert!(
            gc_dir(state.path(), NOW, RETENTION_SECS).is_err(),
            "{corrupt}"
        );
        assert!(
            candidate.exists() && candidate_blob.exists(),
            "{corrupt} metadata allowed partial GC"
        );
        assert!(latest.exists() && latest_blob.exists());
        assert!(bad_file.exists());
    }
}

#[test]
fn gc_removes_only_aged_temporary_manifest_files() {
    let state = tempfile::tempdir().unwrap();
    let kept = manifest(state.path(), "session", 1, "blob", true);
    let dir = kept.parent().unwrap();
    let file = |name: &str, age_secs| {
        let path = dir.join(name);
        fs::write(&path, "0").unwrap();
        age(&path, age_secs);
        path
    };
    let recovery_dir = state.path().join("recovery/session");
    fs::create_dir_all(&recovery_dir).unwrap();
    let old_recovery = recovery_dir.join(".4.json.tmp.99.789");
    fs::write(&old_recovery, "{").unwrap();
    age(&old_recovery, 30 * DAY);
    let managed = state.path().join("managed");
    fs::create_dir_all(&managed).unwrap();
    let old_managed = managed.join(".proc-1.before.json.tmp.99.789");
    fs::write(&old_managed, "{").unwrap();
    age(&old_managed, 30 * DAY);
    let old = [
        old_recovery,
        old_managed,
        file(".2.json.tmp.99.123", 30 * DAY),
        file(".pruned_through.99.tmp", 30 * DAY),
    ];
    let marker = file(".pruned_through", 30 * DAY);
    let fresh = file(".3.json.tmp.99.456", DAY);

    gc_dir_dry_run(state.path(), NOW, RETENTION_SECS).unwrap();
    assert!(old.iter().all(|path| path.exists()));
    gc_dir(state.path(), NOW, RETENTION_SECS).unwrap();
    assert!(!old.iter().any(|path| path.exists()));
    assert!(kept.exists() && marker.exists() && fresh.exists());
}
