use devcode::agent::anthropic::Anthropic;
use devcode::agent::code_assist::CodeAssist;
use devcode::agent::model::{
    Message, Model, ModelError, Request, Response, StreamChunk, ToolCall, ToolSchema, Usage,
};
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::agent::{run_agent_loop, ExitReason, LoopLimits, ScriptedModel};
use devcode::approval::ApprovalPrompt;
use devcode::auth::{save_oauth, StoredOAuth};
use devcode::config::{ProviderConfig, ProviderKind};
use devcode::model_catalog::{ModelCapabilities, SupportState};
use devcode::tools::{registry_with_context, MutationContext};
use devcode::Profile;
use serde_json::{json, Value};
use std::io::{Cursor, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

fn read_http_request(stream: &mut TcpStream) -> (String, Value) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let header_end = loop {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        data.push(byte[0]);
        if data.ends_with(b"\r\n\r\n") {
            break data.len();
        }
    };
    let headers = String::from_utf8_lossy(&data).into_owned();
    let length: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap_or(0);
    data.resize(header_end + length, 0);
    if length > 0 {
        stream.read_exact(&mut data[header_end..]).unwrap();
    }
    let body = if length > 0 {
        serde_json::from_slice(&data[header_end..]).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    (headers, body)
}

enum Reply {
    Json(u16, Value),
}

type Recorded = Arc<Mutex<Vec<(String, Value)>>>;

fn serve(replies: Vec<Reply>) -> (String, Recorded) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&recorded);
    thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            copy.lock().unwrap().push(req);
            match reply {
                Reply::Json(status, val) => {
                    let text = val.to_string();
                    write!(
                        stream,
                        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        text.len()
                    )
                    .unwrap();
                }
            }
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
    (format!("http://{addr}"), recorded)
}

fn serve_sse_clean(events: Vec<Value>) -> (String, Recorded) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&recorded);
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let req = read_http_request(&mut stream);
        copy.lock().unwrap().push(req);
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        for ev in events {
            let chunk = format!("data: {ev}\n\n");
            write!(stream, "{:x}\r\n{chunk}\r\n", chunk.len()).unwrap();
        }
        let done = "data: [DONE]\n\n";
        write!(stream, "{:x}\r\n{done}\r\n0\r\n\r\n", done.len()).unwrap();
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Write);
    });
    (format!("http://{addr}"), recorded)
}

fn base_provider(kind: ProviderKind, url: String, model: &str) -> ProviderConfig {
    ProviderConfig {
        kind,
        base_url: url,
        api_key_env: String::new(),
        connector: None,
        model: model.into(),
        context_window: 64_000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}

fn read_tool_request() -> Request {
    Request {
        system_prompt: "be concise".into(),
        messages: vec![Message::user("inspect a.rs")],
        tools: vec![ToolSchema {
            name: "read_file".into(),
            description: "read a file".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "start_line": {"type": "integer", "minimum": 1}
                },
                "required": ["path"]
            }),
        }],
    }
}

#[test]
fn deepseek_reasoner_preserves_reasoning_content_and_strips_unsupported_params() {
    let first_reply = json!({
        "choices": [{
            "message": {
                "content": null,
                "reasoning_content": "check a.rs first",
                "tool_calls": [{
                    "id": "ds_call_1",
                    "type": "function",
                    "function": {"name": "read_file", "arguments": "{\"path\":\"a.rs\"}"}
                }]
            }
        }],
        "usage": {"prompt_tokens": 20, "completion_tokens": 12}
    });
    let second_reply = json!({
        "choices": [{"message": {"content": "all good"}}],
        "usage": {"prompt_tokens": 35, "completion_tokens": 5}
    });
    let (url, recorded) = serve(vec![
        Reply::Json(200, first_reply),
        Reply::Json(200, second_reply),
    ]);
    let mut cfg = base_provider(ProviderKind::OpenaiCompat, url, "deepseek-reasoner");
    cfg.extra_body.insert("temperature".into(), json!(0.7));
    cfg.extra_body.insert("top_p".into(), json!(0.9));
    cfg.extra_body.insert("presence_penalty".into(), json!(0.2));
    cfg.extra_body
        .insert("reasoning_effort".into(), json!("high"));

    let client = OpenAiCompat::new(cfg).unwrap();
    let req1 = read_tool_request();
    let resp1 = client.complete(&req1).unwrap();
    assert_eq!(resp1.tool_calls.len(), 1);
    assert!(resp1.tool_calls[0].openai_reasoning() == Some("check a.rs first"));

    let mut req2 = read_tool_request();
    req2.messages
        .push(Message::assistant("", resp1.tool_calls.clone()));
    req2.messages
        .push(Message::tool("fn main() {}", "ds_call_1"));
    let resp2 = client.complete(&req2).unwrap();
    assert_eq!(resp2.text.as_deref(), Some("all good"));

    let calls = recorded.lock().unwrap();
    let body1 = &calls[0].1;
    assert!(body1.get("temperature").is_none(), "{body1}");
    assert!(body1.get("top_p").is_none(), "{body1}");
    assert!(body1.get("presence_penalty").is_none(), "{body1}");
    assert!(body1.get("reasoning_effort").is_none(), "{body1}");

    let body2 = &calls[1].1;
    let assistant_msg = body2["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(assistant_msg["reasoning_content"], "check a.rs first");

    // Streaming SSE also captures delta.reasoning_content for tool calls.
    let sse_events = vec![
        json!({"choices": [{"delta": {"reasoning_content": "stream step ", "tool_calls": [{"index": 0, "id": "ds_call_s", "function": {"name": "read_file", "arguments": "{\"path\":"}}]}}]}),
        json!({"choices": [{"delta": {"reasoning_content": "done", "tool_calls": [{"index": 0, "function": {"arguments": "\"b.rs\"}"}}]}}]}),
    ];
    let (sse_url, _) = serve_sse_clean(sse_events);
    let sse_client = OpenAiCompat::new(base_provider(
        ProviderKind::OpenaiCompat,
        sse_url,
        "deepseek-reasoner",
    ))
    .unwrap();
    let mut streamed_reasoning = String::new();
    let sse_resp = sse_client
        .complete_stream_cancellable(&read_tool_request(), None, &mut |chunk| {
            if let StreamChunk::Reasoning(s) = chunk {
                streamed_reasoning.push_str(s);
            }
        })
        .unwrap();
    assert_eq!(streamed_reasoning, "stream step done");
    assert_eq!(
        sse_resp.tool_calls[0].openai_reasoning(),
        Some("stream step done")
    );

    // Reasoning-only OpenAI models (o3/gpt-5) keep reasoning_effort and omit temperature.
    let mut o3_cfg = base_provider(
        ProviderKind::OpenaiCompat,
        "http://localhost".into(),
        "o3-mini",
    );
    o3_cfg
        .extra_body
        .insert("reasoning_effort".into(), json!("medium"));
    o3_cfg.extra_body.insert("temperature".into(), json!(0.3));
    let o3_body = OpenAiCompat::new(o3_cfg)
        .unwrap()
        .request_body(&read_tool_request());
    assert_eq!(o3_body["reasoning_effort"], "medium");
    assert!(o3_body.get("temperature").is_none(), "{o3_body}");
}

#[test]
fn default_openai_model_can_call_tools() {
    let model = devcode::config::preset("openai").unwrap().default_model;
    let body = |model: &str, req: &Request| {
        OpenAiCompat::new(base_provider(
            ProviderKind::OpenaiCompat,
            "http://localhost".into(),
            model,
        ))
        .unwrap()
        .request_body(req)
    };
    // GPT-6 Luna answers a request with function tools only when reasoning is off.
    assert_eq!(
        body(model, &read_tool_request())["reasoning_effort"],
        "none"
    );
    let mut no_tools = read_tool_request();
    no_tools.tools.clear();
    assert!(body(model, &no_tools).get("reasoning_effort").is_none());
    let routed = body("openai/gpt-6-luna", &read_tool_request());
    assert!(routed.get("reasoning_effort").is_none(), "{routed}");
}

#[test]
fn anthropic_omits_incompatible_sampling_and_thinking_on_switch() {
    let mut cfg = base_provider(
        ProviderKind::Anthropic,
        "http://localhost".into(),
        "claude-sonnet-4-5",
    );
    cfg.extra_body
        .insert("reasoning_effort".into(), json!("medium"));
    cfg.extra_body.insert("temperature".into(), json!(0.4));
    cfg.extra_body.insert("top_p".into(), json!(0.8));
    cfg.extra_body.insert("top_k".into(), json!(10));
    let model = Anthropic::new(cfg).unwrap();

    // Fresh turn with thinking enabled: temperature/top_p/top_k must be stripped.
    let body = model.request_body(&read_tool_request()).unwrap();
    assert!(body.get("thinking").is_some(), "{body}");
    assert!(body.get("temperature").is_none(), "{body}");
    assert!(body.get("top_p").is_none(), "{body}");
    assert!(body.get("top_k").is_none(), "{body}");

    // Continuation after another provider's tool call (no stored Anthropic thinking block):
    // must gracefully omit `thinking` rather than risking a 400.
    let mut switched_req = read_tool_request();
    switched_req.messages.push(Message::assistant(
        "",
        vec![ToolCall {
            id: "call_ext_1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"a.rs"}"#.into(),
            thought_signature: None,
        }],
    ));
    switched_req
        .messages
        .push(Message::tool("contents", "call_ext_1"));
    let switched_body = model.request_body(&switched_req).unwrap();
    assert!(switched_body.get("thinking").is_none(), "{switched_body}");

    // Legacy non-thinking Claude also strips explicit extra_body.thinking.
    let mut legacy_cfg = base_provider(
        ProviderKind::Anthropic,
        "http://localhost".into(),
        "claude-3-5-sonnet-latest",
    );
    legacy_cfg.extra_body.insert(
        "thinking".into(),
        json!({"type": "enabled", "budget_tokens": 1024}),
    );
    let legacy_body = Anthropic::new(legacy_cfg)
        .unwrap()
        .request_body(&read_tool_request())
        .unwrap();
    assert!(legacy_body.get("thinking").is_none(), "{legacy_body}");
}

#[test]
fn code_assist_respects_capabilities_and_rejects_malformed_calls() {
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let dir = TempDir::new().unwrap();
    save_oauth(
        dir.path(),
        &StoredOAuth {
            access_token: "ya29.tok".into(),
            refresh_token: None,
            expires_at: None,
            project_id: Some("proj-1".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Streaming unsupported -> falls back to generateContent; tools & reasoning unsupported -> omitted.
    let (url, recorded) = serve(vec![Reply::Json(
        200,
        json!({
            "response": {
                "candidates": [{
                    "content": {"parts": [{"text": "fallback ok"}]}
                }]
            }
        }),
    )]);
    let mut cfg = base_provider(ProviderKind::OpenaiCompat, url, "gemini-2.5-flash");
    cfg.extra_body
        .insert("reasoning_effort".into(), json!("high"));
    cfg.capabilities = Some(ModelCapabilities {
        chat: SupportState::Supported,
        tools: SupportState::Unsupported,
        streaming: SupportState::Unsupported,
        reasoning: SupportState::Unsupported,
        multimodal: SupportState::Unknown,
    });
    let ca =
        CodeAssist::new_at(cfg, dir.path().to_path_buf(), "http://localhost/tok".into()).unwrap();
    let mut got = String::new();
    let resp = ca
        .complete_stream_cancellable(&read_tool_request(), None, &mut |chunk| {
            if let StreamChunk::Text(s) = chunk {
                got.push_str(s);
            }
        })
        .unwrap();
    assert_eq!(got, "fallback ok");
    assert_eq!(resp.text.as_deref(), Some("fallback ok"));
    let calls = recorded.lock().unwrap();
    assert!(calls[0].0.contains(":generateContent "));
    let inner = &calls[0].1["request"];
    assert!(inner.get("tools").is_none(), "{inner}");
    assert!(inner.get("toolConfig").is_none(), "{inner}");
    assert!(
        inner.pointer("/generationConfig/thinkingConfig").is_none(),
        "{inner}"
    );

    // Non-object args and MALFORMED_FUNCTION_CALL are surfaced as FormatError.
    let (err_url, _) = serve(vec![
        Reply::Json(
            200,
            json!({
                "response": {
                    "candidates": [{
                        "content": {"parts": [{"functionCall": {"name": "read_file", "args": "not-an-object"}}]}
                    }]
                }
            }),
        ),
        Reply::Json(
            200,
            json!({
                "response": {
                    "candidates": [{
                        "finishReason": "MALFORMED_FUNCTION_CALL",
                        "content": {"parts": []}
                    }]
                }
            }),
        ),
    ]);
    let ca_err = CodeAssist::new_at(
        base_provider(ProviderKind::OpenaiCompat, err_url, "gemini-2.5-flash"),
        dir.path().to_path_buf(),
        "http://localhost/tok".into(),
    )
    .unwrap();
    let err1 = ca_err.complete(&read_tool_request()).unwrap_err();
    assert!(matches!(err1, ModelError::FormatError(_)), "{err1}");
    let err2 = ca_err.complete(&read_tool_request()).unwrap_err();
    assert!(
        matches!(err2, ModelError::FormatError(ref msg) if msg.contains("MALFORMED_FUNCTION_CALL")),
        "{err2}"
    );
}

#[test]
fn malformed_tool_arguments_rejected_across_adapters_and_tools_with_bounded_recovery() {
    // OpenAiCompat rejects non-object JSON, missing required field, and wrong field type.
    let (oa_url, _) = serve(vec![
        Reply::Json(
            200,
            json!({"choices": [{"message": {"tool_calls": [{"id": "1", "function": {"name": "read_file", "arguments": "[1,2]"}}]}}]}),
        ),
        Reply::Json(
            200,
            json!({"choices": [{"message": {"tool_calls": [{"id": "2", "function": {"name": "read_file", "arguments": "{}"}}]}}]}),
        ),
        Reply::Json(
            200,
            json!({"choices": [{"message": {"tool_calls": [{"id": "3", "function": {"name": "read_file", "arguments": "{\"path\":123}"}}]}}]}),
        ),
    ]);
    let oa =
        OpenAiCompat::new(base_provider(ProviderKind::OpenaiCompat, oa_url, "gpt-4o")).unwrap();
    for _ in 0..3 {
        assert!(matches!(
            oa.complete(&read_tool_request()),
            Err(ModelError::FormatError(_))
        ));
    }

    // Anthropic rejects non-object `input` and missing required fields.
    let (an_url, _) = serve(vec![
        Reply::Json(
            200,
            json!({"content": [{"type": "tool_use", "id": "tu_1", "name": "read_file", "input": "bad"}]}),
        ),
        Reply::Json(
            200,
            json!({"content": [{"type": "tool_use", "id": "tu_2", "name": "read_file", "input": {"start_line": 0}}]}),
        ),
    ]);
    let an = Anthropic::new(base_provider(
        ProviderKind::Anthropic,
        an_url,
        "claude-sonnet-4-5",
    ))
    .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            an.complete(&read_tool_request()),
            Err(ModelError::FormatError(_))
        ));
    }

    // Scripted weak model: malformed tool calls never write to disk, and bounded recovery completes when model fixes call.
    let root = TempDir::new().unwrap();
    let tools = registry_with_context(MutationContext::new(
        root.path().to_path_buf(),
        "m39".into(),
        ApprovalPrompt::new(Cursor::new(Vec::<u8>::new()), Vec::<u8>::new(), false, true),
    ));
    let weak_model = ScriptedModel::new(vec![
        Err(ModelError::FormatError(
            "invalid tool arguments for 'write_file': missing required parameter 'content'".into(),
        )),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "bad_call".into(),
                name: "write_file".into(),
                arguments: json!({"path": 123, "content": "nope"}).to_string(),
                thought_signature: None,
            }],
            usage: Usage::reported(10, 5),
        }),
        Ok(Response {
            text: Some("recovered".into()),
            tool_calls: vec![],
            usage: Usage::reported(12, 4),
        }),
    ]);
    let result = run_agent_loop(
        Profile::Build,
        &weak_model,
        &tools,
        "fix",
        &LoopLimits {
            max_steps: 10,
            max_consecutive_format_errors: 3,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert!(!root.path().join("123").exists());
    assert!(result
        .messages
        .iter()
        .any(|m| m.content.contains("invalid arguments")));

    // Repeated interleaved FormatError + failed call hits bounded format-error cap (cannot loop forever).
    let mut alternating = Vec::new();
    for i in 0..12 {
        alternating.push(Err(ModelError::FormatError("bad json".into())));
        alternating.push(Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: format!("c_{i}"),
                name: "write_file".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::reported(5, 2),
        }));
    }
    let looping_model = ScriptedModel::new(alternating);
    let halted = run_agent_loop(
        Profile::Build,
        &looping_model,
        &tools,
        "loop",
        &LoopLimits {
            max_steps: 50,
            max_consecutive_format_errors: 2,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(halted.exit_reason, ExitReason::FormatErrorLimitExceeded);
}
