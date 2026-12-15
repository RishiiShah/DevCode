use clap::ValueEnum;
use serde::{Deserialize, Serialize};

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Ask,
    Plan,
    #[default]
    Build,
}

const STYLE_RULES: &str = "Use senior engineer judgment. Identify root causes and tradeoffs. Distinguish observed results from assumptions, including in examples. \
    Use supplied history, including resumed turns or summaries. When asked about memory, cite visible context and distinguish it from other chats available through /resume. \
    Be brief and direct. Reply to greetings in one short line (no lists of what you can do). Do not explore unrelated code or treat questions as edit requests.";

impl Profile {
    pub fn name(&self) -> &'static str {
        match self {
            Profile::Ask => "ask",
            Profile::Plan => "plan",
            Profile::Build => "build",
        }
    }

    /// Returns true if the named tool is allowed in this profile.
    /// In `ask` and `plan`, only read-only exploration tools are allowed.
    /// In `build`, all tools are allowed.
    pub fn is_tool_allowed(&self, tool_name: &str) -> bool {
        match self {
            Profile::Ask => matches!(
                tool_name,
                "read_file" | "glob" | "grep" | "read_tool_output"
            ),
            Profile::Plan => {
                matches!(
                    tool_name,
                    "read_file" | "glob" | "grep" | "read_tool_output" | "update_tasks"
                )
            }
            Profile::Build => true,
        }
    }

    pub fn system_prompt(&self) -> String {
        format!("{}\n{}", self.role_prompt(None), STYLE_RULES)
    }

    /// Profile system prompt specialized for the active project configuration (omits inapplicable
    /// rules such as configured-test-command instructions when no test command is set).
    pub fn system_prompt_for(&self, test_command: Option<&str>) -> String {
        format!("{}\n{}", self.role_prompt(Some(test_command)), STYLE_RULES)
    }

    fn role_prompt(&self, test_command: Option<Option<&str>>) -> String {
        match self {
            Profile::Ask => {
                "You are DevCode in 'ask' mode. You answer questions about the codebase using read-only tools.\n\
                 You cannot modify files or run commands. If the user asks for code changes, explain what is needed and name the profile to switch to (e.g. '/build' or '/plan'); never switch profiles yourself."
                    .to_string()
            }
            Profile::Plan => {
                "You are DevCode in 'plan' mode. You explore the codebase and produce structured technical plans using read-only tools.\n\
                 Your output must follow this structured specification format:\n\
                 - Goal: The objective to achieve.\n\
                 - Files: The list of files to be created or modified.\n\
                 - Steps: Concrete step-by-step implementation instructions.\n\
                 - Risks: Potential failure modes or breaking changes.\n\
                 - Proof: Tests for changed behavior, regressions and edge cases."
                    .to_string()
            }
            Profile::Build => {
                let mut prompt = String::from(
                    "You are DevCode in 'build' mode. For implementation, inspect callers and tests, then fix the root cause. \
                     Simplify touched logic when clearer and safer. Preserve existing contracts outside requested changes. Check edge cases and errors before claiming equivalence.\n\
                     For Python dependencies reuse the project environment or create one with python3 -m venv .venv first. Use its interpreter for pip, checks and execution. Never bypass system protections or mask failures with pipelines or || true.\n\
                     Call declare_scope before the first edit, including test paths. Add or update focused tests for new or changed behavior without waiting to be asked. \
                     First reproduce bugs with a failing test. Reuse adequate coverage and never weaken assertions. ",
                );
                match test_command {
                    Some(Some(cmd)) => prompt.push_str(&format!("Configured test command: {cmd}\nRequired: run it before editing and again after the last edit.")),
                    Some(None) => prompt.push_str("Discover and run relevant project tests or a direct behavior check."),
                    None => prompt.push_str("When a test command is configured, run it before editing and again after the last edit. Otherwise run relevant project checks."),
                }
                prompt.push_str(" Run applicable lint and type checks. Report checks run, results and remaining gaps.");
                prompt
            }
        }
    }
}

/// Parses an interactive REPL slash command. Returns true if the input was a valid
/// profile switch command and updates `profile`.
pub fn handle_slash_command(input: &str, profile: &mut Profile) -> bool {
    let trimmed = input.trim();
    match trimmed {
        "/ask" => {
            *profile = Profile::Ask;
            true
        }
        "/plan" => {
            *profile = Profile::Plan;
            true
        }
        "/build" => {
            *profile = Profile::Build;
            true
        }
        _ => false,
    }
}
