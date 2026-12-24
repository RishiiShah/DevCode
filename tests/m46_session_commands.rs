use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};

#[test]
fn plain_session_commands_fork_export_and_inspect_without_another_model_request() {
    let root = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::fs::create_dir_all(private.path().join("config")).unwrap();
    std::fs::write(private.path().join("config").join("settings.json"), json!({
        "provider":{"kind":"openai_compat","base_url":format!("http://{address}"),"api_key_env":"","model":"test","context_window":16384}
    }).to_string()).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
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
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        let mut body = vec![0; size];
        stream.read_exact(&mut body).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["stream"], false);
        let response =
            json!({"choices":[{"message":{"content":"session fixture response"}}]}).to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", private.path().join("config"))
        .env("DEVCODE_STATE_DIR", private.path().join("state"))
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
        .write_all(b"hello\n/fork\n/export session transcript.md\n/diff\n/exit\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    server.join().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("forked conversation"), "{text}");
    assert!(text.contains("exported"), "{text}");
    assert!(text.contains("no session changes"), "{text}");
    let exported = std::fs::read_to_string(root.path().join("session transcript.md")).unwrap();
    assert!(exported.contains("hello"));
    assert!(exported.contains("session fixture response"));
    let project = std::fs::read_dir(private.path().join("state/projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        std::fs::read_dir(project.join("conversations"))
            .unwrap()
            .count(),
        2
    );
}
