use crate::manifest::ManifestError;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Computes hex SHA-256 of `content`.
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
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_str()?;
            (!s.starts_with('.')).then(|| s.to_owned())
        })
        .collect()
}

pub(crate) fn sync_blobs_dir(blobs_dir: &Path) -> Result<(), ManifestError> {
    if let Ok(dir) = fs::File::open(blobs_dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Atomically stores a content-addressed blob in batch mode without per-file directory fsync.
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
        if let Ok(mut guard) = known_blobs.lock() {
            guard.insert(hash.to_owned());
        }
        return Ok(false);
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = blobs_dir.join(format!(".tmp.{hash}.{}.{seq}", std::process::id()));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(content)?;
        file.flush()?;
        fs::rename(&tmp_path, &blob_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(ManifestError::Storage(err));
    }
    if let Ok(mut guard) = known_blobs.lock() {
        guard.insert(hash.to_owned());
    }
    Ok(true)
}

/// Stores a blob in content-addressed storage `<state dir>/blobs/<sha256>` (see `crate::state`).
/// Flushes and fsyncs both the blob file and its directory.
pub fn store_blob(root: &Path, content: &[u8]) -> Result<String, ManifestError> {
    let hash = hash_bytes(content);
    let blobs_dir = ensure_blobs_dir(root)?;

    let blob_path = blobs_dir.join(&hash);
    if !blob_path.exists() {
        let mut file = fs::File::create(&blob_path).map_err(ManifestError::Storage)?;
        file.write_all(content).map_err(ManifestError::Storage)?;
        file.flush().map_err(ManifestError::Storage)?;
        file.sync_all().map_err(ManifestError::Storage)?;

        // Fsync parent directory
        let _ = sync_blobs_dir(&blobs_dir);
    }

    Ok(hash)
}

/// Reads a content-addressed blob from `<state dir>/blobs/<sha256>` (see `crate::state`).
pub fn read_blob(root: &Path, hash: &str) -> Result<Vec<u8>, ManifestError> {
    let blob_path = crate::state::dir(root).join("blobs").join(hash);
    fs::read(&blob_path).map_err(|source| ManifestError::BlobNotFound {
        hash: hash.to_string(),
        source,
    })
}
