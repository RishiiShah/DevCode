mod common;

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Direct,
    Pipe,
    Repl,
    Cancel,
    Disabled,
}

#[test]
fn multiline_pipe_runs_once_in_selected_project() {
    plain_scenario(Scenario::Pipe);
}
#[test]
fn direct_plain_cli_flushes_text_before_response_finishes_once() {
    plain_scenario(Scenario::Direct);
}
#[test]
fn plain_repl_streams_each_turn_without_duplicate_text() {
    plain_scenario(Scenario::Repl);
}
#[cfg(unix)]
#[test]
fn sigint_cancels_stalled_plain_stream_and_returns_130() {
    plain_scenario(Scenario::Cancel);
}
#[test]
fn plain_stream_opt_out_keeps_nonstreaming_behavior() {
    plain_scenario(Scenario::Disabled);
}

fn plain_scenario(scenario: Scenario) {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(settings.path().join("settings.json"), json!({
        "provider":{"kind":"openai_compat","base_url":base,"api_key_env":"","model":"test","context_window":16384}
    }).to_string()).unwrap();
    let (finish_tx, finish_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let size: usize = String::from_utf8_lossy(&head)
            .lines()
            .find_map(|line| {
                let (key, val) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| val.trim().parse().unwrap())
            })
            .unwrap();
        let mut bytes = vec![0; size];
        stream.read_exact(&mut bytes).unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        if scenario == Scenario::Pipe {
            assert_eq!(
                request["messages"].as_array().unwrap().last().unwrap()["content"],
                "hello\nworld"
            );
        }
        let streaming = request["stream"] == true;
        if streaming {
            let first = format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"content":"hello\n"}}]})
            );
            let rest = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{"content":"world"},"finish_reason":"stop"}]})
            );
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}", first.len()+rest.len()).unwrap();
            stream.flush().unwrap();
            let _ = finish_rx.recv_timeout(Duration::from_secs(3));
            let _ = stream.write_all(rest.as_bytes());
        } else {
            let body = json!({"choices":[{"message":{"content":"hello\nworld"}}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        streaming
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_devcode"));
    command
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env_remove("DEVCODE_STREAM")
        .args(["--plain", "--profile", "ask"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if scenario == Scenario::Pipe {
        command
            .current_dir(settings.path())
            .arg("-C")
            .arg(root.path())
            .arg("-");
    } else if scenario != Scenario::Repl {
        command.arg("hello");
    }
    if scenario == Scenario::Disabled {
        command.env("DEVCODE_STREAM", "0");
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    if scenario == Scenario::Repl {
        stdin.write_all(b"hello\n/exit\n").unwrap();
    }
    if scenario == Scenario::Pipe {
        stdin.write_all(b"hello\nworld").unwrap();
    }
    drop(stdin);
    let stdout = child.stdout.take().unwrap();
    let (first_tx, first_rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        first_tx.send(first.clone()).unwrap();
        let mut rest = String::new();
        reader.read_to_string(&mut rest).unwrap();
        format!("{first}{rest}")
    });
    let early = first_rx.recv_timeout(Duration::from_secs(2));
    if scenario == Scenario::Cancel && early.is_ok() {
        assert!(Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success());
        let end = std::time::Instant::now() + Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        if child.try_wait().unwrap().is_none() {
            child.kill().unwrap();
        }
    }
    let _ = finish_tx.send(());
    if early.is_err() {
        child.kill().unwrap();
    }
    let status = child.wait().unwrap();
    let streamed = server.join().unwrap();
    let output = reader.join().unwrap();
    if scenario == Scenario::Cancel {
        assert_eq!(status.code(), Some(130));
        assert!(!output.contains("world"), "{output}");
        return;
    }
    assert!(status.success());
    assert_eq!(
        streamed,
        scenario != Scenario::Disabled,
        "wrong stream mode"
    );
    assert_eq!(early.unwrap(), "hello\n");
    assert_eq!(output.matches("hello").count(), 1, "{output}");
    assert_eq!(output.matches("world").count(), 1, "{output}");
}

#[test]
fn empty_pipe_fails_before_starting_session() {
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .args(["-C", ".", "-"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("empty stdin prompt"));
}

#[test]
fn plain_repl_task_ids_stay_unique_after_a_removal() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(["--plain"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"/tasks add first\n/tasks add second\n/tasks rm t1\n/tasks add third\n/tasks\n/exit\n",
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let list = stdout.split("added task").last().unwrap();
    assert!(list.contains("(pending): second"), "{stdout}");
    assert!(list.contains("(pending): third"), "{stdout}");
}

#[test]
fn plain_repl_rejects_unknown_slash_commands_without_prompting() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(settings.path().join("settings.json"), json!({
        "provider":{"kind":"openai_compat","base_url":base,"api_key_env":"","model":"test","context_window":16384}
    }).to_string()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(["--plain", "--profile", "ask"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // /tools stays a prompt.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"/help\n/nope\n  /rollback 2\n/diff now\n/tools\n/exit\n")
        .unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let watcher = std::thread::spawn(move || {
        while done_rx.try_recv().is_err() {
            if listener.accept().is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        listener.accept().is_ok()
    });
    let output = child.wait_with_output().unwrap();
    let _ = done_tx.send(());
    assert!(
        !watcher.join().unwrap(),
        "a slash command reached the model"
    );
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("commands: /ask"), "{stderr}");
    assert!(!stderr.contains("unknown command /help"), "{stderr}");
    for command in ["/nope", "/rollback 2", "/diff now"] {
        assert!(
            stderr.contains(&format!("unknown command {command}")),
            "{command}: {stderr}"
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ask tools"), "{stdout}");
}

#[test]
fn plain_repl_sends_a_line_that_starts_with_a_path_to_the_model() {
    let root = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let answer = json!({"choices":[{"message":{"content":"path answer"}}]}).to_string();
    let (base, requests) = common::scripted_server(vec![(200, answer)]);
    std::fs::write(settings.path().join("settings.json"), json!({
        "provider":{"kind":"openai_compat","base_url":base,"api_key_env":"","model":"test","context_window":16384}
    }).to_string()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", settings.path())
        .env("DEVCODE_STATE_DIR", settings.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .env("DEVCODE_STREAM", "0")
        .args(["--plain", "--profile", "ask"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"/usr/lib/foo.so fails to load\n/exit\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("unknown command"), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("path answer"), "{stdout}");
    let sent = String::from_utf8_lossy(&requests.lock().unwrap()[0]).into_owned();
    assert!(sent.contains("/usr/lib/foo.so fails to load"), "{sent}");
}
