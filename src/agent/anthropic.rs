use super::model::{
    check_truncation, CancelToken, Message, Model, ModelError, Request, Response, Role,
    StreamChunk, ToolCall, Usage, ANTHROPIC_THINKING_TAG, TRUNC_NOTE,
};
use super::session::RequestPacer;
use super::sse::{
    drive_ureq_response, spawn_http_json, HttpEvent, HttpRetries, RedactTail, SseParser,
};
use crate::config::ProviderConfig;
use crate::credentials::redactable;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Anthropic {
    config: ProviderConfig,
    auth: crate::credentials::ProviderAuth,
    client: ureq::Agent,
    pacer: RequestPacer,
}

fn api_root(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/v1")
    }
}

/// The output limit for models without catalog data and for non-streaming requests.
const FALLBACK_MAX_TOKENS: u64 = 4096;

struct ToolSlot {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

struct StreamState {
    tail: RedactTail,
    reasoning_tail: RedactTail,
    text: String,
    tools: BTreeMap<u64, ToolSlot>,
    thinking: BTreeMap<u64, Value>,
    input_tokens: u64,
    cached_input_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    output_tokens: u64,
    usage_reported: bool,
    stop_reason: Option<String>,
}

fn cut_short(stop_reason: Option<&str>) -> bool {
    matches!(
        stop_reason,
        Some("max_tokens" | "model_context_window_exceeded")
    )
}

impl StreamState {
    fn new(key: &str) -> Self {
        let key = redactable(key);
        Self {
            tail: RedactTail::new(key),
            reasoning_tail: RedactTail::new(key),
            text: String::new(),
            tools: BTreeMap::new(),
            thinking: BTreeMap::new(),
            input_tokens: 0,
            cached_input_tokens: None,
            cache_write_tokens: None,
            output_tokens: 0,
            usage_reported: false,
            stop_reason: None,
        }
    }

    fn apply_usage_obj(&mut self, usage: &Value) {
        if let Some(tokens) = usage.get("input_tokens").and_then(Value::as_u64) {
            self.input_tokens = tokens;
            self.usage_reported = true;
        }
        if let Some(cached) = usage.get("cache_read_input_tokens").and_then(Value::as_u64) {
            self.cached_input_tokens = Some(cached);
            self.usage_reported = true;
        }
        if let Some(cache_write) = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
        {
            self.cache_write_tokens = Some(cache_write);
            self.usage_reported = true;
        }
        if let Some(tokens) = usage.get("output_tokens").and_then(Value::as_u64) {
            self.output_tokens = tokens;
            self.usage_reported = true;
        }
    }

    fn to_usage(&self) -> Usage {
        let total_input = self
            .input_tokens
            .saturating_add(self.cached_input_tokens.unwrap_or(0))
            .saturating_add(self.cache_write_tokens.unwrap_or(0));
        Usage {
            input_tokens: total_input,
            output_tokens: self.output_tokens,
            cached_input_tokens: self.cached_input_tokens,
            cache_write_tokens: self.cache_write_tokens,
            reasoning_tokens: None,
            reported: self.usage_reported,
        }
    }
}

impl Anthropic {
    pub fn new(config: ProviderConfig) -> Result<Self, ModelError> {
        if config.extra_body.keys().any(|key| {
            matches!(
                key.as_str(),
                "model" | "messages" | "tools" | "stream" | "system"
            )
        }) {
            return Err(ModelError::Other(
                "extra_body cannot override model, messages, tools, stream, or system".into(),
            ));
        }
        let auth = crate::credentials::ProviderAuth::new(&config).map_err(ModelError::Other)?;
        let pacer = RequestPacer::from_rpm(config.max_rpm)?;
        Ok(Self {
            config,
            auth,
            pacer,
            client: super::sse::provider_client(),
        })
    }

    fn redact(&self, text: &str) -> String {
        self.auth.redact(text)
    }

    fn anthropic_messages(
        messages: &[Message],
        include_thinking: bool,
    ) -> Result<Vec<Value>, ModelError> {
        let mut out: Vec<Value> = Vec::new();
        let mut index = 0;
        while index < messages.len() {
            let message = &messages[index];
            match message.role {
                Role::User => {
                    let user_blocks = if message.images.is_empty() {
                        None
                    } else {
                        let mut blocks: Vec<Value> = message
                            .images
                            .iter()
                            .map(|img| {
                                json!({
                                    "type": "image",
                                    "source": {
                                        "type": "base64",
                                        "media_type": img.media_type,
                                        "data": img.data,
                                    }
                                })
                            })
                            .collect();
                        if !message.content.is_empty() {
                            blocks.push(json!({"type": "text", "text": message.content}));
                        }
                        Some(blocks)
                    };
                    if let Some(last) = out.last_mut().filter(|m| m["role"] == "user") {
                        let extra = user_blocks.unwrap_or_else(|| {
                            vec![json!({"type": "text", "text": message.content})]
                        });
                        if let Some(prev) = last["content"].as_str().map(str::to_owned) {
                            let mut merged = vec![json!({"type": "text", "text": prev})];
                            merged.extend(extra);
                            last["content"] = json!(merged);
                        } else if let Some(arr) = last["content"].as_array_mut() {
                            arr.extend(extra);
                        }
                    } else if let Some(blocks) = user_blocks {
                        out.push(json!({
                            "role": "user",
                            "content": blocks,
                        }));
                    } else {
                        out.push(json!({
                            "role": "user",
                            "content": message.content,
                        }));
                    }
                }
                Role::Assistant => {
                    let mut blocks = Vec::new();
                    // Anthropic requires the turn's thinking blocks, signatures intact, ahead of
                    // `tool_use` when thinking is enabled.
                    if include_thinking {
                        blocks.extend(stored_thinking(&message.tool_calls));
                    }
                    if !message.content.is_empty() {
                        blocks.push(json!({"type": "text", "text": message.content}));
                    }
                    for call in &message.tool_calls {
                        let input: Value = serde_json::from_str(&call.arguments).map_err(|_| {
                            ModelError::FormatError("invalid tool arguments JSON".into())
                        })?;
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": call.name,
                            "input": input,
                        }));
                    }
                    if !blocks.is_empty() {
                        if let Some(last) = out.last_mut().filter(|m| m["role"] == "assistant") {
                            if let Some(arr) = last["content"].as_array_mut() {
                                arr.extend(blocks);
                            }
                        } else {
                            out.push(json!({"role": "assistant", "content": blocks}));
                        }
                    }
                }
                Role::Tool => {
                    let mut blocks = Vec::new();
                    while index < messages.len() && messages[index].role == Role::Tool {
                        let tool = &messages[index];
                        let id = tool.tool_call_id.as_deref().unwrap_or_default();
                        let mut block = json!({
                            "type": "tool_result",
                            "tool_use_id": id,
                            "content": tool.content,
                        });
                        if tool.content.starts_with("Error") {
                            block["is_error"] = json!(true);
                        }
                        blocks.push(block);
                        index += 1;
                    }
                    // A message the user sent mid-run follows the results in the same turn.
                    while index < messages.len() && messages[index].role == Role::User {
                        for img in &messages[index].images {
                            blocks.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": img.media_type,
                                    "data": img.data,
                                }
                            }));
                        }
                        if !messages[index].content.is_empty() || messages[index].images.is_empty()
                        {
                            blocks.push(json!({"type": "text", "text": messages[index].content}));
                        }
                        index += 1;
                    }
                    if let Some(last) = out.last_mut().filter(|m| m["role"] == "user") {
                        if let Some(prev) = last["content"].as_str().map(str::to_owned) {
                            let mut merged = vec![json!({"type": "text", "text": prev})];
                            merged.extend(blocks);
                            last["content"] = json!(merged);
                        } else if let Some(arr) = last["content"].as_array_mut() {
                            arr.extend(blocks);
                        }
                    } else {
                        out.push(json!({"role": "user", "content": blocks}));
                    }
                    continue;
                }
                Role::System => {}
            }
            index += 1;
        }
        Ok(out)
    }

    pub fn request_body(&self, req: &Request) -> Result<Value, ModelError> {
        crate::agent::model::ensure_multimodal_supported(&self.config, req)?;
        let resolved = crate::model_catalog::resolve_cached(&self.config);
        let caps = resolved.capabilities;
        let thinking_supported = caps.reasoning != crate::model_catalog::SupportState::Unsupported;
        let takes_effort = crate::config::claude_takes_effort(&self.config.model);
        let has_foreign_tool_turn = req.messages.iter().any(|message| {
            message.role == Role::Assistant
                && !message.tool_calls.is_empty()
                && stored_thinking(&message.tool_calls).is_empty()
        });
        let thinking_enabled = thinking_supported
            && (takes_effort || !has_foreign_tool_turn)
            && self
                .config
                .extra_body
                .get("reasoning_effort")
                .and_then(Value::as_str)
                .is_some_and(|level| matches!(level, "low" | "medium" | "high"));
        // These models refuse a replayed block once earlier messages changed, and the agent loop
        // shortens old tool results. They accept turns without their thinking.
        let mut messages =
            Self::anthropic_messages(&req.messages, thinking_enabled && !takes_effort)?;
        let tools_allowed = caps.tools != crate::model_catalog::SupportState::Unsupported;
        let mut tools: Vec<_> = if tools_allowed {
            req.tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "input_schema": tool.parameters,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let sys_tokens = crate::discipline::compaction::estimate_tokens(&req.system_prompt);
        let tools_json = serde_json::to_string(&req.tools).unwrap_or_default();
        let tools_tokens = crate::discipline::compaction::estimate_tokens(&tools_json);
        let total_tokens = crate::discipline::compaction::estimate_request_tokens(
            &req.system_prompt,
            &req.messages,
            &tools_json,
        );
        // Official Anthropic prompt caching activates at >= 1024 tokens; leave short prefixes plain.
        const ANTHROPIC_CACHE_THRESHOLD: u64 = 1024;
        if !tools.is_empty() && (sys_tokens + tools_tokens) >= ANTHROPIC_CACHE_THRESHOLD {
            if let Some(last_tool) = tools.last_mut().and_then(Value::as_object_mut) {
                last_tool.insert("cache_control".into(), json!({"type": "ephemeral"}));
            }
        }
        if total_tokens >= ANTHROPIC_CACHE_THRESHOLD && messages.len() >= 3 {
            // The loop shortens older tool results in later requests, and a cached prefix must not
            // change. So it ends before the first result that is still to be shortened.
            let unsettled = req.messages.iter().find(|m| {
                m.role == Role::Tool && crate::agent::observation::is_ageable(&m.content)
            });
            let end = unsettled
                .and_then(|tool| tool.tool_call_id.as_deref())
                .and_then(|id| messages.iter().rposition(|m| holds_tool_result(m, id)))
                .map_or(messages.len() - 1, |idx| idx.min(messages.len() - 1));
            if let Some(last) = messages[..end].last_mut() {
                attach_cache_breakpoint(last);
            }
        }
        let mut extra = self.config.extra_body.clone();
        if !thinking_supported {
            extra.remove("thinking");
            extra.remove("reasoning_effort");
        }
        if thinking_enabled {
            extra.remove("temperature");
            extra.remove("top_p");
            extra.remove("top_k");
        }
        let effort = extra
            .remove("reasoning_effort")
            .filter(|_| thinking_enabled)
            .and_then(|v| v.as_str().map(str::to_owned));
        let effort_budget =
            effort
                .as_deref()
                .filter(|_| !takes_effort)
                .and_then(|level| match level {
                    "low" => Some(1024u32),
                    "medium" => Some(4096u32),
                    "high" => Some(10000u32),
                    _ => None,
                });
        let limit = if resolved.max_output_known {
            // The prompt and the answer share the context window.
            let room = resolved.context_window.saturating_sub(total_tokens);
            resolved
                .max_output_tokens
                .min(room.max(FALLBACK_MAX_TOKENS))
        } else {
            FALLBACK_MAX_TOKENS
        };
        let base_max = u32::try_from(limit).unwrap_or(u32::MAX);
        let effective_max = match effort_budget {
            Some(budget) => base_max.max(budget + 4096),
            None => base_max,
        };
        let mut body = json!({
            "model": self.config.model,
            "max_tokens": effective_max,
            "messages": messages,
            "stream": false,
        });
        // Anthropic rejects `tool_choice` when no tools are declared, and requires an object.
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            body["tool_choice"] = json!({"type": "auto"});
        }
        if let Some(budget) = effort_budget {
            body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
        } else if let Some(level) = effort {
            body["thinking"] = json!({"type": "adaptive"});
            body["output_config"] = json!({"effort": level});
        }
        if !req.system_prompt.is_empty() {
            if sys_tokens >= ANTHROPIC_CACHE_THRESHOLD {
                body["system"] = json!([{
                    "type": "text",
                    "text": req.system_prompt,
                    "cache_control": {"type": "ephemeral"}
                }]);
            } else {
                body["system"] = json!(req.system_prompt);
            }
        }
        if let Some(object) = body.as_object_mut() {
            object.extend(extra);
        }
        Ok(body)
    }

    fn parse_response(value: &Value, req: &Request) -> Result<Response, ModelError> {
        let blocks = value
            .get("content")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::FormatError("missing message content".into()))?;
        let mut parsed_usage = StreamState::new("");
        if let Some(usage) = value.get("usage") {
            parsed_usage.apply_usage_obj(usage);
        }
        let usage = parsed_usage.to_usage();
        let truncated = cut_short(value.get("stop_reason").and_then(Value::as_str));
        check_truncation(
            truncated,
            blocks.iter().any(|block| block["type"] == "tool_use"),
            blocks
                .iter()
                .any(|block| block["text"].as_str().is_some_and(|text| !text.is_empty())),
            &usage,
        )?;
        let mut text_parts = Vec::new();
        let mut calls = Vec::new();
        let mut thinking = Vec::new();
        for block in blocks {
            let kind = block
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match kind {
                "text" => {
                    if let Some(part) = block.get("text").and_then(Value::as_str) {
                        if !part.is_empty() {
                            text_parts.push(part);
                        }
                    }
                }
                "tool_use" => {
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    let arguments = serde_json::to_string(&input)
                        .map_err(|e| ModelError::FormatError(e.to_string()))?;
                    calls.push(crate::agent::model::validate_adapter_tool_call(
                        req,
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                        &input,
                        &arguments,
                        None,
                    )?);
                }
                "thinking" | "redacted_thinking" => thinking.push(block.clone()),
                _ => {}
            }
        }
        attach_thinking(&mut calls, thinking)?;
        if truncated {
            text_parts.push(TRUNC_NOTE);
        }
        let text = if text_parts.is_empty() {
            None
        } else {
            Some(text_parts.join(""))
        };
        if text.is_none() && calls.is_empty() {
            return Err(ModelError::FormatError(
                "response has no text or tool calls; model may lack tool-calling support".into(),
            ));
        }
        Ok(Response {
            text,
            tool_calls: calls,
            usage,
        })
    }

    fn effective_beta(&self, with_thinking: bool) -> Option<String> {
        let mut parts = Vec::new();
        if with_thinking {
            parts.push("interleaved-thinking-2025-05-14");
        }
        if self.auth.is_oauth() {
            parts.push("oauth-2025-04-20");
        }
        (!parts.is_empty()).then(|| parts.join(","))
    }

    fn complete_inner(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
    ) -> Result<Response, ModelError> {
        let mut body = self.request_body(req)?;
        // A non-streaming reply sends no byte before it is complete. A long one would exceed the
        // read timeout, and each retry is billed again. An explicit `max_tokens` still wins.
        if !self.config.extra_body.contains_key("max_tokens") {
            let thinking = body.pointer("/thinking/budget_tokens");
            let cap = thinking.and_then(Value::as_u64).unwrap_or(0) + FALLBACK_MAX_TOKENS;
            if body["max_tokens"].as_u64().is_some_and(|max| max > cap) {
                body["max_tokens"] = json!(cap);
            }
        }
        let beta = self.effective_beta(body.pointer("/thinking/budget_tokens").is_some());
        let url = format!("{}/messages", api_root(&self.config.base_url));
        let mut resolved = self.auth.current().map_err(ModelError::Other)?;
        let mut refreshed_401 = false;
        let mut http_retries = HttpRetries::default();
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(ModelError::Cancelled);
            }
            self.pacer.wait(cancel)?;
            let client = self.client.clone();
            let req_url = url.clone();
            let key = resolved.secret.clone();
            let bearer_oauth = resolved.bearer_oauth;
            let beta_val = beta.clone();
            let payload = body.clone();
            let rx = spawn_http_json(cancel, move |tx| {
                let call = apply_anthropic_headers(
                    client.post(&req_url),
                    &key,
                    bearer_oauth,
                    beta_val.as_deref(),
                );
                drive_ureq_response(call.send_json(payload), false, tx);
            });
            match rx.recv()? {
                Some(HttpEvent::Json(value)) => return Self::parse_response(&value, req),
                Some(HttpEvent::Status {
                    code,
                    retry_after,
                    body: err_body,
                }) => {
                    if code == 401 && !refreshed_401 {
                        if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&resolved.secret)
                        {
                            resolved = fresh;
                            refreshed_401 = true;
                            continue;
                        }
                    }
                    http_retries.pause(
                        code,
                        retry_after,
                        ModelError::http(code, self.redact(&err_body)),
                        cancel,
                    )?;
                }
                Some(HttpEvent::Format(err)) => {
                    return Err(ModelError::FormatError(self.redact(&err)));
                }
                Some(HttpEvent::Transport {
                    message: err,
                    timed_out,
                }) => {
                    return Err(ModelError::transport(self.redact(&err), timed_out));
                }
                Some(HttpEvent::Bytes(_)) | Some(HttpEvent::Eof) | None => {
                    return Err(ModelError::Network("unexpected end of response".into()));
                }
            }
        }
    }

    fn complete_stream_inner(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<Response, ModelError> {
        let mut body = self.request_body(req)?;
        body["stream"] = json!(true);
        let beta = self.effective_beta(body.pointer("/thinking/budget_tokens").is_some());
        let url = format!("{}/messages", api_root(&self.config.base_url));
        let mut resolved = self.auth.current().map_err(ModelError::Other)?;
        let mut refreshed_401 = false;
        let mut http_retries = HttpRetries::default();
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(ModelError::Cancelled);
            }
            self.pacer.wait(cancel)?;
            let client = self.client.clone();
            let req_url = url.clone();
            let key = resolved.secret.clone();
            let bearer_oauth = resolved.bearer_oauth;
            let beta_val = beta.clone();
            let payload = body.clone();
            let rx = spawn_http_json(cancel, move |tx| {
                let call = apply_anthropic_headers(
                    client.post(&req_url),
                    &key,
                    bearer_oauth,
                    beta_val.as_deref(),
                );
                drive_ureq_response(call.send_json(payload), true, tx);
            });
            match rx.recv()? {
                Some(HttpEvent::Json(value)) => return Self::parse_response(&value, req),
                // Status is known before any success-body byte. One non-streaming attempt.
                Some(HttpEvent::Status { code: 400, .. }) => {
                    return self.complete_inner(req, cancel);
                }
                Some(HttpEvent::Status {
                    code,
                    retry_after,
                    body: err_body,
                }) => {
                    if code == 401 && !refreshed_401 {
                        if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&resolved.secret)
                        {
                            resolved = fresh;
                            refreshed_401 = true;
                            continue;
                        }
                    }
                    http_retries.pause(
                        code,
                        retry_after,
                        ModelError::http(code, self.redact(&err_body)),
                        cancel,
                    )?;
                }
                Some(HttpEvent::Format(err)) => {
                    return Err(ModelError::FormatError(self.redact(&err)));
                }
                Some(HttpEvent::Transport {
                    message: err,
                    timed_out,
                }) => {
                    return Err(ModelError::transport(self.redact(&err), timed_out));
                }
                Some(first) => {
                    let mut parser = SseParser::new();
                    let mut state = StreamState::new(&resolved.secret);
                    let mut done = false;
                    let mut current = Some(first);
                    while let Some(ev) = current {
                        match ev {
                            HttpEvent::Bytes(chunk) => {
                                let proceed = parser.push(&chunk, &mut |name, data| {
                                    self.on_sse_event(name, data, req, &mut state, on_chunk)
                                })?;
                                if !proceed {
                                    done = true;
                                    break;
                                }
                            }
                            HttpEvent::Eof => break,
                            HttpEvent::Transport { message: err, .. } => {
                                return Err(ModelError::StreamInterrupted(self.redact(&err)));
                            }
                            HttpEvent::Format(err) => {
                                return Err(ModelError::FormatError(self.redact(&err)));
                            }
                            HttpEvent::Json(_) | HttpEvent::Status { .. } => break,
                        }
                        current = rx.recv()?;
                    }
                    if !done {
                        done = !parser.finish(&mut |name, data| {
                            self.on_sse_event(name, data, req, &mut state, on_chunk)
                        })?;
                    }
                    if !done {
                        return Err(ModelError::StreamInterrupted(
                            "stream ended before message_stop".into(),
                        ));
                    }
                    state
                        .reasoning_tail
                        .finish(&mut |piece| on_chunk(StreamChunk::Reasoning(piece)));
                    state
                        .tail
                        .finish(&mut |piece| on_chunk(StreamChunk::Text(piece)));
                    return self.assemble_stream(state, req);
                }
                None => return Err(ModelError::Network("unexpected end of response".into())),
            }
        }
    }

    fn on_sse_event(
        &self,
        name: &str,
        data: &str,
        req: &Request,
        state: &mut StreamState,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<bool, ModelError> {
        if name == "ping" {
            return Ok(true);
        }
        if name == "error" {
            return Err(ModelError::Network(
                self.redact(&format!("stream error: {data}")),
            ));
        }
        let value: Value = serde_json::from_str(data)
            .map_err(|e| ModelError::FormatError(self.redact(&e.to_string())))?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| !kind.is_empty())
            .unwrap_or(name);
        match kind {
            "ping" => Ok(true),
            "error" => Err(ModelError::Network(
                self.redact(&format!("stream error: {data}")),
            )),
            "message_start" => {
                if let Some(usage) = value.pointer("/message/usage") {
                    state.apply_usage_obj(usage);
                }
                Ok(true)
            }
            "content_block_start" => {
                note_block_start(&value, state)?;
                Ok(true)
            }
            "content_block_delta" => {
                note_block_delta(&value, state, &mut |chunk| match chunk {
                    StreamChunk::ToolArguments {
                        name,
                        argument_bytes,
                    } => {
                        if req.tools.iter().any(|tool| tool.name == name) {
                            on_chunk(StreamChunk::ToolArguments {
                                name,
                                argument_bytes,
                            });
                        }
                    }
                    other => on_chunk(other),
                })?;
                Ok(true)
            }
            "message_delta" => {
                if let Some(reason) = value.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    state.stop_reason = Some(reason.to_owned());
                }
                if let Some(usage) = value.get("usage") {
                    state.apply_usage_obj(usage);
                }
                Ok(true)
            }
            "message_stop" => Ok(false),
            _ => Ok(true),
        }
    }

    fn assemble_stream(
        &self,
        mut state: StreamState,
        req: &Request,
    ) -> Result<Response, ModelError> {
        let usage = state.to_usage();
        let truncated = cut_short(state.stop_reason.as_deref());
        check_truncation(
            truncated,
            !state.tools.is_empty(),
            !state.text.is_empty(),
            &usage,
        )?;
        if truncated {
            state.text.push_str(TRUNC_NOTE);
        }
        let mut calls = Vec::new();
        for (_, slot) in state.tools {
            let name = slot
                .name
                .ok_or_else(|| ModelError::FormatError("missing tool name".into()))?;
            if !req.tools.iter().any(|tool| tool.name == name) {
                return Err(ModelError::FormatError("unknown tool name".into()));
            }
            let id = slot
                .id
                .ok_or_else(|| ModelError::FormatError("missing tool call id".into()))?;
            let arguments = if slot.arguments.is_empty() {
                "{}".to_owned()
            } else {
                slot.arguments
            };
            serde_json::from_str::<Value>(&arguments)
                .map_err(|e| ModelError::FormatError(self.redact(&e.to_string())))?;
            calls.push(ToolCall {
                id,
                name,
                arguments,
                thought_signature: None,
            });
        }
        attach_thinking(&mut calls, state.thinking.into_values().collect())?;
        let text = if state.text.is_empty() {
            None
        } else {
            Some(state.text)
        };
        if text.is_none() && calls.is_empty() {
            return Err(ModelError::FormatError(
                "response has no text or tool calls; model may lack tool-calling support".into(),
            ));
        }
        Ok(Response {
            text,
            tool_calls: calls,
            usage,
        })
    }
}

fn note_block_start(value: &Value, state: &mut StreamState) -> Result<(), ModelError> {
    let Some(block) = value.get("content_block") else {
        return Ok(());
    };
    let kind = block.get("type").and_then(Value::as_str);
    if !matches!(kind, Some("tool_use" | "thinking" | "redacted_thinking")) {
        return Ok(());
    }
    let index = value
        .get("index")
        .and_then(Value::as_u64)
        .ok_or_else(|| ModelError::FormatError("missing content block index".into()))?;
    if kind != Some("tool_use") {
        state.thinking.insert(index, block.clone());
        return Ok(());
    }
    state.tools.insert(
        index,
        ToolSlot {
            id: block.get("id").and_then(Value::as_str).map(str::to_owned),
            name: block.get("name").and_then(Value::as_str).map(str::to_owned),
            arguments: String::new(),
        },
    );
    Ok(())
}

fn note_block_delta(
    value: &Value,
    state: &mut StreamState,
    on_chunk: &mut dyn FnMut(StreamChunk<'_>),
) -> Result<(), ModelError> {
    let delta = value.get("delta");
    match delta
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
    {
        "text_delta" => {
            if let Some(piece) = delta
                .and_then(|item| item.get("text"))
                .and_then(Value::as_str)
            {
                state.text.push_str(piece);
                state
                    .tail
                    .push(piece, &mut |s| on_chunk(StreamChunk::Text(s)));
            }
        }
        "thinking_delta" => {
            if let Some(piece) = delta
                .and_then(|item| item.get("thinking"))
                .and_then(Value::as_str)
            {
                if let Some(block) = value
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| state.thinking.get_mut(&index))
                {
                    append_str_field(block, "thinking", piece);
                }
                state
                    .reasoning_tail
                    .push(piece, &mut |s| on_chunk(StreamChunk::Reasoning(s)));
            }
        }
        "signature_delta" => {
            if let (Some(piece), Some(block)) = (
                delta
                    .and_then(|item| item.get("signature"))
                    .and_then(Value::as_str),
                value
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| state.thinking.get_mut(&index)),
            ) {
                append_str_field(block, "signature", piece);
            }
        }
        "input_json_delta" => {
            let index = value
                .get("index")
                .and_then(Value::as_u64)
                .ok_or_else(|| ModelError::FormatError("missing content block index".into()))?;
            let slot = state.tools.get_mut(&index).ok_or_else(|| {
                ModelError::FormatError("tool delta for content block that never started".into())
            })?;
            if let Some(partial) = delta
                .and_then(|item| item.get("partial_json"))
                .and_then(Value::as_str)
            {
                slot.arguments.push_str(partial);
                if let Some(name) = &slot.name {
                    on_chunk(StreamChunk::ToolArguments {
                        name,
                        argument_bytes: slot.arguments.len(),
                    });
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn append_str_field(block: &mut Value, field: &str, piece: &str) {
    let current = block.get(field).and_then(Value::as_str).unwrap_or_default();
    block[field] = json!(format!("{current}{piece}"));
}

/// Stores a turn's thinking blocks on its first tool call so they can be replayed with it.
/// Turns without tool calls drop them: Anthropic only requires them ahead of `tool_use`.
fn attach_thinking(calls: &mut [ToolCall], thinking: Vec<Value>) -> Result<(), ModelError> {
    if thinking.is_empty() {
        return Ok(());
    }
    if let Some(first) = calls.first_mut() {
        let raw =
            serde_json::to_string(&thinking).map_err(|e| ModelError::FormatError(e.to_string()))?;
        first.thought_signature = Some(format!("{ANTHROPIC_THINKING_TAG}{raw}"));
    }
    Ok(())
}

fn holds_tool_result(message: &Value, id: &str) -> bool {
    message["content"]
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|block| block["tool_use_id"] == id))
}

fn attach_cache_breakpoint(message: &mut Value) {
    let Some(obj) = message.as_object_mut() else {
        return;
    };
    let Some(content) = obj.get_mut("content") else {
        return;
    };
    if let Some(text) = content
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        *content = json!([{
            "type": "text",
            "text": text,
            "cache_control": {"type": "ephemeral"}
        }]);
        return;
    }
    if let Some(blocks) = content.as_array_mut() {
        for block in blocks.iter_mut().rev() {
            let Some(b) = block.as_object_mut() else {
                continue;
            };
            let is_empty_text = b.get("type").and_then(Value::as_str) == Some("text")
                && b.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(str::is_empty);
            if !is_empty_text {
                b.insert("cache_control".into(), json!({"type": "ephemeral"}));
                return;
            }
        }
    }
}

fn stored_thinking(calls: &[ToolCall]) -> Vec<Value> {
    calls
        .iter()
        .filter_map(|call| call.thought_signature.as_deref())
        .filter_map(|sig| sig.strip_prefix(ANTHROPIC_THINKING_TAG))
        .filter_map(|raw| serde_json::from_str::<Vec<Value>>(raw).ok())
        .flatten()
        .collect()
}

impl Model for Anthropic {
    fn redact_sensitive(&self, text: &str) -> String {
        self.redact(text)
    }

    fn complete(&self, req: &Request) -> Result<Response, ModelError> {
        self.complete_cancellable(req, None)
    }

    fn complete_cancellable(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
    ) -> Result<Response, ModelError> {
        self.complete_stream_inner(req, cancel, &mut |_| ())
    }

    fn complete_stream(
        &self,
        req: &Request,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<Response, ModelError> {
        self.complete_stream_cancellable(req, None, &mut |chunk| {
            if let StreamChunk::Text(piece) = chunk {
                on_delta(piece);
            }
        })
    }

    fn complete_stream_cancellable(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<Response, ModelError> {
        let caps = crate::model_catalog::resolve_cached(&self.config).capabilities;
        if caps.streaming == crate::model_catalog::SupportState::Unsupported {
            let resp = self.complete_inner(req, cancel)?;
            if let Some(text) = &resp.text {
                let redacted = self.redact(text);
                on_chunk(StreamChunk::Text(&redacted));
            }
            return Ok(resp);
        }
        self.complete_stream_inner(req, cancel, on_chunk)
    }

    fn list_models(&self) -> Result<Vec<String>, ModelError> {
        let url = format!("{}/models", api_root(&self.config.base_url));
        let beta = self.effective_beta(false);
        let mut resolved = self.auth.current().map_err(ModelError::Other)?;
        let mut refreshed_401 = false;
        let value: Value = loop {
            let call = apply_anthropic_headers(
                self.client.get(&url),
                &resolved.secret,
                resolved.bearer_oauth,
                beta.as_deref(),
            );
            match call.call() {
                Ok(response) => {
                    break response
                        .into_json()
                        .map_err(|e| ModelError::FormatError(self.redact(&e.to_string())))?;
                }
                Err(ureq::Error::Status(401, response)) if !refreshed_401 => {
                    if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&resolved.secret) {
                        resolved = fresh;
                        refreshed_401 = true;
                        continue;
                    }
                    let body = response.into_string().unwrap_or_default();
                    return Err(ModelError::http(401, self.redact(&body)));
                }
                Err(ureq::Error::Status(code, response)) => {
                    let body = response.into_string().unwrap_or_default();
                    return Err(ModelError::http(code, self.redact(&body)));
                }
                Err(err) => return Err(ModelError::Network(self.redact(&err.to_string()))),
            }
        };
        let mut ids: Vec<String> = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::FormatError("model list has no data array".into()))?
            .iter()
            .filter_map(|model| model.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }
}

fn apply_anthropic_headers(
    call: ureq::Request,
    key: &str,
    bearer_oauth: bool,
    beta: Option<&str>,
) -> ureq::Request {
    let mut call = call
        .set("anthropic-version", "2023-06-01")
        .set("content-type", "application/json");
    if !key.is_empty() {
        if bearer_oauth {
            call = call.set("Authorization", &format!("Bearer {key}"));
        } else {
            call = call.set("x-api-key", key);
        }
    }
    if let Some(beta) = beta {
        call = call.set("anthropic-beta", beta);
    }
    call
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacted_consecutive_assistant_turns_merge_cleanly() {
        let msgs = vec![
            Message::user("goal"),
            Message::assistant("summary", Vec::new()),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "t1".into(),
                    name: "read".into(),
                    arguments: r#"{"path":"a"}"#.into(),
                    thought_signature: None,
                }],
            ),
            Message::tool("contents", "t1"),
        ];
        let encoded = Anthropic::anthropic_messages(&msgs, false).unwrap();
        assert_eq!(encoded.len(), 3, "assistant turns must merge: {encoded:?}");
        assert_eq!(encoded[0]["role"], "user");
        assert_eq!(encoded[1]["role"], "assistant");
        assert_eq!(encoded[2]["role"], "user");
        let blocks = encoded[1]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "tool_use");
    }

    #[test]
    fn anthropic_messages_encodes_user_images_as_base64_blocks() {
        let msgs = vec![Message::user_with_images(
            "what is wrong?",
            vec![crate::agent::ImageAttachment {
                media_type: "image/png".into(),
                data: "AQID".into(),
                label: None,
            }],
        )];
        let encoded = Anthropic::anthropic_messages(&msgs, false).unwrap();
        let blocks = encoded[0]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["source"]["type"], "base64");
        assert_eq!(blocks[0]["source"]["media_type"], "image/png");
        assert_eq!(blocks[0]["source"]["data"], "AQID");
        assert_eq!(blocks[1]["type"], "text");
        assert_eq!(blocks[1]["text"], "what is wrong?");
    }

    #[test]
    fn oauth_bearer_mode_sets_authorization_and_oauth_beta() {
        let model = Anthropic {
            config: crate::config::provider_from_preset("anthropic").unwrap(),
            auth: crate::credentials::ProviderAuth::for_test("oauth-tok-abc", true),
            client: ureq::Agent::new(),
            pacer: RequestPacer::from_rpm(None).unwrap(),
        };
        let resolved = model.auth.current().unwrap();
        assert_eq!(
            model.effective_beta(true).as_deref(),
            Some("interleaved-thinking-2025-05-14,oauth-2025-04-20")
        );
        let req = apply_anthropic_headers(
            model.client.post("http://127.0.0.1:9/v1/messages"),
            &resolved.secret,
            resolved.bearer_oauth,
            model.effective_beta(false).as_deref(),
        );
        assert_eq!(req.header("authorization"), Some("Bearer oauth-tok-abc"));
        assert!(req.header("x-api-key").is_none());
        assert_eq!(req.header("anthropic-beta"), Some("oauth-2025-04-20"));
    }
}
