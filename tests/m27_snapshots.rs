//! Snapshots in `.devcode/` survive commands; a missing one does not break the run.
use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, ModelError, ProgressEvent, ProgressSink,
    Response, ScriptedModel, ToolCall, Usage,
};
use devcode::approval::{check_shell_command, ApprovalPrompt, CommandCheck};
use devcode::config::Config;
use devcode::tools::{registry_with_context, MutationContext};
use devcode::Profile;
use serde_json::json;
use std::io::{self, Cursor};
use std::sync::Arc;

#[test]
fn rm_of_the_snapshot_store_is_denied() {
    let dir = tempfile::tempdir().unwrap();
    for cmd in [
        "rm -rf .devcode",
        "rm -rf basic.py .devcode/blobs",
        "rm -rf .*",
        "rm -rf ./.devcode/",
        "cd src && rm -rf .",
    ] {
        assert!(
            matches!(
                check_shell_command(cmd, dir.path(), &[]),
                CommandCheck::Denied(_)
            ),
            "{cmd}"
        );
    }
    assert!(matches!(
        check_shell_command("rm -rf basic.py birthday.html", dir.path(), &[]),
        CommandCheck::Ask(_)
    ));
}

fn call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        thought_signature: None,
        name: name.into(),
        arguments: args.to_string(),
    }
}

#[test]
fn missing_snapshot_blob_does_not_fail_the_run() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), "old").unwrap();
    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "test".into(),
        ApprovalPrompt::new(Cursor::new(b"y\n".to_vec()), io::sink(), true, true),
    ));
    let blobs = devcode::state::dir(dir.path()).join("blobs");
    let limits = LoopLimits {
        progress: Some(ProgressSink(Arc::new(move |e| {
            if matches!(e, ProgressEvent::ToolResult { ref name, .. } if name == "write_file") {
                let _ = std::fs::remove_dir_all(&blobs);
            }
        }))),
        ..Default::default()
    };
    let response = |text: &str, calls: Vec<ToolCall>| -> Result<Response, ModelError> {
        Ok(Response {
            text: Some(text.into()),
            tool_calls: calls,
            usage: Usage::default(),
        })
    };
    let result = run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(vec![
            response(
                "editing",
                vec![
                    call("1", "declare_scope", json!({"files":["a"],"reason":"t"})),
                    call("2", "write_file", json!({"path":"a","content":"new"})),
                ],
            ),
            response("done", vec![]),
        ]),
        &tools,
        "task",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .expect("a missing snapshot must not fail the run");
    assert_eq!(result.exit_reason, ExitReason::Completed);
}

fn run_calls(
    root: &std::path::Path,
    calls: Vec<ToolCall>,
) -> Result<devcode::agent::LoopResult, ModelError> {
    let tools = registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "test".into(),
        ApprovalPrompt::new(Cursor::new("y\n".repeat(9)), io::sink(), true, true),
    ));
    let response = |tool_calls| {
        Ok(Response {
            text: Some("text".into()),
            tool_calls,
            usage: Usage::default(),
        })
    };
    // The loop asks again when no edit succeeded.
    let mut script = vec![response(calls)];
    script.extend((0..9).map(|_| response(vec![])));
    run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(script),
        &tools,
        "task",
        &LoopLimits::default(),
        root,
        &Config::default(),
    )
}

#[cfg(unix)]
#[test]
fn a_changed_file_replaced_by_a_directory_does_not_end_the_run() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("d")).unwrap();
    for file in ["a", "d/b"] {
        std::fs::write(dir.path().join(file), "old").unwrap();
    }
    for args in [&["init", "-q"][..], &["add", "."]] {
        let git = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .status();
        assert!(git.unwrap().success());
    }
    let result = run_calls(
        dir.path(),
        vec![
            call(
                "1",
                "run_command",
                json!({"command":"rm -r a d; mkdir a; touch d"}),
            ),
            call("2", "run_command", json!({"command":"ls"})),
        ],
    )
    .expect("a file that became a directory must not fail the run");
    assert!(dir.path().join("a").is_dir() && dir.path().join("d").is_file());
    assert_eq!(result.exit_reason, ExitReason::Completed);
    devcode::agent::session::workspace_hash(dir.path()).unwrap();
}

#[test]
fn a_write_to_a_directory_path_is_a_tool_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("file"), "old").unwrap();
    let write = |id, path| call(id, "write_file", json!({"path":path,"content":"new"}));
    let scope = json!({"files":["src", "file/x"],"reason":"t"});
    let result = run_calls(
        dir.path(),
        vec![
            call("1", "declare_scope", scope),
            write("2", "src"),
            write("3", "file/x"),
        ],
    )
    .expect("a directory path must not fail the run");
    for id in ["2", "3"] {
        assert!(result.messages.iter().any(|m| {
            m.tool_call_id.as_deref() == Some(id) && m.content.starts_with("Error executing tool")
        }));
    }
}
