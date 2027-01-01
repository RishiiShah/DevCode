mod common;

use common::scripted_server;
use devcode::agent::anthropic::Anthropic;
use devcode::agent::model::{Message, Model, ModelError, Request, Role, ToolSchema};
use devcode::agent::{run_agent_loop, ExitReason, LoopLimits, LoopResult, ToolCall, ToolRegistry};
use devcode::config::{BudgetConfig, ProviderConfig, ProviderKind};
use devcode::profile::Profile;

fn config(url: String) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenaiCompat,
        base_url: url,
        api_key_env: String::new(),
        connector: None,
        model: "claude-test".into(),
        context_window: 100_000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}

fn tool_request() -> Request {
    Request {
        system_prompt: String::new(),
        messages: vec![],
        tools: vec![ToolSchema {
            name: "read".into(),
            description: "read a file".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }),
        }],
    }
}

#[test]
fn tool_use_parses_and_round_trips_in_next_request() {
    let first = r#"{"content":[{"type":"tool_use","id":"tu_1","name":"read","input":{"path":"a"}}],"usage":{"input_tokens":3,"output_tokens":4}}"#;
    let second = r#"{"content":[{"type":"text","text":"done"}],"usage":{"input_tokens":2,"output_tokens":1}}"#;
    let (url, requests) = scripted_server(vec![(200, first.into()), (200, second.into())]);
    let model = Anthropic::new(config(url)).unwrap();
    let first_response = model.complete(&tool_request()).unwrap();
    assert_eq!(first_response.tool_calls.len(), 1);
    assert_eq!(first_response.tool_calls[0].name, "read");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first_response.tool_calls[0].arguments).unwrap(),
        serde_json::json!({"path": "a"})
    );
    assert_eq!(first_response.usage.input_tokens, 3);
    assert_eq!(first_response.usage.output_tokens, 4);
    let mut follow_up = tool_request();
    follow_up
        .messages
        .push(Message::assistant("", first_response.tool_calls.clone()));
    follow_up
        .messages
        .push(Message::tool("file contents", "tu_1"));
    follow_up.messages.push(Message::user("use port 3000"));
    model.complete(&follow_up).unwrap();
    let captured = requests.lock().unwrap();
    let second_body = String::from_utf8_lossy(captured.last().unwrap());
    let json: serde_json::Value =
        serde_json::from_str(second_body.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let messages = json["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"][0]["type"], "tool_use");
    assert_eq!(messages[0]["content"][0]["id"], "tu_1");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["content"][0]["type"], "tool_result");
    assert_eq!(messages[1]["content"][0]["tool_use_id"], "tu_1");
    assert_eq!(messages[1]["content"][0]["content"], "file contents");
    assert_eq!(messages[1]["content"][1]["type"], "text");
    assert_eq!(messages[1]["content"][1]["text"], "use port 3000");
}

#[test]
fn tool_error_sets_is_error() {
    let model = Anthropic::new(config("http://localhost".into())).unwrap();
    let mut req = tool_request();
    req.messages.push(Message::assistant(
        "",
        vec![ToolCall {
            id: "tu_1".into(),
            name: "read".into(),
            arguments: "{}".into(),
            thought_signature: None,
        }],
    ));
    req.messages.push(Message::tool("Error: not found", "tu_1"));
    let body = model.request_body(&req).unwrap();
    assert_eq!(body["messages"][1]["content"][0]["is_error"], true);
}

#[test]
fn unauthorized_redacts_key() {
    const KEY: &str = "anthropic-secret-key-77";
    std::env::set_var("M20_ANTHROPIC_401_KEY", KEY);
    let (url, _) = scripted_server(vec![(401, format!("bad {KEY}"))]);
    let mut cfg = config(url);
    cfg.api_key_env = "M20_ANTHROPIC_401_KEY".into();
    let err = Anthropic::new(cfg)
        .unwrap()
        .complete(&tool_request())
        .unwrap_err()
        .to_string();
    assert!(!err.contains(KEY));
    assert!(err.contains("[REDACTED]"));
    std::env::remove_var("M20_ANTHROPIC_401_KEY");
}

#[test]
fn missing_message_content_is_format_error() {
    let (url, _) = scripted_server(vec![(
        200,
        r#"{"usage":{"input_tokens":0,"output_tokens":0}}"#.into(),
    )]);
    assert!(matches!(
        Anthropic::new(config(url))
            .unwrap()
            .complete(&tool_request()),
        Err(ModelError::FormatError(_))
    ));
    let (url, _) = scripted_server(vec![(200, r#"{"content":[]}"#.into())]);
    assert!(matches!(
        Anthropic::new(config(url))
            .unwrap()
            .complete(&tool_request()),
        Err(ModelError::FormatError(_))
    ));
}

#[test]
fn base_url_with_v1_suffix_does_not_double() {
    let reply = r#"{"content":[{"type":"text","text":"ok"}]}"#;
    let (url, requests) = scripted_server(vec![(200, reply.into())]);
    let mut cfg = config(url);
    cfg.base_url = format!("{}/v1", cfg.base_url);
    Anthropic::new(cfg)
        .unwrap()
        .complete(&tool_request())
        .unwrap();
    let captured = requests.lock().unwrap();
    let raw = String::from_utf8_lossy(&captured[0]);
    assert!(raw.contains("POST /v1/messages "));
    assert!(!raw.contains("POST /v1/v1/messages "));
}

#[test]
fn request_body_uses_object_tool_choice_and_omits_when_no_tools() {
    let model = Anthropic::new(config("http://localhost".into())).unwrap();
    let with_tools = model.request_body(&tool_request()).unwrap();
    assert_eq!(
        with_tools["tool_choice"],
        serde_json::json!({"type": "auto"})
    );
    assert!(with_tools["tools"].as_array().is_some_and(|a| a.len() == 1));

    let no_tools_req = Request {
        system_prompt: String::new(),
        messages: vec![Message::user("hi")],
        tools: vec![],
    };
    let without_tools = model.request_body(&no_tools_req).unwrap();
    assert!(without_tools.get("tools").is_none(), "{without_tools}");
    assert!(
        without_tools.get("tool_choice").is_none(),
        "{without_tools}"
    );
}

#[test]
fn system_prompt_is_sent_as_is_with_api_key_auth() {
    let reply =
        r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let (url, requests) = scripted_server(vec![(200, reply.into())]);
    std::env::set_var("M20_ANTHROPIC_SYS_KEY", "sk-ant-oat-test-token-123");
    let mut cfg = config(url);
    cfg.api_key_env = "M20_ANTHROPIC_SYS_KEY".into();
    let req = Request {
        system_prompt: "repo rules".into(),
        messages: vec![Message::user("hi")],
        tools: vec![],
    };
    Anthropic::new(cfg).unwrap().complete(&req).unwrap();
    std::env::remove_var("M20_ANTHROPIC_SYS_KEY");

    let captured = requests.lock().unwrap();
    let raw = String::from_utf8_lossy(&captured[0]);
    let headers = raw.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
    assert!(headers.contains("x-api-key: sk-ant-oat-test-token-123"));
    assert!(!headers.contains("authorization:"));
    assert!(!headers.contains("anthropic-beta:"));
    let body: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["system"], "repo rules");
}

#[test]
fn reasoning_effort_maps_to_anthropic_thinking_and_interleaved_beta() {
    let reply =
        r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let (url, requests) = scripted_server(vec![(200, reply.into())]);
    let mut cfg = config(url);
    cfg.model = "claude-sonnet-4-5".into();
    cfg.extra_body
        .insert("reasoning_effort".into(), serde_json::json!("medium"));
    Anthropic::new(cfg)
        .unwrap()
        .complete(&tool_request())
        .unwrap();
    let captured = requests.lock().unwrap();
    let raw = String::from_utf8_lossy(&captured[0]);
    let headers = raw.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
    assert!(headers.contains("anthropic-beta: interleaved-thinking-2025-05-14"));
    let body: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert!(body.get("reasoning_effort").is_none(), "{body}");
    assert_eq!(
        body["thinking"],
        serde_json::json!({"type": "enabled", "budget_tokens": 4096})
    );
    assert_eq!(body["max_tokens"], 32_000);
}

#[test]
fn newer_claude_models_get_an_effort_level_and_no_replayed_thinking() {
    let first = r#"{"content":[{"type":"thinking","thinking":"plan","signature":"SIG-1"},{"type":"tool_use","id":"tu_1","name":"read","input":{"path":"a"}}],"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let second = r#"{"content":[{"type":"text","text":"done"}]}"#;
    let (url, requests) = scripted_server(vec![(200, first.into()), (200, second.into())]);
    let mut cfg = config(url);
    cfg.model = "claude-sonnet-5-5".into();
    cfg.extra_body
        .insert("reasoning_effort".into(), serde_json::json!("high"));
    let model = Anthropic::new(cfg).unwrap();
    let response = model.complete(&tool_request()).unwrap();
    let mut follow_up = tool_request();
    follow_up
        .messages
        .push(Message::assistant("", response.tool_calls));
    follow_up.messages.push(Message::tool("contents", "tu_1"));
    model.complete(&follow_up).unwrap();

    let captured = requests.lock().unwrap();
    assert_eq!(captured.len(), 2);
    for raw in captured.iter() {
        let raw = String::from_utf8_lossy(raw);
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(!headers.contains("interleaved-thinking"), "{headers}");
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["thinking"], serde_json::json!({"type": "adaptive"}));
        assert_eq!(body["output_config"], serde_json::json!({"effort": "high"}));
        assert!(body.get("reasoning_effort").is_none(), "{body}");
        assert!(!body["messages"].to_string().contains("SIG-1"), "{body}");
    }
}

#[test]
fn thinking_blocks_replay_ahead_of_tool_use_only_when_effort_set() {
    let first = r#"{"content":[{"type":"thinking","thinking":"plan","signature":"SIG-1"},{"type":"redacted_thinking","data":"ENC"},{"type":"tool_use","id":"tu_1","name":"read","input":{"path":"a"}}],"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let second = r#"{"content":[{"type":"text","text":"done"}],"usage":{"input_tokens":2,"output_tokens":1}}"#;
    let (url, requests) = scripted_server(vec![(200, first.into()), (200, second.into())]);
    let mut cfg = config(url.clone());
    cfg.model = "claude-sonnet-4-5".into();
    cfg.extra_body
        .insert("reasoning_effort".into(), serde_json::json!("low"));
    let model = Anthropic::new(cfg).unwrap();
    let first_response = model.complete(&tool_request()).unwrap();
    let mut follow_up = tool_request();
    follow_up
        .messages
        .push(Message::assistant("", first_response.tool_calls.clone()));
    follow_up
        .messages
        .push(Message::tool("file contents", "tu_1"));
    model.complete(&follow_up).unwrap();
    let captured = requests.lock().unwrap();
    let raw = String::from_utf8_lossy(captured.last().unwrap());
    let json: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let content = &json["messages"][0]["content"];
    assert_eq!(
        content[0],
        serde_json::json!({"type": "thinking", "thinking": "plan", "signature": "SIG-1"})
    );
    assert_eq!(
        content[1],
        serde_json::json!({"type": "redacted_thinking", "data": "ENC"})
    );
    assert_eq!(content[2]["type"], "tool_use");
    assert_eq!(content.as_array().unwrap().len(), 3);

    let plain = Anthropic::new(config(url)).unwrap();
    let body = plain.request_body(&follow_up).unwrap();
    assert_eq!(body["messages"][0]["content"][0]["type"], "tool_use");
    assert!(body.get("thinking").is_none());
}

#[test]
fn max_tokens_stop_marks_text_and_rejects_tool_calls() {
    let text = r#"{"content":[{"type":"text","text":"partial"}],"stop_reason":"max_tokens"}"#;
    let tool = r#"{"content":[{"type":"text","text":"ok"},{"type":"tool_use","id":"tu_1","name":"read","input":{"path":"a"}}],"stop_reason":"max_tokens"}"#;
    let (url, _) = scripted_server(vec![(200, text.into()), (200, tool.into())]);
    let model = Anthropic::new(config(url)).unwrap();
    assert_eq!(
        model.complete(&tool_request()).unwrap().text.as_deref(),
        Some("partial\n[output truncated: max_tokens limit reached]")
    );
    match model.complete(&tool_request()) {
        Err(error) => assert!(error.to_string().contains("max_tokens"), "{error}"),
        other => panic!("truncated tool call was accepted: {other:?}"),
    }
}

/// Runs the loop on one truncated reply, then a normal answer.
fn run_after_truncation(truncated: &str, budget: Option<u64>) -> LoopResult {
    let answer = r#"{"content":[{"type":"text","text":"done"}],"usage":{"input_tokens":2,"output_tokens":3}}"#;
    let (url, _) = scripted_server(vec![(200, truncated.into()), (200, answer.into())]);
    let model = Anthropic::new(config(url)).unwrap();
    let limits = LoopLimits {
        budget: BudgetConfig {
            max_output_tokens: budget,
            ..Default::default()
        },
        ..Default::default()
    };
    run_agent_loop(Profile::Ask, &model, &ToolRegistry::new(), "hi", &limits).unwrap()
}

#[test]
fn truncated_tool_call_counts_its_tokens_against_the_budget() {
    let cut = r#"{"content":[{"type":"tool_use","id":"tu_1","name":"read","input":{"path":"a"}}],"stop_reason":"max_tokens","usage":{"input_tokens":10,"output_tokens":500}}"#;
    let result = run_after_truncation(cut, None);
    assert_eq!(result.exit_reason, ExitReason::Completed);
    assert_eq!(result.usage.requests, 2);
    assert_eq!(result.total_input_tokens, 12);
    assert_eq!(result.total_output_tokens, 503);

    let stopped = run_after_truncation(cut, Some(400));
    assert_eq!(stopped.exit_reason, ExitReason::BudgetExceeded);
    assert_eq!(stopped.total_output_tokens, 500);
}

#[test]
fn truncation_without_text_is_not_a_final_answer() {
    let cut = r#"{"content":[{"type":"thinking","thinking":"plan","signature":"S"}],"stop_reason":"max_tokens","usage":{"input_tokens":10,"output_tokens":500}}"#;
    let result = run_after_truncation(cut, None);
    assert_eq!(result.messages.last().unwrap().content, "done");
    assert!(!result
        .messages
        .iter()
        .any(|m| m.role == Role::Assistant && m.content.contains("output truncated")));
    assert_eq!(result.total_output_tokens, 503);
}

#[test]
fn non_streaming_requests_keep_a_low_output_cap() {
    let answer = r#"{"content":[{"type":"text","text":"done"}]}"#;
    let sent_caps = |extra: serde_json::Value| {
        // HTTP 400 on the streaming request falls back to a non-streaming one.
        let (url, requests) = scripted_server(vec![(400, "{}".into()), (200, answer.into())]);
        let mut cfg = config(url);
        cfg.model = "claude-sonnet-4-5".into();
        cfg.context_window = 200_000;
        cfg.extra_body = serde_json::from_value(extra).unwrap();
        Anthropic::new(cfg)
            .unwrap()
            .complete(&tool_request())
            .unwrap();
        let captured = requests.lock().unwrap();
        captured
            .iter()
            .map(|raw| {
                let raw = String::from_utf8_lossy(raw);
                let body: serde_json::Value =
                    serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                (body["stream"] == true, body["max_tokens"].as_u64().unwrap())
            })
            .collect::<Vec<_>>()
    };
    let caps = sent_caps(serde_json::json!({}));
    assert_eq!(caps, [(true, 32_000), (false, 4_096)]);
    // The thinking budget must stay below max_tokens.
    let caps = sent_caps(serde_json::json!({"reasoning_effort": "medium"}));
    assert_eq!(caps, [(true, 32_000), (false, 8_192)]);
    let caps = sent_caps(serde_json::json!({"max_tokens": 9_000}));
    assert_eq!(caps, [(true, 9_000), (false, 9_000)]);
}

#[test]
fn output_limit_comes_from_the_model_catalog_when_known() {
    let max_tokens = |model: &str, window: u64, prompt: &str| {
        let mut cfg = config("http://localhost".into());
        cfg.model = model.into();
        cfg.context_window = window;
        let mut req = tool_request();
        req.messages.push(Message::user(prompt));
        Anthropic::new(cfg).unwrap().request_body(&req).unwrap()["max_tokens"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(max_tokens("claude-sonnet-4-5", 200_000, "hi"), 32_000);
    assert_eq!(
        max_tokens("claude-3-5-sonnet-20241022", 200_000, "hi"),
        8_192
    );
    assert_eq!(max_tokens("claude-3-haiku-20240307", 200_000, "hi"), 4_096);
    assert_eq!(max_tokens("unlisted-model", 200_000, "hi"), 4_096);
    // The answer must still fit in the window beside the prompt.
    let long = "word ".repeat(12_000);
    let near_limit = max_tokens("claude-sonnet-4-5", 40_000, &long);
    assert!((4_096..=25_000).contains(&near_limit), "{near_limit}");
}
