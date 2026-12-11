//! Saved conversations, so a later `devcode --continue`, `devcode --resume` or `/resume` can pick
//! one up again. Codex keeps rollouts in `~/.codex/sessions`, Claude Code keeps transcripts per
//! project, and opencode keeps sessions in its data dir; DevCode keeps one JSON file per
//! conversation in the project's state dir (`crate::state`).

use crate::agent::{Message, Role};
use crate::discipline::TaskList;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    /// Seconds since the Unix epoch of the last save.
    updated: u64,
    title: String,
    messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "TaskList::is_empty")]
    tasks: TaskList,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_results: Vec<SavedToolResult>,
}

/// Presentation-only result data; never included in model messages or provider context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedToolResult {
    pub name: String,
    pub ok: bool,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

/// One saved conversation, newest first in `list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub id: String,
    pub updated: u64,
    pub title: String,
    /// User prompts in the conversation.
    pub turns: usize,
    /// Unfinished required tasks in the saved conversation.
    pub unfinished_tasks: usize,
}

fn dir(root: &Path) -> PathBuf {
    crate::state::dir(root).join("conversations")
}

/// Archive path storing the full uncompacted conversation history outside `list()`.
pub fn archive_path(root: &Path, id: &str) -> PathBuf {
    dir(root).join("archive").join(format!("{id}.json"))
}

/// Atomically saves the full uncompacted message history for recovery after compaction.
pub fn save_archive(root: &Path, id: &str, messages: &[Message]) -> std::io::Result<PathBuf> {
    save_archive_with_metadata(root, id, messages, &[])
}

/// Saves full history together with its presentation-only tool outcomes.
pub fn save_archive_with_metadata(
    root: &Path,
    id: &str,
    messages: &[Message],
    tool_results: &[SavedToolResult],
) -> std::io::Result<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid conversation id '{id}'"),
        ));
    }
    let arch_dir = dir(root).join("archive");
    std::fs::create_dir_all(&arch_dir)?;
    let saved = Saved {
        id: id.to_string(),
        updated: now(),
        title: String::new(),
        messages: messages.to_vec(),
        tasks: TaskList::default(),
        tool_results: tool_results.to_vec(),
    };
    let json = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    let path = archive_path(root, id);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => validate_archive(&path, id)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    atomic_write(&arch_dir, &format!("{id}.json"), &json)?;
    Ok(path)
}

fn validate_archive(path: &Path, id: &str) -> std::io::Result<()> {
    let bytes = std::fs::read(path)?;
    let saved: Saved = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    if saved.id != id {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("archive id '{}' does not match '{id}'", saved.id),
        ));
    }
    Ok(())
}

/// Loads the full uncompacted message history if an archive exists.
pub fn load_archive(root: &Path, id: &str) -> std::io::Result<Vec<Message>> {
    load_archive_with_metadata(root, id).map(|(messages, _)| messages)
}

/// Loads full history and optional presentation-only tool outcomes.
pub fn load_archive_with_metadata(
    root: &Path,
    id: &str,
) -> std::io::Result<(Vec<Message>, Vec<SavedToolResult>)> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("no saved conversation archive '{id}'"),
        ));
    }
    let bytes = std::fs::read(archive_path(root, id))?;
    let saved: Saved = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    if saved.id != id {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("archive id '{}' does not match '{id}'", saved.id),
        ));
    }
    Ok((saved.messages, saved.tool_results))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A new conversation id; sorts by start time.
pub fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}")
}

/// The first line of the first prompt, as the picker shows it.
pub fn title_for(prompt: &str) -> String {
    let line = prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut title: String = line.chars().take(72).collect();
    if line.chars().count() > 72 {
        title.push('…');
    }
    title
}

/// Writes the conversation (temp file, then rename, so a crash never leaves half a file).
pub fn save(root: &Path, id: &str, title: &str, messages: &[Message]) -> std::io::Result<()> {
    save_with_tasks(root, id, title, messages, &TaskList::default())
}

/// Writes the conversation together with its structured task list.
pub fn save_with_tasks(
    root: &Path,
    id: &str,
    title: &str,
    messages: &[Message],
    tasks: &TaskList,
) -> std::io::Result<()> {
    save_with_metadata(root, id, title, messages, tasks, &[])
}

/// Saves messages, tasks, and presentation-only tool outcomes atomically.
pub fn save_with_metadata(
    root: &Path,
    id: &str,
    title: &str,
    messages: &[Message],
    tasks: &TaskList,
    tool_results: &[SavedToolResult],
) -> std::io::Result<()> {
    validate_id(id)?;
    let dir = dir(root);
    std::fs::create_dir_all(&dir)?;
    let saved = Saved {
        id: id.to_string(),
        updated: now(),
        title: title.to_string(),
        messages: messages.to_vec(),
        tasks: tasks.clone(),
        tool_results: tool_results.to_vec(),
    };
    let json = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    atomic_write(&dir, &format!("{id}.json"), &json)
}

/// The conversation's id, title and messages.
pub fn load(root: &Path, id: &str) -> std::io::Result<(String, String, Vec<Message>)> {
    let (id, title, messages, _) = load_with_tasks(root, id)?;
    Ok((id, title, messages))
}

/// Loads the conversation's id, title, messages, and persisted tasks.
pub fn load_with_tasks(
    root: &Path,
    id: &str,
) -> std::io::Result<(String, String, Vec<Message>, TaskList)> {
    let (id, title, messages, tasks, _) = load_with_metadata(root, id)?;
    Ok((id, title, messages, tasks))
}

pub type ConversationWithMetadata = (String, String, Vec<Message>, TaskList, Vec<SavedToolResult>);

/// Loads the conversation and optional presentation-only tool outcomes.
pub fn load_with_metadata(root: &Path, id: &str) -> std::io::Result<ConversationWithMetadata> {
    validate_id(id)?;
    let bytes = std::fs::read(dir(root).join(format!("{id}.json"))).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            std::io::Error::new(e.kind(), format!("no saved conversation '{id}'"))
        } else {
            e
        }
    })?;
    let saved: Saved = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    Ok((
        saved.id,
        saved.title,
        saved.messages,
        saved.tasks,
        saved.tool_results,
    ))
}

fn validate_id(id: &str) -> std::io::Result<()> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid conversation id '{id}'"),
        ));
    }
    Ok(())
}

fn atomic_write(parent: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = parent.join(format!(".{name}.{}.tmp", new_id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, parent.join(name))?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

/// Atomically creates a new record and refuses collisions.
pub fn save_fork(
    root: &Path,
    id: &str,
    title: &str,
    messages: &[Message],
    tasks: &TaskList,
    tool_results: &[SavedToolResult],
) -> std::io::Result<()> {
    validate_id(id)?;
    let dir = dir(root);
    std::fs::create_dir_all(&dir)?;
    let saved = Saved {
        id: id.to_string(),
        updated: now(),
        title: title.to_string(),
        messages: messages.to_vec(),
        tasks: tasks.clone(),
        tool_results: tool_results.to_vec(),
    };
    let bytes = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    atomic_create(&dir, &format!("{id}.json"), &bytes)
}

fn atomic_create(parent: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = parent.join(format!(".{name}.{}.tmp", new_id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::hard_link(&tmp, parent.join(name))?;
        std::fs::remove_file(&tmp)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub(crate) fn sync_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Saved conversations for this project, most recently updated first.
pub fn list(root: &Path) -> Vec<Summary> {
    let Ok(entries) = std::fs::read_dir(dir(root)) else {
        return Vec::new();
    };
    let mut all: Vec<Summary> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .map(|s| Summary {
            turns: s
                .messages
                .iter()
                .filter(|m| m.role == Role::User && m.tool_call_id.is_none())
                .count(),
            unfinished_tasks: s.tasks.unfinished_required().len(),
            id: s.id,
            updated: s.updated,
            title: s.title,
        })
        .collect();
    all.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
    all
}

/// Corrupt saved conversations omitted from `list`, with path and parse/read diagnostic.
pub fn diagnostics(root: &Path) -> Vec<(PathBuf, String)> {
    [dir(root), dir(root).join("archive")]
        .into_iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flat_map(|entries| entries.filter_map(Result::ok))
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let path = e.path();
            let issue = std::fs::read(&path)
                .map_err(|err| err.to_string())
                .and_then(|bytes| {
                    let saved: Saved =
                        serde_json::from_slice(&bytes).map_err(|err| err.to_string())?;
                    let file_id = path
                        .file_stem()
                        .and_then(|id| id.to_str())
                        .unwrap_or_default();
                    if saved.id != file_id {
                        return Err(format!(
                            "saved id '{}' does not match filename '{file_id}'",
                            saved.id
                        ));
                    }
                    Ok(())
                });
            issue.err().map(|err| (path, err))
        })
        .collect()
}

/// "3m ago", "2h ago", "5d ago" for the picker.
pub fn age(updated: u64) -> String {
    let secs = now().saturating_sub(updated);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}
