use crate::manifest::blob::store_blob;
use crate::manifest::ManifestError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileType {
    File,
    Symlink,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRecord {
    pub path: PathBuf,
    pub exists: bool,
    pub file_type: Option<FileType>,
    pub symlink_target: Option<PathBuf>,
    pub mode: Option<u32>,
    pub sha256: Option<String>,
    pub blob_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepManifest {
    pub session_id: String,
    pub step_id: usize,
    /// Unix time in milliseconds. Edit manifests from older releases hold seconds.
    pub timestamp: u64,
    pub pre_state: Vec<PathRecord>,
    pub post_state: Option<Vec<PathRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback: Option<String>,
    /// Changed paths that rollback does not restore or remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unprotected: Vec<PathBuf>,
}

impl PathRecord {
    /// True for a file that could have existed before the step with content that was not saved.
    /// Rollback leaves it alone.
    pub(crate) fn content_unknown(&self) -> bool {
        self.exists && self.file_type == Some(FileType::File) && self.sha256.is_none()
    }
}

impl StepManifest {
    /// Values below 1e11 are seconds: as milliseconds they would date from before 1974.
    pub(crate) fn timestamp_ms(&self) -> u64 {
        if self.timestamp < 100_000_000_000 {
            self.timestamp * 1000
        } else {
            self.timestamp
        }
    }
}

/// Records the exact pre-step or post-step state of a path on disk.
/// For regular files, the content is captured and stored in blob storage.
pub fn record_path(root: &Path, rel_path: &Path) -> Result<PathRecord, ManifestError> {
    if rel_path.as_os_str().is_empty()
        || rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(ManifestError::Conflict {
            path: rel_path.to_path_buf(),
            reason: "invalid record path".into(),
        });
    }
    crate::guard::canonicalize(root, rel_path.parent().unwrap_or_else(|| Path::new(""))).map_err(
        |e| ManifestError::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, e)),
    )?;
    let full_path = root.join(rel_path);

    let meta = match fs::symlink_metadata(&full_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PathRecord {
                path: rel_path.to_path_buf(),
                exists: false,
                file_type: None,
                symlink_target: None,
                mode: None,
                sha256: None,
                blob_ref: None,
            });
        }
        Err(e) => return Err(ManifestError::Io(e)),
    };

    let mode = crate::platform::mode(&meta);

    if meta.file_type().is_symlink() {
        let target = fs::read_link(&full_path).map_err(ManifestError::Io)?;
        Ok(PathRecord {
            path: rel_path.to_path_buf(),
            exists: true,
            file_type: Some(FileType::Symlink),
            symlink_target: Some(target),
            mode: Some(mode),
            sha256: None,
            blob_ref: None,
        })
    } else if meta.file_type().is_dir() {
        Ok(PathRecord {
            path: rel_path.to_path_buf(),
            exists: true,
            file_type: Some(FileType::Dir),
            symlink_target: None,
            mode: Some(mode),
            sha256: None,
            blob_ref: None,
        })
    } else if meta.file_type().is_file() {
        let content = fs::read(&full_path).map_err(ManifestError::Io)?;
        let blob_hash = store_blob(root, &content)?;
        Ok(PathRecord {
            path: rel_path.to_path_buf(),
            exists: true,
            file_type: Some(FileType::File),
            symlink_target: None,
            mode: Some(mode),
            sha256: Some(blob_hash.clone()),
            blob_ref: Some(blob_hash),
        })
    } else {
        Err(ManifestError::Conflict {
            path: rel_path.to_path_buf(),
            reason: "unsupported file type".into(),
        })
    }
}

/// Captures pre-mutation state for the given paths, publishes the manifest,
/// and fsyncs the file and directory.
pub fn capture(
    root: &Path,
    session_id: &str,
    step_id: usize,
    paths: &[&Path],
) -> Result<StepManifest, ManifestError> {
    super::validate_session_id(session_id)?;
    let _lock = super::StateLock::shared(root)?;
    let mut pre_state = Vec::new();

    for path in paths {
        let rel_path = if path.is_absolute() {
            path.strip_prefix(root).map_err(|_| {
                ManifestError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "path outside root",
                ))
            })?
        } else {
            path
        };
        let rec = record_path(root, rel_path)?;
        pre_state.push(rec);
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let manifest = StepManifest {
        session_id: session_id.to_string(),
        step_id,
        timestamp,
        pre_state,
        post_state: None,
        rollback: None,
        unprotected: Vec::new(),
    };

    save_manifest(root, &manifest)?;
    Ok(manifest)
}

/// Records post-mutation state for all paths present in the manifest.
pub fn record_post(
    root: &Path,
    session_id: &str,
    step_id: usize,
) -> Result<StepManifest, ManifestError> {
    let _lock = super::StateLock::shared(root)?;
    let mut manifest = load_manifest(root, session_id, step_id)?;

    let mut post_state = Vec::new();
    for pre in &manifest.pre_state {
        let post = record_path(root, &pre.path)?;
        post_state.push(post);
    }

    manifest.post_state = Some(post_state);
    save_manifest(root, &manifest)?;
    Ok(manifest)
}

pub fn save_manifest(root: &Path, manifest: &StepManifest) -> Result<(), ManifestError> {
    super::validate_session_id(&manifest.session_id)?;
    let manifest_dir = crate::state::dir(root)
        .join("manifests")
        .join(&manifest.session_id);
    fs::create_dir_all(&manifest_dir).map_err(ManifestError::Storage)?;

    let manifest_path = manifest_dir.join(format!("{}.json", manifest.step_id));
    let json = serde_json::to_string_pretty(manifest).map_err(ManifestError::Serialization)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = manifest_dir.join(format!(
        ".{}.json.tmp.{}.{}",
        manifest.step_id,
        std::process::id(),
        nanos
    ));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&tmp_path, &manifest_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(ManifestError::Storage(err));
    }

    if let Ok(dir) = fs::File::open(&manifest_dir) {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Publishes a complete new snapshot file, or none: a crash leaves only a hidden temporary file,
/// which garbage collection skips. Fails when `path` exists.
pub(crate) fn publish_snapshot(
    path: &Path,
    snapshot: &super::GuardSetSnapshot,
) -> std::io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.tmp.{}.{nanos}", std::process::id()));
    let json = serde_json::to_vec(snapshot)?;
    let mut file = fs::File::create_new(&temp)?;
    let written = file.write_all(&json).and_then(|()| file.sync_all());
    drop(file);
    // Unlike a rename, a link never replaces recovery data that another step or session holds.
    let published = written.and_then(|()| fs::hard_link(&temp, path));
    let _ = fs::remove_file(&temp);
    published?;
    crate::conversation::sync_directory(path.parent().unwrap_or_else(|| Path::new("")))
}

pub fn load_manifest(
    root: &Path,
    session_id: &str,
    step_id: usize,
) -> Result<StepManifest, ManifestError> {
    super::validate_session_id(session_id)?;
    let manifest_path = crate::state::dir(root)
        .join("manifests")
        .join(session_id)
        .join(format!("{}.json", step_id));

    let content = fs::read_to_string(&manifest_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ManifestError::ManifestNotFound {
                session_id: session_id.to_string(),
                step_id,
            }
        } else {
            ManifestError::Io(e)
        }
    })?;

    let manifest: StepManifest =
        serde_json::from_str(&content).map_err(ManifestError::Serialization)?;
    if manifest.session_id != session_id || manifest.step_id != step_id {
        return Err(ManifestError::Conflict {
            path: manifest_path,
            reason: "manifest identity mismatch".into(),
        });
    }
    Ok(manifest)
}

#[test]
fn a_published_snapshot_is_complete_and_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("1.json");
    let mut snapshot = super::GuardSetSnapshot::default();
    publish_snapshot(&path, &snapshot).unwrap();
    let first = fs::read(&path).unwrap();
    serde_json::from_slice::<super::GuardSetSnapshot>(&first).unwrap();

    snapshot.total_blob_bytes = 7;
    let error = publish_snapshot(&path, &snapshot).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
