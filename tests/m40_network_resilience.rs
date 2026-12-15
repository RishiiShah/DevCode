use devcode::agent::anthropic::Anthropic;
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::agent::{
    run_agent_loop, ExitReason, LoopLimits, Model, ModelError, ProgressSink, Request, Response,
    ScriptedModel, StreamChunk, ToolRegistry, Usage,
};
use devcode::config::{ProviderConfig, ProviderKind};
use devcode::Profile;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn config(url: String, kind: ProviderKind) -> ProviderConfig {
    ProviderConfig {
        kind,
        base_url: url,
        api_key_env: String::new(),
        connector: None,
        model: "test-model".into(),
        context_window: 4096,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}

fn request() -> Request {
    Request {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    }
}

fn error_server(status: u16) -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let worker = std::thread::spawn(move || {
        // A nonblocking accept lets the fixture exit even when the client correctly stops early.
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            // macOS inherits nonblocking mode from the listener.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                headers.push(byte[0]);
            }
            let length: usize = String::from_utf8_lossy(&headers)
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            stream.read_exact(&mut vec![0; length]).unwrap();
            seen.fetch_add(1, Ordering::SeqCst);
            write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: 6\r\nRetry-After: 0\r\nConnection: close\r\n\r\ndenied").unwrap();
        }
    });
    (format!("http://{address}"), requests, worker)
}

#[test]
fn authentication_failures_are_typed_and_not_retried() {
    for kind in [ProviderKind::OpenaiCompat, ProviderKind::Anthropic] {
        let (url, requests, worker) = error_server(401);
        let cfg = config(url, kind);
        let model: Box<dyn Model> = match kind {
            ProviderKind::OpenaiCompat => Box::new(OpenAiCompat::new(cfg).unwrap()),
            ProviderKind::Anthropic => Box::new(Anthropic::new(cfg).unwrap()),
        };
        let err = model.complete(&request()).unwrap_err();
        assert!(err.to_string().contains("authentication"), "{err}");
        worker.join().unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn permanent_server_errors_are_not_retried() {
    for kind in [ProviderKind::OpenaiCompat, ProviderKind::Anthropic] {
        let (url, requests, worker) = error_server(501);
        let cfg = config(url, kind);
        let model: Box<dyn Model> = match kind {
            ProviderKind::OpenaiCompat => Box::new(OpenAiCompat::new(cfg).unwrap()),
            ProviderKind::Anthropic => Box::new(Anthropic::new(cfg).unwrap()),
        };
        assert!(model.complete(&request()).is_err());
        worker.join().unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}

struct InterruptedStream(AtomicUsize);

impl Model for InterruptedStream {
    fn complete(&self, _: &Request) -> Result<Response, ModelError> {
        unreachable!()
    }

    fn complete_stream_cancellable(
        &self,
        _: &Request,
        _: Option<&devcode::agent::CancelToken>,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<Response, ModelError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        on_chunk(StreamChunk::Text("partial answer"));
        Err(ModelError::Network("connection reset by peer".into()))
    }
}

#[test]
fn interrupted_output_is_not_replayed_by_loop_retries() {
    let model = InterruptedStream(AtomicUsize::new(0));
    let limits = LoopLimits {
        stream: true,
        progress: Some(ProgressSink(Arc::new(|_| {}))),
        ..Default::default()
    };
    assert!(run_agent_loop(Profile::Ask, &model, &ToolRegistry::new(), "hi", &limits).is_err());
    assert_eq!(model.0.load(Ordering::SeqCst), 1);
}

#[test]
fn retry_backoff_respects_remaining_run_time() {
    let model = ScriptedModel::new(vec![
        Err(ModelError::Network("connection reset by peer".into())),
        Ok(Response {
            text: Some("should not send another request".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        }),
    ]);
    let limits = LoopLimits {
        max_wall_time: Duration::from_millis(25),
        ..Default::default()
    };
    let result = run_agent_loop(Profile::Ask, &model, &ToolRegistry::new(), "hi", &limits).unwrap();
    assert_eq!(result.exit_reason, ExitReason::TimeLimitExceeded);
}

#[test]
fn deadline_bounds_inflight_provider_wait_without_cancelling_parent() {
    struct Waiting;
    impl Model for Waiting {
        fn complete(&self, _: &Request) -> Result<Response, ModelError> {
            unreachable!()
        }
        fn complete_cancellable(
            &self,
            _: &Request,
            cancel: Option<&devcode::agent::CancelToken>,
        ) -> Result<Response, ModelError> {
            assert!(cancel.unwrap().sleep(Duration::from_secs(60)));
            Err(ModelError::Cancelled)
        }
    }
    let parent = devcode::agent::CancelToken::new();
    let limits = LoopLimits {
        max_wall_time: Duration::from_millis(25),
        cancel: Some(parent.clone()),
        ..Default::default()
    };
    let result =
        run_agent_loop(Profile::Ask, &Waiting, &ToolRegistry::new(), "hi", &limits).unwrap();
    assert_eq!(result.exit_reason, ExitReason::TimeLimitExceeded);
    assert!(!parent.is_cancelled());
}

#[test]
fn fallback_configuration_is_bounded_and_opt_in() {
    for json in [
        r#"{"fallback_models":[""]}"#,
        r#"{"fallback_models":["a","b","c","d"]}"#,
    ] {
        assert!(devcode::parse_config(json).is_err());
    }
    assert!(devcode::parse_config("{}")
        .unwrap()
        .fallback_models
        .is_empty());
}

#[test]
fn fallback_does_not_hide_authentication_failure() {
    let (url, requests, worker) = error_server(401);
    let cfg = devcode::parse_config(&serde_json::json!({
        "provider": {"kind":"openai_compat", "base_url":url, "api_key_env":"", "model":"primary"},
        "fallback_models": ["secondary"]
    }).to_string()).unwrap();
    let model = OpenAiCompat::new(cfg.provider.clone().unwrap()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let err = devcode::agent::run_agent_with_config(
        Profile::Ask,
        &model,
        &ToolRegistry::new(),
        "hi",
        &LoopLimits::default(),
        root.path(),
        &cfg,
    )
    .unwrap_err();
    worker.join().unwrap();
    assert!(matches!(err, ModelError::Authentication(_)));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
}

#[test]
fn fallback_that_cannot_fit_the_request_is_never_contacted() {
    let cfg = devcode::parse_config(r#"{"provider":{"kind":"openai_compat","base_url":"http://127.0.0.1:1","api_key_env":"","model":"primary"},"fallback_models":["o1-mini"]}"#).unwrap();
    let model = ScriptedModel::new(vec![Err(ModelError::Http {
        status: 503,
        message: "primary exhausted retries".into(),
    })]);
    let root = tempfile::tempdir().unwrap();
    let err = devcode::agent::run_agent_with_config(
        Profile::Ask,
        &model,
        &ToolRegistry::new(),
        &"word ".repeat(150_000),
        &LoopLimits::default(),
        root.path(),
        &cfg,
    )
    .unwrap_err();
    assert!(matches!(err, ModelError::Http { status: 503, .. }));
}

#[test]
fn configured_fallback_recovers_without_reexecuting_mutations() {
    use devcode::agent::{run_agent_with_config, Tool};
    use serde_json::{json, Value};
    use std::sync::Mutex;

    struct CountWrite(Arc<AtomicUsize>);
    impl Tool for CountWrite {
        fn name(&self) -> &str {
            "write_file"
        }
        fn description(&self) -> &str {
            "Count a non-idempotent mutation"
        }
        fn parameters_schema(&self) -> Value {
            json!({"type":"object"})
        }
        fn execute(&self, _: &str) -> Result<String, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok("mutation done".into())
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::<Value>::new()));
    let copy = recorded.clone();
    let server = std::thread::spawn(move || {
        let replies = [
            (
                200,
                json!({"choices":[{"message":{"tool_calls":[{"id":"w1","function":{"name":"write_file","arguments":"{}"}}]}}]}),
            ),
            (503, json!({"error":"busy"})),
            (503, json!({"error":"busy"})),
            (503, json!({"error":"busy"})),
            (
                200,
                json!({"choices":[{"message":{"content":"recovered"}}]}),
            ),
        ];
        for (status, body) in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                bytes.push(byte[0]);
            }
            let length: usize = String::from_utf8_lossy(&bytes)
                .lines()
                .find_map(|line| {
                    let (key, val) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| val.trim().parse().unwrap())
                })
                .unwrap();
            let mut payload = vec![0; length];
            stream.read_exact(&mut payload).unwrap();
            copy.lock()
                .unwrap()
                .push(serde_json::from_slice(&payload).unwrap());
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let cfg = devcode::parse_config(&json!({
        "provider": {"kind":"openai_compat", "base_url":url, "api_key_env":"", "model":"primary", "context_window":16384},
        "fallback_models": ["test-fallback"]
    }).to_string()).unwrap();
    let model = OpenAiCompat::new(cfg.provider.clone().unwrap()).unwrap();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut tools = ToolRegistry::new();
    tools.register(CountWrite(writes.clone()));
    let root = tempfile::tempdir().unwrap();
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "do task",
        &LoopLimits::default(),
        root.path(),
        &cfg,
    )
    .unwrap();
    server.join().unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    let requests = recorded.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[4]["model"], "test-fallback");
    assert_eq!(
        requests[4]["messages"].as_array().unwrap().last().unwrap()["role"],
        "tool"
    );
}
