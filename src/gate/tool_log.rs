use crate::gate::CheckStatus;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKind {
    FileEdit,
    CommandFileChange,
    GeneratedArtifact,
    RunCommand,
    DependencyJustification,
    OutsideScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolLogEntry {
    pub order: usize,
    pub kind: ToolKind,
    pub detail: String,
    pub exit_code: Option<i32>,
    pub timestamp: u64,
}

/// Stands in for the entries of a manifest that could not be read after a command changed it.
pub(crate) const UNREADABLE_MANIFEST: &str = "unreadable manifest";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolLog {
    pub entries: Vec<ToolLogEntry>,
    #[serde(default)]
    pub test_workspace_hash: Option<String>,
    /// Manifest path and entry of each dependency that a command added without approval. The gate
    /// refuses completion while one of them is still in its manifest.
    #[serde(default)]
    pub unapproved_dependencies: BTreeSet<(String, String)>,
    /// Entries that the user approved. A managed process is compared with its pre-start state, so
    /// without this record it would ask again for each dependency approved while it runs.
    #[serde(default)]
    pub approved_dependencies: BTreeSet<(String, String)>,
}

impl ToolLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_file_edit(&mut self, path: &str, timestamp: u64) {
        self.push(ToolKind::FileEdit, path.to_string(), None, timestamp);
    }

    pub fn record_command_file_change(&mut self, path: &str, timestamp: u64) {
        self.push(
            ToolKind::CommandFileChange,
            path.to_string(),
            None,
            timestamp,
        );
    }

    pub fn record_generated_artifact(&mut self, path: &str, timestamp: u64) {
        self.push(
            ToolKind::GeneratedArtifact,
            path.to_string(),
            None,
            timestamp,
        );
    }

    pub fn record_command(&mut self, command: &str, exit_code: Option<i32>, timestamp: u64) {
        self.push(
            ToolKind::RunCommand,
            command.to_string(),
            exit_code,
            timestamp,
        );
    }

    pub fn record_outside_scope(&mut self, path: &str, timestamp: u64) {
        self.push(ToolKind::OutsideScope, path.to_string(), None, timestamp);
    }

    pub fn record_dependency_justification(
        &mut self,
        file: &str,
        added: &[String],
        justification: &str,
        timestamp: u64,
    ) {
        self.unapproved_dependencies
            .retain(|(path, dep)| path != file || !added.contains(dep));
        let approved = added.iter().map(|dep| (file.to_string(), dep.clone()));
        self.approved_dependencies.extend(approved);
        self.push(
            ToolKind::DependencyJustification,
            format!("{}: {}", file, justification),
            None,
            timestamp,
        );
    }

    fn push(&mut self, kind: ToolKind, detail: String, exit_code: Option<i32>, timestamp: u64) {
        self.entries.push(ToolLogEntry {
            order: self.entries.len() + 1,
            kind,
            detail,
            exit_code,
            timestamp,
        });
    }

    pub fn red_then_edit_then_green(&self, test_cmd: &str) -> bool {
        let mut red = false;
        let mut edit_after_red = false;
        for entry in &self.entries {
            if entry.kind == ToolKind::RunCommand && entry.detail == test_cmd {
                if entry.exit_code.is_some_and(|code| code != 0) {
                    red = true;
                }
                if entry.exit_code == Some(0) && edit_after_red {
                    return true;
                }
            } else if red && matches!(entry.kind, ToolKind::FileEdit | ToolKind::CommandFileChange)
            {
                edit_after_red = true;
            }
        }
        false
    }

    pub fn check_status_for_command(&self, test_cmd: &str) -> CheckStatus {
        let last_edit_order = self
            .entries
            .iter()
            .filter(|e| matches!(e.kind, ToolKind::FileEdit | ToolKind::CommandFileChange))
            .map(|e| e.order)
            .max();

        let latest_cmd_run = self
            .entries
            .iter()
            .rfind(|e| e.kind == ToolKind::RunCommand && e.detail == test_cmd);

        let run = match latest_cmd_run {
            Some(r) => r,
            None => return CheckStatus::NotRun,
        };

        if run.exit_code != Some(0) {
            return CheckStatus::Failed(run.exit_code.unwrap_or(1));
        }

        if let Some(edit_order) = last_edit_order {
            if run.order < edit_order {
                return CheckStatus::Stale;
            }
        }

        CheckStatus::Fresh
    }
}
