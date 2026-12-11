use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskSummary {
    pub steps: usize,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub files_edited: usize,
    pub tests_changed: usize,
    pub files_changed_by_commands: usize,
    pub files_outside_scope: usize,
    pub dependencies_added: usize,
    #[serde(default)]
    pub generated_artifacts: usize,
}

impl TaskSummary {
    /// Formats the end-of-task summary line matching the spec:
    /// "steps: N, tokens in: X, tokens out: Y, files edited: F, outside scope: S, dependencies added: D"
    pub fn format_line(&self) -> String {
        let mut line = format!(
            "steps: {}, tokens in: {}, tokens out: {}, files edited: {}, tests changed: {}, files changed by commands: {}, outside scope: {}, dependencies added: {}",
            self.steps,
            self.tokens_in,
            self.tokens_out,
            self.files_edited,
            self.tests_changed,
            self.files_changed_by_commands,
            self.files_outside_scope,
            self.dependencies_added
        );
        if self.generated_artifacts > 0 {
            line.push_str(&format!(", artifacts: {}", self.generated_artifacts));
        }
        line
    }
}
