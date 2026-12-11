use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use devcode::agent::anthropic::Anthropic;
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::agent::{Message, Model, Request, ToolSchema};
use devcode::config::{Config, ProviderConfig, ProviderKind};
use devcode::model_catalog::{
    chat_models, resolve, save_at, CatalogCache, ModelCapabilities, SupportState, CATALOG_TTL_SECS,
    CATALOG_VERSION,
};
use devcode::profile::Profile;
use devcode::Session;

fn custom_provider(kind: ProviderKind, base_url: &str, model: &str) -> ProviderConfig {
    ProviderConfig {
        kind,
        base_url: base_url.to_owned(),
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
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let status = status.to_owned();
    let content_type = content_type.to_owned();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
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
fn capability_resolution_distinguishes_supported_unsupported_and_unknown() {
    let gpt4o = custom_provider(
        ProviderKind::OpenaiCompat,
        "https://api.openai.com/v1",
        "gpt-4o",
    );
    let r_4o = resolve(&gpt4o, None);
    assert_eq!(r_4o.capabilities.tools, SupportState::Supported);
    assert_eq!(r_4o.capabilities.streaming, SupportState::Supported);
    assert_eq!(r_4o.capabilities.multimodal, SupportState::Supported);
    assert_eq!(r_4o.capabilities.reasoning, SupportState::Unsupported);

    let unknown = custom_provider(
        ProviderKind::OpenaiCompat,
        "https://custom-vllm.local/v1",
        "org/private-coder-v3",
    );
    let r_unk = resolve(&unknown, None);
    assert_eq!(r_unk.capabilities.tools, SupportState::Unknown);
    assert_eq!(r_unk.capabilities.streaming, SupportState::Unknown);
    assert_eq!(r_unk.capabilities.reasoning, SupportState::Unknown);
    assert_eq!(r_unk.capabilities.multimodal, SupportState::Unknown);

    // Explicit config override wins over built-in/catalog values.
    let mut overridden = gpt4o.clone();
    overridden.capabilities = Some(ModelCapabilities {
        tools: SupportState::Unsupported,
        ..Default::default()
    });
    let r_over = resolve(&overridden, None);
    assert_eq!(r_over.capabilities.tools, SupportState::Unsupported);
    assert_eq!(r_over.capabilities.multimodal, SupportState::Supported);
}

#[test]
fn adapters_omit_unsupported_parameters_and_fallback_when_streaming_unsupported() {
    // 1. OpenAI-compat: known non-reasoning gpt-4o strips reasoning_effort; tools Unsupported omits tools/tool_choice.
    let mut cfg = custom_provider(
        ProviderKind::OpenaiCompat,
        "https://api.openai.com/v1",
        "gpt-4o",
    );
    cfg.extra_body
        .insert("reasoning_effort".into(), serde_json::json!("high"));
    cfg.capabilities = Some(ModelCapabilities {
        tools: SupportState::Unsupported,
        streaming: SupportState::Unsupported,
        ..Default::default()
    });
    let req = Request {
        system_prompt: "sys".into(),
        messages: vec![Message::user("hi")],
        tools: vec![ToolSchema {
            name: "read_file".into(),
            description: "read".into(),
            parameters: serde_json::json!({"type":"object"}),
        }],
    };
    let adapter = OpenAiCompat::new(cfg.clone()).unwrap();
    let body = adapter.request_body(&req, None);
    assert!(body.get("reasoning_effort").is_none(), "{body}");
    assert!(body.get("tools").is_none(), "{body}");
    assert!(body.get("tool_choice").is_none(), "{body}");

    // Streaming Unsupported falls back cleanly to non-streaming HTTP request.
    let json_reply = serde_json::json!({
        "choices": [{"message": {"role": "assistant", "content": "non-stream ok"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 3}
    })
    .to_string();
    let (url, handle) = spawn_http_once("200 OK", "application/json", json_reply);
    cfg.base_url = url;
    let fallback_adapter = OpenAiCompat::new(cfg).unwrap();
    let mut chunks = Vec::new();
    let resp = fallback_adapter
        .complete_stream_cancellable(&req, None, &mut |c| {
            if let devcode::agent::StreamChunk::Text(t) = c {
                chunks.push(t.to_owned());
            }
        })
        .expect("non-streaming fallback");
    handle.join().unwrap();
    assert_eq!(resp.text.as_deref(), Some("non-stream ok"));
    assert_eq!(chunks.concat(), "non-stream ok");

    // 2. Anthropic: claude-3-5-sonnet does not support thinking -> omit thinking even if reasoning_effort set.
    let mut ant_cfg = custom_provider(
        ProviderKind::Anthropic,
        "https://api.anthropic.com",
        "claude-3-5-sonnet-20241022",
    );
    ant_cfg
        .extra_body
        .insert("reasoning_effort".into(), serde_json::json!("high"));
    let ant = Anthropic::new(ant_cfg).unwrap();
    let ant_body = ant.request_body(&req, None).unwrap();
    assert!(ant_body.get("thinking").is_none(), "{ant_body}");
}

#[test]
fn catalog_filters_non_chat_by_capabilities_and_picker_survives_outage() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_dir = tempfile::tempdir().unwrap();

    // Provider returns a disguised non-chat model with explicit `chat: false` / `type: "embedding"`,
    // plus a valid chat/vision model with supported_parameters.
    let models_json = serde_json::json!({
        "data": [
            {
                "id": "custom/coder-v2",
                "context_length": 65536,
                "supported_parameters": ["tools", "reasoning"],
                "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]}
            },
            {
                "id": "custom/disguised-vec-model",
                "type": "embedding",
                "architecture": {"output_modalities": ["embeddings"]}
            },
            {
                "id": "nvidia/nv-rerankqa-mistral-4b-v3",
                "context_length": 512
            }
        ]
    })
    .to_string();
    let (url, h) = spawn_http_once("200 OK", "application/json", models_json);
    let provider = custom_provider(ProviderKind::OpenaiCompat, &url, "custom/coder-v2");
    let client = OpenAiCompat::new(provider.clone()).unwrap();
    let entries = client.list_model_entries().unwrap();
    h.join().unwrap();

    let coder = entries.iter().find(|e| e.id == "custom/coder-v2").unwrap();
    assert_eq!(coder.capabilities.tools, SupportState::Supported);
    assert_eq!(coder.capabilities.reasoning, SupportState::Supported);
    assert_eq!(coder.capabilities.multimodal, SupportState::Supported);
    let hidden = entries
        .iter()
        .find(|e| e.id == "custom/disguised-vec-model")
        .unwrap();
    assert_eq!(hidden.capabilities.chat, SupportState::Unsupported);

    let filtered: Vec<String> = chat_models(entries.clone())
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(filtered, vec!["custom/coder-v2"]);

    // Seed an expired cache (stale beyond TTL), then simulate provider outage (503).
    // Picker listing still succeeds using stale cached catalog rather than failing empty.
    let dead_provider = custom_provider(ProviderKind::OpenaiCompat, &url, "custom/coder-v2");
    let (err_url, h_err) = spawn_http_once("503 Service Unavailable", "text/plain", "down".into());
    let mut outage_provider = dead_provider.clone();
    outage_provider.base_url = err_url.clone();
    save_at(cfg_dir.path(), &outage_provider, entries, 1_000).unwrap();

    let outage_client = OpenAiCompat::new(outage_provider.clone()).unwrap();
    let cfg = Config {
        provider: Some(outage_provider),
        ..Default::default()
    };
    let mut session = Session::new(
        tmp.path().to_path_buf(),
        cfg,
        Profile::Build,
        Box::new(outage_client),
        devcode::tools::registry(tmp.path().to_path_buf(), false),
    );
    let listed = session
        .list_models_in(cfg_dir.path())
        .expect("picker must fall back to cached catalog during outage");
    h_err.join().unwrap();
    assert_eq!(listed, vec!["custom/coder-v2"]);

    // Manually entering an unknown model id works even during outage.
    assert!(session.set_model("manual-custom-model").is_ok());
    let _ = (CatalogCache {
        version: CATALOG_VERSION,
        updated_at: 1_000 + CATALOG_TTL_SECS,
        provider: String::new(),
        entries: Vec::new(),
    },);
}
