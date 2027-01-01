use crate::agent::sse::sleep_cancellable;
use crate::agent::{CancelToken, ModelError, ToolRegistry};
use crate::gate::{ToolKind, ToolLog};
use crate::manifest::record::{load_manifest, PathRecord, StepManifest};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct SessionState {
    pub log: ToolLog,
    pub manifest: Option<StepManifest>,
    pub changes: Vec<(PathBuf, String, String)>,
    /// True when a snapshot blob is missing, so a changed file has no diff available.
    pub missing_snapshot: bool,
}

impl SessionState {
    /// Unified diff of every change in this session.
    pub fn diff(&self) -> String {
        self.changes
            .iter()
            .map(|(path, old, new)| crate::approval::format_diff(old, new, &path.to_string_lossy()))
            .collect()
    }
}

pub fn session_state(tools: &ToolRegistry) -> Result<SessionState, ModelError> {
    let Some(shared) = &tools.context else {
        return Ok(SessionState {
            log: ToolLog::new(),
            manifest: None,
            changes: Vec::new(),
            missing_snapshot: false,
        });
    };
    let ctx = shared
        .lock()
        .map_err(|e| ModelError::Other(e.to_string()))?;
    let mut pre: BTreeMap<PathBuf, PathRecord> = BTreeMap::new();
    let mut manifest = None;
    for step in 1..=ctx.step {
        match load_manifest(&ctx.root, &ctx.session, step) {
            Ok(m) => {
                if m.post_state.is_none() {
                    return Err(ModelError::Other(format!(
                        "incomplete manifest step {}",
                        m.step_id
                    )));
                }
                for record in &m.pre_state {
                    pre.entry(record.path.clone())
                        .or_insert_with(|| record.clone());
                }
                manifest = Some(m);
            }
            Err(crate::manifest::ManifestError::ManifestNotFound { .. }) => continue,
            Err(e) => return Err(ModelError::Other(e.to_string())),
        }
    }
    let mut changes = Vec::new();
    let mut missing_snapshot = false;
    for (path, record) in pre {
        let old = match record.blob_ref {
            Some(hash) => match crate::manifest::read_blob(&ctx.root, &hash) {
                Ok(bytes) => bytes,
                // A snapshot deleted from `.devcode/blobs` (for example by `rm -rf`) must not
                // fail every later step; that path just has no diff to show or restore.
                Err(crate::manifest::ManifestError::BlobNotFound { .. }) => {
                    missing_snapshot = true;
                    continue;
                }
                Err(e) => return Err(ModelError::Other(e.to_string())),
            },
            None => Vec::new(),
        };
        let new = read_file(&ctx.root.join(&path))?.unwrap_or_default();
        if old != new {
            changes.push((
                path,
                String::from_utf8_lossy(&old).into_owned(),
                String::from_utf8_lossy(&new).into_owned(),
            ));
        }
    }
    Ok(SessionState {
        log: ctx.log.clone(),
        manifest,
        changes,
        missing_snapshot,
    })
}

/// Reads a file. `None` when no file is there, also when a directory took its place.
pub(super) fn read_file(path: &std::path::Path) -> Result<Option<Vec<u8>>, ModelError> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) || path.is_dir() => Ok(None),
        Err(e) => Err(ModelError::Other(e.to_string())),
    }
}

/// Number of distinct files (or commands) logged for one kind of tool action.
pub fn distinct_details(log: &ToolLog, kind: ToolKind) -> usize {
    log.entries
        .iter()
        .filter(|e| e.kind == kind)
        .map(|e| &e.detail)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

pub(super) struct RequestPacer {
    interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl RequestPacer {
    pub(super) fn from_rpm(rpm: Option<u32>) -> Result<Self, ModelError> {
        let interval = match rpm {
            None => Duration::ZERO,
            Some(0) => {
                return Err(ModelError::Other(
                    "provider.max_rpm must be positive".into(),
                ))
            }
            Some(n) => Duration::from_secs_f64(60.0 / f64::from(n)),
        };
        Ok(Self::new(interval))
    }

    fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: Mutex::new(None),
        }
    }

    pub(super) fn wait(&self, cancel: Option<&CancelToken>) -> Result<(), ModelError> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(ModelError::Cancelled);
        }
        if self.interval.is_zero() {
            return Ok(());
        }
        loop {
            let mut last = self
                .last
                .lock()
                .map_err(|e| ModelError::Other(e.to_string()))?;
            let remaining = last
                .map(|t| self.interval.saturating_sub(t.elapsed()))
                .unwrap_or_default();
            if remaining.is_zero() {
                *last = Some(Instant::now());
                return Ok(());
            }
            drop(last);
            sleep_cancellable(cancel, remaining)?;
        }
    }
}

#[test]
fn pacer_spaces_consecutive_requests() {
    let pacer = RequestPacer::new(Duration::from_millis(50));
    pacer.wait(None).unwrap();
    for _ in 0..2 {
        let start = Instant::now();
        pacer.wait(None).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(45));
    }
}

/// Hashes tracked and non-ignored workspace paths without reading .env files.
pub fn workspace_hash(root: &std::path::Path) -> Result<String, ModelError> {
    use sha2::{Digest, Sha256};
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let mut paths = Vec::new();
    let mut index_state = Vec::new();
    if root.join(".git").exists() {
        let result = std::process::Command::new("git")
            .current_dir(root)
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .output()
            .map_err(|e| ModelError::Other(e.to_string()))?;
        if !result.status.success() {
            return Err(ModelError::Other("failed to list workspace files".into()));
        }
        let index = std::process::Command::new("git")
            .current_dir(root)
            .args(["ls-files", "--stage", "-z"])
            .output()
            .map_err(|e| ModelError::Other(e.to_string()))?;
        if !index.status.success() {
            return Err(ModelError::Other(
                "failed to inspect workspace index".into(),
            ));
        }
        index_state = index
            .stdout
            .split(|b| *b == 0)
            .filter(|row| {
                !row.split(|b| *b == b'\t')
                    .next_back()
                    .is_some_and(|name| name.split(|b| *b == b'/').any(|part| part == b".env"))
            })
            .flat_map(|row| row.iter().copied().chain(std::iter::once(0)))
            .collect();
        for path in result.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            paths.push(PathBuf::from(crate::platform::os_from_bytes(path)));
        }
    } else {
        let mut builder = ignore::WalkBuilder::new(root);
        builder.hidden(false).require_git(false);
        for item in builder.build() {
            let entry = item.map_err(|e| ModelError::Other(e.to_string()))?;
            if entry.file_type().is_some_and(|t| !t.is_dir()) {
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .map_err(|e| ModelError::Other(e.to_string()))?;
                paths.push(rel.to_path_buf());
            }
        }
    }
    paths.sort();
    paths.dedup();
    let artifacts = crate::gate::ArtifactFilter::new(root);
    let mut digest = Sha256::new();
    digest.update(index_state);
    for path in paths {
        if path.components().any(|c| {
            c.as_os_str() == ".git" || c.as_os_str() == ".devcode" || c.as_os_str() == ".env"
        }) || artifacts.is_artifact(&path)
        {
            continue;
        }
        let name = crate::platform::os_bytes(path.as_os_str());
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(&name);
        let full = root.join(&path);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) => {
                digest.update(crate::platform::mode(&meta).to_le_bytes());
                if meta.file_type().is_symlink() {
                    digest.update(b"link");
                    let target =
                        std::fs::read_link(full).map_err(|e| ModelError::Other(e.to_string()))?;
                    digest.update(crate::platform::os_bytes(target.as_os_str()));
                } else if meta.is_file() {
                    digest.update(b"file");
                    let data = std::fs::read(full).map_err(|e| ModelError::Other(e.to_string()))?;
                    digest.update((data.len() as u64).to_le_bytes());
                    digest.update(data);
                }
            }
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => digest.update(b"missing"),
            Err(e) => return Err(ModelError::Other(e.to_string())),
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
