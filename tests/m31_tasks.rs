use devcode::agent::Tool;
use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Model, ModelError, Request, Response,
    ScriptedModel, ToolCall, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::discipline::tasks::{TaskTracker, UpdateTasksTool};
use devcode::discipline::{TaskItem, TaskStatus};
use devcode::tools::{registry_with_context, MutationContext};
use devcode::{Profile, Session};
use serde_json::json;
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

fn call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        thought_signature: None,
        name: name.into(),
        arguments: args.to_string(),
    }
}

fn reply(text: &str, calls: Vec<ToolCall>) -> Result<Response, ModelError> {
    Ok(Response {
        text: Some(text.into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}

struct InspectModel {
    replies: Mutex<VecDeque<Result<Response, ModelError>>>,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl InspectModel {
    fn new(replies: Vec<Result<Response, ModelError>>) -> (Self, Arc<Mutex<Vec<Request>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                replies: Mutex::new(replies.into()),
                seen: Arc::clone(&seen),
            },
            seen,
        )
    }
}

impl Model for InspectModel {
    fn complete(&self, req: &Request) -> Result<Response, ModelError> {
        self.seen.lock().unwrap().push(req.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelError::EmptyScript))
    }
}

fn build_tools(root: &Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "m31".into(),
        ApprovalPrompt::new(Cursor::new(Vec::<u8>::new()), Vec::<u8>::new(), false, true),
    ))
}

#[test]
fn trivial_request_forces_no_planning_stage() {
    let dir = tempfile::tempdir().unwrap();
    let (model, seen) = InspectModel::new(vec![reply("Hi!", vec![])]);
    let tools = build_tools(dir.path());
    let mut session = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Build,
        Box::new(model),
        tools,
    );
    let run = session.prompt("hello").unwrap();
    assert_eq!(run.exit_reason, ExitReason::Completed);
    assert_eq!(run.steps, 1);
    assert!(session.tasks().is_empty());
    let reqs = seen.lock().unwrap();
    assert!(!reqs[0].system_prompt.contains("Active tasks:"));
}

#[test]
fn task_states_persist_across_compaction_and_session_resume() {
    let dir = tempfile::tempdir().unwrap();
    let tools = build_tools(dir.path());
    let update_call = call(
        "t_call",
        "update_tasks",
        json!({
            "tasks": [
                {"id": "t1", "title": "Parse input", "status": "completed", "required": true},
                {"id": "t2", "title": "Add validation", "status": "in_progress", "required": true, "verification": "cargo test"},
                {"id": "t3", "title": "Docs polish", "status": "pending", "required": false},
                {"id": "t4", "title": "Fix lint", "status": "failed", "required": true, "note": "clippy err"},
                {"id": "t5", "title": "Deploy", "status": "blocked", "required": true, "note": "needs key"}
            ]
        }),
    );
    let model = ScriptedModel::new(vec![
        reply("tracking", vec![update_call]),
        reply("step 1 done", vec![]),
        reply("turn 2", vec![]),
    ]);
    let mut session = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Plan,
        Box::new(model),
        tools,
    );
    session.prompt("implement feature").unwrap();
    session.prompt("continue").unwrap();
    assert_eq!(session.tasks().items.len(), 5);
    assert_eq!(session.tasks().unfinished_required().len(), 3);

    session.compact().unwrap();
    let list = session.conversations();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].unfinished_tasks, 3);
    let compacted = devcode::conversation::load_record(dir.path(), &list[0].id).unwrap();
    let summary_text = compacted
        .messages
        .into_iter()
        .map(|m| m.content)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(summary_text.contains("Pinned Tasks:"));
    assert!(summary_text.contains("Add validation"));
    assert!(summary_text.contains("[verify: cargo test]"));

    let mut resumed = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Plan,
        Box::new(ScriptedModel::new(vec![])),
        build_tools(dir.path()),
    );
    resumed.resume(&list[0].id).unwrap();
    let restored = resumed.tasks();
    assert_eq!(restored.items.len(), 5);
    assert_eq!(restored.items[1].status, TaskStatus::InProgress);
    assert_eq!(restored.items[3].status, TaskStatus::Failed);
    assert_eq!(restored.items[4].status, TaskStatus::Blocked);
    assert_eq!(restored.unfinished_required().len(), 3);
}

#[test]
fn unfinished_required_task_prevents_verified_completion() {
    let dir = tempfile::tempdir().unwrap();
    let tools = build_tools(dir.path());
    let mut cfg = Config::default();
    cfg.verification.test_command = Some("true".into());
    let model = ScriptedModel::new(vec![
        reply(
            "starting",
            vec![
                call("run_true", "run_command", json!({"command": "true"})),
                call(
                    "scope",
                    "declare_scope",
                    json!({"files": ["a.rs", "tests/a.rs"], "reason": "task"}),
                ),
                call(
                    "tasks",
                    "update_tasks",
                    json!({
                        "tasks": [
                            {"id": "t1", "title": "Write code", "status": "completed", "required": true},
                            {"id": "t2", "title": "Handle edge case", "status": "in_progress", "required": true}
                        ]
                    }),
                ),
                call(
                    "w1",
                    "write_file",
                    json!({"path": "a.rs", "content": "fn f(){}"}),
                ),
                call(
                    "w2",
                    "write_file",
                    json!({"path": "tests/a.rs", "content": "#[test] fn t(){}"}),
                ),
                call("run_true_2", "run_command", json!({"command": "true"})),
            ],
        ),
        reply("done!", vec![]),
        reply("still done!", vec![]),
        reply("giving up", vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "do work",
        &LoopLimits::default(),
        dir.path(),
        &cfg,
    )
    .unwrap();
    let ver = result.verification.unwrap();
    assert!(
        ver.contains("UNVERIFIED") && ver.contains("Handle edge case"),
        "unfinished required task must never report verified: {ver}"
    );
}

#[test]
fn completed_task_cannot_substitute_for_actual_verification() {
    let dir = tempfile::tempdir().unwrap();
    let tools = build_tools(dir.path());
    // Note: no global test_command configured; the task itself requires `true`.
    let cfg = Config::default();
    let model = ScriptedModel::new(vec![
        reply(
            "marked complete without running verification",
            vec![call(
                "tasks",
                "update_tasks",
                json!({
                    "tasks": [
                        {"id": "t1", "title": "Verify build", "status": "completed", "required": true, "verification": "true"}
                    ]
                }),
            )],
        ),
        reply("all good", vec![]),
        reply(
            "running check",
            vec![call("v", "run_command", json!({"command": "true"}))],
        ),
        reply("verified", vec![]),
    ]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "check",
        &LoopLimits::default(),
        dir.path(),
        &cfg,
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert!(
        result.messages.iter().any(|m| m
            .content
            .contains("Task 't1' requires fresh verification command 'true'")),
        "missing task verification must block finish"
    );
}

#[test]
fn user_can_steer_and_modify_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let (model, seen) = InspectModel::new(vec![
        reply("ok", vec![]),
        reply("updated", vec![]),
        reply("still blocked", vec![]),
        reply("done", vec![]),
    ]);
    let mut session = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Build,
        Box::new(model),
        build_tools(dir.path()),
    );
    session.prompt("initial").unwrap();
    let mut item = TaskItem::new("u1", "User added requirement");
    item.verification = Some("cargo check".into());
    session.add_task(item).unwrap();
    session
        .set_task_status("u1", TaskStatus::Blocked, Some("waiting on user".into()))
        .unwrap();
    assert_eq!(session.tasks().items[0].status, TaskStatus::Blocked);

    session.prompt("next step").unwrap();
    let reqs = seen.lock().unwrap();
    assert!(reqs[1].system_prompt.contains("User added requirement"));
    assert!(reqs[1].system_prompt.contains("blocked"));

    session.remove_task("u1").unwrap();
    assert!(session.tasks().is_empty());
}

#[test]
fn model_cannot_drop_an_unfinished_required_task() {
    let tracker = TaskTracker::new();
    let tool = UpdateTasksTool::new(tracker.clone());
    let update = |args: serde_json::Value| tool.execute(&args.to_string());
    update(json!({"tasks": [
        {"id": "t1", "title": "Fix bug", "status": "in_progress"},
        {"id": "t2", "title": "Polish", "status": "pending", "required": false}
    ]}))
    .unwrap();
    for args in [
        json!({"remove": ["t1"]}),
        json!({"replace": true}),
        json!({"replace": true, "tasks": [{"id": "t9", "title": "Other", "status": "completed"}]}),
        json!({"tasks": [{"id": "t1", "title": "Fix bug", "status": "pending", "required": false}]}),
    ] {
        let err = update(args.clone()).unwrap_err();
        assert!(err.contains("t1"), "{args}: {err}");
        assert_eq!(tracker.snapshot().items.len(), 2, "{args}");
        assert!(tracker.snapshot().items[0].required, "{args}");
    }
    update(json!({"remove": ["t2"]})).unwrap();
    update(json!({"update": {"id": "t1", "status": "completed"}, "remove": ["t1"]})).unwrap();
    assert!(tracker.snapshot().is_empty());
}

#[test]
fn model_cannot_drop_the_verification_of_a_required_task() {
    let tracker = TaskTracker::new();
    let tool = UpdateTasksTool::new(tracker.clone());
    let update = |args: serde_json::Value| tool.execute(&args.to_string());
    let task = |id: &str, verification: &str| json!({"id": id, "title": "Fix", "status": "completed", "verification": verification});
    update(json!({"tasks": [task("t1", "cargo test")]})).unwrap();
    for args in [
        json!({"remove": ["t1"]}),
        json!({"replace": true}),
        json!({"tasks": [{"id": "t1", "title": "Fix", "status": "completed"}]}),
        json!({"tasks": [task("t1", " ")]}),
        json!({"tasks": [{"id": "t1", "title": "Fix", "status": "completed",
            "required": false, "verification": "cargo test"}]}),
    ] {
        let err = update(args.clone()).unwrap_err();
        assert!(err.contains("t1"), "{args}: {err}");
        assert_eq!(tracker.snapshot().required_verifications().len(), 1);
    }
    // A wrong command stays correctable, and a new list can carry the task along.
    update(json!({"replace": true, "tasks": [task("t1", "cargo test --lib"), task("t2", "")]}))
        .unwrap();
    assert_eq!(
        tracker.snapshot().required_verifications()[0].1,
        "cargo test --lib"
    );
}
