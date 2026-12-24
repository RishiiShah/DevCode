#![cfg(unix)]

use devcode::manifest::record::{capture, record_post};
use devcode::manifest::{read_blob, rollback, store_blob, ManifestError};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires a dedicated capacity-limited mounted filesystem"]
fn enospc_preserves_recovery() {
    let mount = PathBuf::from(
        std::env::var_os("DEVCODE_H13_CAPACITY_ROOT").expect("capacity mount required"),
    )
    .canonicalize()
    .unwrap();
    let device = fs::metadata(&mount).unwrap().dev();
    assert_ne!(
        device,
        fs::metadata(mount.parent().unwrap()).unwrap().dev(),
        "refusing host filesystem"
    );
    let directory = File::open(&mount).unwrap();
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    assert_eq!(
        unsafe { libc::fstatvfs(directory.as_raw_fd(), stat.as_mut_ptr()) },
        0
    );
    let stat = unsafe { stat.assume_init() };
    let capacity = u128::from(stat.f_blocks) * u128::from(stat.f_frsize);
    assert!(
        (8 * 1024 * 1024..=128 * 1024 * 1024).contains(&capacity),
        "refusing capacity {capacity}"
    );
    let state_base = mount.join("state");
    let configured =
        PathBuf::from(std::env::var_os("DEVCODE_STATE_DIR").expect("state directory required"));
    assert_eq!(
        configured
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(configured.file_name().unwrap()),
        state_base,
        "state must be on the test volume"
    );
    fs::create_dir(&state_base).expect("test volume must have a fresh state directory");
    assert_eq!(fs::metadata(&state_base).unwrap().dev(), device);
    let work = tempfile::tempdir_in(&mount).unwrap();
    assert_eq!(fs::metadata(work.path()).unwrap().dev(), device);
    let state = devcode::state::dir(work.path());
    fs::create_dir_all(&state).unwrap();
    assert_eq!(
        fs::metadata(state).unwrap().dev(),
        device,
        "state must use the limited volume"
    );
    fs::write(work.path().join("file"), b"before").unwrap();
    let manifest = capture(work.path(), "enospc", 0, &[Path::new("file")]).unwrap();
    fs::write(work.path().join("file"), b"after").unwrap();
    record_post(work.path(), "enospc", 0).unwrap();
    let filler_path = mount.join("h13-filler");
    let mut filler = File::create_new(&filler_path).unwrap();
    assert_eq!(
        filler.metadata().unwrap().dev(),
        device,
        "refusing host filesystem"
    );
    let chunk = [0xa5; 65536];
    let mut written = 0;
    loop {
        let result = filler.write_all(&chunk).and_then(|()| filler.sync_data());
        match result {
            Ok(()) => {
                written += chunk.len();
                assert!(written <= capacity as usize, "capacity changed");
            }
            Err(error) if error.raw_os_error() == Some(libc::ENOSPC) => break,
            Err(error) => panic!("unexpected fill error: {error}"),
        }
    }
    let result = store_blob(work.path(), &vec![0x5a; 4 * 1024 * 1024]);
    assert!(
        matches!(result, Err(ManifestError::Storage(ref e)) if e.raw_os_error() == Some(libc::ENOSPC)),
        "{result:?}"
    );
    drop(filler);
    fs::remove_file(filler_path).unwrap();
    assert_eq!(
        read_blob(
            work.path(),
            manifest.pre_state[0].blob_ref.as_deref().unwrap()
        )
        .unwrap(),
        b"before"
    );
    rollback(work.path(), "enospc", Some(0)).unwrap();
    assert_eq!(fs::read(work.path().join("file")).unwrap(), b"before");
}

#[test]
#[ignore = "uses a 64 MiB subprocess to interrupt blob publication"]
fn interrupted_blob_publication() {
    if let Some(root) = std::env::var_os("DEVCODE_H13_INTERRUPT_CHILD") {
        store_blob(Path::new(&root), &vec![0x73; 64 * 1024 * 1024]).unwrap();
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    fs::create_dir(&root).unwrap();
    let state = temp.path().join("state");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "interrupted_blob_publication"])
        .env("DEVCODE_H13_INTERRUPT_CHILD", &root)
        .env("DEVCODE_STATE_DIR", &state)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut observed = false;
    while Instant::now() < deadline {
        let projects = state.join("projects");
        if let Ok(entries) = fs::read_dir(projects) {
            for project in entries.flatten() {
                if let Ok(blobs) = fs::read_dir(project.path().join("blobs")) {
                    observed |= blobs
                        .flatten()
                        .any(|e| e.file_name().to_string_lossy().starts_with(".tmp."));
                }
            }
        }
        if observed || child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    child
        .kill()
        .expect("publication finished before interruption");
    assert!(!child.wait().unwrap().success());
    assert!(observed, "did not observe publication in progress");
    let hash = format!("{:x}", Sha256::digest(vec![0x73; 64 * 1024 * 1024]));
    let projects = state.join("projects");
    for project in fs::read_dir(projects).unwrap().flatten() {
        let published = project.path().join("blobs").join(&hash);
        if published.exists() {
            assert_eq!(
                format!("{:x}", Sha256::digest(fs::read(published).unwrap())),
                hash
            );
        }
    }
}
