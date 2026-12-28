//! Structured task state (DC-004). Optional: trivial requests create no tasks and pay no step overhead.
//! Status set: pending, in-progress, completed, failed, blocked. Tasks persist across compaction and resume.

use crate::agent::tool::Tool;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Blocked,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pending" | "todo" => Some(Self::Pending),
            "in_progress" | "in-progress" | "active" => Some(Self::InProgress),
            "completed" | "done" => Some(Self::Completed),
            "failed" | "fail" => Some(Self::Failed),
            "blocked" | "block" => Some(Self::Blocked),
            _ => None,
        }
    }

    pub fn marker(self) -> &'static str {
        match self {
            Self::Pending => "[ ]",
            Self::InProgress => "[~]",
            Self::Completed => "[x]",
            Self::Failed => "[!]",
            Self::Blocked => "[#]",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskItem {
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl TaskItem {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status: TaskStatus::Pending,
            required: true,
            verification: None,
            note: None,
        }
    }

    fn verifies(&self) -> bool {
        self.required
            && self
                .verification
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    #[serde(default)]
    pub items: Vec<TaskItem>,
}

impl TaskList {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// First free `tN` id, so adding a task never replaces an existing one.
    pub fn next_id(&self) -> String {
        (1..)
            .map(|n| format!("t{n}"))
            .find(|id| self.items.iter().all(|t| t.id != *id))
            .expect("the task list is finite")
    }

    pub fn upsert(&mut self, item: TaskItem) {
        if let Some(existing) = self.items.iter_mut().find(|t| t.id == item.id) {
            *existing = item;
        } else {
            self.items.push(item);
        }
    }

    pub fn set_status(&mut self, id: &str, status: TaskStatus, note: Option<String>) -> bool {
        let Some(existing) = self.items.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        existing.status = status;
        if note.is_some() {
            existing.note = note;
        }
        true
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|t| t.id != id);
        self.items.len() != before
    }

    /// Applies an `update_tasks` JSON payload; shared by live tool execution and rewind replay.
    /// After an error the list can be partly changed. The live tool discards it then.
    pub fn apply_update_json(&mut self, arguments: &str) -> Result<(), String> {
        let args: UpdateTasksArgs =
            serde_json::from_str(arguments).map_err(|e| format!("invalid arguments json: {e}"))?;
        // Each required task that is unfinished or has a verification command, and which it is.
        let required: Vec<(String, bool)> = self
            .items
            .iter()
            .filter(|t| t.required && (t.status != TaskStatus::Completed || t.verifies()))
            .map(|t| (t.id.clone(), t.verifies()))
            .collect();
        if args.replace {
            self.items.clear();
        }
        for item in args.tasks {
            if item.id.trim().is_empty() || item.title.trim().is_empty() {
                return Err("task id and title must be non-empty".into());
            }
            self.upsert(item);
        }
        if let Some(patch) = args.update {
            if !self.set_status(&patch.id, patch.status, patch.note) {
                return Err(format!("unknown task id '{}'", patch.id));
            }
        }
        let dropped = required.into_iter().find(|(id, verified)| {
            let task = self.items.iter().find(|t| t.id == *id);
            task.is_none_or(|t| {
                (*verified || t.status != TaskStatus::Completed)
                    && (!t.required || args.remove.contains(id))
                    || *verified && !t.verifies()
            })
        });
        for id in args.remove {
            self.remove(&id);
        }
        // Checked last, so that replaying a session saved before this rule still applies it whole.
        if let Some((id, verified)) = dropped {
            return Err(if verified {
                format!(
                    "required task '{id}' has a verification command; keep both in the list, or ask the user to remove the task"
                )
            } else {
                format!(
                    "required task '{id}' is unfinished; complete it, or ask the user to remove it"
                )
            });
        }
        Ok(())
    }

    pub fn unfinished_required(&self) -> Vec<&TaskItem> {
        self.items
            .iter()
            .filter(|t| t.required && t.status != TaskStatus::Completed)
            .collect()
    }

    pub fn required_verifications(&self) -> Vec<(&TaskItem, &str)> {
        self.items
            .iter()
            .filter_map(|t| {
                (t.required)
                    .then_some(t.verification.as_deref().map(str::trim))
                    .flatten()
                    .filter(|cmd| !cmd.is_empty())
                    .map(|cmd| (t, cmd))
            })
            .collect()
    }

    pub fn format_summary(&self) -> String {
        self.items
            .iter()
            .map(|t| {
                let mut line = format!(
                    "- {} {} ({}): {}",
                    t.status.marker(),
                    t.id,
                    t.status.as_str(),
                    t.title
                );
                if !t.required {
                    line.push_str(" [optional]");
                }
                if let Some(cmd) = t.verification.as_deref().filter(|c| !c.trim().is_empty()) {
                    line.push_str(&format!(" [verify: {cmd}]"));
                }
                if let Some(note) = t.note.as_deref().filter(|n| !n.trim().is_empty()) {
                    line.push_str(&format!(" — {note}"));
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Clone, Default)]
pub struct TaskTracker {
    pub state: Arc<Mutex<TaskList>>,
}

impl TaskTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> TaskList {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace(&self, list: TaskList) {
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = list;
    }

    pub fn upsert(&self, item: TaskItem) {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .upsert(item);
    }

    pub fn set_status(&self, id: &str, status: TaskStatus, note: Option<String>) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_status(id, status, note)
    }

    pub fn remove(&self, id: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id)
    }
}

pub struct UpdateTasksTool {
    pub tracker: TaskTracker,
}

impl UpdateTasksTool {
    pub fn new(tracker: TaskTracker) -> Self {
        Self { tracker }
    }
}

#[derive(Deserialize)]
struct UpdateTasksArgs {
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    tasks: Vec<TaskItem>,
    #[serde(default)]
    update: Option<TaskPatch>,
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Deserialize)]
struct TaskPatch {
    id: String,
    status: TaskStatus,
    #[serde(default)]
    note: Option<String>,
}

impl Tool for UpdateTasksTool {
    fn name(&self) -> &str {
        "update_tasks"
    }

    fn description(&self) -> &str {
        "Track multi-step tasks"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "replace": { "type": "boolean" },
                "tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "title": { "type": "string" },
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "completed", "failed", "blocked"]
                            },
                            "required": { "type": "boolean" },
                            "verification": { "type": "string" },
                            "note": { "type": "string" }
                        },
                        "required": ["id", "title", "status"]
                    }
                },
                "update": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "status": {
                            "type": "string",
                            "enum": ["pending", "in_progress", "completed", "failed", "blocked"]
                        },
                        "note": { "type": "string" }
                    },
                    "required": ["id", "status"]
                },
                "remove": {
                    "type": "array",
                    "items": { "type": "string" }
                }
            }
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, String> {
        let mut list = self
            .tracker
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut staged = list.clone();
        staged.apply_update_json(arguments)?;
        *list = staged;
        if list.is_empty() {
            Ok("Task list cleared (0 tasks).".into())
        } else {
            Ok(format!(
                "Tasks updated ({} total):\n{}",
                list.items.len(),
                list.format_summary()
            ))
        }
    }
}
