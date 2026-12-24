use crate::manifest::blob::read_blob;
use crate::manifest::record::{load_manifest, FileType, StepManifest};
use crate::manifest::ManifestError;
use crate::platform::{set_mode, symlink};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Validates that a manifest/recovery relative path stays strictly inside `root`
/// and does not traverse outside via `..`, absolute components, or symlinked parents.
fn validate_relative_path(
    root: &Path,
    canonical_root: Option<&Path>,
    path: &Path,
    reason: &str,
) -> Result<PathBuf, ManifestError> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(ManifestError::Conflict {
            path: path.to_path_buf(),
            reason: reason.into(),
        });
    }
    let full = root.join(path);
    if let Some(canon_root) = canonical_root {
        // Check the deepest existing ancestor (including dangling symlinks) stays inside canon_root.
        for anc in full.ancestors() {
            if anc == root || anc == canon_root {
                break;
            }
            if fs::symlink_metadata(anc).is_ok() {
                match fs::canonicalize(anc) {
                    Ok(resolved) if resolved.starts_with(canon_root) => {}
                    _ => {
                        return Err(ManifestError::Conflict {
                            path: path.to_path_buf(),
                            reason: reason.into(),
                        });
                    }
                }
                break;
            }
        }
    }
    Ok(full)
}

/// Extracts a pre-command snapshot without overwriting the working tree.
pub fn recover_snapshot(root: &Path, session: &str, step: usize) -> Result<PathBuf, ManifestError> {
    crate::manifest::validate_session_id(session)?;
    let _lock = crate::manifest::StateLock::shared(root)?;
    let source = crate::state::dir(root)
        .join("recovery")
        .join(session)
        .join(format!("{step}.json"));
    let data = fs::read(source).map_err(ManifestError::Io)?;
    let snapshot: crate::manifest::GuardSetSnapshot =
        serde_json::from_slice(&data).map_err(ManifestError::Serialization)?;
    for (path, record) in &snapshot.files {
        validate_relative_path(root, None, path, "invalid recovery path")?;
        if record.file_type == FileType::File {
            let hash = record
                .sha256
                .as_ref()
                .ok_or_else(|| ManifestError::Conflict {
                    path: path.clone(),
                    reason: "missing recovery blob".into(),
                })?;
            read_blob(root, hash)?;
        }
        if path
            .ancestors()
            .skip(1)
            .any(|p| snapshot.files.contains_key(p))
        {
            return Err(ManifestError::Conflict {
                path: path.clone(),
                reason: "recovery path has a non-directory parent".into(),
            });
        }
    }
    let dest = crate::state::dir(root)
        .join("recovered")
        .join(session)
        .join(step.to_string());
    fs::create_dir_all(
        dest.parent()
            .ok_or_else(|| ManifestError::Io(std::io::Error::other("invalid destination")))?,
    )
    .map_err(ManifestError::Io)?;
    fs::create_dir(&dest).map_err(ManifestError::Io)?;
    for (path, record) in &snapshot.files {
        let target = dest.join(path);
        fs::create_dir_all(
            target
                .parent()
                .ok_or_else(|| ManifestError::Io(std::io::Error::other("invalid path")))?,
        )
        .map_err(ManifestError::Io)?;
        match record.file_type {
            FileType::File => {
                let hash = record
                    .sha256
                    .as_ref()
                    .ok_or_else(|| ManifestError::Io(std::io::Error::other("missing blob")))?;
                fs::write(&target, read_blob(root, hash)?).map_err(ManifestError::Io)?;
                set_mode(&target, record.mode).map_err(ManifestError::Io)?;
            }
            FileType::Symlink => {
                let link = record.symlink_target.as_ref().ok_or_else(|| {
                    ManifestError::Io(std::io::Error::other("missing symlink target"))
                })?;
                symlink(link, &target).map_err(ManifestError::Io)?;
            }
            FileType::Dir => {
                return Err(ManifestError::Io(std::io::Error::other(
                    "unexpected directory",
                )));
            }
        }
    }
    Ok(dest)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RollbackReport {
    pub restored_paths: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
}

/// Rolls back session mutations down to target_step (or the entire session if None) in reverse step order.
/// Preflights every touched path against recorded post-state before applying changes.
/// Never reads HEAD or git index, never mutates git index.
pub fn rollback(
    root: &Path,
    session_id: &str,
    target_step: Option<usize>,
) -> Result<RollbackReport, ManifestError> {
    let _lock = crate::manifest::StateLock::shared(root)?;
    rollback_locked(root, session_id, target_step)
}

fn rollback_locked(
    root: &Path,
    session_id: &str,
    target_step: Option<usize>,
) -> Result<RollbackReport, ManifestError> {
    crate::manifest::validate_session_id(session_id)?;
    let session_dir = crate::state::dir(root).join("manifests").join(session_id);
    if !session_dir.exists() {
        return Ok(RollbackReport::default());
    }

    let mut step_ids = Vec::new();
    for entry in fs::read_dir(&session_dir).map_err(ManifestError::Io)? {
        let entry = entry.map_err(ManifestError::Io)?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if let Ok(id) = stem.parse::<usize>() {
                    step_ids.push(id);
                }
            }
        }
    }

    step_ids.sort_unstable_by(|a, b| b.cmp(a));

    let steps_to_rollback: Vec<usize> = match target_step {
        Some(target) => step_ids.into_iter().filter(|&id| id >= target).collect(),
        None => step_ids,
    };

    let marker = session_dir.join(".pruned_through");
    match fs::read_to_string(&marker) {
        Ok(text) => {
            let pruned_through =
                text.trim()
                    .parse::<usize>()
                    .map_err(|e| ManifestError::Conflict {
                        path: marker.clone(),
                        reason: format!("invalid GC pruning marker: {e}"),
                    })?;
            match target_step {
                Some(target) if target > pruned_through => {}
                Some(target) => {
                    return Err(ManifestError::Conflict {
                            path: PathBuf::from(format!("manifests/{session_id}")),
                            reason: format!(
                                "cannot roll back to step {target}: steps through {pruned_through} were pruned by GC"
                            ),
                        });
                }
                None => {
                    return Err(ManifestError::Conflict {
                            path: PathBuf::from(format!("manifests/{session_id}")),
                            reason: format!(
                                "cannot roll back the entire session: steps through {pruned_through} were pruned by GC"
                            ),
                        });
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(ManifestError::Io(e)),
    }
    if steps_to_rollback.is_empty() {
        return Ok(RollbackReport::default());
    }

    let mut manifests: Vec<StepManifest> = Vec::new();
    for &id in &steps_to_rollback {
        let m = load_manifest(root, session_id, id)?;
        if m.rollback.as_deref() == Some("unavailable") {
            let recovery = crate::state::dir(root)
                .join("recovery")
                .join(session_id)
                .join(format!("{id}.json"));
            return Err(ManifestError::Conflict {
                path: PathBuf::from("<workspace>"),
                reason: if recovery.exists() {
                    format!(
                        "changes of step {id} could not be recorded (rollback: unavailable); extract the earlier files with `devcode recover {session_id} {id}`"
                    )
                } else {
                    format!("step {id} ran under OVERRIDE_NO_SNAPSHOT (rollback: unavailable)")
                },
            });
        }
        manifests.push(m);
    }

    let canonical_root = fs::canonicalize(root).map_err(ManifestError::Io)?;
    let mut non_dir_pre_paths = std::collections::HashSet::new();
    for m in &manifests {
        for pre in &m.pre_state {
            if pre.exists && pre.file_type != Some(FileType::Dir) {
                non_dir_pre_paths.insert(pre.path.clone());
            }
        }
    }
    let mut expected = std::collections::HashMap::new();
    for m in &manifests {
        let post_records = match &m.post_state {
            Some(records) => records,
            None => return Err(ManifestError::IncompleteStepRecord { step_id: m.step_id }),
        };

        for post in post_records {
            let full_path = validate_relative_path(
                root,
                Some(&canonical_root),
                &post.path,
                "invalid rollback path",
            )?;
            if let Some(later_pre) = expected.get(&post.path) {
                if later_pre != post {
                    return Err(ManifestError::Conflict {
                        path: post.path.clone(),
                        reason: "intervening state differs from earlier post-state".into(),
                    });
                }
                continue;
            }
            let meta_opt = fs::symlink_metadata(&full_path).ok();

            if !post.exists {
                if meta_opt.is_some() {
                    return Err(ManifestError::Conflict {
                        path: post.path.clone(),
                        reason: "path was created externally since step completion".to_string(),
                    });
                }
            } else {
                let meta = match meta_opt {
                    Some(m) => m,
                    None => {
                        return Err(ManifestError::Conflict {
                            path: post.path.clone(),
                            reason: "path was deleted externally since step completion".to_string(),
                        });
                    }
                };

                let cur_type = if meta.file_type().is_symlink() {
                    FileType::Symlink
                } else if meta.file_type().is_dir() {
                    FileType::Dir
                } else {
                    FileType::File
                };

                if Some(cur_type) != post.file_type {
                    return Err(ManifestError::Conflict {
                        path: post.path.clone(),
                        reason: "file type changed externally".to_string(),
                    });
                }

                if cur_type != FileType::Symlink
                    && post
                        .mode
                        .is_some_and(|mode| mode & 0o7777 != crate::platform::mode(&meta) & 0o7777)
                {
                    return Err(ManifestError::Conflict {
                        path: post.path.clone(),
                        reason: "file permissions modified externally since step completion".into(),
                    });
                }

                if cur_type == FileType::File {
                    let content = fs::read(&full_path).map_err(ManifestError::Io)?;
                    let mut hasher = Sha256::new();
                    hasher.update(&content);
                    let cur_hash = format!("{:x}", hasher.finalize());

                    if Some(cur_hash) != post.sha256 {
                        return Err(ManifestError::Conflict {
                            path: post.path.clone(),
                            reason: "file content modified externally since step completion"
                                .to_string(),
                        });
                    }
                } else if cur_type == FileType::Symlink {
                    let target = fs::read_link(&full_path).map_err(ManifestError::Io)?;
                    if Some(target) != post.symlink_target {
                        return Err(ManifestError::Conflict {
                            path: post.path.clone(),
                            reason: "symlink target modified externally".to_string(),
                        });
                    }
                }
            }
        }
        for pre in &m.pre_state {
            validate_relative_path(
                root,
                Some(&canonical_root),
                &pre.path,
                "invalid rollback path",
            )?;
            if pre
                .path
                .ancestors()
                .skip(1)
                .any(|p| !p.as_os_str().is_empty() && non_dir_pre_paths.contains(p))
            {
                return Err(ManifestError::Conflict {
                    path: pre.path.clone(),
                    reason: "rollback path has a non-directory parent in manifest".into(),
                });
            }
            if let Some(blob) = &pre.blob_ref {
                read_blob(root, blob)?;
            }
            expected.insert(pre.path.clone(), pre.clone());
        }
    }

    let mut restored_paths = Vec::new();
    let mut removed_paths = Vec::new();

    for m in &manifests {
        for pre in &m.pre_state {
            let full_path = validate_relative_path(
                root,
                Some(&canonical_root),
                &pre.path,
                "invalid rollback path",
            )?;

            if !pre.exists {
                if full_path.exists() || fs::symlink_metadata(&full_path).is_ok() {
                    let res = if full_path.is_dir()
                        && !fs::symlink_metadata(&full_path)
                            .map(|m| m.file_type().is_symlink())
                            .unwrap_or(false)
                    {
                        fs::remove_dir(&full_path)
                    } else {
                        fs::remove_file(&full_path)
                    };
                    if let Err(source) = res {
                        return Err(ManifestError::PartialRecovery {
                            restored: restored_paths,
                            failed_path: pre.path.clone(),
                            source,
                        });
                    }
                    removed_paths.push(pre.path.clone());
                }
            } else {
                if pre.file_type != Some(FileType::File) {
                    if let Some(parent) = full_path.parent() {
                        fs::create_dir_all(parent).map_err(ManifestError::Io)?;
                    }
                }

                match pre.file_type {
                    Some(FileType::File) => {
                        let blob_ref = match &pre.blob_ref {
                            Some(r) => r,
                            None => {
                                return Err(ManifestError::Conflict {
                                    path: pre.path.clone(),
                                    reason: "missing blob reference in pre-state".to_string(),
                                });
                            }
                        };
                        let bytes = read_blob(root, blob_ref)?;
                        if fs::symlink_metadata(&full_path)
                            .is_ok_and(|m| m.file_type().is_symlink())
                        {
                            fs::remove_file(&full_path).map_err(|source| {
                                ManifestError::PartialRecovery {
                                    restored: restored_paths.clone(),
                                    failed_path: pre.path.clone(),
                                    source,
                                }
                            })?;
                        }
                        if let Err(source) =
                            crate::guard::write_workspace_file(root, &pre.path, &bytes, pre.mode)
                        {
                            return Err(ManifestError::PartialRecovery {
                                restored: restored_paths,
                                failed_path: pre.path.clone(),
                                source,
                            });
                        }
                        if let Some(expected_sha) = &pre.sha256 {
                            let written = fs::read(&full_path).map_err(|source| {
                                ManifestError::PartialRecovery {
                                    restored: restored_paths.clone(),
                                    failed_path: pre.path.clone(),
                                    source,
                                }
                            })?;
                            let actual_sha = format!("{:x}", Sha256::digest(&written));
                            if actual_sha != *expected_sha {
                                return Err(ManifestError::Conflict {
                                    path: pre.path.clone(),
                                    reason: format!(
                                        "post-restore sha256 mismatch (expected {expected_sha}, got {actual_sha})"
                                    ),
                                });
                            }
                        }
                        restored_paths.push(pre.path.clone());
                    }
                    Some(FileType::Symlink) => {
                        let target =
                            pre.symlink_target
                                .as_ref()
                                .ok_or_else(|| ManifestError::Conflict {
                                    path: pre.path.clone(),
                                    reason: "missing symlink target in pre-state".into(),
                                })?;
                        if full_path.exists() || fs::symlink_metadata(&full_path).is_ok() {
                            fs::remove_file(&full_path).map_err(|source| {
                                ManifestError::PartialRecovery {
                                    restored: restored_paths.clone(),
                                    failed_path: pre.path.clone(),
                                    source,
                                }
                            })?;
                        }
                        if let Err(source) = symlink(target, &full_path) {
                            return Err(ManifestError::PartialRecovery {
                                restored: restored_paths,
                                failed_path: pre.path.clone(),
                                source,
                            });
                        }
                        restored_paths.push(pre.path.clone());
                    }
                    Some(FileType::Dir) => {
                        if let Err(source) = fs::create_dir_all(&full_path) {
                            return Err(ManifestError::PartialRecovery {
                                restored: restored_paths,
                                failed_path: pre.path.clone(),
                                source,
                            });
                        }
                        if let Some(mode) = pre.mode {
                            if let Err(source) = set_mode(&full_path, mode) {
                                return Err(ManifestError::PartialRecovery {
                                    restored: restored_paths,
                                    failed_path: pre.path.clone(),
                                    source,
                                });
                            }
                        }
                        restored_paths.push(pre.path.clone());
                    }
                    None => {}
                }
            }
        }
    }

    Ok(RollbackReport {
        restored_paths,
        removed_paths,
    })
}

/// Finds the latest active session in the project's state manifests and rolls it back.
pub fn rollback_latest(
    root: &Path,
    target_step: Option<usize>,
) -> Result<RollbackReport, ManifestError> {
    let _lock = crate::manifest::StateLock::shared(root)?;
    let manifests_dir = crate::state::dir(root).join("manifests");
    if !manifests_dir.exists() {
        return Err(ManifestError::ManifestNotFound {
            session_id: "latest".to_string(),
            step_id: 0,
        });
    }

    let mut sessions: Vec<(String, u64)> = Vec::new();
    for entry in fs::read_dir(&manifests_dir).map_err(ManifestError::Io)? {
        let entry = entry.map_err(ManifestError::Io)?;
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            let mut max_ts: Option<u64> = None;
            for f in fs::read_dir(&path).map_err(ManifestError::Io)? {
                let f = f.map_err(ManifestError::Io)?;
                let fp = f.path();
                if fp.extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Some(id) = fp
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| s.parse::<usize>().ok())
                    {
                        let ts = load_manifest(root, &name, id)
                            .map(|m| m.timestamp_ms())
                            .unwrap_or(0);
                        max_ts = Some(max_ts.map_or(ts, |prev| prev.max(ts)));
                    }
                }
            }
            let Some(latest_ts) = max_ts else {
                continue;
            };
            sessions.push((name, latest_ts));
        }
    }

    if sessions.is_empty() {
        return Err(ManifestError::ManifestNotFound {
            session_id: "latest".to_string(),
            step_id: 0,
        });
    }

    sessions.sort_by_key(|a| std::cmp::Reverse(a.1));
    let latest_session = &sessions[0].0;

    rollback_locked(root, latest_session, target_step)
}

/// Removes manifest records at or above `min_step_id` for `session_id` after a rewind.
pub fn prune_manifests_from(
    root: &Path,
    session_id: &str,
    min_step_id: usize,
) -> Result<(), ManifestError> {
    crate::manifest::validate_session_id(session_id)?;
    let _lock = crate::manifest::StateLock::shared(root)?;
    let session_dir = crate::state::dir(root).join("manifests").join(session_id);
    if !session_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&session_dir).map_err(ManifestError::Io)? {
        let entry = entry.map_err(ManifestError::Io)?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            if let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<usize>().ok())
            {
                if id >= min_step_id {
                    match fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(ManifestError::Io(e)),
                    }
                }
            }
        }
    }
    Ok(())
}
