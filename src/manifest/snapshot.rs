use crate::manifest::blob::{
    ensure_blobs_dir, hash_bytes, load_existing_blobs, store_blob_batched, sync_blobs_dir,
};
use crate::manifest::record::FileType;
use crate::manifest::ManifestError;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// Size and mtime of each file over `MAX_PER_FILE_BYTES`. These files are not protected.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub oversized: HashMap<PathBuf, (u64, u128)>,
    /// The ignore rules that each walked folder sets, to see which folders got other rules.
    #[serde(skip)]
    pub ignore_rules: HashMap<PathBuf, String>,
    /// When this snapshot was complete, by the clock that stamps files.
    #[serde(skip)]
    pub taken: Option<SystemTime>,
    /// Files that are not in the previous snapshot but are older than it.
    #[serde(skip)]
    pub older: HashSet<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReconcileResult {
    pub created: Vec<PathBuf>,
    pub modified: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
    /// Changes that rollback does not cover: files over the size cap, files that appeared where
    /// an ignore rule changed, and files older than the command that it moved here.
    pub unprotected: Vec<PathBuf>,
}

impl ReconcileResult {
    pub(crate) fn unprotected_note(&self) -> Option<String> {
        const LISTED: usize = 20;
        let paths = self.unprotected.iter().take(LISTED);
        let paths: Vec<String> = paths.map(|p| crate::platform::slashed(p)).collect();
        let more = match self.unprotected.len().saturating_sub(LISTED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        (!paths.is_empty()).then(|| {
            format!(
                "not protected by rollback (over {} MB, or possibly older than the command): {}{more}",
                MAX_PER_FILE_BYTES / (1024 * 1024),
                paths.join(", ")
            )
        })
    }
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

fn guard_set_walker(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(false);
    builder.git_ignore(true);
    builder.git_global(true);
    builder.git_exclude(true);

    if !root.join(".git").exists() {
        let mut ov = ignore::overrides::OverrideBuilder::new(root);
        for dir in DERIVED_DIRS {
            let _ = ov.add(&format!("!{}/**", dir));
            let _ = ov.add(&format!("!{}", dir));
        }
        if let Ok(built) = ov.build() {
            builder.overrides(built);
        }
    }
    builder
}

/// Fingerprints what `guard_set_walker` reads in one folder to decide what it ignores there.
fn folder_ignore_rules(dir: &Path) -> String {
    let git = dir.join(".git");
    let mut rules = format!("{} {}", git.exists(), dir.join(".jj").exists());
    let mut files = vec![dir.join(".gitignore"), dir.join(".ignore")];
    if git.is_file() {
        // A linked worktree keeps its exclude file in the main repository.
        let line = |path: &Path| fs::read_to_string(path).unwrap_or_default();
        let pointer = line(&git);
        let linked = dir.join(pointer.trim().trim_start_matches("gitdir: "));
        let common = line(&linked.join("commondir"));
        files.push(linked.join(common.trim()).join("info/exclude"));
        files.push(git);
    } else {
        files.push(git.join("info/exclude"));
    }
    for bytes in files.iter().map(fs::read) {
        rules.push(' ');
        rules.push_str(&bytes.map(|b| hash_bytes(&b)).unwrap_or_default());
    }
    rules
}

/// The rules of the root also hold those from outside it: parent folders and the global file.
fn root_ignore_rules(root: &Path) -> String {
    let absolute = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut rules: Vec<String> = absolute.ancestors().map(folder_ignore_rules).collect();
    let global = ignore::gitignore::gitconfig_excludes_path().and_then(|path| fs::read(path).ok());
    rules.extend(global.map(|bytes| hash_bytes(&bytes)));
    rules.join("\n")
}

pub(crate) fn excluded_guard_path(rel_path: &Path) -> bool {
    rel_path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.eq_ignore_ascii_case(".devcode") || s == ".git"
    })
}

/// Lists every guard-set path without reading file contents or writing blobs.
/// Used to report the real unprotected paths when an approved no-snapshot run is allowed.
pub fn list_guard_set_paths(root: &Path) -> Result<Vec<PathBuf>, ManifestError> {
    let mut paths = Vec::new();
    for result in guard_set_walker(root).build() {
        let entry = result.map_err(|e| ManifestError::Io(std::io::Error::other(e)))?;
        let path = entry.path();
        let rel_path = match path.strip_prefix(root) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel,
            _ => continue,
        };
        if excluded_guard_path(rel_path) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(_) => {
                fs::symlink_metadata(path).map_err(|source| ManifestError::UnreadableFile {
                    path: rel_path.to_path_buf(),
                    source,
                })?
            }
        };
        if meta.file_type().is_dir() {
            continue;
        }
        paths.push(rel_path.to_path_buf());
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Snapshots non-ignored workspace files, excluding .devcode/, within 5,000-file and 50 MB budgets.
/// Reuses previous snapshot metadata to skip hashing unchanged paths.
pub fn snapshot_guard_set(
    root: &Path,
    previous: Option<&GuardSetSnapshot>,
) -> Result<GuardSetSnapshot, ManifestError> {
    take_snapshot(root, previous, true)
}

/// Snapshots the state after a command. The command already ran, so new content beyond the blob
/// budget is hashed but not stored: rollback needs only the hash of a post-state.
pub(crate) fn snapshot_after_command(
    root: &Path,
    before: &GuardSetSnapshot,
) -> Result<GuardSetSnapshot, ManifestError> {
    take_snapshot(root, Some(before), false)
}

/// Lists the files from `before` that still exist but that the walk no longer returns, because the
/// command added an ignore rule. Without them, reconciliation would call them deleted.
fn hidden_files(
    root: &Path,
    before: &GuardSetSnapshot,
    found: &[(PathBuf, Option<fs::Metadata>)],
) -> Vec<PathBuf> {
    let found: HashSet<&Path> = found.iter().map(|(path, _)| path.as_path()).collect();
    // Compare listed names: a lookup by path follows linked folders and can ignore case.
    let list = |folder: &Path| -> std::io::Result<HashSet<PathBuf>> {
        let relative = folder.strip_prefix(root).unwrap_or(folder);
        if folder.canonicalize()? != root.canonicalize()?.join(relative) {
            return Ok(HashSet::new());
        }
        let entries = fs::read_dir(folder)?;
        entries.map(|entry| Ok(entry?.path())).collect()
    };
    let mut folders: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
    let known = before.files.keys().chain(before.oversized.keys());
    let missing = known.map(|path| root.join(path));
    missing
        .filter(|path| !found.contains(path.as_path()))
        .filter(|path| {
            let folder = path.parent().unwrap_or(root);
            let names = folders
                .entry(folder.to_path_buf())
                .or_insert_with(|| list(folder).unwrap_or_default());
            names.contains(path)
        })
        .collect()
}

/// The current time as the file system stamps it. The system clock can run a few milliseconds ahead
/// of file times, which would make a file that the command creates look older than the command.
fn file_clock(root: &Path) -> std::io::Result<SystemTime> {
    let state = crate::state::dir(root);
    fs::create_dir_all(&state)?;
    let probe = state.join(".clock");
    fs::write(&probe, "0")?;
    fs::metadata(&probe)?.modified()
}

/// A move keeps the creation and modification times. A copy or an unpacked archive can keep the
/// modification time too; it counts as older, because the original can be gone.
fn older_than(meta: &fs::Metadata, time: SystemTime) -> bool {
    let times = [meta.created(), meta.modified()];
    times.into_iter().flatten().any(|stamp| stamp < time)
}

fn take_snapshot(
    root: &Path,
    previous: Option<&GuardSetSnapshot>,
    enforce_blob_budget: bool,
) -> Result<GuardSetSnapshot, ManifestError> {
    let builder = guard_set_walker(root);
    let existing_blobs = load_existing_blobs(&crate::state::dir(root).join("blobs"));

    let mut current_files: HashMap<PathBuf, FileFingerprint> = previous
        .map(|p| HashMap::with_capacity(p.files.len()))
        .unwrap_or_default();
    let mut pending: Vec<PendingFile> = Vec::new();
    let mut oversized = HashMap::new();
    let mut older = HashSet::new();
    let mut ignore_rules = HashMap::from([(PathBuf::new(), root_ignore_rules(root))]);

    let mut found = Vec::new();
    for result in builder.build() {
        let entry = result.map_err(|e| ManifestError::Io(std::io::Error::other(e)))?;
        let meta = entry.metadata().ok();
        found.push((entry.into_path(), meta));
    }
    if let Some(before) = previous.filter(|_| !enforce_blob_budget) {
        let hidden = hidden_files(root, before, &found);
        found.extend(hidden.into_iter().map(|path| (path, None)));
    }

    for (path, meta) in &found {
        let rel_path = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };

        if rel_path.as_os_str().is_empty() {
            continue;
        }

        if excluded_guard_path(rel_path) {
            continue;
        }

        let meta = match meta {
            Some(m) => m.clone(),
            None => fs::symlink_metadata(path).map_err(|source| ManifestError::UnreadableFile {
                path: rel_path.to_path_buf(),
                source,
            })?,
        };

        if meta.file_type().is_dir() {
            ignore_rules.insert(rel_path.to_path_buf(), folder_ignore_rules(path));
            continue;
        }

        if !meta.file_type().is_file() && !meta.file_type().is_symlink() {
            return Err(ManifestError::Conflict {
                path: rel_path.to_path_buf(),
                reason: "unsupported file type".into(),
            });
        }
        if current_files.len() + pending.len() >= MAX_GUARD_SET_FILES {
            return Err(ManifestError::BudgetExceeded(format!(
                "guard set exceeded file count ceiling of {}",
                MAX_GUARD_SET_FILES
            )));
        }

        if let Some(before) = previous {
            let new = !before.files.contains_key(rel_path);
            if new && before.taken.is_some_and(|time| older_than(&meta, time)) {
                older.insert(rel_path.to_path_buf());
            }
        }

        let size = meta.len();
        let mode = crate::platform::mode(&meta);
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let ctime_ns = crate::platform::ctime_ns(&meta);
        let inode = crate::platform::inode(&meta);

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
            } else {
                oversized.insert(rel_path.to_path_buf(), (size, mtime_ns));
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
                    symlink_target: Some(fs::read_link(path).map_err(|source| {
                        ManifestError::UnreadableFile {
                            path: rel_path.to_path_buf(),
                            source,
                        }
                    })?),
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

    // Count only newly stored unique blob bytes per snapshot so post-command
    // reconciliation does not double-count `previous.total_blob_bytes`.
    let mut total_blob_bytes = 0;
    if !pending.is_empty() {
        let need_blobs = pending.iter().any(|p| !p.oversized_hash_only);
        let blobs_dir = if need_blobs {
            Some(ensure_blobs_dir(root)?)
        } else {
            None
        };
        let known_blobs = Mutex::new(std::collections::HashSet::new());
        let budget_counter = AtomicU64::new(0);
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
                            enforce_blob_budget,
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

        if let Some(dir) = &blobs_dir {
            sync_blobs_dir(dir)?;
        }
        total_blob_bytes = budget_counter.load(Ordering::Relaxed);
    }

    Ok(GuardSetSnapshot {
        files: current_files,
        total_blob_bytes,
        oversized,
        ignore_rules,
        taken: Some(file_clock(root).map_err(ManifestError::Storage)?),
        older,
    })
}

fn hash_large_file(item: &PendingFile) -> Result<(PathBuf, FileFingerprint), ManifestError> {
    use sha2::{Digest, Sha256};
    let unreadable = |source| ManifestError::UnreadableFile {
        path: item.rel_path.clone(),
        source,
    };
    let mut file = fs::File::open(&item.full_path).map_err(unreadable)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = file.read(&mut buffer).map_err(unreadable)?;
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
    enforce_blob_budget: bool,
) -> Result<(PathBuf, FileFingerprint), ManifestError> {
    let content = fs::read(&item.full_path).map_err(|source| ManifestError::UnreadableFile {
        path: item.rel_path.clone(),
        source,
    })?;
    let len = content.len() as u64;
    let hash = hash_bytes(&content);
    // Count only unique newly stored blob bytes (ARCH §6.4.5).
    let over_budget =
        budget_counter.load(Ordering::Relaxed).saturating_add(len) > MAX_TOTAL_BLOB_BYTES;
    if (enforce_blob_budget || !over_budget)
        && store_blob_batched(blobs_dir, &hash, &content, known_blobs)?
    {
        let prev = budget_counter.fetch_add(len, Ordering::Relaxed);
        if enforce_blob_budget && prev.saturating_add(len) > MAX_TOTAL_BLOB_BYTES {
            return Err(ManifestError::BudgetExceeded(
                "total blob bytes exceeded ceiling of 50 MB".to_string(),
            ));
        }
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

pub fn reconcile(before: &GuardSetSnapshot, after: &GuardSetSnapshot) -> ReconcileResult {
    let mut created = Vec::new();
    let mut modified = Vec::new();
    let mut deleted = Vec::new();
    let mut maybe_older = Vec::new();
    // A folder that the walk did not see before is new, unless a rule above it changed.
    let changed_rules: std::collections::HashSet<&Path> = after
        .ignore_rules
        .iter()
        .filter(|(dir, rules)| {
            before
                .ignore_rules
                .get(*dir)
                .is_some_and(|old| old != *rules)
        })
        .map(|(dir, _)| dir.as_path())
        .collect();

    // Rollback restores a deleted file from its saved content, so a moved copy of it can go.
    let content = |fp: &FileFingerprint| (fp.sha256.clone(), fp.symlink_target.clone());
    let gone = before.files.iter();
    let gone = gone.filter(|(path, _)| !after.files.contains_key(*path));
    let saved: HashSet<_> = gone.map(|(_, fp)| content(fp)).collect();

    for (path, after_fp) in &after.files {
        match before.files.get(path) {
            // It was there before, over the size cap: rollback must not delete it.
            None if before.oversized.contains_key(path) => {}
            None if path.ancestors().any(|dir| changed_rules.contains(dir)) => {
                maybe_older.push(path)
            }
            None if after.older.contains(path) && !saved.contains(&content(after_fp)) => {
                maybe_older.push(path)
            }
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

    let changed = after.oversized.iter();
    let changed = changed.filter(|(path, state)| before.oversized.get(*path) != Some(state));
    let gone = before.oversized.keys();
    let gone = gone.filter(|path| !after.oversized.contains_key(*path));
    let mut unprotected: Vec<PathBuf> = changed
        .map(|(path, _)| path)
        .chain(gone)
        .chain(maybe_older)
        .cloned()
        .collect();

    unprotected.sort();
    created.sort();
    modified.sort();
    deleted.sort();

    ReconcileResult {
        created,
        modified,
        deleted,
        unprotected,
    }
}
