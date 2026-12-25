use crate::agent::model::{ToolCall, ToolSchema};
use crate::tools::mutate::MutationContext;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters_schema(&self) -> serde_json::Value;
    /// True only for strictly read-only, stateless tools safe for bounded parallel execution.
    fn is_read_only(&self) -> bool {
        false
    }
    fn execute(&self, arguments: &str) -> Result<String, String>;

    /// Typed execution path. Legacy tools retain source compatibility; guarded tools can
    /// preserve policy denials separately from ordinary execution failures.
    fn execute_classified(&self, arguments: &str) -> Result<String, crate::tools::ToolError> {
        self.execute(arguments)
            .map_err(crate::tools::ToolError::Execution)
    }

    /// Typed execution path that receives the active cancellation token when one exists.
    fn execute_classified_cancellable(
        &self,
        arguments: &str,
        _cancel: Option<&crate::agent::CancelToken>,
    ) -> Result<String, crate::tools::ToolError> {
        self.execute_classified(arguments)
    }
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Box<dyn Tool>>,
    pub(crate) context: Option<Arc<Mutex<MutationContext>>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: BTreeMap::new(),
            context: None,
        }
    }

    pub fn register<T: Tool + 'static>(&mut self, tool: T) {
        self.tools.insert(tool.name().to_string(), Box::new(tool));
    }

    pub(crate) fn set_test_workspace_hash(&self, hash: String) -> Result<(), String> {
        if let Some(context) = &self.context {
            context
                .lock()
                .map_err(|e| e.to_string())?
                .log
                .test_workspace_hash = Some(hash);
        }
        Ok(())
    }

    pub(crate) fn approval_wait(&self) -> std::time::Duration {
        self.context
            .as_ref()
            .and_then(|c| c.lock().ok())
            .and_then(|c| c.approval_wait.lock().ok().map(|v| *v))
            .unwrap_or_default()
    }

    pub(crate) fn cancel_token(&self) -> Option<crate::agent::CancelToken> {
        self.context
            .as_ref()
            .and_then(|c| c.lock().ok())
            .map(|c| c.cancel.clone())
    }

    pub(crate) fn task_tracker(&self) -> Option<crate::discipline::TaskTracker> {
        self.context
            .as_ref()
            .and_then(|c| c.lock().ok())
            .map(|c| c.tasks.clone())
    }

    /// Runs `f` on the managed processes and tool log, for UI commands between model turns.
    pub(crate) fn process_control(&self) -> Option<crate::tools::managed::ProcessControl> {
        self.context
            .as_ref()
            .map(|c| crate::tools::managed::ProcessControl(Arc::clone(c)))
    }

    pub(crate) fn take_diff(&self) -> Option<String> {
        self.context.as_ref()?.lock().ok()?.last_diff.take()
    }

    pub(crate) fn with_processes<T>(
        &self,
        f: impl FnOnce(
            &mut crate::tools::managed::ManagedProcesses,
            &mut crate::gate::tool_log::ToolLog,
        ) -> T,
    ) -> Option<T> {
        let context = self.context.as_ref()?;
        let mut guard = context.lock().ok()?;
        let ctx = &mut *guard;
        Some(f(&mut ctx.processes, &mut ctx.log))
    }

    /// Checks the managed processes that are not reconciled yet; see `check_dependencies`.
    pub(crate) fn check_process_dependencies(
        &self,
    ) -> Result<Vec<(std::path::PathBuf, String, String)>, String> {
        let Some(context) = &self.context else {
            return Ok(Vec::new());
        };
        let mut guard = context.lock().map_err(|e| e.to_string())?;
        let ctx = &mut *guard;
        ctx.processes
            .check_dependencies(&mut ctx.log, &mut ctx.prompt)
    }

    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools
            .values()
            .map(|t| ToolSchema {
                name: t.name().to_string(),
                description: t.description().to_string(),
                parameters: t.parameters_schema(),
            })
            .collect()
    }

    pub fn is_read_only(&self, name: &str) -> bool {
        self.tools.get(name).is_some_and(|t| t.is_read_only())
    }

    pub fn execute(&self, call: &ToolCall) -> Result<String, String> {
        self.execute_classified(call)
            .map_err(|error| error.to_string())
    }

    pub fn execute_classified(&self, call: &ToolCall) -> Result<String, crate::tools::ToolError> {
        match self.tools.get(&call.name) {
            Some(tool) => {
                crate::agent::model::validate_tool_arguments(
                    &tool.parameters_schema(),
                    &call.arguments,
                )
                .map_err(|err| {
                    crate::tools::ToolError::Execution(format!("invalid arguments: {err}"))
                })?;
                let cancel = self.cancel_token();
                tool.execute_classified_cancellable(&call.arguments, cancel.as_ref())
            }
            None => Err(crate::tools::ToolError::Execution(format!(
                "unknown tool '{}'",
                call.name
            ))),
        }
    }
}
