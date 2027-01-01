//! State-directory garbage collection (ARCH §4.2, NFR-7).
//!
//! The last 20 completed step manifests per session and all unresolved recovery snapshots stay.
//! Older completed manifests can expire. Blobs are content
//! addressed and shared, so a blob is removed only when no remaining manifest or recovery
//! snapshot references it and the blob itself is older than the retention window.
//! Writers and GC coordinate through `<state>/gc.lock`; dry-run is advisory.

use crate::manifest::{GuardSetSnapshot, ManifestError, StepManifest};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// NFR-7: checkpoints are auto-pruned at seven days.
pub const RETENTION_SECS: u64 = 7 * 24 * 60 * 60;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    pub dry_run: bool,
    pub manifests_removed: usize,
    pub manifests_kept: usize,
    pub blobs_removed: usize,
    pub blobs_kept: usize,
}

impl GcReport {
    pub fn summary(&self) -> String {
        if self.dry_run {
            format!(
                "gc dry-run: would remove {} manifests and {} blobs; would keep {} manifests and {} blobs",
                self.manifests_removed, self.blobs_removed, self.manifests_kept, self.blobs_kept
            )
        } else {
            format!(
                "gc: removed {} manifests and {} blobs; kept {} manifests and {} blobs",
                self.manifests_removed, self.blobs_removed, self.manifests_kept, self.blobs_kept
            )
        }
    }
}

pub fn gc(root: &Path) -> Result<GcReport, ManifestError> {
    gc_dir(&crate::state::dir(root), now_secs(), RETENTION_SECS)
}

pub fn gc_dry_run(root: &Path) -> Result<GcReport, ManifestError> {
    gc_dir_dry_run(&crate::state::dir(root), now_secs(), RETENTION_SECS)
}

/// Operates on an explicit state directory so the retention rules are testable without
/// touching the developer's real state.
pub fn gc_dir(state_dir: &Path, now: u64, retention_secs: u64) -> Result<GcReport, ManifestError> {
    gc_dir_with_mode(state_dir, now, retention_secs, false)
}

pub fn gc_dir_dry_run(
    state_dir: &Path,
    now: u64,
    retention_secs: u64,
) -> Result<GcReport, ManifestError> {
    gc_dir_with_mode(state_dir, now, retention_secs, true)
}

fn gc_dir_with_mode(
    state_dir: &Path,
    now: u64,
    retention_secs: u64,
    dry_run: bool,
) -> Result<GcReport, ManifestError> {
    if !dry_run && !state_dir.exists() {
        return Ok(GcReport::default());
    }
    let _lock = if dry_run {
        None
    } else {
        Some(
            crate::manifest::StateLock::try_exclusive(state_dir)?.ok_or_else(|| {
                ManifestError::Conflict {
                    path: state_dir.join("gc.lock"),
                    reason: "garbage collection skipped because state is in use".into(),
                }
            })?,
        )
    };
    let mut report = GcReport {
        dry_run,
        ..GcReport::default()
    };
    let manifests_dir = state_dir.join("manifests");
    let recovery_dir = state_dir.join("recovery");
    let blobs_dir = state_dir.join("blobs");

    // Preflight every manifest and unresolved recovery snapshot before deleting anything.
    let mut manifests = Vec::new();
    let mut seen_sessions = Vec::new();
    for session in read_dirs(&manifests_dir)? {
        let session_name = session
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        seen_sessions.push(session_name.clone());
        for path in read_files(&session, "json")? {
            let bytes = fs::read(&path).map_err(|e| metadata_error(&path, e))?;
            let manifest: StepManifest =
                serde_json::from_slice(&bytes).map_err(|e| metadata_error(&path, e))?;
            if manifest.session_id != session_name
                || path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<usize>().ok())
                    != Some(manifest.step_id)
            {
                return Err(ManifestError::Conflict {
                    path,
                    reason: "manifest path and identity do not match".into(),
                });
            }
            manifests.push((path, manifest));
        }
    }

    let mut recovery_snapshots = Vec::new();
    for session in read_dirs(&recovery_dir)? {
        for path in read_files(&session, "json")? {
            let bytes = fs::read(&path).map_err(|e| metadata_error(&path, e))?;
            let snapshot: GuardSetSnapshot =
                serde_json::from_slice(&bytes).map_err(|e| metadata_error(&path, e))?;
            recovery_snapshots.push(snapshot);
        }
    }
    recovery_snapshots.extend(read_managed_snapshots(&state_dir.join("managed"))?);

    // Keep the newest 20 completed checkpoints in every session, plus all unresolved steps.
    let mut completed_by_session: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for (_, manifest) in manifests.iter().filter(|(_, m)| m.post_state.is_some()) {
        completed_by_session
            .entry(manifest.session_id.clone())
            .or_default()
            .push(manifest.step_id);
    }
    let mut retained_steps = std::collections::HashMap::<String, HashSet<usize>>::new();
    for (session, mut steps) in completed_by_session {
        steps.sort_unstable_by(|a, b| b.cmp(a));
        retained_steps.insert(session, steps.into_iter().take(20).collect());
    }

    let mut kept_manifests = Vec::new();
    let mut remove_manifests = Vec::new();
    for (path, manifest) in manifests {
        let complete = manifest.post_state.is_some();
        let within_last_twenty = retained_steps
            .get(&manifest.session_id)
            .is_some_and(|steps| steps.contains(&manifest.step_id));
        if complete && !within_last_twenty && is_aged(&path, now, retention_secs) {
            report.manifests_removed += 1;
            remove_manifests.push(path);
        } else {
            report.manifests_kept += 1;
            kept_manifests.push(manifest);
        }
    }

    let mut referenced = HashSet::new();
    for manifest in &kept_manifests {
        for record in manifest
            .pre_state
            .iter()
            .chain(manifest.post_state.iter().flatten())
        {
            if let Some(hash) = record.blob_ref.as_ref().or(record.sha256.as_ref()) {
                referenced.insert(hash.clone());
            }
        }
    }
    for snapshot in &recovery_snapshots {
        for fingerprint in snapshot.files.values() {
            if let Some(hash) = &fingerprint.sha256 {
                referenced.insert(hash.clone());
            }
        }
    }

    let mut remove_blobs = Vec::new();
    for blob in read_blob_files(&blobs_dir)? {
        let name = blob
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if referenced.contains(&name) || !is_aged(&blob, now, retention_secs) {
            report.blobs_kept += 1;
        } else {
            report.blobs_removed += 1;
            remove_blobs.push(blob);
        }
    }

    if !dry_run {
        let mut changed_dirs = HashSet::new();
        let mut pruned_through: std::collections::HashMap<PathBuf, usize> =
            std::collections::HashMap::new();
        for path in &remove_manifests {
            let dir = path.with_file_name("");
            if let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<usize>().ok())
            {
                let entry = pruned_through.entry(dir.clone()).or_insert(id);
                *entry = (*entry).max(id);
            }
            changed_dirs.insert(dir);
        }
        // Persist the marker before deleting manifests, so interrupted GC fails closed.
        for (dir, max_id) in pruned_through {
            let marker = dir.join(".pruned_through");
            let prev = match fs::read_to_string(&marker) {
                Ok(text) => text
                    .trim()
                    .parse::<usize>()
                    .map_err(|e| metadata_error(&marker, e))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(ManifestError::Io(e)),
            };
            let tmp = dir.join(format!(".pruned_through.{}.tmp", std::process::id()));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .map_err(ManifestError::Io)?;
            let result = (|| -> std::io::Result<()> {
                use std::io::Write;
                write!(file, "{}", prev.max(max_id))?;
                file.sync_all()?;
                drop(file);
                fs::rename(&tmp, &marker)?;
                crate::conversation::sync_directory(&dir)
            })();
            if let Err(e) = result {
                let _ = fs::remove_file(&tmp);
                return Err(ManifestError::Io(e));
            }
        }
        for path in remove_manifests {
            fs::remove_file(path).map_err(ManifestError::Io)?;
        }
        // Persist reference removal before reclaiming the corresponding blobs.
        for dir in changed_dirs {
            crate::conversation::sync_directory(&dir).map_err(ManifestError::Io)?;
        }
        #[cfg(test)]
        if std::env::var_os("DEVCODE_TEST_GC_CRASH_DIR").as_deref() == Some(state_dir.as_os_str()) {
            std::process::exit(77);
        }
        for blob in remove_blobs {
            if fs::remove_file(blob).is_err() {
                report.blobs_removed -= 1;
                report.blobs_kept += 1;
            }
        }
        let sessions = seen_sessions.iter().map(|name| manifests_dir.join(name));
        for dir in sessions.chain(read_dirs(&recovery_dir)?) {
            // A crash between write and rename leaves the temporary file behind.
            for path in read_entries(&dir)?.iter().map(fs::DirEntry::path) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let temporary = name.starts_with('.') && name.contains(".tmp");
                if temporary && is_aged(&path, now, retention_secs) {
                    let _ = fs::remove_file(&path);
                }
            }
            if fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_none()) {
                let _ = fs::remove_dir(&dir);
            }
        }
    }

    Ok(report)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// A file is aged when its modification time is at least `retention_secs` before `now`.
/// A future timestamp (clock skew) counts as fresh.
fn is_aged(path: &Path, now: u64, retention_secs: u64) -> bool {
    let Ok(modified) = fs::metadata(path).and_then(|m| m.modified()) else {
        return false;
    };
    let secs = modified
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(now);
    now.saturating_sub(secs) >= retention_secs
}

fn read_dirs(dir: &Path) -> Result<Vec<PathBuf>, ManifestError> {
    let mut dirs = Vec::new();
    for entry in read_entries(dir)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| metadata_error(dir, e))?;
        if kind.is_symlink() {
            return Err(metadata_error(
                &path,
                "unexpected symlink in state directory",
            ));
        }
        if kind.is_dir() {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

fn read_files(dir: &Path, extension: &str) -> Result<Vec<PathBuf>, ManifestError> {
    let mut files = Vec::new();
    for entry in read_entries(dir)? {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(extension) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| metadata_error(dir, e))?;
        if !kind.is_file() {
            return Err(metadata_error(&path, "expected regular state file"));
        }
        files.push(path);
    }
    Ok(files)
}

fn read_blob_files(dir: &Path) -> Result<Vec<PathBuf>, ManifestError> {
    let mut files = Vec::new();
    for entry in read_entries(dir)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| metadata_error(dir, e))?;
        if kind.is_symlink() {
            return Err(metadata_error(
                &path,
                "unexpected symlink in blob directory",
            ));
        }
        if kind.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

fn read_managed_snapshots(dir: &Path) -> Result<Vec<GuardSetSnapshot>, ManifestError> {
    let mut snapshots = Vec::new();
    for entry in read_entries(dir)? {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".before.json"))
        {
            continue;
        }
        let kind = entry.file_type().map_err(|e| metadata_error(dir, e))?;
        if !kind.is_file() {
            return Err(metadata_error(&path, "expected regular managed snapshot"));
        }
        let bytes = fs::read(&path).map_err(|e| metadata_error(&path, e))?;
        let snapshot: GuardSetSnapshot =
            serde_json::from_slice(&bytes).map_err(|e| metadata_error(&path, e))?;
        snapshots.push(snapshot);
    }
    Ok(snapshots)
}

fn read_entries(dir: &Path) -> Result<Vec<fs::DirEntry>, ManifestError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(metadata_error(dir, e)),
    };
    entries
        .map(|entry| entry.map_err(|e| metadata_error(dir, e)))
        .collect()
}

fn metadata_error(path: &Path, error: impl std::fmt::Display) -> ManifestError {
    ManifestError::Conflict {
        path: path.to_path_buf(),
        reason: format!("cannot safely garbage collect: {error}"),
    }
}

#[test]
fn restart_after_manifest_prune() {
    const CHILD: &str = "DEVCODE_TEST_GC_CRASH_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        gc_dir(Path::new(&dir), now_secs(), 0).unwrap();
        panic!("GC failed to stop before sweeping blobs");
    }
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let session = state.join("manifests/test");
    fs::create_dir_all(&session).unwrap();
    let blobs = state.join("blobs");
    fs::create_dir(&blobs).unwrap();
    fs::write(blobs.join("old"), "old").unwrap();
    fs::write(blobs.join("shared"), "shared").unwrap();
    for step in 0..21 {
        let hash = if step == 0 { "old" } else { "shared" };
        let manifest = serde_json::json!({
            "session_id":"test", "step_id":step, "timestamp":0,
            "pre_state":[{"path":"src","exists":true,"blob_ref":hash}], "post_state":[]
        });
        fs::write(session.join(format!("{step}.json")), manifest.to_string()).unwrap();
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "manifest::gc::restart_after_manifest_prune"])
        .env(CHILD, state)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(77));
    assert!(!session.join("0.json").exists());
    assert!(blobs.join("old").exists());
    let report = gc_dir(state, now_secs(), 0).unwrap();
    assert_eq!((report.manifests_kept, report.blobs_removed), (20, 1));
    assert_eq!(fs::read(blobs.join("shared")).unwrap(), b"shared");
    assert!(!blobs.join("old").exists());
}
