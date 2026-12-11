use crate::manifest::blob::{
    ensure_blobs_dir, hash_bytes, load_existing_blobs, store_blob_batched, sync_blobs_dir,
};
use crate::manifest::record::FileType;
use crate::manifest::ManifestError;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

pub const MAX_GUARD_SET_FILES: usize = 5_000;
pub const MAX_TOTAL_BLOB_BYTES: u64 = 50 * 1024 * 1024; // 50 MB
pub const MAX_PER_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MB
const MAX_HASH_WORKERS: usize = 4;

pub const DERIVED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    "__pycache__",
    ".cache",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFingerprint {
    pub file_type: FileType,
    pub size: u64,
    pub mtime_ns: u128,
    #[serde(default)]
    pub ctime_ns: i128,
    #[serde(default)]
    pub inode: u64,
    pub mode: u32,
    pub sha256: Option<String>,
    #[serde(default)]
    pub symlink_target: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GuardSetSnapshot {
    pub files: HashMap<PathBuf, FileFingerprint>,
    pub total_blob_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReconcileResult {
    pub created: Vec<PathBuf>,
    pub modified: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
}

struct PendingFile {
    full_path: PathBuf,
    rel_path: PathBuf,
    size: u64,
    mtime_ns: u128,
    ctime_ns: i128,
    inode: u64,
    mode: u32,
    oversized_hash_only: bool,
}

fn metadata_ctime_ns(meta: &fs::Metadata) -> i128 {
    (meta.ctime() as i128) * 1_000_000_000 + (meta.ctime_nsec() as i128)
}

type WorkerSlot = Mutex<Option<Result<(PathBuf, FileFingerprint), ManifestError>>>;

fn can_reuse_fingerprint(
    prev: &FileFingerprint,
    candidate: &FileFingerprint,
    existing_blobs: &std::collections::HashSet<String>,
) -> bool {
    if prev.file_type != candidate.file_type
        || prev.size != candidate.size
        || prev.mtime_ns != candidate.mtime_ns
        || prev.mode != candidate.mode
    {
        return false;
    }
    if (prev.ctime_ns != 0 || prev.inode != 0)
        && (prev.ctime_ns != candidate.ctime_ns || prev.inode != candidate.inode)
    {
        return false;
    }
    prev.sha256
        .as_ref()
        .is_some_and(|h| existing_blobs.contains(h))
}

/// Snapshots the guard set (all non-ignored workspace files excluding .devcode/).
/// Checks budgets (5,000 files, 50 MB blob storage). Uses previous snapshot + metadata
/// (`size`, `mtime_ns`, `ctime_ns`, `inode`, `mode`, existing blobs) for incremental hashing
/// and bounded parallel hashing/blob storage for new or changed paths.
pub fn snapshot_guard_set(
    root: &Path,
    previous: Option<&GuardSetSnapshot>,
) -> Result<GuardSetSnapshot, ManifestError> {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(false);
    builder.git_ignore(true);
    builder.git_global(true);
    builder.git_exclude(true);

    let is_git = root.join(".git").exists();
    if !is_git {
        let mut ov = ignore::overrides::OverrideBuilder::new(root);
        for dir in DERIVED_DIRS {
            let _ = ov.add(&format!("!{}/**", dir));
            let _ = ov.add(&format!("!{}", dir));
        }
        if let Ok(built) = ov.build() {
            builder.overrides(built);
        }
    }

    let blobs_dir_probe = crate::state::dir(root).join("blobs");
    let existing_blobs = load_existing_blobs(&blobs_dir_probe);

    let mut current_files: HashMap<PathBuf, FileFingerprint> = previous
        .map(|p| HashMap::with_capacity(p.files.len()))
        .unwrap_or_default();
    let base_blob_bytes = previous.map(|p| p.total_blob_bytes).unwrap_or(0);
    let mut pending: Vec<PendingFile> = Vec::new();

    for result in builder.build() {
        let entry = result.map_err(|e| ManifestError::Io(std::io::Error::other(e)))?;

        let path = entry.path();
        let rel_path = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };

        if rel_path.as_os_str().is_empty() {
            continue;
        }

        // Exclude .devcode/ case-insensitively
        let is_devcode = rel_path.components().any(|c| {
            c.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(".devcode")
        });
        if is_devcode {
            continue;
        }

        // Exclude .git directory
        let is_git_dir = rel_path
            .components()
            .any(|c| c.as_os_str().to_string_lossy() == ".git");
        if is_git_dir {
            continue;
        }

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => fs::symlink_metadata(path).map_err(ManifestError::Io)?,
        };

        if meta.file_type().is_dir() {
            continue;
        }

        if current_files.len() + pending.len() >= MAX_GUARD_SET_FILES {
            return Err(ManifestError::BudgetExceeded(format!(
                "guard set exceeded file count ceiling of {}",
                MAX_GUARD_SET_FILES
            )));
        }

        let size = meta.len();
        let mode = meta.permissions().mode();
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let ctime_ns = metadata_ctime_ns(&meta);
        let inode = meta.ino();

        if size > MAX_PER_FILE_BYTES {
            if previous.is_some_and(|p| p.files.contains_key(rel_path)) {
                pending.push(PendingFile {
                    full_path: path.to_path_buf(),
                    rel_path: rel_path.to_path_buf(),
                    size,
                    mtime_ns,
                    ctime_ns,
                    inode,
                    mode,
                    oversized_hash_only: true,
                });
            }
            continue;
        }

        let file_type = if meta.file_type().is_symlink() {
            FileType::Symlink
        } else {
            FileType::File
        };

        if file_type == FileType::Symlink {
            current_files.insert(
                rel_path.to_path_buf(),
                FileFingerprint {
                    file_type,
                    size,
                    mtime_ns,
                    ctime_ns,
                    inode,
                    mode,
                    sha256: None,
                    symlink_target: Some(fs::read_link(path).map_err(ManifestError::Io)?),
                },
            );
            continue;
        }

        if let Some(prev) = previous.and_then(|p| p.files.get(rel_path)) {
            let mut candidate = FileFingerprint {
                file_type,
                size,
                mtime_ns,
                ctime_ns,
                inode,
                mode,
                sha256: None,
                symlink_target: None,
            };
            if can_reuse_fingerprint(prev, &candidate, &existing_blobs) {
                candidate.sha256 = prev.sha256.clone();
                current_files.insert(rel_path.to_path_buf(), candidate);
                continue;
            }
        }

        pending.push(PendingFile {
            full_path: path.to_path_buf(),
            rel_path: rel_path.to_path_buf(),
            size,
            mtime_ns,
            ctime_ns,
            inode,
            mode,
            oversized_hash_only: false,
        });
    }

    let mut total_blob_bytes = base_blob_bytes;
    if !pending.is_empty() {
        let need_blobs = pending.iter().any(|p| !p.oversized_hash_only);
        let blobs_dir = if need_blobs {
            Some(ensure_blobs_dir(root)?)
        } else {
            None
        };
        let known_blobs = Mutex::new(existing_blobs);
        let budget_counter = AtomicU64::new(base_blob_bytes);
        let wrote_any = AtomicBool::new(false);
        let cursor = AtomicUsize::new(0);
        let worker_count = std::thread::available_parallelism()
            .map_or(2, |n| n.get().clamp(2, MAX_HASH_WORKERS))
            .min(pending.len());
        let results: Vec<WorkerSlot> = (0..pending.len()).map(|_| Mutex::new(None)).collect();

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| loop {
                    let idx = cursor.fetch_add(1, Ordering::Relaxed);
                    if idx >= pending.len() {
                        break;
                    }
                    let item = &pending[idx];
                    let res = if item.oversized_hash_only {
                        hash_large_file(item)
                    } else {
                        process_regular_file(
                            item,
                            blobs_dir.as_deref().expect("blobs_dir"),
                            &known_blobs,
                            &budget_counter,
                            &wrote_any,
                        )
                    };
                    if let Ok(mut slot) = results[idx].lock() {
                        *slot = Some(res);
                    }
                });
            }
        });

        for slot in results {
            let (rel, fp) = slot.into_inner().ok().flatten().ok_or_else(|| {
                ManifestError::Io(std::io::Error::other("missing worker result"))
            })??;
            current_files.insert(rel, fp);
        }

        if wrote_any.load(Ordering::Relaxed) {
            if let Some(dir) = &blobs_dir {
                sync_blobs_dir(dir)?;
            }
        }
        total_blob_bytes = budget_counter.load(Ordering::Relaxed);
    }

    Ok(GuardSetSnapshot {
        files: current_files,
        total_blob_bytes,
    })
}

fn hash_large_file(item: &PendingFile) -> Result<(PathBuf, FileFingerprint), ManifestError> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(&item.full_path).map_err(ManifestError::Io)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = file.read(&mut buffer).map_err(ManifestError::Io)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok((
        item.rel_path.clone(),
        FileFingerprint {
            file_type: FileType::File,
            size: item.size,
            mtime_ns: item.mtime_ns,
            ctime_ns: item.ctime_ns,
            inode: item.inode,
            mode: item.mode,
            sha256: Some(format!("{:x}", hash.finalize())),
            symlink_target: None,
        },
    ))
}

fn process_regular_file(
    item: &PendingFile,
    blobs_dir: &Path,
    known_blobs: &Mutex<std::collections::HashSet<String>>,
    budget_counter: &AtomicU64,
    wrote_any: &AtomicBool,
) -> Result<(PathBuf, FileFingerprint), ManifestError> {
    let content = fs::read(&item.full_path).map_err(ManifestError::Io)?;
    let len = content.len() as u64;
    let prev = budget_counter.fetch_add(len, Ordering::Relaxed);
    if prev.saturating_add(len) > MAX_TOTAL_BLOB_BYTES {
        return Err(ManifestError::BudgetExceeded(
            "total blob bytes exceeded ceiling of 50 MB".to_string(),
        ));
    }
    let hash = hash_bytes(&content);
    if store_blob_batched(blobs_dir, &hash, &content, known_blobs)? {
        wrote_any.store(true, Ordering::Relaxed);
    }
    Ok((
        item.rel_path.clone(),
        FileFingerprint {
            file_type: FileType::File,
            size: item.size,
            mtime_ns: item.mtime_ns,
            ctime_ns: item.ctime_ns,
            inode: item.inode,
            mode: item.mode,
            sha256: Some(hash),
            symlink_target: None,
        },
    ))
}

fn content_equal(a: &FileFingerprint, b: &FileFingerprint) -> bool {
    a.file_type == b.file_type
        && a.size == b.size
        && a.mode == b.mode
        && a.sha256 == b.sha256
        && a.symlink_target == b.symlink_target
}

/// Reconciles differences between pre-command and post-command snapshots.
pub fn reconcile(before: &GuardSetSnapshot, after: &GuardSetSnapshot) -> ReconcileResult {
    let mut created = Vec::new();
    let mut modified = Vec::new();
    let mut deleted = Vec::new();

    for (path, after_fp) in &after.files {
        match before.files.get(path) {
            None => created.push(path.clone()),
            Some(before_fp) => {
                if !content_equal(before_fp, after_fp) {
                    modified.push(path.clone());
                }
            }
        }
    }

    for path in before.files.keys() {
        if !after.files.contains_key(path) {
            deleted.push(path.clone());
        }
    }

    created.sort();
    modified.sort();
    deleted.sort();

    ReconcileResult {
        created,
        modified,
        deleted,
    }
}
