use devcode::agent::CancelToken;
use devcode::manifest::record::{capture, record_post};
use devcode::manifest::{read_blob, rollback, snapshot_guard_set, store_blob, ManifestError};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

struct Workspace {
    dir: tempfile::TempDir,
    state: std::path::PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = devcode::state::dir(dir.path());
        Self { dir, state }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // Each workspace has a unique state directory.
        let _ = fs::remove_dir_all(&self.state);
    }
}

#[test]
fn concurrent_sessions_and_gc_preserve_recovery_blobs() {
    let ws = Workspace::new();
    fs::write(ws.root().join("shared"), b"original").unwrap();
    store_blob(ws.root(), b"original").unwrap();
    let barrier = Barrier::new(5);
    thread::scope(|scope| {
        for id in 0..4 {
            let barrier = &barrier;
            let root = ws.root();
            scope.spawn(move || {
                barrier.wait();
                let session = format!("session-{id}");
                for step in 0..5 {
                    let manifest = capture(root, &session, step, &[Path::new("shared")]).unwrap();
                    let hash = manifest.pre_state[0].blob_ref.as_deref().unwrap();
                    assert_eq!(read_blob(root, hash).unwrap(), b"original");
                    record_post(root, &session, step).unwrap();
                }
            });
        }
        scope.spawn(|| {
            barrier.wait();
            for _ in 0..20 {
                match devcode::manifest::gc::gc_dir(&ws.state, u64::MAX, 0) {
                    Ok(_) | Err(ManifestError::Busy) => {}
                    Err(error) => panic!("unexpected GC failure: {error}"),
                }
            }
        });
    });
    for id in 0..4 {
        rollback(ws.root(), &format!("session-{id}"), Some(0)).unwrap();
        assert_eq!(fs::read(ws.root().join("shared")).unwrap(), b"original");
    }
}

#[test]
fn interrupted_and_corrupt_recovery_never_overwrite_current_files() {
    let ws = Workspace::new();
    let path = ws.root().join("file");
    fs::write(&path, b"before").unwrap();
    let manifest = capture(ws.root(), "interrupted", 0, &[Path::new("file")]).unwrap();
    fs::write(&path, b"after").unwrap();
    assert!(matches!(
        rollback(ws.root(), "interrupted", Some(0)),
        Err(ManifestError::IncompleteStepRecord { .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), b"after");

    record_post(ws.root(), "interrupted", 0).unwrap();
    let hash = manifest.pre_state[0].blob_ref.as_ref().unwrap();
    let blob = ws.state.join("blobs").join(hash);
    fs::write(&blob, b"corrupt").unwrap();
    assert!(rollback(ws.root(), "interrupted", Some(0)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"after");
    fs::remove_file(&blob).unwrap();
    assert!(rollback(ws.root(), "interrupted", Some(0)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"after");

    fs::write(&blob, b"before").unwrap();
    rollback(ws.root(), "interrupted", Some(0)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"before");
}

#[test]
fn corrupt_manifest_refuses_rollback_without_mutation() {
    let ws = Workspace::new();
    let path = ws.root().join("file");
    fs::write(&path, b"before").unwrap();
    capture(ws.root(), "corrupt", 0, &[Path::new("file")]).unwrap();
    fs::write(&path, b"after").unwrap();
    record_post(ws.root(), "corrupt", 0).unwrap();
    fs::write(ws.state.join("manifests/corrupt/0.json"), b"{").unwrap();
    assert!(rollback(ws.root(), "corrupt", Some(0)).is_err());
    assert_eq!(fs::read(path).unwrap(), b"after");
}

#[test]
fn invalid_state_identifiers_and_record_paths_are_rejected() {
    let ws = Workspace::new();
    for session in ["..", "../other", "a/b", "a\\b", "C:other", ""] {
        assert!(capture(ws.root(), session, 0, &[]).is_err());
        assert!(rollback(ws.root(), session, None).is_err());
        assert!(devcode::manifest::prune_manifests_from(ws.root(), session, 0).is_err());
    }
    assert!(capture(ws.root(), "valid", 0, &[Path::new("../outside")]).is_err());
    assert!(read_blob(ws.root(), "../../outside").is_err());
}

#[test]
fn copied_manifest_identity_is_rejected() {
    let ws = Workspace::new();
    capture(ws.root(), "original", 1, &[]).unwrap();
    let dir = ws.state.join("manifests/original");
    fs::copy(dir.join("1.json"), dir.join("2.json")).unwrap();
    assert!(devcode::manifest::record::load_manifest(ws.root(), "original", 2).is_err());
}

#[cfg(unix)]
#[test]
fn a_fifo_is_never_read() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let ws = Workspace::new();
    let path = ws.root().join("fifo");
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(capture(ws.root(), "fifo", 0, &[Path::new("fifo")]).is_err());
    // The snapshot leaves it out: there is no content to restore.
    let snapshot = snapshot_guard_set(ws.root(), None).unwrap();
    assert!(!snapshot.files.contains_key(Path::new("fifo")));
}

#[test]
fn repeated_cancellation_wakes_waiters_and_allows_restart() {
    let token = Arc::new(CancelToken::new());
    for _ in 0..20 {
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                barrier.wait();
                assert!(token.sleep(Duration::from_secs(30)));
            });
            barrier.wait();
            token.cancel();
            waiter.join().unwrap();
        });
        token.reset();
        assert!(!token.is_cancelled());
    }
}

#[test]
fn concurrent_snapshots_reuse_existing_blobs() {
    let ws = Workspace::new();
    fs::write(ws.root().join("file"), b"same").unwrap();
    store_blob(ws.root(), b"same").unwrap();
    let barrier = Barrier::new(4);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                let snapshot = snapshot_guard_set(ws.root(), None).unwrap();
                assert_eq!(snapshot.total_blob_bytes, 0);
                assert_eq!(snapshot.files.len(), 1);
            });
        }
    });
}
