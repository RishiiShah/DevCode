pub mod diff;
pub mod lexical;
pub mod prompt;
pub mod runner;

pub use diff::format_diff;
pub use lexical::{check_shell_command, CommandCheck};
pub use prompt::{terminal_prompt, ApprovalPrompt};
pub use runner::{apply_guarded_file_edit, execute_guarded_command, CommandOutput, ExecutionError};
pub(crate) use runner::{
    approve_additions, approve_dependency_additions, dependency_additions, now_ms,
    save_reconciled_changes,
};
