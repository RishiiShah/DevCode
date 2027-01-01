use crate::manifest::blob::{hash_bytes, read_blob};
use crate::manifest::record::{load_manifest, save_manifest, FileType, PathRecord, StepManifest};
use crate::manifest::ManifestError;
use crate::platform::{can_change_entries, set_mode, symlink};
use std::collections::{BTreeSet, HashSet};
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
    /// Paths that a step changed without rollback protection. Rollback leaves them as they are.
    pub unprotected_paths: Vec<PathBuf>,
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

/// Lists the step id and path of each `<step>.json` manifest in a session directory.
fn step_files(session_dir: &Path) -> Result<Vec<(usize, PathBuf)>, ManifestError> {
    let mut steps = Vec::new();
    for entry in fs::read_dir(session_dir).map_err(ManifestError::Io)? {
        let path = entry.map_err(ManifestError::Io)?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str());
        if let Some(id) = stem.and_then(|s| s.parse().ok()) {
            steps.push((id, path));
        }
    }
    Ok(steps)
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

    let mut steps_to_rollback: Vec<usize> = step_files(&session_dir)?
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| target_step.is_none_or(|target| *id >= target))
        .collect();
    steps_to_rollback.sort_unstable_by(|a, b| b.cmp(a));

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
    let mut unprotected = BTreeSet::new();
    for &id in &steps_to_rollback {
        let mut m = load_manifest(root, session_id, id)?;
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
        let unknown = m.pre_state.iter().filter(|r| r.content_unknown());
        let unknown: HashSet<PathBuf> = unknown.map(|r| r.path.clone()).collect();
        m.pre_state.retain(|r| !unknown.contains(&r.path));
        if let Some(post) = &mut m.post_state {
            post.retain(|r| !unknown.contains(&r.path));
        }
        unprotected.append(&mut m.unprotected.drain(..).collect());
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
    let mut created = HashSet::new();
    let mut replaced_by_folder = HashSet::new();
    for m in &manifests {
        created.extend(m.pre_state.iter().filter(|r| !r.exists).map(|r| &r.path));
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
                let was_file = |r: &PathRecord| {
                    r.path == post.path && r.exists && r.file_type != Some(FileType::Dir)
                };
                if meta_opt.as_ref().is_some_and(|meta| meta.is_dir())
                    && m.pre_state.iter().any(was_file)
                    && can_remove(&full_path, &post.path, &created)
                {
                    replaced_by_folder.insert(&post.path);
                } else if meta_opt.is_some() {
                    let reason = if meta_opt.is_some_and(|meta| meta.is_dir()) {
                        "a folder is in its place, and rollback cannot remove all of it"
                    } else {
                        "path was created externally since step completion"
                    };
                    return Err(ManifestError::Conflict {
                        path: post.path.clone(),
                        reason: reason.to_string(),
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
                    if Some(hash_bytes(&content)) != post.sha256 {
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
            // A path that did not exist can be inside a folder that replaced a file.
            if pre.exists
                && pre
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
                if fs::symlink_metadata(&full_path).is_ok() {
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
                if replaced_by_folder.remove(&pre.path) {
                    if let Err(source) = remove_empty_folders(&full_path) {
                        return Err(ManifestError::PartialRecovery {
                            restored: restored_paths,
                            failed_path: pre.path.clone(),
                            source,
                        });
                    }
                }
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
                            let actual_sha = hash_bytes(&written);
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
                        if fs::symlink_metadata(&full_path).is_ok() {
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

    // The record of an earlier step can still cover a path that a later step left unprotected.
    let covered = |path: &PathBuf| restored_paths.contains(path) || removed_paths.contains(path);
    unprotected.retain(|path| !covered(path));

    Ok(RollbackReport {
        restored_paths,
        removed_paths,
        unprotected_paths: unprotected.into_iter().collect(),
    })
}

/// True when the folder at `dir` can be emptied, and holds only files from `created` and the folders
/// that lead to them.
fn can_remove(dir: &Path, relative: &Path, created: &HashSet<&PathBuf>) -> bool {
    let known = |entry: std::io::Result<fs::DirEntry>| -> std::io::Result<bool> {
        let entry = entry?;
        let path = relative.join(entry.file_name());
        if !entry.file_type()?.is_dir() {
            return Ok(created.contains(&path));
        }
        Ok(created.iter().any(|file| file.starts_with(&path))
            && can_remove(&entry.path(), &path, created))
    };
    can_change_entries(dir)
        && fs::read_dir(dir)
            .is_ok_and(|mut entries| entries.all(|entry| known(entry).unwrap_or(false)))
}

/// Removes a folder tree without files. `remove_dir` refuses a folder that holds anything.
fn remove_empty_folders(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_empty_folders(&entry.path())?;
        }
    }
    fs::remove_dir(dir)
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
            for (id, _) in step_files(&path)? {
                let ts = load_manifest(root, &name, id)
                    .map(|m| m.timestamp_ms())
                    .unwrap_or(0);
                max_ts = Some(max_ts.map_or(ts, |prev| prev.max(ts)));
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
    let (latest_session, timestamp) = &sessions[0];

    let report = rollback_locked(root, latest_session, target_step)?;
    // The record of an undone step would conflict with every later rollback.
    prune_manifests_from(root, latest_session, target_step.unwrap_or(0))?;
    // An empty record keeps the time of the undone steps, so this session stays the latest one. Without
    // it, a repeated rollback could undo another session.
    save_manifest(
        root,
        &StepManifest {
            session_id: latest_session.clone(),
            step_id: target_step.unwrap_or(0),
            timestamp: *timestamp,
            pre_state: Vec::new(),
            post_state: Some(Vec::new()),
            rollback: None,
            unprotected: Vec::new(),
        },
    )?;
    Ok(report)
}

/// Removes manifest records at or above `min_step_id` for `session_id` after a rewind or rollback.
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
    for (id, path) in step_files(&session_dir)? {
        if id >= min_step_id {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ManifestError::Io(e)),
            }
        }
    }
    Ok(())
}
