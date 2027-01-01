use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};

use devcode::agent::anthropic::Anthropic;
use devcode::agent::{
    measure_prompt_overhead, run_agent_with_config, LoopLimits, Message, Model, ModelError,
    Request, Response, ScriptedModel, Tool, ToolCall, Usage,
};
use devcode::config::{Config, ProviderConfig, ProviderKind};
use devcode::profile::Profile;
use devcode::tools::{
    read_file, registry_with_context, GlobTool, GrepTool, MutationContext, TOOL_OUTPUT_CAP,
};

struct RecordingModel {
    seen: Arc<Mutex<Vec<Request>>>,
    replies: Mutex<VecDeque<Result<Response, ModelError>>>,
}

impl RecordingModel {
    fn new(replies: Vec<Result<Response, ModelError>>) -> (Self, Arc<Mutex<Vec<Request>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                seen: Arc::clone(&seen),
                replies: Mutex::new(VecDeque::from(replies)),
            },
            seen,
        )
    }
}

impl Model for RecordingModel {
    fn complete(&self, req: &Request) -> Result<Response, ModelError> {
        self.seen.lock().unwrap().push(req.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelError::EmptyScript))
    }
}

#[test]
fn prompt_overhead_measurement_and_profile_pruning() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc007-test".into(),
        devcode::approval::terminal_prompt(false),
    ));

    let ask_tools: Vec<_> = tools
        .schemas()
        .into_iter()
        .filter(|t| Profile::Ask.is_tool_allowed(&t.name))
        .map(|t| t.name)
        .collect();
    for forbidden in [
        "write_file",
        "edit_file",
        "run_command",
        "declare_scope",
        "update_tasks",
        "start_process",
        "stop_process",
        "list_processes",
        "status_process",
    ] {
        assert!(
            !ask_tools.contains(&forbidden.to_string()),
            "Ask must omit {forbidden}"
        );
    }

    let req = Request {
        system_prompt: Profile::Build.system_prompt_for(None),
        messages: vec![Message::user("hello")],
        tools: tools.schemas(),
    };
    let overhead = measure_prompt_overhead(&req);
    assert!(overhead.system_prompt_tokens > 0);
    assert!(overhead.tool_schema_tokens > 0);
    assert!(overhead.message_tokens > 0);
    assert!(
        !Profile::Build
            .system_prompt_for(None)
            .contains("When a test command is configured"),
        "Build without test command should omit conditional test-command sentence"
    );
    assert!(
        Profile::Build
            .system_prompt_for(Some("cargo test"))
            .contains("cargo test"),
        "Build with test command must preserve command instruction"
    );
}

#[test]
fn multi_step_loop_preserves_stable_prompt_prefix_across_task_updates() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "hello world\n").unwrap();
    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc007-prefix".into(),
        devcode::approval::terminal_prompt(true),
    ));

    let (model, seen) = RecordingModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "t1".into(),
                name: "update_tasks".into(),
                arguments: r#"{"tasks":[{"id":"1","title":"Inspect file","status":"in_progress","required":false}]}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(100, 20),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "t2".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(150, 20),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "t3".into(),
                name: "update_tasks".into(),
                arguments: r#"{"tasks":[{"id":"1","title":"Inspect file","status":"completed","required":false}]}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(200, 20),
        }),
        Ok(Response {
            text: Some("all done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(240, 15),
        }),
    ]);

    let limits = LoopLimits {
        stream: false,
        ..Default::default()
    };
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "inspect a.txt",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .expect("run");
    assert_eq!(res.steps, 4);

    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    for r in reqs.iter().skip(1) {
        assert_eq!(
            r.system_prompt, reqs[0].system_prompt,
            "system prompt must stay immutable across task updates for cache hits"
        );
        assert_eq!(
            r.tools, reqs[0].tools,
            "tool schemas must stay identical across steps"
        );
    }
    for i in 1..reqs.len() {
        let prev_len = reqs[i - 1].messages.len();
        assert_eq!(
            &reqs[i].messages[..prev_len],
            &reqs[i - 1].messages[..],
            "earlier message prefix must remain byte-identical at step {i}"
        );
    }
}

#[test]
fn anthropic_attaches_ephemeral_cache_control_only_for_cacheable_prefixes() {
    let cfg = ProviderConfig {
        kind: ProviderKind::Anthropic,
        base_url: "https://api.anthropic.com".into(),
        api_key_env: String::new(),
        connector: None,
        model: "claude-sonnet-4-5".into(),
        context_window: 200_000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    };
    let adapter = Anthropic::new(cfg).unwrap();

    let small_req = Request {
        system_prompt: "repo rules".into(),
        messages: vec![Message::user("hi")],
        tools: Vec::new(),
    };
    let small_body = adapter.request_body(&small_req).unwrap();
    assert_eq!(small_body["system"], "repo rules");

    let large_sys = "rule line for prompt caching verification\n".repeat(120);
    let large_req = Request {
        system_prompt: large_sys.clone(),
        messages: vec![
            Message::user("step 1"),
            Message::assistant("ok", Vec::new()),
            Message::user("step 2"),
            Message::assistant("next", Vec::new()),
            Message::user("step 3"),
        ],
        tools: vec![devcode::agent::ToolSchema {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"}}}),
        }],
    };
    let large_body = adapter.request_body(&large_req).unwrap();
    assert_eq!(
        large_body["system"][0]["cache_control"],
        serde_json::json!({"type": "ephemeral"})
    );
    assert_eq!(
        large_body["tools"][0]["cache_control"],
        serde_json::json!({"type": "ephemeral"})
    );
    assert_eq!(
        large_body["messages"][3]["content"][0]["cache_control"],
        serde_json::json!({"type": "ephemeral"})
    );
}

#[test]
fn anthropic_cached_prefix_stays_the_same_in_the_next_request() {
    struct BigRead;
    impl Tool for BigRead {
        fn name(&self) -> &str {
            "read_file"
        }
        fn description(&self) -> &str {
            "reads"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn execute(&self, arguments: &str) -> Result<String, String> {
            Ok(format!("{arguments} let value = 1;\n").repeat(100))
        }
    }
    let read = |step: usize, calls: usize| {
        let call = |n: usize| ToolCall {
            id: format!("c{step}_{n}"),
            name: "read_file".into(),
            arguments: format!("{{\"path\":\"f{step}_{n}\"}}"),
            thought_signature: None,
        };
        Ok(Response {
            text: Some("next".into()),
            tool_calls: (0..calls).map(call).collect(),
            usage: Usage::default(),
        })
    };
    let mut replies: Vec<_> = [1, 1, 1, 3, 1, 2, 1, 1]
        .into_iter()
        .enumerate()
        .map(|(step, calls)| read(step, calls))
        .collect();
    replies.push(Ok(Response {
        text: Some("done".into()),
        tool_calls: Vec::new(),
        usage: Usage::default(),
    }));
    let (model, seen) = RecordingModel::new(replies);
    let mut tools = devcode::agent::ToolRegistry::new();
    tools.register(BigRead);
    devcode::agent::run_agent_loop(
        Profile::Ask,
        &model,
        &tools,
        "explain",
        &LoopLimits::default(),
    )
    .unwrap();

    let adapter = Anthropic::new(ProviderConfig {
        kind: ProviderKind::Anthropic,
        base_url: "https://api.anthropic.com".into(),
        api_key_env: String::new(),
        connector: None,
        model: "claude-sonnet-5-5".into(),
        context_window: 200_000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    })
    .unwrap();
    let bodies: Vec<Vec<String>> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|req| {
            let body = adapter.request_body(req).unwrap();
            let messages = body["messages"].as_array().unwrap();
            messages.iter().map(|m| m.to_string()).collect()
        })
        .collect();
    assert_eq!(bodies.len(), 9);
    let mut last_end = 0;
    for pair in bodies.windows(2).skip(1) {
        let plain = |m: &String| {
            let mut value: serde_json::Value = serde_json::from_str(m).unwrap();
            for block in value["content"].as_array_mut().into_iter().flatten() {
                block.as_object_mut().unwrap().remove("cache_control");
            }
            value
        };
        let end = pair[0]
            .iter()
            .position(|m| m.contains("cache_control"))
            .expect("a cached prefix");
        let cached: Vec<_> = pair[0][..=end].iter().map(plain).collect();
        let next: Vec<_> = pair[1][..=end].iter().map(plain).collect();
        assert_eq!(cached, next);
        assert!(end >= last_end);
        last_end = end;
    }
    assert!(last_end > 8, "the cached prefix must grow: {last_end}");
}

#[test]
fn read_glob_and_grep_truncate_with_pagination_references() {
    let dir = tempfile::tempdir().unwrap();

    let mut big_file = String::new();
    for i in 1..=900 {
        big_file.push_str(&format!("line {i:04}: {}\n", "x".repeat(40)));
    }
    fs::write(dir.path().join("big.txt"), &big_file).unwrap();
    let page1 = read_file(dir.path(), std::path::Path::new("big.txt"), None, None).unwrap();
    assert!(page1.len() <= TOOL_OUTPUT_CAP);
    assert!(
        page1.contains("start_line="),
        "expected pagination hint: {page1}"
    );
    let next_start: usize = page1
        .split("start_line=")
        .nth(1)
        .unwrap()
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let page2 = read_file(
        dir.path(),
        std::path::Path::new("big.txt"),
        Some(next_start),
        None,
    )
    .unwrap();
    assert!(page2.contains(&format!("{next_start:4} | line {next_start:04}:")));

    for i in 0..10 {
        fs::write(dir.path().join(format!("f_{i:02}.rs")), "// hi\n").unwrap();
    }
    let glob_tool = GlobTool {
        root: dir.path().to_path_buf(),
    };
    let g1 = glob_tool
        .execute(r#"{"pattern":"*.rs","offset":0,"limit":4}"#)
        .unwrap();
    assert!(g1.contains("offset=4"), "{g1}");
    let g2 = glob_tool
        .execute(r#"{"pattern":"*.rs","offset":4,"limit":4}"#)
        .unwrap();
    assert!(g2.contains("f_04.rs"), "{g2}");
    assert!(!g2.contains("f_00.rs"), "{g2}");

    fs::write(
        dir.path().join("matches.txt"),
        (1..=10)
            .map(|i| format!("needle_{i:02}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let grep_tool = GrepTool {
        root: dir.path().to_path_buf(),
    };
    let gr1 = grep_tool
        .execute(r#"{"pattern":"needle_","path":"matches.txt","offset":0,"max_results":3}"#)
        .unwrap();
    assert!(gr1.contains("offset=3"), "{gr1}");
    let gr2 = grep_tool
        .execute(r#"{"pattern":"needle_","path":"matches.txt","offset":3,"max_results":3}"#)
        .unwrap();
    assert!(gr2.contains("needle_04"), "{gr2}");
    assert!(!gr2.contains("needle_01"), "{gr2}");
}

struct OversizedOutputTool;
impl Tool for OversizedOutputTool {
    fn name(&self) -> &str {
        "glob"
    }
    fn description(&self) -> &str {
        "oversized test tool"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object"})
    }
    fn execute(&self, _arguments: &str) -> Result<String, String> {
        let mut out = String::new();
        for i in 1..=1500 {
            out.push_str(&format!("entry {i:04}: {}\n", "y".repeat(30)));
        }
        Ok(out)
    }
}

#[test]
fn oversized_tool_output_is_bounded_and_recoverable_via_read_tool_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc007-spill".into(),
        devcode::approval::terminal_prompt(true),
    ));
    tools.register(OversizedOutputTool);

    let (model, seen) = RecordingModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "glob".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::reported(50, 10),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c2".into(),
                name: "read_tool_output".into(),
                arguments: "PLACEHOLDER".into(),
                thought_signature: None,
            }],
            usage: Usage::reported(80, 10),
        }),
    ]);

    let single = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "glob".into(),
                arguments: "{}".into(),
                thought_signature: None,
            }],
            usage: Usage::reported(50, 10),
        }),
        Ok(Response {
            text: Some("saw truncated ref".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(60, 10),
        }),
    ]);
    let limits = LoopLimits {
        stream: false,
        ..Default::default()
    };
    let res = run_agent_with_config(
        Profile::Ask,
        &single,
        &tools,
        "list big",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .expect("run");

    let tool_msg = res
        .messages
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("c1"))
        .expect("bounded tool msg");
    assert!(tool_msg.content.len() <= TOOL_OUTPUT_CAP);
    assert!(tool_msg.content.contains("read_tool_output"));
    let ref_id = tool_msg
        .content
        .split("ref_id=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();

    let full_msg = res
        .full_messages
        .as_ref()
        .unwrap_or(&res.messages)
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("c1"))
        .unwrap();
    assert!(full_msg.content.contains("entry 0800:"));

    let page = tools
        .execute(&ToolCall {
            id: "r1".into(),
            name: "read_tool_output".into(),
            arguments: serde_json::json!({
                "ref_id": ref_id,
                "start_line": 800,
                "end_line": 802
            })
            .to_string(),
            thought_signature: None,
        })
        .expect("read_tool_output");
    assert!(page.contains("entry 0800:"), "{page}");

    assert!(tools
        .execute(&ToolCall {
            id: "r2".into(),
            name: "read_tool_output".into(),
            arguments: r#"{"ref_id":"../secrets"}"#.into(),
            thought_signature: None,
        })
        .is_err());

    let _ = (model, seen);
}

#[test]
fn runtime_model_identity_is_included_in_system_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc-model".into(),
        devcode::approval::terminal_prompt(true),
    ));
    let (model, seen) = RecordingModel::new(vec![Ok(Response {
        text: Some("I am nvidia/nemotron-3.5-super-vl-120b-a12b.".into()),
        tool_calls: Vec::new(),
        usage: Usage::reported(20, 10),
    })]);
    let mut config = Config::default();
    let mut provider = devcode::config::provider_from_preset("nim").expect("nim preset");
    provider.model = "nvidia/nemotron-3.5-super-vl-120b-a12b".into();
    config.provider = Some(provider);

    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "what model are you",
        &LoopLimits {
            stream: false,
            ..Default::default()
        },
        dir.path(),
        &config,
    )
    .expect("run");
    assert_eq!(res.steps, 1);

    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert!(
        reqs[0]
            .system_prompt
            .contains("nvidia/nemotron-3.5-super-vl-120b-a12b"),
        "system prompt must tell the assistant its active model: {}",
        reqs[0].system_prompt
    );
    assert!(
        reqs[0].system_prompt.contains("(nim)"),
        "system prompt should include connector label: {}",
        reqs[0].system_prompt
    );
}
