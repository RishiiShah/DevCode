use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use devcode::agent::anthropic::Anthropic;
use devcode::agent::code_assist::CodeAssist;
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::agent::{
    run_agent_loop, run_agent_with_config, ExitReason, LoopLimits, Message, Model, ModelError,
    Request, Response, ScriptedModel, ToolCall, ToolRegistry, Usage,
};
use devcode::auth::{save_oauth, StoredOAuth};
use devcode::config::{BudgetConfig, Config, ProviderConfig, ProviderKind};
use devcode::model_catalog::ModelPricing;
use devcode::profile::Profile;
use devcode::tools::ReadFileTool;
use devcode::Session;

fn dummy_request() -> Request {
    Request {
        system_prompt: "test".into(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
    }
}

fn provider_cfg(kind: ProviderKind, base_url: String, model: &str) -> ProviderConfig {
    ProviderConfig {
        kind,
        base_url,
        api_key_env: String::new(),
        connector: None,
        model: model.to_owned(),
        context_window: 0,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}

fn spawn_http_once(
    status: &str,
    content_type: &str,
    body: String,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let status = status.to_owned();
    let content_type = content_type.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut req = Vec::new();
        let header_end = loop {
            let mut b = [0u8; 1];
            if stream.read_exact(&mut b).is_err() {
                break req.len();
            }
            req.push(b[0]);
            if req.ends_with(b"\r\n\r\n") {
                break req.len();
            }
        };
        let headers = String::from_utf8_lossy(&req[..header_end]);
        let content_len: usize = headers
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if content_len > 0 {
            let mut body_buf = vec![0u8; content_len];
            let _ = stream.read_exact(&mut body_buf);
        }
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn openai_compat_streaming_and_non_streaming_usage_match() {
    let json_body = serde_json::json!({
        "choices": [{
            "message": {"role": "assistant", "content": "done"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 1200,
            "completion_tokens": 300,
            "prompt_tokens_details": {"cached_tokens": 900},
            "completion_tokens_details": {"reasoning_tokens": 150}
        }
    })
    .to_string();
    let (url1, h1) = spawn_http_once("200 OK", "application/json", json_body);
    let m1 = OpenAiCompat::new(provider_cfg(ProviderKind::OpenaiCompat, url1, "gpt-5")).unwrap();
    let r1 = m1.complete(&dummy_request()).expect("complete");
    h1.join().unwrap();

    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1200,\"completion_tokens\":300,\"prompt_tokens_details\":{\"cached_tokens\":900},\"completion_tokens_details\":{\"reasoning_tokens\":150}}}\n\n",
        "data: [DONE]\n\n"
    )
    .to_owned();
    let (url2, h2) = spawn_http_once("200 OK", "text/event-stream", sse_body);
    let m2 = OpenAiCompat::new(provider_cfg(ProviderKind::OpenaiCompat, url2, "gpt-5")).unwrap();
    let r2 = m2
        .complete_stream(&dummy_request(), &mut |_| {})
        .expect("stream");
    h2.join().unwrap();

    assert_eq!(r1.usage, r2.usage);
    assert_eq!(r1.usage.input_tokens, 1200);
    assert_eq!(r1.usage.output_tokens, 300);
    assert_eq!(r1.usage.cached_input_tokens, Some(900));
    assert_eq!(r1.usage.cache_write_tokens, None);
    assert_eq!(r1.usage.reasoning_tokens, Some(150));
    assert!(r1.usage.reported);

    let missing_body = serde_json::json!({
        "choices": [{
            "message": {"role": "assistant", "content": "ok"},
            "finish_reason": "stop"
        }]
    })
    .to_string();
    let (url3, h3) = spawn_http_once("200 OK", "application/json", missing_body);
    let m3 = OpenAiCompat::new(provider_cfg(ProviderKind::OpenaiCompat, url3, "gpt-5")).unwrap();
    let r3 = m3.complete(&dummy_request()).expect("missing usage");
    h3.join().unwrap();
    assert!(!r3.usage.reported);
    assert!(!r3.usage.is_reported());
}

#[test]
fn anthropic_streaming_and_non_streaming_usage_match() {
    let json_body = serde_json::json!({
        "content": [{"type": "text", "text": "hello"}],
        "usage": {
            "input_tokens": 100,
            "cache_read_input_tokens": 800,
            "cache_creation_input_tokens": 200,
            "output_tokens": 50
        }
    })
    .to_string();
    let (url1, h1) = spawn_http_once("200 OK", "application/json", json_body);
    let m1 = Anthropic::new(provider_cfg(
        ProviderKind::Anthropic,
        url1,
        "claude-sonnet-4-5",
    ))
    .unwrap();
    let r1 = m1.complete(&dummy_request()).expect("complete");
    h1.join().unwrap();

    let sse_body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":800,\"cache_creation_input_tokens\":200}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":50}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_owned();
    let (url2, h2) = spawn_http_once("200 OK", "text/event-stream", sse_body);
    let m2 = Anthropic::new(provider_cfg(
        ProviderKind::Anthropic,
        url2,
        "claude-sonnet-4-5",
    ))
    .unwrap();
    let r2 = m2
        .complete_stream(&dummy_request(), &mut |_| {})
        .expect("stream");
    h2.join().unwrap();

    assert_eq!(r1.usage, r2.usage);
    assert_eq!(r1.usage.input_tokens, 1100);
    assert_eq!(r1.usage.output_tokens, 50);
    assert_eq!(r1.usage.cached_input_tokens, Some(800));
    assert_eq!(r1.usage.cache_write_tokens, Some(200));
    assert!(r1.usage.reported);
}

#[test]
fn code_assist_streaming_and_non_streaming_usage_match() {
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let cfg_dir = tempfile::tempdir().unwrap();
    save_oauth(
        cfg_dir.path(),
        &StoredOAuth {
            access_token: "ya29.test".into(),
            refresh_token: Some("rt".into()),
            expires_at: None,
            project_id: Some("proj".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let json_body = serde_json::json!({
        "response": {
            "candidates": [{"content": {"parts": [{"text": "hi"}]}}],
            "usageMetadata": {
                "promptTokenCount": 1000,
                "cachedContentTokenCount": 600,
                "candidatesTokenCount": 120,
                "thoughtsTokenCount": 80,
                "totalTokenCount": 1200
            }
        }
    })
    .to_string();
    let (url1, h1) = spawn_http_once("200 OK", "application/json", json_body);
    let m1 = CodeAssist::new_at(
        provider_cfg(ProviderKind::OpenaiCompat, url1.clone(), "gemini-2.5-pro"),
        cfg_dir.path().to_path_buf(),
        format!("{url1}/token"),
    )
    .unwrap();
    let r1 = m1.complete(&dummy_request()).expect("complete");
    h1.join().unwrap();

    let sse_body = concat!(
        "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"thinking\",\"thought\":true}]}}],\"usageMetadata\":{\"promptTokenCount\":1000,\"thoughtsTokenCount\":80}}}\n\n",
        "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hi\"}]}}],\"usageMetadata\":{\"promptTokenCount\":1000,\"cachedContentTokenCount\":600,\"candidatesTokenCount\":120,\"thoughtsTokenCount\":80,\"totalTokenCount\":1200}}}\n\n"
    )
    .to_owned();
    let (url2, h2) = spawn_http_once("200 OK", "text/event-stream", sse_body);
    let m2 = CodeAssist::new_at(
        provider_cfg(ProviderKind::OpenaiCompat, url2.clone(), "gemini-2.5-pro"),
        cfg_dir.path().to_path_buf(),
        format!("{url2}/token"),
    )
    .unwrap();
    let r2 = m2
        .complete_stream(&dummy_request(), &mut |_| {})
        .expect("stream");
    h2.join().unwrap();

    assert_eq!(r1.usage, r2.usage);
    assert_eq!(r1.usage.input_tokens, 1000);
    assert_eq!(r1.usage.output_tokens, 200);
    assert_eq!(r1.usage.cached_input_tokens, Some(600));
    assert_eq!(r1.usage.reasoning_tokens, Some(80));
    assert!(r1.usage.reported);
}

#[test]
fn missing_provider_metrics_are_explicit_and_never_zero_verified() {
    let model = ScriptedModel::new(vec![Ok(Response {
        text: Some("answered without usage".into()),
        tool_calls: Vec::new(),
        usage: Usage::default(),
    })]);
    let res = run_agent_loop(
        Profile::Ask,
        &model,
        &ToolRegistry::new(),
        "hello",
        &LoopLimits::default(),
    )
    .expect("run");
    assert_eq!(res.usage.requests, 1);
    assert_eq!(res.usage.reported_requests, 0);
    assert_eq!(res.usage.unreported_requests, 1);
    assert_eq!(res.usage.input_tokens, 0);
    assert_eq!(res.usage.output_tokens, 0);
    assert!(res.usage.estimated_input_tokens > 0);
    assert!(res.usage.estimated_output_tokens > 0);
    assert_eq!(res.usage.cost_known_requests, 0);
    assert_eq!(res.usage.cost_unknown_requests, 1);
}

struct FlakyRetryModel {
    steps: Mutex<VecDeque<Result<Response, ModelError>>>,
}

impl Model for FlakyRetryModel {
    fn complete(&self, _req: &Request) -> Result<Response, ModelError> {
        self.steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelError::EmptyScript))
    }
}

#[test]
fn retry_and_pricing_track_accurately_and_trace_omits_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let pricing = ModelPricing {
        input_micros_per_million: 3_000_000,
        cached_input_micros_per_million: Some(300_000),
        cache_write_micros_per_million: Some(3_750_000),
        output_micros_per_million: 15_000_000,
        source: Some("config".into()),
    };
    let model = FlakyRetryModel {
        steps: Mutex::new(VecDeque::from(vec![
            Err(ModelError::Network("connection reset".into())),
            Ok(Response {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "c1".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"a.txt"}"#.into(),
                    thought_signature: None,
                }],
                usage: Usage {
                    input_tokens: 1100,
                    output_tokens: 100,
                    cached_input_tokens: Some(800),
                    cache_write_tokens: Some(200),
                    reasoning_tokens: Some(20),
                    reported: true,
                },
            }),
            Ok(Response {
                text: Some("done".into()),
                tool_calls: Vec::new(),
                usage: Usage::reported(500, 50),
            }),
        ])),
    };
    std::fs::write(
        tmp.path().join("a.txt"),
        "SECRET_FILE_BODY_SHOULD_NOT_TRACE",
    )
    .unwrap();
    let mut reg = ToolRegistry::new();
    reg.register(ReadFileTool {
        root: tmp.path().to_path_buf(),
    });
    let limits = LoopLimits {
        trace: true,
        stream: false,
        pricing: Some(pricing),
        ..Default::default()
    };
    let res = run_agent_with_config(
        Profile::Ask,
        &model,
        &reg,
        "TOP_SECRET_PROMPT_MARKER",
        &limits,
        tmp.path(),
        &Config::default(),
    )
    .expect("run");

    assert_eq!(res.exit_reason, ExitReason::Completed);
    assert_eq!(res.usage.requests, 2);
    assert_eq!(res.usage.reported_requests, 2);
    assert_eq!(res.usage.retries, 1);
    assert_eq!(res.usage.input_tokens, 1600);
    assert_eq!(res.usage.output_tokens, 150);
    assert_eq!(res.usage.cached_input_tokens, 800);
    assert_eq!(res.usage.cache_write_tokens, 200);
    assert_eq!(res.usage.reasoning_tokens, 20);
    assert_eq!(res.usage.cost_known_requests, 2);
    assert_eq!(res.usage.cost_unknown_requests, 0);
    assert_eq!(res.usage.cost_pico_usd, 5_040_000_000);
    let last = res.last_request_usage.as_ref().expect("last request");
    assert_eq!(last.usage.input_tokens, 500);
    assert_eq!(last.usage.output_tokens, 50);

    let trace_path = devcode::state::dir(tmp.path()).join("trace.jsonl");
    let trace = std::fs::read_to_string(trace_path).unwrap();
    assert!(!trace.contains("TOP_SECRET_PROMPT_MARKER"));
    assert!(!trace.contains("SECRET_FILE_BODY_SHOULD_NOT_TRACE"));
    let first: serde_json::Value =
        serde_json::from_str(trace.lines().next().expect("line 1")).unwrap();
    assert!(first.get("system_prompt_tokens").is_some());
    assert!(first.get("tool_schema_tokens").is_some());
    assert_eq!(first["usage_reported"], true);
    assert_eq!(first["cached_input_tokens"], 800);
    assert_eq!(first["cache_write_tokens"], 200);
    assert_eq!(first["reasoning_tokens"], 20);
    assert_eq!(first["retries"], 1);
    assert_eq!(first["cost_pico_usd"], 2_790_000_000u64);
}

struct SharedScriptModel {
    steps: Arc<Mutex<VecDeque<Result<Response, ModelError>>>>,
}

impl Model for SharedScriptModel {
    fn complete(&self, _req: &Request) -> Result<Response, ModelError> {
        self.steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelError::EmptyScript))
    }
}

#[test]
fn session_accumulates_across_turns_enforces_budget_and_formats_usage() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg: Config = serde_json::from_str(
        r#"{
            "provider": {
                "kind": "openai_compat",
                "base_url": "https://example.invalid/v1",
                "api_key_env": "TEST_KEY",
                "model": "custom-model",
                "pricing": {
                    "input_micros_per_million": 2000000,
                    "output_micros_per_million": 10000000
                }
            },
            "budget": {
                "max_total_tokens": 150
            }
        }"#,
    )
    .expect("parse budget config");
    let expected = BudgetConfig {
        max_total_tokens: Some(150),
        ..Default::default()
    };
    assert_eq!(cfg.budget, expected);

    let script = Arc::new(Mutex::new(VecDeque::from(vec![
        Ok(Response {
            text: Some("turn1".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(70, 30),
        }),
        Ok(Response {
            text: Some("turn2".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(50, 20),
        }),
    ])));
    let mut session = Session::new(
        tmp.path().to_path_buf(),
        cfg,
        Profile::Ask,
        Box::new(SharedScriptModel {
            steps: script.clone(),
        }),
        ToolRegistry::new(),
    );

    let r1 = session.prompt("first").expect("turn 1");
    assert_eq!(r1.exit_reason, ExitReason::Completed);
    assert_eq!(session.usage().input_tokens, 70);
    assert_eq!(session.usage().output_tokens, 30);

    let r2 = session.prompt("second").expect("turn 2");
    assert_eq!(r2.exit_reason, ExitReason::Completed);
    assert_eq!(session.usage().input_tokens, 120);
    assert_eq!(session.usage().output_tokens, 50);

    let usage_text = session.format_usage();
    assert!(usage_text.contains("120 in"));
    assert!(usage_text.contains("50 out"));
    assert!(usage_text.contains("$0.0007"));

    let r3 = session.prompt("third").expect("turn 3");
    assert_eq!(r3.exit_reason, ExitReason::BudgetExceeded);
}

#[test]
fn budget_config_stops_within_single_loop_when_cost_exceeded() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg: Config = serde_json::from_str(
        r#"{
            "provider": {
                "kind": "openai_compat",
                "base_url": "https://example.invalid/v1",
                "api_key_env": "TEST_KEY",
                "model": "custom-model",
                "pricing": {
                    "input_micros_per_million": 1000000,
                    "output_micros_per_million": 1000000
                }
            },
            "budget": {
                "max_cost_usd": 0.001
            }
        }"#,
    )
    .expect("parse cost budget");
    assert_eq!(cfg.budget.max_cost_usd_micros, Some(1000));

    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(1000, 500),
        }),
        Ok(Response {
            text: Some("should never reach step 2".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(10, 10),
        }),
    ]);
    std::fs::write(tmp.path().join("a.txt"), "hi").unwrap();
    let mut reg = ToolRegistry::new();
    reg.register(ReadFileTool {
        root: tmp.path().to_path_buf(),
    });
    let res = run_agent_with_config(
        Profile::Ask,
        &model,
        &reg,
        "go",
        &LoopLimits::default(),
        tmp.path(),
        &cfg,
    )
    .expect("run");
    assert_eq!(res.exit_reason, ExitReason::BudgetExceeded);
    assert_eq!(res.steps, 1);
}

#[test]
fn failed_turn_keeps_its_usage_in_the_session_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config {
        budget: BudgetConfig {
            max_total_tokens: Some(150),
            ..Default::default()
        },
        ..Default::default()
    };
    let tool_turn = |input, output| {
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "missing_tool".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::reported(input, output),
        })
    };
    let mut session = Session::new(
        tmp.path().to_path_buf(),
        cfg,
        Profile::Ask,
        Box::new(SharedScriptModel {
            steps: Arc::new(Mutex::new(VecDeque::from(vec![
                tool_turn(80, 20),
                Err(ModelError::Other("provider failed".into())),
                tool_turn(40, 20),
                Ok(Response {
                    text: Some("over budget".into()),
                    tool_calls: Vec::new(),
                    usage: Usage::reported(10, 10),
                }),
            ]))),
        }),
        ToolRegistry::new(),
    );

    session.prompt("first").expect_err("the provider fails");
    assert_eq!(session.usage().input_tokens, 80);
    assert_eq!(session.usage().output_tokens, 20);
    assert_eq!(session.usage().requests, 1);
    let last = session.last_request_usage().expect("last request");
    assert_eq!(last.usage.input_tokens, 80);

    let second = session.prompt("second").expect("turn 2");
    assert_eq!(second.exit_reason, ExitReason::BudgetExceeded);
    assert_eq!(session.usage().input_tokens, 120);
}
