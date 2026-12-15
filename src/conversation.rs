//! Saved conversations, so a later `devcode --continue`, `devcode --resume` or `/resume` can pick
//! one up again. Codex keeps rollouts in `~/.codex/sessions`, Claude Code keeps transcripts per
//! project, and opencode keeps sessions in its data dir; DevCode keeps one JSON file per
//! conversation in the project's state dir (`crate::state`).

use crate::agent::{Message, Role};
use crate::discipline::TaskList;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Persisted genuine user turn boundary and pre-turn snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTurn {
    pub msg_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<(String, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<TaskList>,
}

/// Complete record payload written to `<state>/conversations/<id>.json`.
pub struct SaveRecord<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub messages: &'a [Message],
    pub tasks: &'a TaskList,
    pub tool_results: &'a [SavedToolResult],
    pub parent_id: Option<&'a str>,
    pub branched_at_turn: Option<usize>,
    pub turn_boundaries: &'a [SavedTurn],
}

/// Complete record loaded from `<state>/conversations/<id>.json`.
#[derive(Debug, Clone)]
pub struct LoadedRecord {
    pub id: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub tasks: TaskList,
    pub tool_results: Vec<SavedToolResult>,
    pub parent_id: Option<String>,
    pub branched_at_turn: Option<usize>,
    pub turn_boundaries: Vec<SavedTurn>,
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branched_at_turn: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    turn_boundaries: Vec<SavedTurn>,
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
    pub parent_id: Option<String>,
    pub branched_at_turn: Option<usize>,
}

fn dir(root: &Path) -> PathBuf {
    crate::state::dir(root).join("conversations")
}

/// Path to the saved conversation JSON (outside the project root).
pub fn path(root: &Path, id: &str) -> std::io::Result<PathBuf> {
    validate_id(id)?;
    Ok(dir(root).join(format!("{id}.json")))
}

/// Restores raw saved conversation and archive bytes atomically (rollback recovery helper).
pub fn restore_raw(
    root: &Path,
    id: &str,
    conv_bytes: Option<&[u8]>,
    archive_bytes: Option<&[u8]>,
) -> std::io::Result<()> {
    validate_id(id)?;
    if let Some(bytes) = conv_bytes {
        atomic_write(&dir(root), &format!("{id}.json"), bytes)?;
    }
    if let Some(bytes) = archive_bytes {
        let arch_dir = dir(root).join("archive");
        atomic_write(&arch_dir, &format!("{id}.json"), bytes)?;
    }
    Ok(())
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
    save_archive_with_turns(root, id, messages, tool_results, &[])
}

/// Saves full history, tool outcomes, and genuine user turn snapshots atomically.
pub fn save_archive_with_turns(
    root: &Path,
    id: &str,
    messages: &[Message],
    tool_results: &[SavedToolResult],
    turn_boundaries: &[SavedTurn],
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
        parent_id: None,
        branched_at_turn: None,
        turn_boundaries: turn_boundaries.to_vec(),
    };
    let json = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    let path = archive_path(root, id);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {
            read_saved(&path)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    atomic_write(&arch_dir, &format!("{id}.json"), &json)?;
    Ok(path)
}

fn read_saved(path: &Path) -> std::io::Result<Saved> {
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    validate_id(id)?;
    let bytes = std::fs::read(path)?;
    let saved: Saved = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    if saved.id != id {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("saved id '{}' does not match filename '{id}'", saved.id),
        ));
    }
    Ok(saved)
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
    let (messages, tool_results, _) = load_archive_with_turns(root, id)?;
    Ok((messages, tool_results))
}

/// Loads full history, tool outcomes, and genuine user turn snapshots from the archive.
pub fn load_archive_with_turns(
    root: &Path,
    id: &str,
) -> std::io::Result<(Vec<Message>, Vec<SavedToolResult>, Vec<SavedTurn>)> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("no saved conversation archive '{id}'"),
        ));
    }
    let saved = read_saved(&archive_path(root, id))?;
    Ok((saved.messages, saved.tool_results, saved.turn_boundaries))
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
    save_with_lineage(root, id, title, messages, tasks, tool_results, None, None)
}

/// Saves messages, tasks, presentation outcomes, and optional fork lineage atomically.
#[allow(clippy::too_many_arguments)]
pub fn save_with_lineage(
    root: &Path,
    id: &str,
    title: &str,
    messages: &[Message],
    tasks: &TaskList,
    tool_results: &[SavedToolResult],
    parent_id: Option<&str>,
    branched_at_turn: Option<usize>,
) -> std::io::Result<()> {
    save_record(
        root,
        &SaveRecord {
            id,
            title,
            messages,
            tasks,
            tool_results,
            parent_id,
            branched_at_turn,
            turn_boundaries: &[],
        },
        false,
    )
}

/// Writes or creates a complete conversation record atomically (`create_only` fails if exists).
pub fn save_record(root: &Path, rec: &SaveRecord<'_>, create_only: bool) -> std::io::Result<()> {
    validate_id(rec.id)?;
    let dir = dir(root);
    std::fs::create_dir_all(&dir)?;
    let saved = Saved {
        id: rec.id.to_string(),
        updated: now(),
        title: rec.title.to_string(),
        messages: rec.messages.to_vec(),
        tasks: rec.tasks.clone(),
        tool_results: rec.tool_results.to_vec(),
        parent_id: rec.parent_id.map(str::to_owned),
        branched_at_turn: rec.branched_at_turn,
        turn_boundaries: rec.turn_boundaries.to_vec(),
    };
    let json = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    let filename = format!("{}.json", rec.id);
    if create_only {
        atomic_create(&dir, &filename, &json)
    } else {
        atomic_write(&dir, &filename, &json)
    }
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

pub type ConversationWithLineage = (ConversationWithMetadata, Option<String>, Option<usize>);

/// Loads the conversation and optional presentation-only tool outcomes.
pub fn load_with_metadata(root: &Path, id: &str) -> std::io::Result<ConversationWithMetadata> {
    load_with_lineage(root, id).map(|(meta, _, _)| meta)
}

/// Loads conversation metadata plus parent/branch lineage.
pub fn load_with_lineage(root: &Path, id: &str) -> std::io::Result<ConversationWithLineage> {
    let rec = load_record(root, id)?;
    Ok((
        (rec.id, rec.title, rec.messages, rec.tasks, rec.tool_results),
        rec.parent_id,
        rec.branched_at_turn,
    ))
}

/// Loads the complete conversation record including genuine turn boundaries and task snapshots.
pub fn load_record(root: &Path, id: &str) -> std::io::Result<LoadedRecord> {
    validate_id(id)?;
    let saved = read_saved(&dir(root).join(format!("{id}.json"))).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            std::io::Error::new(e.kind(), format!("no saved conversation '{id}'"))
        } else {
            e
        }
    })?;
    Ok(LoadedRecord {
        id: saved.id,
        title: saved.title,
        messages: saved.messages,
        tasks: saved.tasks,
        tool_results: saved.tool_results,
        parent_id: saved.parent_id,
        branched_at_turn: saved.branched_at_turn,
        turn_boundaries: saved.turn_boundaries,
    })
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
    save_fork_with_lineage(root, id, title, messages, tasks, tool_results, None, None)
}

/// Atomically creates a new forked record with optional parent/branch turn lineage.
#[allow(clippy::too_many_arguments)]
pub fn save_fork_with_lineage(
    root: &Path,
    id: &str,
    title: &str,
    messages: &[Message],
    tasks: &TaskList,
    tool_results: &[SavedToolResult],
    parent_id: Option<&str>,
    branched_at_turn: Option<usize>,
) -> std::io::Result<()> {
    save_record(
        root,
        &SaveRecord {
            id,
            title,
            messages,
            tasks,
            tool_results,
            parent_id,
            branched_at_turn,
            turn_boundaries: &[],
        },
        true,
    )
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
        .filter_map(|e| read_saved(&e.path()).ok())
        .map(|s| Summary {
            turns: if !s.turn_boundaries.is_empty() {
                s.turn_boundaries.len()
            } else {
                s.messages
                    .iter()
                    .filter(|m| m.role == Role::User && m.tool_call_id.is_none())
                    .count()
            },
            unfinished_tasks: s.tasks.unfinished_required().len(),
            id: s.id,
            updated: s.updated,
            title: s.title,
            parent_id: s.parent_id,
            branched_at_turn: s.branched_at_turn,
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
            read_saved(&path).err().map(|err| (path, err.to_string()))
        })
        .collect()
}

/// Formats saved conversations as a parent-child tree for `/tree`.
/// Orphaned forks (whose parent was deleted or pruned) promote to root level.
pub fn tree_rows(summaries: &[Summary], active_id: &str) -> Vec<(String, String)> {
    use std::collections::{HashMap, HashSet};
    let known: HashSet<&str> = summaries.iter().map(|s| s.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&Summary>> = HashMap::new();
    let mut roots: Vec<&Summary> = Vec::new();
    for s in summaries {
        match s.parent_id.as_deref() {
            Some(pid) if pid != s.id && known.contains(pid) => {
                children.entry(pid).or_default().push(s);
            }
            _ => roots.push(s),
        }
    }

    struct TreeWalk<'a> {
        active_id: &'a str,
        children: HashMap<&'a str, Vec<&'a Summary>>,
        seen: HashSet<&'a str>,
        out: Vec<(String, String)>,
    }

    impl<'a> TreeWalk<'a> {
        fn visit(&mut self, node: &'a Summary, prefix: &str, branch: &str, child_prefix: &str) {
            if !self.seen.insert(node.id.as_str()) {
                return;
            }
            let active = if node.id == self.active_id { "* " } else { "" };
            let title = if node.title.is_empty() {
                "(untitled)"
            } else {
                node.title.as_str()
            };
            let turns = if node.turns == 1 {
                "1 turn".to_owned()
            } else {
                format!("{} turns", node.turns)
            };
            let branch_note = node
                .branched_at_turn
                .map(|t| format!(" · from turn {t}"))
                .unwrap_or_default();
            let short_id: String = {
                let tail: Vec<char> = node.id.chars().rev().take(8).collect();
                tail.into_iter().rev().collect()
            };
            let label = format!(
                "{prefix}{branch}{active}{title}  ({turns}{branch_note} · {} · {short_id})",
                age(node.updated)
            );
            self.out.push((label, node.id.clone()));
            if let Some(kids) = self.children.get(node.id.as_str()).cloned() {
                for (idx, kid) in kids.iter().enumerate() {
                    let last = idx + 1 == kids.len();
                    let next_branch = if last { "└─ " } else { "├─ " };
                    let next_child_prefix = if last {
                        format!("{child_prefix}   ")
                    } else {
                        format!("{child_prefix}│  ")
                    };
                    self.visit(kid, child_prefix, next_branch, &next_child_prefix);
                }
            }
        }
    }

    let mut walk = TreeWalk {
        active_id,
        children,
        seen: HashSet::new(),
        out: Vec::with_capacity(summaries.len()),
    };
    for root in roots {
        walk.visit(root, "", "", "");
    }
    // Safety net for any cycle in malformed external files.
    for s in summaries {
        if !walk.seen.contains(s.id.as_str()) {
            walk.visit(s, "", "", "");
        }
    }
    walk.out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_rows_indents_forks_and_promotes_orphans() {
        let summaries = vec![
            Summary {
                id: "root1".into(),
                updated: 100,
                title: "main task".into(),
                turns: 3,
                unfinished_tasks: 0,
                parent_id: None,
                branched_at_turn: None,
            },
            Summary {
                id: "child1".into(),
                updated: 120,
                title: "experiment".into(),
                turns: 2,
                unfinished_tasks: 0,
                parent_id: Some("root1".into()),
                branched_at_turn: Some(2),
            },
            Summary {
                id: "orphan".into(),
                updated: 90,
                title: "pruned parent".into(),
                turns: 1,
                unfinished_tasks: 0,
                parent_id: Some("missing".into()),
                branched_at_turn: Some(1),
            },
        ];
        let rows = tree_rows(&summaries, "child1");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].1, "root1");
        assert!(rows[0].0.contains("main task"), "{:?}", rows[0]);
        assert_eq!(rows[1].1, "child1");
        assert!(rows[1].0.contains("└─ * experiment"), "{:?}", rows[1]);
        assert!(rows[1].0.contains("from turn 2"), "{:?}", rows[1]);
        assert_eq!(rows[2].1, "orphan");
    }
}
