use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::thread;

#[test]
fn jsonl_direct_answer_has_progress_and_one_readonly_final() {
    let (root, settings, server) = fixture(vec![answer("hello")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "ask", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records = records(&output.stdout);
    assert!(records
        .iter()
        .any(|r| r["type"] == "progress" && r["event"] == "assistant"));
    let finals: Vec<_> = records.iter().filter(|r| r["type"] == "final").collect();
    assert_eq!(finals.len(), 1);
    assert_eq!(finals[0]["version"], 1);
    assert_eq!(finals[0]["status"], "readonly");
    assert_eq!(finals[0]["exit_reason"], "completed");
    assert_eq!(finals[0]["usage"]["unreported_requests"], 1);
    assert_eq!(finals[0]["last_request_usage"]["provider_reported"], false);
}

#[test]
fn jsonl_build_without_changes_is_readonly_not_verified() {
    let (root, settings, server) = fixture(vec![answer("hello")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(output.status.code(), Some(0));
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "readonly");
    assert_eq!(final_record["verification"]["outcome"], "not_applicable");
}

#[test]
fn jsonl_rejects_unverified_documentation_changes() {
    let scope = tool_call(
        "declare_scope",
        "{\"files\":[\"notes.md\"],\"reason\":\"test\"}",
    );
    let edit = tool_call("write_file", "{\"path\":\"notes.md\",\"content\":\" \"}");
    let (root, settings, server) = fixture(vec![scope, edit, answer("done")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("notes.md")).unwrap(),
        " "
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "unverified");
    assert_eq!(final_record["exit_reason"], "completed");
    assert_ne!(final_record["verification"]["outcome"], "verified");
}

#[test]
fn jsonl_reports_class_a_verified_only_after_local_test_passes() {
    let command = "rustc --test tests/m51_acceptance.rs -o test-bin && ./test-bin";
    let failing_run = tool_call("run_command", &format!("{{\"command\":{:?}}}", command));
    let scope = tool_call(
        "declare_scope",
        "{\"files\":[\"src/value.rs\"],\"reason\":\"fix behavior\"}",
    );
    let source = "pub fn value() -> i32 { 3 }\n";
    let edit = tool_call(
        "write_file",
        &format!(
            "{{\"path\":\"src/value.rs\",\"content\":{}}}",
            serde_json::to_string(source).unwrap()
        ),
    );
    let passing_run = tool_call("run_command", &format!("{{\"command\":{:?}}}", command));
    let (root, settings, server) =
        fixture(vec![failing_run, scope, edit, passing_run, answer("done")]);
    std::fs::create_dir_all(root.path().join("src")).unwrap();
    std::fs::create_dir_all(root.path().join("tests")).unwrap();
    std::fs::write(
        root.path().join("src/value.rs"),
        "pub fn value() -> i32 { 2 }\n",
    )
    .unwrap();
    std::fs::write(
        root.path().join("tests/m51_acceptance.rs"),
        "#[path=\"../src/value.rs\"] mod value;\n#[test]\nfn acceptance() { assert_eq!(value::value(), 3); }\n",
    )
    .unwrap();
    let mut config: Value = std::fs::read(root.path().join(".devcode.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    config["verification"] = json!({"test_command":command});
    std::fs::write(root.path().join(".devcode.json"), config.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "verified");
    assert_eq!(final_record["verification"]["outcome"], "verified");
    assert!(final_record["verification"]["summary"]
        .as_str()
        .unwrap()
        .contains("fresh"));
    assert_eq!(
        std::fs::read_to_string(root.path().join("src/value.rs")).unwrap(),
        source
    );
}

#[test]
fn jsonl_reports_explicit_policy_rejection_with_distinct_exit_code() {
    let scope = tool_call(
        "declare_scope",
        "{\"files\":[\"blocked.txt\"],\"reason\":\"test\"}",
    );
    let edit = tool_call("write_file", "{\"path\":\"blocked.txt\",\"content\":\"x\"}");
    let (root, settings, server) = fixture(vec![scope, edit, answer("read only")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(4),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.path().join("blocked.txt").exists());
    let records = records(&output.stdout);
    let finals: Vec<_> = records.iter().filter(|r| r["type"] == "final").collect();
    assert_eq!(finals.len(), 1);
    assert_eq!(finals[0]["status"], "policy_rejected");
}

#[test]
fn ordinary_failed_tool_does_not_become_policy_rejection() {
    let failure = tool_call("run_command", "{\"command\":\"false\"}");
    let (root, settings, server) = fixture(vec![failure, answer("done")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(output.status.code(), Some(0));
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "readonly");
    assert_eq!(final_record["policy_rejected"], false);
}

#[test]
fn jsonl_read_batch_keeps_outside_root_rejection_typed() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let settings = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(
        settings.path().join("settings.json"),
        json!({"provider":{"kind":"openai_compat","base_url":base,"api_key_env":"","model":"test","context_window":16384}}).to_string(),
    )
    .unwrap();
    let outside_name = format!("{}.outside", root.file_name().unwrap().to_string_lossy());
    let outside_path = parent.path().join(&outside_name);
    std::fs::write(&outside_path, "outside").unwrap();
    std::fs::write(root.join("inside.txt"), "inside").unwrap();
    let outside_args = json!({"path":format!("../{outside_name}")}).to_string();
    let inside_args = json!({"path":"inside.txt"}).to_string();
    let calls = json!({"choices":[{"message":{"role":"assistant","tool_calls":[
        {"id":"read-outside","type":"function","function":{"name":"read_file","arguments":outside_args}},
        {"id":"read-inside","type":"function","function":{"name":"read_file","arguments":inside_args}}
    ]},"finish_reason":"tool_calls"}]});
    let server = fixture_server(listener, vec![calls, answer("done")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(&root)
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();
    std::fs::remove_file(outside_path).unwrap();

    assert_eq!(output.status.code(), Some(4));
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "policy_rejected");
}

#[test]
fn jsonl_rejects_interactive_resume_picker() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .args(["--output", "jsonl", "--resume=", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let records = records(&output.stdout);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "final");
    assert_eq!(records[0]["status"], "failed");
    assert!(records[0]["steps"].is_null());
    assert!(records[0]["usage"].is_null());
}

#[test]
fn jsonl_rejects_subcommands_without_stdout_pollution() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .args(["--output", "jsonl", "recover", "session", "1", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn jsonl_yes_does_not_bypass_destructive_command_guard() {
    let command = json!({
        "choices": [{"message": {"role": "assistant", "tool_calls": [{
            "id": "call-1",
            "type": "function",
            "function": {"name": "run_command", "arguments": "{\"command\":\"rm -f protected.txt\"}"}
        }]}, "finish_reason": "tool_calls"}]
    });
    let (root, settings, server) = fixture(vec![command, answer("blocked")]);
    std::fs::write(root.path().join("protected.txt"), "keep").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(output.status.code(), Some(4));
    assert_eq!(
        std::fs::read_to_string(root.path().join("protected.txt")).unwrap(),
        "keep"
    );
    let records = records(&output.stdout);
    assert_eq!(records.iter().filter(|r| r["type"] == "final").count(), 1);
    assert_eq!(records.last().unwrap()["status"], "policy_rejected");
    assert!(records.iter().any(|record| {
        record["event"] == "tool_result"
            && record["name"] == "run_command"
            && record["preview"]
                .as_str()
                .is_some_and(|preview| preview.contains("command rejected: Destructive command"))
    }));
}

#[test]
fn jsonl_yes_does_not_bypass_managed_process_approval() {
    let start = tool_call(
        "start_process",
        "{\"command\":\"rm -f protected.txt\",\"port\":65432}",
    );
    let (root, settings, server) = fixture(vec![start, answer("blocked")]);
    std::fs::write(root.path().join("protected.txt"), "keep").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(4),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("protected.txt")).unwrap(),
        "keep"
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "policy_rejected");
}

#[test]
fn jsonl_scope_without_changes_fails_instead_of_readonly() {
    let scope = tool_call(
        "declare_scope",
        "{\"files\":[\"new.txt\"],\"reason\":\"test\"}",
    );
    let (root, settings, server) =
        fixture(vec![scope, answer("done"), answer("done"), answer("done")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "failed");
    assert_eq!(final_record["exit_reason"], "incomplete");
}

#[test]
fn jsonl_verification_failure_terminates_with_failed_status() {
    let scope = tool_call(
        "declare_scope",
        "{\"files\":[\"new.txt\"],\"reason\":\"test\"}",
    );
    let baseline = tool_call("run_command", "{\"command\":\"false\"}");
    let edit = tool_call("write_file", "{\"path\":\"new.txt\",\"content\":\"new\"}");
    let (root, settings, server) = fixture(vec![
        baseline.clone(),
        scope,
        edit,
        baseline,
        answer("done"),
        answer("done"),
        answer("done"),
    ]);
    let mut config: Value = std::fs::read(root.path().join(".devcode.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    config["verification"] = json!({"test_command":"false"});
    std::fs::write(root.path().join(".devcode.json"), config.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "failed");
    assert_eq!(final_record["exit_reason"], "verification_failed");
}

#[test]
fn jsonl_repeated_failed_reads_fail_no_progress() {
    let missing = tool_call("read_file", "{\"path\":\"missing.txt\"}");
    let (root, settings, server) = fixture(vec![missing.clone(), missing.clone(), missing]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "failed");
    assert_eq!(final_record["exit_reason"], "no_progress");
}

#[test]
fn jsonl_unverified_completion_uses_exit_three() {
    let scope = json!({
        "choices": [{"message": {"role": "assistant", "tool_calls": [{
            "id": "call-1",
            "type": "function",
            "function": {"name": "declare_scope", "arguments": "{\"files\":[\"new.txt\"],\"reason\":\"test\"}"}
        }]}, "finish_reason": "tool_calls"}]
    });
    let edit = json!({
        "choices": [{"message": {"role": "assistant", "tool_calls": [{
            "id": "call-2",
            "type": "function",
            "function": {"name": "write_file", "arguments": "{\"path\":\"new.txt\",\"content\":\"new\"}"}
        }]}, "finish_reason": "tool_calls"}]
    });
    let (root, settings, server) = fixture(vec![scope, edit, answer("done")]);
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(
        output.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("new.txt")).unwrap(),
        "new"
    );
    let records = records(&output.stdout);
    let final_record = records.iter().find(|r| r["type"] == "final").unwrap();
    assert_eq!(final_record["status"], "unverified");
    assert_eq!(final_record["verification"]["outcome"], "unverified");
}

#[test]
fn jsonl_budget_exhaustion_uses_exit_124() {
    let mut first = tool_call(
        "declare_scope",
        "{\"files\":[\"new.txt\"],\"reason\":\"test\"}",
    );
    first["usage"] = json!({"prompt_tokens":5,"completion_tokens":1});
    let (root, settings, server) = fixture(vec![first]);
    let mut config: Value = std::fs::read(root.path().join(".devcode.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    config["budget"] = json!({"max_total_tokens":1});
    std::fs::write(root.path().join(".devcode.json"), config.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();

    assert_eq!(output.status.code(), Some(124));
    let final_record = records(&output.stdout)
        .into_iter()
        .find(|r| r["type"] == "final")
        .unwrap();
    assert_eq!(final_record["status"], "limit_exceeded");
    assert_eq!(final_record["exit_reason"], "budget_exceeded");
}

#[test]
fn jsonl_setup_failure_still_emits_one_final_record() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".devcode.json"), "{}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .args(["--output", "jsonl", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let records = records(&output.stdout);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "final");
    assert_eq!(records[0]["status"], "failed");
}

fn records(stdout: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn answer(text: &str) -> Value {
    json!({"choices": [{"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}]})
}

fn tool_call(name: &str, arguments: &str) -> Value {
    json!({"choices": [{"message": {"role": "assistant", "tool_calls": [{
        "id": "call-1",
        "type": "function",
        "function": {"name":name, "arguments":arguments}
    }]}, "finish_reason": "tool_calls"}]})
}

fn fixture(
    responses: Vec<Value>,
) -> (tempfile::TempDir, tempfile::TempDir, thread::JoinHandle<()>) {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(
        settings.path().join("settings.json"),
        json!({"provider":{"kind":"openai_compat","base_url":base,"api_key_env":"","model":"test","context_window":16384}}).to_string(),
    )
    .unwrap();
    let server = fixture_server(listener, responses);
    (root, settings, server)
}

#[test]
fn fixture_waits_for_request_after_accept() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = fixture_server(listener, vec![answer("hello")]);
    thread::sleep(std::time::Duration::from_millis(50));
    client
        .write_all(b"POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
        .unwrap();
    server.join().unwrap();
}

fn fixture_server(listener: TcpListener, responses: Vec<Value>) -> thread::JoinHandle<()> {
    listener.set_nonblocking(true).unwrap();
    thread::spawn(move || {
        for response in responses {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return;
                        }
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            // macOS inherits nonblocking mode from the listener.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let size = String::from_utf8_lossy(&head)
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            let mut body = vec![0; size];
            stream.read_exact(&mut body).unwrap();
            let body = response.to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    })
}

#[test]
fn session_honors_project_shell_timeout() {
    let run = tool_call("run_command", r#"{"command":"sleep 3"}"#);
    let (root, settings, server) = fixture(vec![run, answer("done")]);
    let path = root.path().join(".devcode.json");
    let mut config: Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    config["sandbox"] = json!({"timeout_seconds":1});
    std::fs::write(path, config.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "hello"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    server.join().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("timed out: true"), "{stdout}");
    assert!(stdout.contains("sandbox.timeout_seconds"), "{stdout}");
}

#[test]
fn local_inventory_needs_no_provider_credentials() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env_clear()
        .env("HOME", settings.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(["--output", "jsonl", "--profile", "build", "/tools"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows = records(&output.stdout);
    let last = rows.last().unwrap();
    assert_eq!(last["status"], "readonly");
    assert_eq!(last["steps"], 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("run_command"));
}

/// Runs a stale-test edit of "path" and returns the final record and the audit log text.
fn skip_tests_run(path: &str, content: &str, flags: &[&str]) -> (Value, String) {
    let scope = tool_call(
        "declare_scope",
        &json!({"files":[path], "reason":"edit"}).to_string(),
    );
    let edit = tool_call(
        "write_file",
        &json!({"path":path, "content":content}).to_string(),
    );
    let (root, settings, server) = fixture(vec![
        tool_call("run_command", r#"{"command":"true"}"#),
        scope,
        edit,
        answer("done"),
        answer("done"),
        answer("done"),
    ]);
    std::fs::write(
        root.path().join(".devcode.json"),
        json!({"verification":{"test_command":"true"}}).to_string(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--output", "jsonl", "--profile", "build", "--yes"])
        .args(flags)
        .arg("hello")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    drop(server);
    let last = records(&output.stdout).pop().unwrap_or_else(|| {
        panic!(
            "no final record: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let audit = walk_for(settings.path(), "audit.log")
        .map(|p| std::fs::read_to_string(p).unwrap())
        .unwrap_or_default();
    (last, audit)
}

fn walk_for(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            walk_for(&path, name)
        } else {
            (entry.file_name() == name).then_some(path)
        }
    })
}

#[test]
fn skip_tests_flag_completes_unverified_with_one_audit_entry() {
    let (refused, audit) = skip_tests_run("src/value.rs", "pub fn v() {}\n", &[]);
    assert_eq!(refused["status"], "failed");
    assert_eq!(audit, "");

    let (last, audit) = skip_tests_run("src/value.rs", "pub fn v() {}\n", &["--skip-tests"]);
    assert_eq!(last["exit_reason"], "completed", "{last}");
    assert_eq!(last["status"], "unverified");
    assert!(last["verification"]["summary"]
        .as_str()
        .unwrap()
        .contains("--skip-tests"));
    let entries: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 1, "{audit}");
    assert_eq!(entries[0]["action"], "OVERRIDE_SKIP_TESTS");
    assert_eq!(entries[0]["actor"], "user_cli_flag");
    assert_eq!(entries[0]["files"], json!(["src/value.rs"]));
}

#[test]
fn skip_tests_flag_keeps_test_integrity_checks() {
    let (last, audit) = skip_tests_run(
        "tests/value.rs",
        "#[test]\n#[ignore]\nfn v() { assert_eq!(1, 1); }\n",
        &["--skip-tests"],
    );
    assert_eq!(last["status"], "policy_rejected", "{last}");
    assert_eq!(audit, "");
}

#[test]
fn plain_direct_prompt_uses_the_jsonl_exit_codes() {
    let run = |responses: Vec<Value>, profile: &str, budget: Option<u64>| {
        let (root, settings, server) = fixture(responses);
        if let Some(max) = budget {
            let config = json!({"budget": {"max_total_tokens": max}});
            std::fs::write(root.path().join(".devcode.json"), config.to_string()).unwrap();
        }
        let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
            .current_dir(root.path())
            .env("DEVCODE_CONFIG_DIR", settings.path())
            .env("DEVCODE_STATE_DIR", settings.path().join("state"))
            .env("DEVCODE_CREDENTIALS_STORE", "file")
            .env("DEVCODE_STREAM", "0")
            .args(["--profile", profile, "--yes", "hello"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        server.join().unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let scope = || tool_call("declare_scope", r#"{"files":["notes.md"],"reason":"test"}"#);
    let mut costly = scope();
    costly["usage"] = json!({"prompt_tokens": 5, "completion_tokens": 1});
    let (code, stderr) = run(vec![costly], "build", Some(1));
    assert_eq!(code, Some(124), "{stderr}");
    assert!(stderr.contains("budget exceeded"), "{stderr}");

    let edit = tool_call("write_file", r#"{"path":"notes.md","content":" "}"#);
    let (code, stderr) = run(vec![scope(), edit, answer("done")], "build", None);
    assert_eq!(code, Some(3), "{stderr}");

    let (code, stderr) = run(vec![answer("hello")], "ask", None);
    assert_eq!(code, Some(0), "{stderr}");
}

#[test]
fn jsonl_reports_a_bad_directory_and_an_empty_stdin_prompt() {
    let root = tempfile::tempdir().unwrap();
    for args in [["-C", "missing", "hello"], ["--profile", "ask", "-"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
            .current_dir(root.path())
            .args(["--output", "jsonl"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let records = records(&output.stdout);
        assert_eq!(records.len(), 1, "{args:?}");
        assert_eq!(records[0]["type"], "final");
        assert_eq!(records[0]["status"], "failed");
        assert!(!records[0]["error"].as_str().unwrap().is_empty());
    }
}
