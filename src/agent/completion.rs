//! Decides whether a run may end when the model stops calling tools.
use super::loop_runner::{ExitReason, LoopLimits, VerificationOutcome};
use crate::agent::model::ModelError;
use crate::agent::tool::ToolRegistry;
use crate::profile::Profile;

pub(super) enum CompletionStep {
    /// The run goes on with this message to the model.
    Nudge(String),
    Exit(ExitReason),
}

pub(super) struct CompletionGate {
    pub(super) verification: Option<String>,
    pub(super) outcome: VerificationOutcome,
    pub(super) policy_rejected: bool,
    pub(super) declared_scope: bool,
    task_nudges: usize,
    gate_nudges: usize,
    completion_nudges: usize,
}

impl CompletionGate {
    pub(super) fn new(profile: Profile) -> Self {
        Self {
            verification: None,
            outcome: if matches!(profile, Profile::Ask | Profile::Plan) {
                VerificationOutcome::NotApplicable
            } else {
                VerificationOutcome::Unverified
            },
            policy_rejected: false,
            declared_scope: false,
            task_nudges: 0,
            gate_nudges: 0,
            completion_nudges: 0,
        }
    }

    /// Checks the required tasks, the declared scope and the test evidence of a build run.
    pub(super) fn check(
        &mut self,
        tools: &ToolRegistry,
        limits: &LoopLimits,
        context: Option<(&std::path::Path, &crate::config::Config)>,
    ) -> Result<CompletionStep, ModelError> {
        let task_list = tools
            .task_tracker()
            .map(|t| t.snapshot())
            .unwrap_or_default();
        let unfinished = task_list.unfinished_required();
        if !unfinished.is_empty() {
            let details = unfinished
                .iter()
                .map(|t| format!("- {} ({}): {}", t.id, t.status.as_str(), t.title))
                .collect::<Vec<_>>()
                .join("\n");
            if self.task_nudges < 2 {
                self.task_nudges += 1;
                self.verification = Some(format!(
                    "Verification Summary: UNVERIFIED. Unfinished required tasks:\n{details}"
                ));
                return Ok(CompletionStep::Nudge(format!(
                            "Unfinished required tasks remain:\n{details}\nComplete them or update task status before finishing."
                        )));
            }
            self.verification = Some(format!(
                "Verification Summary: UNVERIFIED. Unfinished required tasks:\n{details}"
            ));
            return Ok(CompletionStep::Exit(ExitReason::VerificationFailed));
        }
        if let Some((root, config)) = context {
            let process_changes = tools.check_process_dependencies();
            let mut state = crate::agent::session::session_state(tools)?;
            for change in process_changes.iter().flatten() {
                if !state.changes.iter().any(|(path, ..)| *path == change.0) {
                    state.changes.push(change.clone());
                }
            }
            if let Some((task, cmd)) =
                task_list
                    .required_verifications()
                    .into_iter()
                    .find(|(_, cmd)| {
                        state.log.check_status_for_command(cmd) != crate::gate::CheckStatus::Fresh
                            && !(limits.skip_tests
                                && config.verification.test_command.as_deref() == Some(cmd))
                    })
            {
                let reason = format!(
                    "Task '{}' requires fresh verification command '{}'. Run it before finishing.",
                    task.id, cmd
                );
                self.verification = Some(format!("Verification Summary: UNVERIFIED. {reason}"));
                if self.task_nudges < 2 {
                    self.task_nudges += 1;
                    return Ok(CompletionStep::Nudge(format!(
                        "Verification blocked: {reason}"
                    )));
                }
                return Ok(CompletionStep::Exit(ExitReason::VerificationFailed));
            }
            if !self.policy_rejected
                && self.declared_scope
                && !has_meaningful_changes(root, &state.changes)
                && !state.missing_snapshot
            {
                let reason = "Scope was declared, but no files changed. Apply the requested edit before finishing.";
                self.verification = Some(format!("Verification Summary: INCOMPLETE. {reason}"));
                if self.completion_nudges < 2 {
                    self.completion_nudges += 1;
                    return Ok(CompletionStep::Nudge(format!(
                        "Completion blocked: {reason}"
                    )));
                }
                return Ok(CompletionStep::Exit(ExitReason::Incomplete));
            }
            let mut tests_bypassed = false;
            if let Some(hash) = &state.log.test_workspace_hash {
                if config
                    .verification
                    .test_command
                    .as_deref()
                    .is_some_and(|cmd| {
                        state.log.check_status_for_command(cmd) == crate::gate::CheckStatus::Fresh
                    })
                    && *hash != crate::agent::session::workspace_hash(root)?
                {
                    if !limits.skip_tests {
                        let reason = format!(
                            "Workspace changed since the test command ran. Run `{}` again.",
                            config.verification.test_command.as_deref().unwrap()
                        );
                        self.verification = Some(format!("Verification Summary: {}", reason));
                        if self.gate_nudges < 2 {
                            self.gate_nudges += 1;
                            return Ok(CompletionStep::Nudge(reason));
                        }
                        return Ok(CompletionStep::Exit(ExitReason::VerificationFailed));
                    }
                    tests_bypassed = true;
                }
            }
            let diff_sha = compute_diff_sha(&state.changes);
            let evaluate = |skip_tests| {
                if let Err(reason) = &process_changes {
                    return Err(crate::gate::GateError::Io(std::io::Error::other(
                        reason.clone(),
                    )));
                }
                crate::gate::evaluate_gate(
                    root,
                    config,
                    &state.log,
                    &state.changes,
                    skip_tests,
                    None,
                    &diff_sha,
                )
            };
            let mut gate = evaluate(tests_bypassed);
            // The bypass covers only test evidence; other refusals occur again.
            if gate.is_err() && limits.skip_tests && !tests_bypassed {
                tests_bypassed = true;
                gate = evaluate(true);
            }
            match gate {
                Ok(summary) => {
                    let has_meaningful_changes = has_meaningful_changes(root, &state.changes);
                    self.outcome = if !has_meaningful_changes {
                        VerificationOutcome::NotApplicable
                    } else if tests_bypassed {
                        VerificationOutcome::Unverified
                    } else {
                        VerificationOutcome::Verified
                    };
                    self.verification = Some(if tests_bypassed && has_meaningful_changes {
                        format!("Verification Summary: UNVERIFIED. Tests bypassed by --skip-tests (recorded in the audit log).\n{summary}")
                    } else {
                        summary.to_string()
                    });
                }
                // No test command configured: the model cannot satisfy the gate, so
                // finish honestly as unverified instead of looping until the step limit.
                Err(e @ crate::gate::GateError::TestCommandNotRun)
                    if config.verification.test_command.is_none() =>
                {
                    self.verification = Some(format!(
                        "Verification Summary: UNVERIFIED. {}",
                        e.guidance(root, None)
                    ));
                }
                Err(e) => {
                    if matches!(
                        &e,
                        crate::gate::GateError::SuspiciousTestChange(_)
                            | crate::gate::GateError::PolicyTampering(_)
                            | crate::gate::GateError::UnapprovedDependency(_)
                    ) {
                        self.policy_rejected = true;
                    }
                    let reason = e.guidance(root, config.verification.test_command.as_deref());
                    self.verification = Some(format!("Verification Summary: {reason}"));
                    if self.gate_nudges < 2 {
                        self.gate_nudges += 1;
                        return Ok(CompletionStep::Nudge(format!(
                            "Verification blocked: {reason}"
                        )));
                    }
                    return Ok(CompletionStep::Exit(ExitReason::VerificationFailed));
                }
            }
        }
        Ok(CompletionStep::Exit(ExitReason::Completed))
    }
}

fn compute_diff_sha(changes: &[(std::path::PathBuf, String, String)]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for (path, old, new) in changes {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update([0]);
        hasher.update(old.as_bytes());
        hasher.update([0]);
        hasher.update(new.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

fn has_meaningful_changes(
    root: &std::path::Path,
    changes: &[(std::path::PathBuf, String, String)],
) -> bool {
    let artifacts = crate::gate::ArtifactFilter::new(root);
    changes
        .iter()
        .any(|(path, _, _)| !artifacts.is_artifact(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn generated_artifacts_do_not_count_as_verified_changes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_meaningful_changes(
            dir.path(),
            &[(
                PathBuf::from("__pycache__/module.pyc"),
                String::new(),
                "compiled".into(),
            )]
        ));
        assert!(has_meaningful_changes(
            dir.path(),
            &[(
                PathBuf::from("src/main.rs"),
                String::new(),
                "fn main() {}".into(),
            )]
        ));
    }

    #[test]
    fn a_missing_test_run_is_asked_for_twice_and_then_ends_the_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "old").unwrap();
        let prompt = crate::approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), true, true);
        let tools = crate::tools::registry_with_context(crate::tools::MutationContext::new(
            dir.path().into(),
            "gate".into(),
            prompt,
        ));
        let call = |name: &str, arguments: serde_json::Value| {
            tools.execute(&crate::agent::ToolCall {
                id: name.into(),
                name: name.into(),
                arguments: arguments.to_string(),
                thought_signature: None,
            })
        };
        call(
            "declare_scope",
            serde_json::json!({"files": ["a.rs", "tests/a.rs"], "reason": "r"}),
        )
        .unwrap();
        call(
            "edit_file",
            serde_json::json!({"path": "a.rs", "old_string": "old", "new_string": "new"}),
        )
        .unwrap();
        // The gate also wants a test that changed with the code.
        call(
            "write_file",
            serde_json::json!({"path": "tests/a.rs", "content": "assert_eq!(f(), 1);\n"}),
        )
        .unwrap();
        let mut config = crate::config::Config::default();
        config.verification.test_command = Some("true".into());
        let limits = LoopLimits::default();
        let context = Some((dir.path(), &config));
        let mut gate = CompletionGate::new(Profile::Build);
        for _ in 0..2 {
            let step = gate.check(&tools, &limits, context).unwrap();
            assert!(matches!(step, CompletionStep::Nudge(text) if text.contains("true")));
        }
        let step = gate.check(&tools, &limits, context).unwrap();
        assert!(matches!(
            step,
            CompletionStep::Exit(ExitReason::VerificationFailed)
        ));
        assert_eq!(gate.outcome, VerificationOutcome::Unverified);

        call("run_command", serde_json::json!({"command": "true"})).unwrap();
        let step = gate.check(&tools, &limits, context).unwrap();
        assert!(
            matches!(step, CompletionStep::Exit(ExitReason::Completed)),
            "{:?}",
            gate.verification
        );
        assert_eq!(gate.outcome, VerificationOutcome::Verified);
    }
}
