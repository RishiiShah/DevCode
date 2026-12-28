use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Response, ScriptedModel, ToolCall, ToolRegistry,
    Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::tools::{registry_with_context, MutationContext};
use devcode::Profile;
use std::fs;
use std::io::Cursor;
use std::net::TcpListener;
use std::path::Path;

/// Registry with a scripted approval reader: one answer line per approval prompt.
fn registry(root: &Path, answers: &str) -> ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "managed-test".into(),
        ApprovalPrompt::new(
            Cursor::new(answers.as_bytes().to_vec()),
            Vec::new(),
            true,
            true,
        ),
    ))
}

fn call(tools: &ToolRegistry, name: &str, args: serde_json::Value) -> Result<String, String> {
    tools.execute(&ToolCall {
        id: "t".into(),
        name: name.into(),
        arguments: args.to_string(),
        thought_signature: None,
    })
}

fn start(tools: &ToolRegistry, command: &str, port: u16, ready: u64) -> Result<String, String> {
    call(
        tools,
        "start_process",
        serde_json::json!({"command": command, "port": port, "ready_timeout_secs": ready}),
    )
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// `socketserver`, not `http.server.HTTPServer`: the latter looks up the host name before it
// listens, which can take longer than the ready timeout on macOS CI runners.
fn server(port: u16) -> String {
    format!(
        "python3 -c \"import http.server,socketserver\nsocketserver.TCPServer(('127.0.0.1', {port}), http.server.SimpleHTTPRequestHandler).serve_forever()\""
    )
}

fn port_open(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(200),
    )
    .is_ok()
}

#[test]
fn startup_failure_reports_exit_and_never_claims_ready() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let err = start(&tools, "echo boom; exit 3", free_port(), 10).unwrap_err();
    assert!(err.contains("exited before"), "{err}");
    assert!(err.contains("exit code 3"), "{err}");
    assert!(err.contains("boom"), "{err}");
    assert!(!devcode::state::dir(dir.path())
        .join("managed/proc-1.before.json")
        .exists());
}

#[test]
fn slow_start_keeps_running_in_background_and_can_be_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let port = free_port();
    let ok = start(&tools, "sleep 30", port, 1).unwrap();
    assert!(ok.contains("still starting"), "{ok}");
    assert!(ok.contains("keeps running"), "{ok}");
    let listed = call(&tools, "list_processes", serde_json::json!({})).unwrap();
    assert!(listed.contains("proc-1  running"), "{listed}");
    let stopped = call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
    assert!(stopped.contains("stopped proc-1"), "{stopped}");
    let listed = call(&tools, "list_processes", serde_json::json!({})).unwrap();
    assert!(listed.contains("proc-1  stopped"), "{listed}");
}

#[test]
fn ready_on_ipv6_loopback_and_port_the_server_chose() {
    // The server ignores the requested port, binds ::1 only, and prints its URL (like Vite).
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let actual = free_port();
    let command = format!(
        "python3 -c \"import http.server,socket,socketserver\nclass S(socketserver.TCPServer): address_family = socket.AF_INET6\ns = S(('::1', {actual}), http.server.SimpleHTTPRequestHandler)\nprint('Local: http://localhost:{actual}/', flush=True)\ns.serve_forever()\""
    );
    let ok = start(&tools, &command, free_port(), 10).unwrap();
    assert!(ok.contains(&format!("http://localhost:{actual}")), "{ok}");
    assert!(ok.contains("is ready"), "{ok}");
    assert!(ok.contains("the server chose"), "{ok}");
    call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
}

#[test]
fn rejected_approval_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "n\n");
    let err = start(&tools, &server(free_port()), free_port(), 5).unwrap_err();
    assert!(err.contains("rejected"), "{err}");
}

#[test]
fn denied_command_is_not_started() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let err = start(
        &tools,
        "echo x > .devcode/leak.txt; sleep 30",
        free_port(),
        5,
    )
    .unwrap_err();
    assert!(err.contains("denied"), "{err}");
}

#[test]
fn ready_server_stays_available_until_stop() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let port = free_port();
    let ok = start(&tools, &server(port), port, 30).unwrap();
    assert!(ok.contains("ready"), "{ok}");
    assert!(port_open(port));

    let status = call(
        &tools,
        "process_status",
        serde_json::json!({"id": "proc-1"}),
    )
    .unwrap();
    assert!(status.contains("running"), "{status}");
    assert!(status.contains("responding"), "{status}");

    let stopped = call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
    assert!(stopped.contains("stopped"), "{stopped}");
    assert!(!port_open(port));
    assert!(!devcode::state::dir(dir.path())
        .join("managed/proc-1.before.json")
        .exists());
}

#[test]
fn stop_reconciles_file_changes_made_while_running() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("keep.txt"), "same").unwrap();
    let tools = registry(dir.path(), "y\n");
    let port = free_port();
    let cmd = format!("echo built > made.txt; {}", server(port));
    start(&tools, &cmd, port, 30).unwrap();
    let stopped = call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
    assert!(stopped.contains("made.txt"), "{stopped}");
    assert!(!stopped.contains("keep.txt"), "{stopped}");
    assert!(
        dir.path().join("made.txt").exists(),
        "reconcile must not roll back"
    );
    assert!(devcode::state::dir(dir.path()).join("manifests").exists());
}

#[cfg(unix)]
#[test]
fn status_reports_actual_exit_after_natural_exit() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let port = free_port();
    // Shell exits only after the test sees the server ready (a fixed sleep raced a slow
    // python3 start on CI); the backgrounded server stays in the group.
    let signal = tempfile::tempdir().unwrap();
    let go = signal.path().join("go");
    let cmd = format!(
        "{} & while [ ! -f '{}' ]; do sleep 0.1; done; exit 7",
        server(port),
        go.display()
    );
    start(&tools, &cmd, port, 30).unwrap();
    std::fs::write(&go, "").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let status = loop {
        let status = call(
            &tools,
            "process_status",
            serde_json::json!({"id": "proc-1"}),
        )
        .unwrap();
        if status.contains("stopped") || std::time::Instant::now() > deadline {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(status.contains("stopped (exit code 7)"), "{status}");
    assert!(!port_open(port), "group must be killed after leader exit");
}

#[test]
fn server_output_is_visible_and_secrets_stripped() {
    std::env::set_var("DEVCODE_TEST_SECRET_TOKEN", "s3cret-value");
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\n");
    let port = free_port();
    let cmd = format!("echo token=$DEVCODE_TEST_SECRET_TOKEN; {}", server(port));
    start(&tools, &cmd, port, 30).unwrap();
    let status = call(
        &tools,
        "process_status",
        serde_json::json!({"id": "proc-1"}),
    )
    .unwrap();
    assert!(status.contains("token="), "{status}");
    assert!(!status.contains("s3cret-value"), "{status}");
    call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
}

#[test]
fn dropping_registry_stops_running_servers() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    {
        let tools = registry(dir.path(), "y\n");
        start(&tools, &server(port), port, 30).unwrap();
        assert!(port_open(port));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!port_open(port), "server survived DevCode exit");
}

#[test]
fn sessions_in_one_project_do_not_share_a_recovery_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (registry(dir.path(), "y\n"), registry(dir.path(), "y\n"));
    start(&first, "sleep 30", free_port(), 1).unwrap();
    let started = start(&second, "sleep 30", free_port(), 1).unwrap();
    call(&first, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
    let id = started
        .strip_prefix("started ")
        .and_then(|rest| rest.split(':').next())
        .unwrap();
    let stopped = call(&second, "stop_process", serde_json::json!({"id": id})).unwrap();
    assert!(stopped.contains("no workspace changes"), "{stopped}");
}

#[test]
fn dependency_added_by_a_process_needs_a_justification() {
    let stop = |answers: &str| {
        let dir = tempfile::tempdir().unwrap();
        let tools = registry(dir.path(), answers);
        let command = "echo requests > requirements.txt; sleep 30";
        start(&tools, command, free_port(), 1).unwrap();
        call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap()
    };
    let refused = stop("y\nn\n");
    assert!(refused.contains("stopped proc-1"), "{refused}");
    assert!(refused.contains("requests"), "{refused}");
    assert!(refused.contains("not approved"), "{refused}");
    let approved = stop("y\nHTTP client\n");
    assert!(approved.contains("requirements.txt"), "{approved}");
    assert!(!approved.contains("not approved"), "{approved}");
}

#[test]
fn unapproved_dependency_from_a_process_blocks_completion() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry(dir.path(), "y\nn\n");
    let reply = |text: Option<&str>, call: Option<(&str, serde_json::Value)>| {
        Ok(Response {
            text: text.map(str::to_owned),
            tool_calls: call
                .into_iter()
                .map(|(name, args)| ToolCall {
                    id: name.into(),
                    name: name.into(),
                    arguments: args.to_string(),
                    thought_signature: None,
                })
                .collect(),
            usage: Usage::default(),
        })
    };
    let command = "echo requests > requirements.txt; sleep 30";
    let model = ScriptedModel::new(vec![
        reply(
            None,
            Some((
                "start_process",
                serde_json::json!({"command": command, "port": free_port(), "ready_timeout_secs": 1}),
            )),
        ),
        reply(
            None,
            Some(("stop_process", serde_json::json!({"id": "proc-1"}))),
        ),
        reply(Some("done"), None),
        reply(Some("done"), None),
        reply(Some("done"), None),
    ]);
    let limits = LoopLimits {
        skip_tests: true,
        ..Default::default()
    };
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "start the server",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::VerificationFailed);
    let verification = result.verification.unwrap();
    assert!(
        verification.contains("unapproved dependency"),
        "{verification}"
    );
}

#[test]
fn dependency_from_a_running_process_is_checked_before_completion() {
    let run = |answers: &str| {
        let dir = tempfile::tempdir().unwrap();
        let tools = registry(dir.path(), answers);
        let command = "echo requests > requirements.txt; sleep 30";
        start(&tools, command, free_port(), 1).unwrap();
        let done = || {
            Ok(Response {
                text: Some("done".into()),
                tool_calls: Vec::new(),
                usage: Usage::default(),
            })
        };
        let result = run_agent_with_config(
            Profile::Build,
            &ScriptedModel::new(vec![done(), done(), done()]),
            &tools,
            "start the server",
            &LoopLimits {
                skip_tests: true,
                ..Default::default()
            },
            dir.path(),
            &Config::default(),
        )
        .unwrap();
        // The check must not stop a server that the user wants to keep.
        let listed = call(&tools, "list_processes", serde_json::json!({})).unwrap();
        assert!(listed.contains("proc-1  running"), "{listed}");
        let stopped = call(&tools, "stop_process", serde_json::json!({"id": "proc-1"})).unwrap();
        (result, stopped)
    };
    let (refused, _) = run("y\nn\n");
    assert_eq!(refused.exit_reason, ExitReason::VerificationFailed);
    let verification = refused.verification.unwrap();
    assert!(verification.contains("requests"), "{verification}");

    let (approved, stopped) = run("y\nHTTP client\n");
    assert_eq!(approved.exit_reason, ExitReason::Completed);
    // One approval is enough: the stop does not ask for the same dependency again.
    assert!(!stopped.contains("not approved"), "{stopped}");
}

#[test]
fn rollback_keeps_a_file_that_a_process_shrank_below_the_size_cap() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let big = fs::File::create(root.join("big.bin")).unwrap();
    big.set_len(11_000_000).unwrap();
    let tools = registry(root, "y\n");
    let command =
        "python3 -c 'open(\"big.bin\",\"w\").write(\"rest\"); open(\"new.txt\",\"w\").close()'";
    let error = start(&tools, command, free_port(), 10).unwrap_err();
    assert!(error.contains("not protected by rollback"), "{error}");
    assert!(error.contains("big.bin"), "{error}");
    devcode::manifest::rollback(root, "managed-test", None).unwrap();
    assert_eq!(fs::read(root.join("big.bin")).unwrap(), b"rest");
    assert!(!root.join("new.txt").exists());
}

#[test]
fn rollback_keeps_a_file_that_a_process_revealed_with_an_ignore_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join(".ignore"), "mine.txt\n").unwrap();
    fs::write(root.join("mine.txt"), "user data").unwrap();
    let tools = registry(root, "y\n");
    let command = "python3 -c 'open(\".ignore\",\"w\").close()'";
    let error = start(&tools, command, free_port(), 10).unwrap_err();
    assert!(error.contains("not protected by rollback"), "{error}");
    assert!(error.contains("mine.txt"), "{error}");
    devcode::manifest::rollback(root, "managed-test", None).unwrap();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(text("mine.txt"), "user data");
    assert_eq!(text(".ignore"), "mine.txt\n");
}

#[test]
fn rollback_works_after_a_process_hid_a_file_with_an_ignore_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join(".ignore"), "").unwrap();
    fs::write(root.join("mine.txt"), "user data").unwrap();
    let tools = registry(root, "y\n");
    let command = "python3 -c 'open(\".ignore\",\"w\").write(\"mine.txt\")'";
    start(&tools, command, free_port(), 10).unwrap_err();
    devcode::manifest::rollback(root, "managed-test", None).unwrap();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(text("mine.txt"), "user data");
    assert_eq!(text(".ignore"), "");
}
