#![cfg(unix)]
use devcode::manifest::gc::{gc_dir, RETENTION_SECS};
use devcode::manifest::record::capture;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

const CONTENT: &[u8] = b"aged shared content";

fn blob_hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

fn age(path: &Path) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(30 * 86_400))
        .unwrap();
}

fn project_state_dirs(base: &Path) -> Vec<PathBuf> {
    fs::read_dir(base.join("projects"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect()
}

struct PausedWriter {
    child: ChildGuard,
    fifo_writer: Option<File>,
    state_base: PathBuf,
}

struct ChildGuard(Option<std::process::Child>);

impl ChildGuard {
    fn child_mut(&mut self) -> &mut std::process::Child {
        self.0.as_mut().unwrap()
    }

    fn wait(mut self) -> std::process::ExitStatus {
        self.0.take().unwrap().wait().unwrap()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl PausedWriter {
    fn state_dir(&self) -> PathBuf {
        let dirs = project_state_dirs(&self.state_base);
        assert_eq!(dirs.len(), 1);
        dirs[0].clone()
    }

    fn finish(mut self) -> std::process::ExitStatus {
        self.fifo_writer
            .take()
            .unwrap()
            .write_all(b"pause complete")
            .unwrap();
        self.child.wait()
    }
}

fn start_paused_writer(tmp: &Path) -> PausedWriter {
    let root = tmp.join("workspace");
    let state_base = tmp.join("state");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&state_base).unwrap();

    let mut child = ChildGuard(Some(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "gc_writer_child"])
            .env("DEVCODE_STATE_DIR", &state_base)
            .env("M50_ROOT", &root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    ));

    let fifo = root.join("pause.fifo");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !fifo.exists() && std::time::Instant::now() < deadline {
        assert!(
            child.child_mut().try_wait().unwrap().is_none(),
            "writer child exited before setup"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(fifo.exists(), "writer child did not create FIFO");

    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let opener = std::thread::spawn(move || {
        let result = OpenOptions::new().write(true).open(fifo);
        let _ = ready_tx.send(result);
    });
    let fifo_writer = ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("writer did not open FIFO")
        .expect("open writer FIFO");
    opener.join().unwrap();

    PausedWriter {
        child,
        fifo_writer: Some(fifo_writer),
        state_base,
    }
}

#[test]
fn gc_writer_child() {
    let Ok(root) = std::env::var("M50_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let content_path = root.join("content.txt");
    fs::write(&content_path, CONTENT).unwrap();

    let fifo = root.join("pause.fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());

    let state = devcode::state::dir(&root);
    let blobs = state.join("blobs");
    fs::create_dir_all(&blobs).unwrap();
    let blob = blobs.join(blob_hash(CONTENT));
    fs::write(&blob, CONTENT).unwrap();
    age(&blob);

    // Hold the same shared lock as capture while the parent probes GC.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state.join("gc.lock"))
        .unwrap();
    lock.lock_shared().unwrap();
    File::open(fifo)
        .unwrap()
        .read_to_end(&mut Vec::new())
        .unwrap();
    capture(&root, "concurrent-writer", 1, &[Path::new("content.txt")]).unwrap();
}

#[test]
fn gc_cannot_delete_aged_blob_between_writer_reuse_and_manifest_publish() {
    let tmp = tempfile::tempdir().unwrap();
    let paused = start_paused_writer(tmp.path());
    let state = paused.state_dir();
    let blob = state.join("blobs").join(blob_hash(CONTENT));
    assert!(blob.exists());

    let busy_result = gc_dir(&state, u64::MAX, 0);
    let child_status = paused.finish();
    assert!(busy_result.is_err(), "GC must report an active writer");
    assert!(child_status.success());

    gc_dir(&state, u64::MAX, RETENTION_SECS).unwrap();
    assert!(blob.exists(), "published manifest must keep the aged blob");
    let manifest = state.join("manifests/concurrent-writer/1.json");
    assert!(manifest.exists());
}

#[test]
fn gc_lock_releases_when_writer_process_is_killed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut paused = start_paused_writer(tmp.path());
    let state = paused.state_dir();
    let blob = state.join("blobs").join(blob_hash(CONTENT));
    assert!(blob.exists());

    paused.child.child_mut().kill().unwrap();
    paused.fifo_writer.take();
    let status = paused.child.wait();
    assert!(!status.success());

    let report = gc_dir(&state, u64::MAX, RETENTION_SECS).unwrap();
    assert_eq!(report.blobs_removed, 1);
    assert!(!blob.exists());
}

#[test]
fn dry_run_does_not_create_lockfile_and_managed_baseline_keeps_blob() {
    let state = tempfile::tempdir().unwrap();
    assert_eq!(
        gc_dir(state.path(), u64::MAX, RETENTION_SECS)
            .unwrap()
            .blobs_removed,
        0
    );
    let managed = state.path().join("managed");
    fs::create_dir_all(&managed).unwrap();
    fs::write(managed.join("proc-1.before.json"), b"{}").unwrap();
    let blob_dir = state.path().join("blobs");
    fs::create_dir_all(&blob_dir).unwrap();
    let blob = blob_dir.join("managed-blob");
    fs::write(&blob, b"managed").unwrap();
    age(&blob);
    fs::write(
        managed.join("proc-1.before.json"),
        serde_json::json!({
            "files": {"src/lib.rs": {
                "file_type": "file", "size": 7, "mtime_ns": 0, "ctime_ns": 0,
                "inode": 0, "mode": 33188, "sha256": "managed-blob",
                "symlink_target": null
            }},
            "total_blob_bytes": 7
        })
        .to_string(),
    )
    .unwrap();

    assert!(state.path().join("gc.lock").exists());
    assert_eq!(
        gc_dir(state.path(), u64::MAX, RETENTION_SECS)
            .unwrap()
            .blobs_removed,
        0
    );
    assert!(blob.exists());
    let fresh_state = tempfile::tempdir().unwrap();
    devcode::manifest::gc::gc_dir_dry_run(fresh_state.path(), u64::MAX, RETENTION_SECS).unwrap();
    assert!(!fresh_state.path().join("gc.lock").exists());
}
