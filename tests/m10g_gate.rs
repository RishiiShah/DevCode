use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Model, ModelError, Request, Response,
    ScriptedModel, ToolCall, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::tools::{registry_with_context, MutationContext};
use devcode::Profile;
use serde_json::json;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: name.into(),
        thought_signature: None,
        name: name.into(),
        arguments: args.to_string(),
    }
}
fn response(calls: Vec<ToolCall>) -> Result<Response, ModelError> {
    Ok(Response {
        text: Some("done".into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}
fn tools(root: &std::path::Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "test".into(),
        ApprovalPrompt::new(Cursor::new(Vec::<u8>::new()), Vec::<u8>::new(), false, true),
    ))
}
fn config() -> Config {
    let mut c = Config::default();
    c.verification.test_command = Some("true".into());
    c
}
fn scope() -> ToolCall {
    call(
        "declare_scope",
        json!({"files":["a","tests/a"],"reason":"test"}),
    )
}
fn write(path: &str, text: &str) -> ToolCall {
    call("write_file", json!({"path":path,"content":text}))
}
fn cmd() -> ToolCall {
    call("run_command", json!({"command":"true"}))
}
fn read(path: &str) -> ToolCall {
    call("read_file", json!({"path": path}))
}
#[test]
fn identical_tool_calls_stop_no_progress() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x.txt"), "hello").unwrap();
    let tools = tools(dir.path());
    let same_read = read("x.txt");
    let model = ScriptedModel::new(vec![
        response(vec![same_read.clone()]),
        response(vec![same_read.clone()]),
        response(vec![same_read]),
    ]);
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools,
        "task",
        &LoopLimits::default(),
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::NoProgress);
    assert!(result.no_progress.is_some());
}
#[test]
fn flip_flop_stops_no_progress() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), "A").unwrap();
    let tools = tools(dir.path());
    let model = ScriptedModel::new(vec![response(vec![
        cmd(),
        scope(),
        write("a", "B"),
        write("a", "A"),
        write("a", "B"),
        write("a", "A"),
    ])]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "task",
        &LoopLimits::default(),
        dir.path(),
        &config(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::NoProgress);
    assert_eq!(result.no_progress, Some(("a".into(), 3)));
}
struct ChangeAfterTest {
    inner: ScriptedModel,
    file: PathBuf,
    calls: Mutex<usize>,
}
impl Model for ChangeAfterTest {
    fn complete(&self, r: &Request) -> Result<Response, ModelError> {
        let mut count = self.calls.lock().unwrap();
        *count += 1;
        if *count == 2 {
            std::fs::write(&self.file, "external").unwrap();
        }
        self.inner.complete(r)
    }
}
#[test]
fn repeated_reads_with_changed_output_continue() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.txt");
    std::fs::write(&file, "initial").unwrap();
    let model = ChangeAfterTest {
        inner: ScriptedModel::new(vec![
            response(vec![read("x.txt")]),
            response(vec![read("x.txt")]),
            response(vec![read("x.txt")]),
            response(vec![]),
        ]),
        file,
        calls: Mutex::new(0),
    };
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(dir.path()),
        "task",
        &LoopLimits::default(),
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
}
#[test]
fn external_change_after_test_blocks_finish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(Command::new("git")
        .current_dir(root)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    std::fs::write(root.join("a"), "initial").unwrap();
    assert!(Command::new("git")
        .current_dir(root)
        .args(["add", "a"])
        .status()
        .unwrap()
        .success());
    let model = ChangeAfterTest {
        inner: ScriptedModel::new(vec![
            response(vec![
                cmd(),
                scope(),
                write("a", "changed"),
                write("tests/a", "test"),
                cmd(),
            ]),
            response(vec![]),
            response(vec![cmd()]),
            response(vec![]),
        ]),
        file: root.join("a"),
        calls: Mutex::new(0),
    };
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &config(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert!(result.messages.iter().any(|m| m
        .content
        .contains("Workspace changed since the test command ran")));
}
#[test]
fn unchanged_after_test_allows_finish() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let model = ScriptedModel::new(vec![
        response(vec![
            cmd(),
            scope(),
            write("a", "changed"),
            write("tests/a", "test"),
            cmd(),
        ]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &config(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert!(!result
        .messages
        .iter()
        .any(|m| m.content.contains("Workspace changed")));
}
#[test]
fn blocked_observation_explains_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let model = ScriptedModel::new(vec![
        response(vec![cmd(), scope(), write("a", "changed"), cmd()]),
        response(vec![]),
        response(vec![write("tests/a", "test"), cmd()]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &config(),
    )
    .unwrap();
    assert!(result.messages.iter().any(|m| m.content.contains(
        "Either add or update a test, or run the test command at a point where it fails"
    )));
}

#[test]
fn abab_alternating_loop_triggers_bounded_recovery_then_terminates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("x.txt"), "hello world").unwrap();
    let a = read("x.txt");
    let b = call("grep", json!({"pattern": "hello"}));
    let mut replies = Vec::new();
    for _ in 0..8 {
        replies.push(response(vec![a.clone()]));
        replies.push(response(vec![b.clone()]));
    }
    let model = ScriptedModel::new(replies);
    let limits = LoopLimits {
        max_steps: 20,
        ..LoopLimits::default()
    };
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(root),
        "find",
        &limits,
        root,
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::NoProgress);
    assert!(
        result.steps < 20,
        "must terminate before max_steps, ran {}",
        result.steps
    );
    assert!(
        result
            .messages
            .iter()
            .any(|m| m.content.contains("Loop detected")),
        "expected actionable recovery feedback in messages"
    );
}

#[test]
fn abab_alternating_loop_recovers_when_model_pivots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("x.txt"), "hello world").unwrap();
    let a = read("x.txt");
    let b = call("grep", json!({"pattern": "hello"}));
    let model = ScriptedModel::new(vec![
        response(vec![a.clone()]),
        response(vec![b.clone()]),
        response(vec![a]),
        response(vec![b]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(root),
        "find",
        &LoopLimits::default(),
        root,
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert_eq!(result.steps, 5);
    assert!(result
        .messages
        .iter()
        .any(|m| m.content.contains("Loop detected")));
}

#[test]
fn equivalent_search_queries_and_unchanged_reads_detected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("x.txt"), "hello world").unwrap();
    let q1 = call("grep", json!({"pattern": "hello", "path": "."}));
    let q2 = call("grep", json!({"path": ".", "pattern": "hello"}));
    let q3 = call("grep", json!({"pattern": "hello"}));
    let model = ScriptedModel::new(vec![
        response(vec![q1]),
        response(vec![q2]),
        response(vec![q3]),
    ]);
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(root),
        "search",
        &LoopLimits::default(),
        root,
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::NoProgress);
}

#[test]
fn productive_iterative_debugging_is_not_prematurely_terminated() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("src_a.txt"), "v0").unwrap();
    std::fs::write(root.join("flag.txt"), "fail1").unwrap();
    let test_cmd = call("run_command", json!({"command": "test -f ok.flag"}));
    let mut cfg = Config::default();
    cfg.verification.test_command = Some("test -f ok.flag".into());
    let model = ScriptedModel::new(vec![
        response(vec![test_cmd.clone()]),
        response(vec![write("a", "v1"), test_cmd.clone()]),
        response(vec![write("a", "v2"), test_cmd.clone()]),
        response(vec![
            write("a", "v3"),
            write("tests/a", "test"),
            write("ok.flag", "ok"),
        ]),
        response(vec![test_cmd]),
        response(vec![]),
    ]);
    let tools = tools(root);
    tools
        .execute(&call(
            "declare_scope",
            json!({"files":["a","tests/a","ok.flag"],"reason":"debug"}),
        ))
        .unwrap();
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "debug",
        &LoopLimits::default(),
        root,
        &cfg,
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
}

#[test]
fn repeated_failed_reads_stop_no_progress_after_recovery_note() {
    let dir = tempfile::tempdir().unwrap();
    let missing = read("missing.txt");
    let model = ScriptedModel::new(vec![
        response(vec![missing.clone()]),
        response(vec![missing.clone()]),
        response(vec![missing]),
    ]);
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(dir.path()),
        "task",
        &LoopLimits::default(),
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::NoProgress);
    assert_eq!(result.steps, 3);
    assert_eq!(result.no_progress.as_ref().unwrap().1, 3);
    assert!(result.no_progress.unwrap().0.contains("missing.txt"));
    assert!(result
        .messages
        .iter()
        .any(|m| m.content.contains("failed identically twice")));
}

#[test]
fn failed_read_then_meaningful_recovery_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let model = ScriptedModel::new(vec![
        response(vec![
            cmd(),
            scope(),
            read("missing.txt"),
            write("a", "changed"),
            write("tests/a", "test"),
            cmd(),
        ]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &config(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert_eq!(
        result.verification_outcome,
        devcode::agent::VerificationOutcome::Verified
    );
}

#[test]
fn single_failed_read_then_finish_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new(vec![response(vec![read("missing.txt")]), response(vec![])]);
    let result = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools(dir.path()),
        "task",
        &LoopLimits::default(),
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
}

#[test]
fn declared_scope_without_changes_fails_after_bounded_nudge() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let model = ScriptedModel::new(vec![
        response(vec![scope()]),
        response(vec![]),
        response(vec![]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &config(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Incomplete);
    assert_eq!(result.steps, 4);
    assert!(result
        .messages
        .iter()
        .any(|m| m.content.contains("Completion blocked: Scope was declared")));
    assert!(result.verification.unwrap().contains("INCOMPLETE"));
}

#[test]
fn repeated_gate_failure_terminates_verification_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cfg = config();
    cfg.verification.test_command = Some("false".into());
    let model = ScriptedModel::new(vec![
        response(vec![
            call("run_command", json!({"command":"false"})),
            scope(),
            write("a", "changed"),
            write("tests/a", "test"),
            call("run_command", json!({"command":"false"})),
        ]),
        response(vec![]),
        response(vec![]),
        response(vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(root),
        "task",
        &LoopLimits::default(),
        root,
        &cfg,
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::VerificationFailed);
    assert_eq!(result.steps, 4);
    assert!(result
        .messages
        .iter()
        .any(|m| m.content.contains("Verification blocked")));
    assert!(result
        .verification
        .unwrap()
        .contains("failed with exit code 1"));
}

#[test]
fn cancel_during_multi_tool_step_preserves_resumable_messages() {
    use devcode::agent::{CancelToken, Tool};
    struct CancellingTool(CancelToken);
    impl Tool for CancellingTool {
        fn name(&self) -> &str {
            "read_file"
        }
        fn description(&self) -> &str {
            "cancels after first call"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            json!({"type": "object"})
        }
        fn execute(&self, _args: &str) -> Result<String, String> {
            self.0.cancel();
            Ok("first".into())
        }
    }
    let cancel = CancelToken::new();
    let mut reg = devcode::agent::ToolRegistry::new();
    reg.register(CancellingTool(cancel.clone()));
    let model = ScriptedModel::new(vec![response(vec![
        ToolCall {
            id: "c1".into(),
            thought_signature: None,
            name: "read_file".into(),
            arguments: json!({"path": "a"}).to_string(),
        },
        ToolCall {
            id: "c2".into(),
            thought_signature: None,
            name: "read_file".into(),
            arguments: json!({"path": "b"}).to_string(),
        },
    ])]);
    let limits = LoopLimits {
        cancel: Some(cancel),
        ..LoopLimits::default()
    };
    let result = devcode::agent::run_agent_loop(Profile::Ask, &model, &reg, "go", &limits).unwrap();
    assert_eq!(result.exit_reason, ExitReason::Cancelled);
    let tool_responses: Vec<_> = result
        .messages
        .iter()
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    assert_eq!(
        tool_responses.len(),
        2,
        "both tool calls must have results for resume"
    );
}
