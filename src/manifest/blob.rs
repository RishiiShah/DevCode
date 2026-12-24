use crate::manifest::ManifestError;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn hash_bytes(content: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content);
    format!("{:x}", hasher.finalize())
}

pub(crate) fn ensure_blobs_dir(root: &Path) -> Result<PathBuf, ManifestError> {
    let blobs_dir = crate::state::dir(root).join("blobs");
    fs::create_dir_all(&blobs_dir).map_err(ManifestError::Storage)?;
    Ok(blobs_dir)
}

pub(crate) fn load_existing_blobs(blobs_dir: &Path) -> HashSet<String> {
    let Ok(entries) = fs::read_dir(blobs_dir) else {
        return HashSet::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect()
}

fn validate_existing_blob(path: &Path, content: &[u8]) -> Result<(), ManifestError> {
    let metadata = fs::symlink_metadata(path).map_err(ManifestError::Storage)?;
    if !metadata.is_file() || metadata.len() != content.len() as u64 {
        return Err(ManifestError::Storage(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "existing blob is not a matching regular file",
        )));
    }
    let mut bytes = Vec::new();
    let mut options = fs::OpenOptions::new();
    crate::platform::open_nofollow(options.read(true).write(true));
    let file = options.open(path).map_err(ManifestError::Storage)?;
    (&file)
        .take(content.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(ManifestError::Storage)?;
    if bytes != content {
        return Err(ManifestError::Storage(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "existing blob content differs",
        )));
    }
    sync_blob_data(&file).map_err(ManifestError::Storage)?;
    Ok(())
}

pub(crate) fn sync_blobs_dir(blobs_dir: &Path) -> Result<(), ManifestError> {
    crate::conversation::sync_directory(blobs_dir).map_err(ManifestError::Storage)
}

fn sync_blob_data(file: &fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // Rust's sync_data issues F_FULLFSYNC on Apple. Flush the device once at batch end.
        loop {
            if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    file.sync_data()
}

/// Atomically stores a synced blob without per-file directory fsync.
/// Returns `Ok(true)` if a new blob was written, `Ok(false)` if an existing blob was reused.
pub(crate) fn store_blob_batched(
    blobs_dir: &Path,
    hash: &str,
    content: &[u8],
    known_blobs: &Mutex<HashSet<String>>,
) -> Result<bool, ManifestError> {
    if let Ok(guard) = known_blobs.lock() {
        if guard.contains(hash) {
            return Ok(false);
        }
    }
    let blob_path = blobs_dir.join(hash);
    if blob_path.exists() {
        validate_existing_blob(&blob_path, content)?;
        if let Ok(mut guard) = known_blobs.lock() {
            guard.insert(hash.to_owned());
        }
        return Ok(false);
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = blobs_dir.join(format!(".tmp.{hash}.{}.{seq}", std::process::id()));
    let mut file = fs::File::create_new(&tmp_path).map_err(ManifestError::Storage)?;
    let write_res = file
        .write_all(content)
        .and_then(|()| file.flush())
        .and_then(|()| sync_blob_data(&file));
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(ManifestError::Storage(err));
    }
    // Publish without replacing an existing blob, including across snapshot processes.
    let publish = fs::hard_link(&tmp_path, &blob_path);
    let _ = fs::remove_file(&tmp_path);
    let stored = match publish {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            validate_existing_blob(&blob_path, content)?;
            false
        }
        Err(err) => return Err(ManifestError::Storage(err)),
    };
    let mut guard = known_blobs.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(hash.to_owned());
    Ok(stored)
}

/// Stores a blob in content-addressed storage `<state dir>/blobs/<sha256>` (see `crate::state`).
/// Flushes and fsyncs both the blob file and its directory.
pub fn store_blob(root: &Path, content: &[u8]) -> Result<String, ManifestError> {
    let hash = hash_bytes(content);
    let blobs_dir = ensure_blobs_dir(root)?;

    store_blob_batched(&blobs_dir, &hash, content, &Mutex::new(HashSet::new()))?;
    fs::OpenOptions::new()
        .write(true)
        .open(blobs_dir.join(&hash))
        .and_then(|file| file.sync_all())
        .map_err(ManifestError::Storage)?;
    sync_blobs_dir(&blobs_dir)?;

    Ok(hash)
}

/// Reads a content-addressed blob from `<state dir>/blobs/<sha256>` (see `crate::state`).
pub fn read_blob(root: &Path, hash: &str) -> Result<Vec<u8>, ManifestError> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ManifestError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid blob hash",
        )));
    }
    let blob_path = crate::state::dir(root).join("blobs").join(hash);
    let bytes = fs::read(&blob_path).map_err(|source| ManifestError::BlobNotFound {
        hash: hash.to_string(),
        source,
    })?;
    let actual = hash_bytes(&bytes);
    if actual != hash {
        return Err(ManifestError::Conflict {
            path: PathBuf::from(hash),
            reason: format!("blob integrity check failed (expected {hash}, got {actual})"),
        });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn concurrent_batches_publish_each_blob_once() {
        let dir = tempfile::tempdir().unwrap();
        let barrier = Barrier::new(16);
        let content = vec![42; 64 * 1024];
        let hash = hash_bytes(&content);
        let stored = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        let known = Mutex::new(HashSet::new());
                        barrier.wait();
                        store_blob_batched(dir.path(), &hash, &content, &known).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .filter(|stored| *stored)
                .count()
        });
        assert_eq!(stored, 1);
        assert_eq!(fs::read(dir.path().join(hash)).unwrap(), content);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn existing_and_failed_blobs_do_not_claim_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = dir.path().join("blobs");
        let known = Mutex::new(HashSet::new());
        let content = b"snapshot";
        let hash = hash_bytes(content);
        assert!(store_blob_batched(&blobs, &hash, content, &known).is_err());
        assert!(known.lock().unwrap().is_empty());
        fs::create_dir(&blobs).unwrap();
        assert!(store_blob_batched(&blobs, &hash, content, &known).unwrap());
        assert!(!store_blob_batched(&blobs, &hash, content, &known).unwrap());
        let other_batch = Mutex::new(HashSet::new());
        assert!(!store_blob_batched(&blobs, &hash, content, &other_batch).unwrap());
        assert_eq!(fs::read(blobs.join(&hash)).unwrap(), content);
        fs::write(blobs.join(&hash), b"corrupt!").unwrap();
        assert!(store_blob_batched(&blobs, &hash, content, &Mutex::new(HashSet::new())).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn failed_write_is_not_published() {
        const CHILD: &str = "DEVCODE_TEST_BLOB_WRITE_LIMIT";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "manifest::blob::tests::failed_write_is_not_published",
                ])
                .env(CHILD, "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Limit only this subprocess so parallel tests retain their normal file limits.
        unsafe {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
        }
        let known = Mutex::new(HashSet::new());
        assert!(store_blob_batched(dir.path(), &hash_bytes(b"data"), b"data", &known).is_err());
        assert!(known.lock().unwrap().is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
