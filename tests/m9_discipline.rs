use devcode::agent::model::{Message, Response, Role, ToolCall, Usage};
use devcode::agent::scripted::ScriptedModel;
use devcode::agent::tool::{Tool, ToolRegistry};
use devcode::agent::{run_agent_loop, ExitReason, LoopLimits};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::discipline::{
    added_dependencies, apply_disciplined_file_edit, compact_messages, compaction_due,
    is_dependency_manifest, should_compact, CompactionContext, DeclareScopeTool, ScopeContract,
    TaskSummary,
};
use devcode::gate::evaluate_gate;
use devcode::gate::tool_log::{ToolKind, ToolLog};
use devcode::manifest::record::{FileType, PathRecord, StepManifest};
use devcode::profile::Profile;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

#[test]
fn compaction_keeps_complete_tool_group_and_unicode() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let calls: Vec<ToolCall> = (0..3)
        .map(|i| ToolCall {
            id: i.to_string(),
            name: "read_file".into(),
            arguments: "{}".into(),
            thought_signature: None,
        })
        .collect();
    let messages = vec![
        Message::user("goal"),
        Message::assistant("", calls),
        Message::tool("é".repeat(700), "0"),
        Message::tool("two", "1"),
        Message::tool("three", "2"),
    ];
    let compacted = compact_messages(&messages, &ctx);
    assert_eq!(compacted[2].tool_calls.len(), 3);
    assert_eq!(compacted[3].tool_call_id.as_deref(), Some("0"));
    assert_eq!(compacted[5].tool_call_id.as_deref(), Some("2"));
    assert!(compacted[3].content.contains("output truncated"));
}

#[test]
fn test_scope_contract_in_scope_and_out_of_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let scope = ScopeContract::new();
    let tool = DeclareScopeTool::new(scope.clone());

    let args = serde_json::json!({
        "files": ["src/in_scope.rs"],
        "reason": "implement feature X"
    })
    .to_string();

    let res = tool.execute(&args).expect("declare_scope should succeed");
    assert!(res.contains("Scope declared: 1 file(s)"));
    assert!(res.contains("implement feature X"));

    assert!(scope.is_in_scope(Path::new("src/in_scope.rs"), root));
    assert!(!scope.is_in_scope(Path::new("src/out_of_scope.rs"), root));
    // A leading "./" names the same file on either side.
    assert!(scope.is_in_scope(Path::new("./src/in_scope.rs"), root));
    tool.execute(r#"{"files":["./src/in_scope.rs"],"reason":"implement feature X"}"#)
        .unwrap();
    assert!(scope.is_in_scope(Path::new("src/in_scope.rs"), root));

    let mut tool_log = ToolLog::new();
    let mut summary = TaskSummary::default();

    {
        let input = Cursor::new(b"");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

        let ok = apply_disciplined_file_edit(
            root,
            Path::new("src/in_scope.rs"),
            "fn in_scope() {}\n",
            "session_scope",
            1,
            &scope,
            &mut prompt,
            &mut tool_log,
            &mut summary,
        )
        .expect("in-scope edit failed");

        assert!(ok, "in-scope edit should be approved without prompt");
        assert!(root.join("src/in_scope.rs").exists());
        assert_eq!(summary.files_outside_scope, 0);
        assert_eq!(summary.files_edited, 1);
    }

    {
        let input = Cursor::new(b"n\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

        let ok = apply_disciplined_file_edit(
            root,
            Path::new("src/out_of_scope.rs"),
            "fn out_of_scope() {}\n",
            "session_scope",
            2,
            &scope,
            &mut prompt,
            &mut tool_log,
            &mut summary,
        )
        .expect("out-of-scope edit failed");

        assert!(
            !ok,
            "out-of-scope edit should be rejected when user says no"
        );
        assert!(!root.join("src/out_of_scope.rs").exists());
        assert_eq!(summary.files_outside_scope, 1);

        let prompt_output = String::from_utf8_lossy(&output);
        assert!(
            prompt_output.contains("outside declared scope"),
            "Prompt must state 'outside declared scope', got: {}",
            prompt_output
        );
    }

    {
        let input = Cursor::new(b"yes\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

        let ok = apply_disciplined_file_edit(
            root,
            Path::new("src/out_of_scope.rs"),
            "fn out_of_scope() {}\n",
            "session_scope",
            3,
            &scope,
            &mut prompt,
            &mut tool_log,
            &mut summary,
        )
        .expect("out-of-scope edit failed");

        assert!(ok, "out-of-scope edit should succeed when user approves");
        assert!(root.join("src/out_of_scope.rs").exists());
        assert_eq!(summary.files_outside_scope, 2);
        assert_eq!(summary.files_edited, 2);
    }
}

#[test]
fn test_dependency_addition_prompts_and_logs_justification() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let scope = ScopeContract::new();
    scope.declare(vec![PathBuf::from("Cargo.toml")]);

    let old_cargo = "[package]\nname = \"my-pkg\"\nversion = \"0.1.0\"\n";
    let new_cargo =
        "[package]\nname = \"my-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1.0\"\n";

    fs::write(root.join("Cargo.toml"), old_cargo).unwrap();

    assert!(is_dependency_manifest(Path::new("Cargo.toml")));
    assert_eq!(
        added_dependencies(Path::new("Cargo.toml"), old_cargo, new_cargo),
        ["serde = \"1.0\""]
    );

    let version_bump_cargo = "[package]\nname = \"my-pkg\"\nversion = \"0.2.0\"\n";
    assert!(added_dependencies(Path::new("Cargo.toml"), old_cargo, version_bump_cargo).is_empty());

    assert!(is_dependency_manifest(Path::new("package.json")));
    assert!(is_dependency_manifest(Path::new("pyproject.toml")));
    assert!(is_dependency_manifest(Path::new("go.mod")));
    assert!(is_dependency_manifest(Path::new("requirements.txt")));
    assert!(is_dependency_manifest(Path::new("requirements-dev.txt")));

    let mut tool_log = ToolLog::new();
    let mut summary = TaskSummary::default();

    let input = Cursor::new(b"serde needed for json config\n");
    let mut output = Vec::new();
    let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

    let ok = apply_disciplined_file_edit(
        root,
        Path::new("Cargo.toml"),
        new_cargo,
        "session_dep",
        1,
        &scope,
        &mut prompt,
        &mut tool_log,
        &mut summary,
    )
    .expect("dependency edit failed");

    assert!(ok, "dependency edit should be approved with justification");
    assert_eq!(summary.dependencies_added, 1);

    let just_entry = tool_log
        .entries
        .iter()
        .find(|e| e.kind == ToolKind::DependencyJustification)
        .expect("justification must be logged in ToolLog");

    assert!(just_entry.detail.contains("Cargo.toml"));
    assert!(just_entry.detail.contains("serde needed for json config"));
}

#[test]
fn test_compaction_triggers_at_threshold_and_preserves_pinned_and_test_result() {
    let context_window = 1000;

    assert!(!should_compact(700, context_window));
    assert!(!should_compact(750, context_window));
    assert!(should_compact(751, context_window));
    assert!(should_compact(900, context_window));

    let mut config = Config::default();
    config.verification.test_command = Some("cargo test --quiet".to_string());

    let mut tool_log = ToolLog::new();
    tool_log.record_file_edit("src/lib.rs", 100);
    tool_log.record_file_edit("src/main.rs", 150);
    let test_cmd_verbatim = "cargo test --quiet";
    tool_log.record_command(test_cmd_verbatim, Some(0), 200);

    let manifest = StepManifest {
        session_id: "compact_sess_1".to_string(),
        step_id: 4,
        timestamp: 200,
        rollback: None,
        unprotected: Vec::new(),
        pre_state: vec![PathRecord {
            path: PathBuf::from("src/lib.rs"),
            exists: true,
            file_type: Some(FileType::File),
            symlink_target: None,
            mode: Some(0o644),
            sha256: Some("sha_pre".to_string()),
            blob_ref: Some("sha_pre".to_string()),
        }],
        post_state: Some(vec![PathRecord {
            path: PathBuf::from("src/lib.rs"),
            exists: true,
            file_type: Some(FileType::File),
            symlink_target: None,
            mode: Some(0o644),
            sha256: Some("sha_post".to_string()),
            blob_ref: Some("sha_post".to_string()),
        }]),
    };

    let current_diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n";

    let ctx = CompactionContext {
        context_window,
        active_manifest: Some(&manifest),
        current_diff,
        config: &config,
        tool_log: &tool_log,
    };

    let long_tool_output = format!(
        "start_head: {}\nend_tail: {}",
        "x".repeat(600),
        "y".repeat(600)
    );

    let messages = vec![
        Message::user("Implement disciplined feature"),
        Message::assistant("I will inspect the files", Vec::new()),
        Message::tool("intermediate observation 1", "call_1"),
        Message::assistant("Now reading larger data", Vec::new()),
        Message::tool(&long_tool_output, "call_2"),
    ];

    let compacted = compact_messages(&messages, &ctx);

    assert_eq!(compacted[0].role, Role::User);
    assert_eq!(compacted[0].content, "Implement disciplined feature");

    let summary_msg = &compacted[1];
    assert_eq!(summary_msg.role, Role::Assistant);
    assert!(summary_msg
        .content
        .contains("--- HARNESS DETERMINISTIC COMPACTION SUMMARY ---"));

    assert!(summary_msg.content.contains("cargo test --quiet"));

    assert!(summary_msg.content.contains("compact_sess_1"));
    assert!(summary_msg.content.contains("Step: 4"));

    assert!(summary_msg.content.contains(current_diff));

    let expected_test_record = format!(
        "Command: '{}', Exit Code: Some(0), Timestamp: 200",
        test_cmd_verbatim
    );
    assert!(
        summary_msg.content.contains(&expected_test_record),
        "Compacted summary must preserve last test result verbatim"
    );

    let last_msg = compacted.last().unwrap();
    assert!(last_msg
        .content
        .contains("[... output truncated by compaction ...]"));
}

#[test]
fn test_end_of_task_summary_line_matches_scripted_run() {
    let mut tools = ToolRegistry::new();
    let scope = ScopeContract::new();
    tools.register(DeclareScopeTool::new(scope));

    let responses = vec![
        Ok(Response {
            text: Some("Declaring scope".to_string()),
            tool_calls: vec![ToolCall {
                id: "call_scope".to_string(),
                thought_signature: None,
                name: "declare_scope".to_string(),
                arguments: serde_json::json!({
                    "files": ["src/app.rs"],
                    "reason": "build app"
                })
                .to_string(),
            }],
            usage: Usage {
                input_tokens: 120,
                output_tokens: 35,
                ..Default::default()
            },
        }),
        Ok(Response {
            text: Some("Task complete".to_string()),
            tool_calls: Vec::new(),
            usage: Usage {
                input_tokens: 180,
                output_tokens: 45,
                ..Default::default()
            },
        }),
    ];

    let model = ScriptedModel::new(responses);
    let limits = LoopLimits {
        context_window: Some(4000),
        ..LoopLimits::default()
    };

    let result = run_agent_loop(
        Profile::Build,
        &model,
        &tools,
        "Build the application",
        &limits,
    )
    .expect("agent loop should succeed");

    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert_eq!(result.steps, 2);
    assert_eq!(result.total_input_tokens, 300);
    assert_eq!(result.total_output_tokens, 80);

    let summary = result.summary.expect("summary should be present");
    assert_eq!(summary.steps, 2);
    assert_eq!(summary.tokens_in, 300);
    assert_eq!(summary.tokens_out, 80);

    let summary_line = summary.format_line();
    assert_eq!(
        summary_line,
        "steps: 2, tokens in: 300, tokens out: 80, files edited: 0, tests changed: 0, files changed by commands: 0, outside scope: 0, dependencies added: 0"
    );
}

#[test]
fn compaction_pins_the_current_request_not_the_first_question() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let call = ToolCall {
        id: "r".into(),
        name: "read_file".into(),
        arguments: "{}".into(),
        thought_signature: None,
    };
    let messages = vec![
        Message::user("what is this repo?"),
        Message::assistant("A calculator.", vec![]),
        Message::user("all i see is a black screen for frontend"),
        Message::assistant("", vec![call]),
        Message::tool("<!DOCTYPE html>", "r"),
    ];
    let compacted = compact_messages(&messages, &ctx);
    assert_eq!(
        compacted[0].content,
        "all i see is a black screen for frontend"
    );
    assert!(compacted[1].content.contains("- what is this repo?"));
}

#[test]
fn compaction_pins_the_original_task_and_verification_outcome() {
    let mut config = Config::default();
    config.verification.test_command = Some("cargo test".into());
    let mut log = ToolLog::new();
    log.record_command("cargo test", Some(1), 1);
    log.record_file_edit("src/lib.rs", 2);
    log.record_command("echo unrelated", Some(0), 3);

    let ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let messages = vec![
        Message::user("fix the parser and keep the public API"),
        Message::assistant("Looking.", vec![]),
        Message::user("now make it build"),
    ];
    let compacted = compact_messages(&messages, &ctx);
    let summary = &compacted[1].content;
    assert!(
        summary.contains("Original task (first request): fix the parser and keep the public API"),
        "{summary}"
    );
    assert!(
        summary.contains("Verification: cargo test: failed (exit 1)"),
        "{summary}"
    );
    assert!(
        summary.contains("Last Test Result: Command: 'cargo test'"),
        "the test run, not the later unrelated command: {summary}"
    );
}

#[test]
fn compaction_answers_tool_calls_it_could_not_retain() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let calls = vec![
        ToolCall {
            id: "a".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
            thought_signature: None,
        },
        ToolCall {
            id: "b".into(),
            name: "grep".into(),
            arguments: "{}".into(),
            thought_signature: None,
        },
    ];
    let messages = vec![
        Message::user("goal"),
        Message::assistant("", calls),
        Message::tool("first result", "a"),
    ];
    let compacted = compact_messages(&messages, &ctx);
    let answered: Vec<&str> = compacted
        .iter()
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    assert!(answered.contains(&"a"));
    assert!(answered.contains(&"b"), "missing call must be answered");
    let synthetic = compacted
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("b"))
        .unwrap();
    assert!(
        synthetic.content.contains("not run"),
        "{}",
        synthetic.content
    );
}

#[test]
fn tokens_that_the_provider_counted_can_start_a_compaction() {
    let reply = |reported: u64, last: bool| {
        Ok(devcode::agent::Response {
            text: Some("x".into()),
            tool_calls: if last {
                Vec::new()
            } else {
                vec![ToolCall {
                    id: format!("c{reported}"),
                    name: "missing_tool".into(),
                    arguments: "{}".into(),
                    thought_signature: None,
                }]
            },
            usage: devcode::agent::Usage::reported(reported, 1),
        })
    };
    let compactions = |reported: u64| {
        let model =
            devcode::agent::ScriptedModel::new(vec![reply(reported, false), reply(1, true)]);
        let limits = devcode::agent::LoopLimits {
            context_window: Some(100_000),
            ..Default::default()
        };
        devcode::agent::run_agent_loop(
            devcode::profile::Profile::Ask,
            &model,
            &devcode::agent::ToolRegistry::new(),
            "go",
            &limits,
        )
        .unwrap()
        .compactions
    };
    assert_eq!(compactions(10), 0);
    assert_eq!(compactions(95_000), 1);
}

#[test]
fn compaction_cooldown_skips_the_step_right_after_compaction() {
    assert!(compaction_due(5, None, 800, 1000));
    assert!(!compaction_due(6, Some(5), 900, 1000));
    assert!(compaction_due(7, Some(5), 900, 1000));
    assert!(!compaction_due(7, Some(5), 700, 1000));
}

struct RecordingModel {
    replies:
        std::sync::Mutex<std::collections::VecDeque<Result<Response, devcode::agent::ModelError>>>,
    seen: std::sync::Mutex<Vec<devcode::agent::Request>>,
}

impl RecordingModel {
    fn new(replies: Vec<Result<Response, devcode::agent::ModelError>>) -> Self {
        Self {
            replies: std::sync::Mutex::new(replies.into()),
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl devcode::agent::Model for RecordingModel {
    fn complete(
        &self,
        req: &devcode::agent::Request,
    ) -> Result<Response, devcode::agent::ModelError> {
        self.seen.lock().unwrap().push(req.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(devcode::agent::ModelError::EmptyScript))
    }
}

struct BigOutputTool(&'static str, usize);

impl Tool for BigOutputTool {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "returns a large payload"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }
    fn execute(&self, _arguments: &str) -> Result<String, String> {
        Ok("z".repeat(self.1))
    }
}

#[test]
fn preflight_hard_overflow_from_large_tool_output_compacts_despite_cooldown() {
    let mut tools = ToolRegistry::new();
    tools.register(BigOutputTool("read_file", 12_000));
    let model = RecordingModel::new(vec![
        Ok(Response {
            text: Some("reading".into()),
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        }),
    ]);
    // Prior history exceeds 75% of 2500 so step 0 compacts, activating the 2-step cooldown.
    let limits = LoopLimits {
        context_window: Some(2500),
        history: vec![
            Message::user("prior request"),
            Message::assistant("a ".repeat(2200), Vec::new()),
        ],
        ..LoopLimits::default()
    };
    let result = run_agent_loop(Profile::Ask, &model, &tools, "inspect", &limits).unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    let seen = model.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    let schemas = serde_json::to_string(&seen[1].tools).unwrap();
    let req_tokens = devcode::discipline::estimate_request_tokens(
        &seen[1].system_prompt,
        &seen[1].messages,
        &schemas,
    ) + devcode::discipline::output_reserve(2500);
    assert!(
        req_tokens <= 2500,
        "2nd request must fit in 2500-token budget despite cooldown, got {req_tokens}"
    );
}

#[test]
fn missing_provider_usage_still_triggers_preflight_compaction() {
    let mut tools = ToolRegistry::new();
    tools.register(BigOutputTool("read_file", 5_000));
    let model = RecordingModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        }),
    ]);
    let limits = LoopLimits {
        context_window: Some(2500),
        ..LoopLimits::default()
    };
    let result = run_agent_loop(Profile::Ask, &model, &tools, "inspect", &limits).unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    let seen = model.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1].messages.iter().any(|m| m
            .content
            .contains("HARNESS DETERMINISTIC COMPACTION SUMMARY")),
        "missing provider usage must not disable preflight compaction"
    );
}

#[test]
fn oversized_mandatory_context_errors_explicitly() {
    let model = RecordingModel::new(Vec::new());
    let tools = ToolRegistry::new();
    // ~750 tokens of user prompt + system prompt + 512 output reserve > 1000 window.
    let limits = LoopLimits {
        context_window: Some(1000),
        ..LoopLimits::default()
    };
    let err = run_agent_loop(Profile::Ask, &model, &tools, &"a".repeat(2250), &limits).unwrap_err();
    assert!(
        err.to_string().contains("context window"),
        "unexpected error: {err}"
    );
    assert!(
        model.seen.lock().unwrap().is_empty(),
        "oversized request must not be transmitted"
    );
}

#[test]
fn model_switching_updates_session_context_window() {
    let dir = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    std::env::set_var("DEVCODE_CONFIG_DIR", store.path());
    let mut config = Config::default();
    config.provider = devcode::config::provider_from_preset("nim");
    let mut session = devcode::Session::new(
        dir.path().to_path_buf(),
        config,
        Profile::Ask,
        Box::new(ScriptedModel::new(Vec::new())),
        ToolRegistry::new(),
    );
    assert_eq!(session.context_window(), Some(128_000));
    assert_eq!(session.context_window_source(), Some("default fallback"));
    let _ = session.set_model("claude-sonnet-4-20250514").unwrap();
    assert_eq!(session.context_window(), Some(200_000));
    assert_eq!(session.context_window_source(), Some("built-in catalog"));
    let _ = session.set_model("gemini-3-flash-preview").unwrap();
    assert_eq!(session.context_window(), Some(1_048_576));
}

#[test]
fn repeated_compaction_preserves_original_task_constraints_and_errors() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 2000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let messages = vec![
        Message::user("Original task: fix parser.rs. Constraint: never edit Cargo.toml; keep public API unchanged."),
        Message::assistant("Decided to use zero-copy slicing; rejected regex approach.", Vec::new()),
        Message::user("step 2: inspect parser"),
        Message::assistant(
            "",
            vec![ToolCall {
                id: "c1".into(),
                name: "run_command".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
        ),
        Message::tool("Error: parse failed at line 42", "c1"),
    ];
    let c1 = compact_messages(&messages, &ctx);

    let mut round2 = c1;
    round2.push(Message::user("step 3: retry fix"));
    round2.push(Message::assistant("trying fix", Vec::new()));
    round2.push(Message::user("step 4: verify"));
    let c2 = compact_messages(&round2, &ctx);

    let mut round3 = c2;
    round3.push(Message::assistant("checking", Vec::new()));
    round3.push(Message::user("step 5: finish"));
    let c3 = compact_messages(&round3, &ctx);

    let summary = &c3[1].content;
    assert_eq!(c3[0].content, "step 5: finish");
    assert!(
        summary.contains("never edit Cargo.toml"),
        "repeated compaction lost constraint: {summary}"
    );
    assert!(
        summary.contains("keep public API unchanged"),
        "repeated compaction lost API constraint: {summary}"
    );
    assert!(
        summary.contains("zero-copy slicing") || summary.contains("rejected regex"),
        "repeated compaction lost architectural decision: {summary}"
    );
    assert!(
        summary.contains("parse failed at line 42"),
        "repeated compaction lost unresolved error: {summary}"
    );
}

#[test]
fn compaction_deduplicates_identical_tool_observations_and_adds_recoverable_ref() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 2000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let payload = "fn alpha() { println!(\"hello\"); }\n".repeat(12);
    assert!(payload.len() > 300);
    let calls = vec![
        ToolCall {
            id: "r1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"src/lib.rs"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "r2".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"src/lib.rs"}"#.into(),
            thought_signature: None,
        },
    ];
    let messages = vec![
        Message::user("inspect lib.rs"),
        Message::assistant("", calls),
        Message::tool(payload.clone(), "r1"),
        Message::tool(payload, "r2"),
    ];
    let compacted = compact_messages(&messages, &ctx);
    let r1 = compacted
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("r1"))
        .unwrap();
    let r2 = compacted
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("r2"))
        .unwrap();
    assert!(
        r1.content.contains("duplicate") && r1.content.contains("sha256:"),
        "expected dedup ref on earlier read: {}",
        r1.content
    );
    assert!(
        r2.content.contains("fn alpha()"),
        "latest read must remain usable: {}",
        r2.content
    );
}

#[test]
fn compaction_bounds_oversized_diff_and_rejects_oversized_mandatory_context() {
    let config = Config::default();
    let log = ToolLog::new();
    let big_diff = format!(
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n+{}",
        "x".repeat(40_000)
    );
    let ctx = CompactionContext {
        context_window: 2000,
        active_manifest: None,
        current_diff: &big_diff,
        config: &config,
        tool_log: &log,
    };
    let messages = vec![
        Message::user("Constraint: keep API stable"),
        Message::assistant("ok", Vec::new()),
        Message::user("finish task"),
    ];
    let compacted =
        devcode::discipline::compact_messages_bounded(&messages, &ctx, "system", "[]", 512, None)
            .expect("bounded compaction must shed oversized diff to fit budget");
    let tokens = devcode::discipline::estimate_request_tokens("system", &compacted, "[]") + 512;
    assert!(tokens <= 2000, "expected <= 2000, got {tokens}");
    assert!(compacted[1].content.contains("keep API stable"));

    let tiny_ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let huge_goal = vec![Message::user("x".repeat(3000))];
    let err = devcode::discipline::compact_messages_bounded(
        &huge_goal, &tiny_ctx, "system", "[]", 512, None,
    )
    .unwrap_err();
    assert!(err.contains("exceeds"), "{err}");
}

#[test]
fn dependency_additions_are_found_in_inline_and_peer_forms() {
    let added = |file: &str, old: &str, new: &str| {
        !added_dependencies(Path::new(file), old, new).is_empty()
    };
    let py = "[project]\nname = \"x\"\n";
    for new in [
        "[project]\nname = \"x\"\ndependencies = [\"requests\"]\n",
        "[project]\nname = \"x\"\ndependencies=['requests[security]>=2', 'rich']\n",
        "[project]\nname = \"x\"\ndependencies = [\n  \"requests\", # http\n]\n",
        "[project]\nname = \"x\"\ndependencies = [\"requests\",\n  \"rich\"]\n",
        "[project]\nname = \"x\"\n[project.optional-dependencies]\ndev = [\"pytest\"]\n",
        "[project]\nname = \"x\"\n[dependency-groups]\ndev = [\"pytest\"]\n",
        "[project]\nname = \"x\"\n[tool.poetry.dependencies]\nrequests = \"^2\"\n",
    ] {
        assert!(added("pyproject.toml", py, new), "{new}");
    }
    let one = "[project]\ndependencies = [\"requests\"]\n";
    assert!(added(
        "pyproject.toml",
        one,
        "[project]\ndependencies = [\"requests\", \"rich\"]\n"
    ));
    for new in [
        "[project]\ndependencies = [\n  \"requests\",\n]\n",
        "[project]\ndependencies = []\n",
        "[project]\ndynamic = [\"dependencies\"]\ndependencies = [\"requests\"]\n",
        "[project]\ndependencies = [\"requests\"]\n[tool.ruff]\nselect = [\"E\"]\n",
    ] {
        assert!(!added("pyproject.toml", one, new), "{new}");
    }

    let js = r#"{"name":"x","dependencies":{"a":"1"}}"#;
    for new in [
        r#"{"name":"x","dependencies":{"a":"1","b":"1"}}"#,
        r#"{"name":"x","dependencies":{"a":"1"},"peerDependencies":{"react":"18"}}"#,
        r#"{"name":"x","dependencies":{"a":"1"},"devDependencies":{"jest":"29"}}"#,
        r#"{"name":"x","dependencies":{"a":"1"},"optionalDependencies":{"c":"1"}}"#,
        "{\n  \"peerDependencies\": {\n    \"react\": \"18\"\n  }\n}\n",
    ] {
        assert!(added("package.json", js, new), "{new}");
    }
    for new in [
        r#"{"name":"y","dependencies":{"a":"1"},"scripts":{"b":"1"}}"#,
        r#"{"name":"x"}"#,
        "{\n  \"name\": \"x\",\n  \"dependencies\": {\n    \"a\": \"1\"\n  }\n}\n",
    ] {
        assert!(!added("package.json", js, new), "{new}");
    }
}

#[test]
fn dependency_sections_are_found_in_every_valid_spelling() {
    for (file, old, new) in [
        (
            "Cargo.toml",
            "[dependencies] # runtime\n",
            "[dependencies] # runtime\nserde = \"1\"\n",
        ),
        (
            "Cargo.toml",
            "[package]\n",
            "[package]\n[dev-dependencies]# tests\nserde = \"1\"\n",
        ),
        (
            "go.mod",
            "module x\n",
            "module x\nrequire(\n\texample.com/a v1.0.0\n)\n",
        ),
        (
            "go.mod",
            "module x\n",
            "module x\nrequire\texample.com/a v1.0.0\n",
        ),
    ] {
        let added = added_dependencies(Path::new(file), old, new);
        assert_eq!(added.len(), 1, "{new}");
    }
    let other = "[dependencies] # runtime\n[features] # no dependencies\nfast = []\n";
    assert!(added_dependencies(Path::new("Cargo.toml"), "", other).is_empty());
}

#[test]
fn dependency_added_by_a_command_needs_a_justification() {
    let run = |input: &'static [u8], tty: bool, session: &str| {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("Cargo.toml"), "[dependencies]\n").unwrap();
        let mut prompt = ApprovalPrompt::new(Cursor::new(input), Vec::new(), tty, true);
        let mut log = ToolLog::new();
        // Stands in for `cargo add serde`, which needs a registry.
        let result = devcode::approval::execute_guarded_command(
            temp.path(),
            "python3 -c 'open(\"Cargo.toml\",\"a\",newline=\"\").write(\"serde = \\\"1\\\"\\n\"); open(\"Cargo.lock\",\"w\").write(\"lock\")'",
            session,
            1,
            30,
            &mut prompt,
            &mut log,
        );
        (temp, result, log)
    };
    let justified = |log: &ToolLog| {
        log.entries
            .iter()
            .find(|e| e.kind == ToolKind::DependencyJustification)
            .map(|e| e.detail.clone())
    };

    let (temp, result, log) = run(b"config parsing\n", true, "dep-approved");
    result.unwrap();
    assert_eq!(
        justified(&log).as_deref(),
        Some("Cargo.toml: config parsing")
    );
    assert!(temp.path().join("Cargo.lock").exists());

    for (input, tty, session) in [
        (b"n\n".as_slice(), true, "dep-rejected"),
        (b"\xff\n".as_slice(), true, "dep-unreadable"),
        (b"".as_slice(), false, "dep-no-tty"),
    ] {
        let (temp, result, log) = run(input, tty, session);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("Cargo.toml"), "{error}");
        assert_eq!(justified(&log), None);
        assert!(error.contains("serde"), "{error}");
        assert!(error.contains("devcode rollback"), "{error}");
        // The changes and their rollback record stay.
        let manifest = fs::read_to_string(temp.path().join("Cargo.toml")).unwrap();
        assert_eq!(manifest, "[dependencies]\nserde = \"1\"\n");
        assert!(temp.path().join("Cargo.lock").exists());

        // The gate refuses the addition, with or without --skip-tests, until it is gone.
        let gate = |new: &str| {
            let change = (
                PathBuf::from("Cargo.toml"),
                "[dependencies]\n".to_string(),
                new.to_string(),
            );
            let config = Config::default();
            evaluate_gate(temp.path(), &config, &log, &[change], true, None, "sha")
        };
        let refused = gate(&manifest).unwrap_err().to_string();
        assert!(refused.contains("serde"), "{refused}");
        gate("[dependencies]\n# none\n").unwrap();

        devcode::manifest::rollback(temp.path(), session, None).unwrap();
        assert_eq!(
            fs::read_to_string(temp.path().join("Cargo.toml")).unwrap(),
            "[dependencies]\n"
        );
        assert!(!temp.path().join("Cargo.lock").exists());
    }
}

#[test]
fn a_command_asks_once_and_skips_installed_manifests() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("a")).unwrap();
    for path in ["Cargo.toml", "a/Cargo.toml"] {
        fs::write(temp.path().join(path), "[dependencies]\n").unwrap();
    }
    let run = |command: &str, step: usize, input: &'static [u8], tty: bool| {
        let mut prompt = ApprovalPrompt::new(Cursor::new(input), Vec::new(), tty, true);
        let mut log = ToolLog::new();
        devcode::approval::execute_guarded_command(
            temp.path(),
            command,
            "dep-vendor",
            step,
            30,
            &mut prompt,
            &mut log,
        )
        .unwrap();
        String::from_utf8(prompt.writer).unwrap()
    };
    // Stands in for `cargo vendor` and package installs: these manifests belong to other packages.
    let vendor = "python3 -c 'import os; [(os.makedirs(d), open(d+\"/Cargo.toml\",\"w\").write(\"[dependencies]\\nlibc = \\\"1\\\"\\n\")) for d in (\"vendor/x\",\"node_modules/x\",\"a/target/x\")]'";
    assert_eq!(run(vendor, 1, b"", false), "");
    assert!(temp.path().join("vendor/x/Cargo.toml").exists());

    // Two changed manifests and one new manifest share one prompt.
    let all = "python3 -c '[open(p,\"a\").write(\"[dependencies]\\nserde = \\\"1\\\"\\n\") for p in (\"Cargo.toml\",\"a/Cargo.toml\",\"new.Cargo.toml\")]; import os; os.mkdir(\"b\"); os.rename(\"new.Cargo.toml\",\"b/Cargo.toml\")'";
    let shown = run(all, 2, b"config parsing\n", true);
    assert_eq!(shown.matches("Enter justification").count(), 1, "{shown}");
    assert!(shown.contains("a/Cargo.toml"), "{shown}");
    assert!(shown.contains("b/Cargo.toml"), "{shown}");
}

#[test]
fn dependency_in_a_manifest_that_a_command_creates_needs_approval() {
    let temp = tempfile::tempdir().unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"".as_slice()), Vec::new(), false, true);
    let mut log = ToolLog::new();
    // An empty dependency table, as `cargo init` writes, needs no approval.
    for (step, command, refused) in [
        (
            1,
            "python3 -c 'open(\"Cargo.toml\",\"w\").write(\"[dependencies]\\n\")'",
            false,
        ),
        (
            2,
            "python3 -c 'open(\"requirements.txt\",\"w\").write(\"requests\\n\")'",
            true,
        ),
    ] {
        let result = devcode::approval::execute_guarded_command(
            temp.path(),
            command,
            "dep-created",
            step,
            30,
            &mut prompt,
            &mut log,
        );
        assert_eq!(result.is_err(), refused, "{command}: {result:?}");
    }
    let key = ("requirements.txt".to_string(), "requests".to_string());
    assert!(log.unapproved_dependencies.contains(&key));
}

#[test]
fn justification_clears_a_refusal_for_another_spelling_of_the_path() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("Cargo.toml"), "[dependencies]\n").unwrap();
    let scope = ScopeContract::new();
    scope.declare(vec![PathBuf::from("Cargo.toml")]);
    let mut log = ToolLog::new();
    log.unapproved_dependencies
        .insert(("Cargo.toml".into(), "serde = \"1\"".into()));
    let input = Cursor::new(b"config parsing\n");
    let mut prompt = ApprovalPrompt::new(input, Vec::new(), true, true);
    let applied = apply_disciplined_file_edit(
        temp.path(),
        Path::new("./Cargo.toml"),
        "[dependencies]\nserde = \"1\"\n",
        "dep-spelling",
        1,
        &scope,
        &mut prompt,
        &mut log,
        &mut TaskSummary::default(),
    );
    assert!(applied.unwrap());
    assert!(log.unapproved_dependencies.is_empty(), "{log:?}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_manifest_does_not_hide_other_additions() {
    let temp = tempfile::tempdir().unwrap();
    let old = "[dependencies]\n";
    let new = "[dependencies]\nevil = \"1\"\n";
    // The walk order is not fixed, so the unreadable manifest sits on both sides of the other one.
    for dir in ["a", "m", "x"] {
        fs::create_dir(temp.path().join(dir)).unwrap();
    }
    fs::write(temp.path().join("m/Cargo.toml"), old).unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"".as_slice()), Vec::new(), false, true);
    let mut log = ToolLog::new();
    let error = devcode::approval::execute_guarded_command(
        temp.path(),
        "echo 'evil = \"1\"' | python3 -c 'import sys; open(\"m/Cargo.toml\",\"a\").write(sys.stdin.read())'; ln -s /missing a/package.json; ln -s /missing x/package.json",
        "dep-unreadable-manifest",
        1,
        30,
        &mut prompt,
        &mut log,
    )
    .unwrap_err()
    .to_string();
    for expected in ["evil", "a/package.json", "x/package.json"] {
        assert!(error.contains(expected), "{error}");
    }

    let config = Config::default();
    let gate = |changes: &[(PathBuf, String, String)]| {
        evaluate_gate(temp.path(), &config, &log, changes, true, None, "sha")
            .map_err(|e| e.to_string())
    };
    let evil = [(PathBuf::from("m/Cargo.toml"), old.into(), new.into())];
    assert!(gate(&evil).unwrap_err().contains("evil"));
    // A dangling link has no content change, so only the record can block completion.
    assert!(gate(&[]).unwrap_err().contains("a/package.json"));
    fs::remove_file(temp.path().join("a/package.json")).unwrap();
    fs::remove_file(temp.path().join("x/package.json")).unwrap();
    gate(&[]).unwrap();
    // Once the manifest is readable, its additions were still never approved.
    let js = r#"{"dependencies":{"left-pad":"1"}}"#;
    let readable = [(PathBuf::from("a/package.json"), String::new(), js.into())];
    assert!(gate(&readable).unwrap_err().contains("left-pad"));
}

#[test]
fn a_refused_dependency_keeps_the_command_output_and_log_entry() {
    let temp = tempfile::tempdir().unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"".as_slice()), Vec::new(), false, true);
    let mut log = ToolLog::new();
    let command = "echo requests > requirements.txt; echo resolver-warning; exit 3";
    let error = devcode::approval::execute_guarded_command(
        temp.path(),
        command,
        "dep-output",
        1,
        30,
        &mut prompt,
        &mut log,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("not approved"), "{error}");
    assert!(error.contains("resolver-warning"), "{error}");
    assert!(error.contains("exit code: Some(3)"), "{error}");
    let run = log.entries.iter().find(|e| e.kind == ToolKind::RunCommand);
    let run = run.expect("the command must be logged");
    assert_eq!((run.detail.as_str(), run.exit_code), (command, Some(3)));
}

#[test]
fn a_prompt_that_reads_like_a_loop_message_stays_the_goal() {
    let config = Config::default();
    let log = ToolLog::new();
    let ctx = CompactionContext {
        context_window: 1000,
        active_manifest: None,
        current_diff: "",
        config: &config,
        tool_log: &log,
    };
    let prompt = "Format error: invalid date in parser.rs, fix it";
    let goal = |messages: &[Message]| compact_messages(messages, &ctx)[0].content.clone();
    let mut messages = vec![
        Message::user("hello"),
        Message::assistant("hi", Vec::new()),
        Message::user(prompt),
        Message::assistant("reading", Vec::new()),
    ];
    assert_eq!(goal(&messages), prompt);
    // The origin survives a save. A record from an older version has none, so its text decides.
    let saved = serde_json::to_value(&messages).unwrap();
    let loaded: Vec<Message> = serde_json::from_value(saved).unwrap();
    assert_eq!(goal(&loaded), prompt);
    let old = serde_json::json!({"role": messages[2].role, "content": prompt});
    messages[2] = serde_json::from_value(old).unwrap();
    assert_eq!(goal(&messages), "hello");
}

#[test]
fn each_compaction_extends_the_archive() {
    use devcode::conversation::{load_archive_with_turns, save_archive_with_turns, SavedTurn};
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ToolRegistry::new();
    tools.register(BigOutputTool("read_file", 5_000));
    let read = |id: &str| {
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: id.into(),
                name: "read_file".into(),
                arguments: format!(r#"{{"path":"{id}"}}"#),
                thought_signature: None,
            }],
            usage: Usage::default(),
        })
    };
    let done = Ok(Response {
        text: Some("done".into()),
        tool_calls: Vec::new(),
        usage: Usage::default(),
    });
    let model = RecordingModel::new(vec![read("c1"), read("c2"), read("c3"), done]);
    // An earlier run compacted this conversation: the archive holds more than the history.
    let archived = [Message::user("dropped"), Message::user("prior request")];
    let turn = SavedTurn {
        msg_index: 0,
        checkpoint: None,
        tasks: None,
    };
    save_archive_with_turns(
        dir.path(),
        "chat",
        &archived,
        &[],
        std::slice::from_ref(&turn),
    )
    .unwrap();
    let limits = LoopLimits {
        context_window: Some(2500),
        conversation_id: Some("chat".into()),
        history: vec![Message::user("prior request")],
        ..LoopLimits::default()
    };
    let result = devcode::agent::run_agent_with_config(
        Profile::Ask,
        &model,
        &tools,
        "inspect",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert!(result.compactions >= 2, "{}", result.compactions);

    let (messages, _, turns) = load_archive_with_turns(dir.path(), "chat").unwrap();
    assert_eq!(messages[..2], archived);
    assert_eq!(messages[2].content, "inspect");
    let has = |id: &str| {
        messages
            .iter()
            .any(|m| m.tool_call_id.as_deref() == Some(id))
    };
    assert!(has("c1") && has("c2"), "{} messages", messages.len());
    assert_eq!(turns, [turn]);
}

#[test]
fn writing_an_empty_new_file_creates_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scope = ScopeContract::new();
    DeclareScopeTool::new(scope.clone())
        .execute(r#"{"files":["pkg/__init__.py"],"reason":"new package"}"#)
        .unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut summary = TaskSummary::default();
    let mut write = |step| {
        apply_disciplined_file_edit(
            root,
            Path::new("pkg/__init__.py"),
            "",
            "empty",
            step,
            &scope,
            &mut prompt,
            &mut ToolLog::new(),
            &mut summary,
        )
        .unwrap()
    };
    assert!(write(1));
    let path = root.join("pkg/__init__.py");
    assert_eq!(fs::read(&path).unwrap(), b"");
    // Writing the same content again changes nothing.
    assert!(write(2));
    assert_eq!(summary.files_edited, 1);
    devcode::manifest::rollback(root, "empty", None).unwrap();
    assert!(!path.exists());
}
