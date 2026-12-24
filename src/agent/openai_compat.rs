use super::model::{
    CancelToken, Model, ModelError, Request, Response, StreamChunk, ToolCall, Usage, TRUNC_NOTE,
};
use super::session::RequestPacer;
use super::sse::{
    drive_ureq_response, spawn_http_json, HttpEvent, HttpRetries, RedactTail, SseParser,
};
use crate::config::ProviderConfig;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct OpenAiCompat {
    config: ProviderConfig,
    auth: crate::credentials::ProviderAuth,
    client: ureq::Agent,
    pacer: RequestPacer,
}

impl OpenAiCompat {
    pub fn new(config: ProviderConfig) -> Result<Self, ModelError> {
        if config
            .extra_body
            .keys()
            .any(|key| matches!(key.as_str(), "model" | "messages" | "tools" | "stream"))
        {
            return Err(ModelError::Other(
                "extra_body cannot override model, messages, tools, or stream".into(),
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
}

impl OpenAiCompat {
    pub fn complete_once(
        &self,
        req: &Request,
        max_tokens: u32,
    ) -> Result<(Response, Option<String>), ModelError> {
        self.complete_inner(req, Some(max_tokens), false, None)
    }

    pub fn request_body(&self, req: &Request, max_tokens: Option<u32>) -> Value {
        let caps = crate::model_catalog::resolve_cached(&self.config).capabilities;
        let mut messages = Vec::new();
        if !req.system_prompt.is_empty() {
            messages.push(json!({"role":"system","content":req.system_prompt}));
        }
        messages.extend(req.messages.iter().map(|m| {
            let content = if m.role == crate::agent::Role::User && !m.images.is_empty() {
                let mut parts = Vec::new();
                if !m.content.is_empty() {
                    parts.push(json!({"type":"text","text":m.content}));
                }
                for img in &m.images {
                    parts.push(json!({
                        "type":"image_url",
                        "image_url":{"url":format!("data:{};base64,{}", img.media_type, img.data)}
                    }));
                }
                json!(parts)
            } else {
                json!(m.content)
            };
            let mut v = json!({"role":m.role,"content":content});
            if let Some(id) = &m.tool_call_id { v["tool_call_id"] = json!(id); }
            if !m.tool_calls.is_empty() { v["tool_calls"] = json!(m.tool_calls.iter().map(|c| {
                let mut call = json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments}});
                if let Some(sig) = c.gemini_signature() { call["extra_content"] = json!({"google":{"thought_signature":sig}}); }
                call
            }).collect::<Vec<_>>());
                if let Some(reasoning) = m.tool_calls.iter().find_map(|call| call.openai_reasoning()) {
                    v["reasoning_content"] = json!(reasoning);
                }
            }
            v
        }));
        let mut body = json!({"model":self.config.model,"messages":messages,"stream":false});
        if !req.tools.is_empty() && caps.tools != crate::model_catalog::SupportState::Unsupported {
            let tools: Vec<_> = req.tools.iter().map(|t| json!({"type":"function","function":{"name":t.name,"description":t.description,"parameters":t.parameters}})).collect();
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        let mut extra = self.config.extra_body.clone();
        if caps.reasoning == crate::model_catalog::SupportState::Unsupported {
            extra.remove("reasoning_effort");
            extra.remove("reasoning");
        }
        if self.config.model.starts_with("deepseek-reasoner")
            || self.config.model.starts_with("o1")
            || self.config.model.starts_with("o3")
            || self.config.model.starts_with("o4")
            || self.config.model.starts_with("gpt-5")
        {
            extra.remove("temperature");
            extra.remove("top_p");
            extra.remove("presence_penalty");
            extra.remove("frequency_penalty");
        }
        if self.config.model.starts_with("deepseek-reasoner") {
            extra.remove("reasoning_effort");
        }
        if let Some(object) = body.as_object_mut() {
            object.extend(extra);
        }
        if let Some(max_tokens) = max_tokens {
            body[if self.config.model.starts_with("o1")
                || self.config.model.starts_with("o3")
                || self.config.model.starts_with("o4")
                || self.config.model.starts_with("gpt-5")
            {
                "max_completion_tokens"
            } else {
                "max_tokens"
            }] = json!(max_tokens);
        }
        body
    }

    fn complete_inner(
        &self,
        req: &Request,
        max_tokens: Option<u32>,
        retries: bool,
        cancel: Option<&CancelToken>,
    ) -> Result<(Response, Option<String>), ModelError> {
        crate::agent::model::ensure_multimodal_supported(&self.config, req)?;
        let body = self.request_body(req, max_tokens);
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let mut http_retries = HttpRetries::default();
        let mut active_key = self.auth.current().map_err(ModelError::Other)?.secret;
        let mut refreshed_401 = false;
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(ModelError::Cancelled);
            }
            self.pacer.wait(cancel)?;
            let client = self.client.clone();
            let req_url = url.clone();
            let key = active_key.clone();
            let payload = body.clone();
            let rx = spawn_http_json(cancel, move |tx| {
                let mut call = client.post(&req_url);
                if !key.is_empty() {
                    call = call.set("Authorization", &format!("Bearer {key}"));
                }
                drive_ureq_response(call.send_json(payload), false, tx);
            });
            match rx.recv()? {
                Some(HttpEvent::Json(value)) => return parse_chat_completion(&value, req),
                Some(HttpEvent::Status {
                    code: 401,
                    retry_after,
                    body,
                }) => {
                    if !refreshed_401 {
                        if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&active_key) {
                            active_key = fresh.secret;
                            refreshed_401 = true;
                            continue;
                        }
                    }
                    http_retries.pause(
                        401,
                        retry_after,
                        ModelError::http(401, self.redact(&body)),
                        retries,
                        cancel,
                    )?;
                }
                Some(HttpEvent::Status {
                    code,
                    retry_after,
                    body,
                }) => {
                    http_retries.pause(
                        code,
                        retry_after,
                        ModelError::http(code, self.redact(&body)),
                        retries,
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

    fn on_sse_data(
        &self,
        data: &str,
        req: &Request,
        accum: &mut StreamAccum,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<bool, ModelError> {
        if data.trim() == "[DONE]" {
            return Ok(false);
        }
        let value: Value = serde_json::from_str(data)
            .map_err(|err| ModelError::FormatError(self.redact(&err.to_string())))?;
        if let Some(reasoning) = value
            .pointer("/choices/0/delta/reasoning_content")
            .and_then(Value::as_str)
            .or_else(|| {
                value
                    .pointer("/choices/0/delta/reasoning")
                    .and_then(Value::as_str)
            })
        {
            accum.reasoning.push_str(reasoning);
            accum.reasoning_redact.push(reasoning, &mut |piece| {
                on_chunk(StreamChunk::Reasoning(piece))
            });
        }
        if let Some(content) = value
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
        {
            accum.raw.push_str(content);
            accum
                .redact
                .push(content, &mut |piece| on_chunk(StreamChunk::Text(piece)));
        }
        if let Some(items) = value
            .pointer("/choices/0/delta/tool_calls")
            .and_then(Value::as_array)
        {
            for item in items {
                apply_tool_call(item, &mut accum.calls)?;
                if let Some(call) = item
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| accum.calls.get(&index))
                {
                    if let Some(name) = call
                        .name
                        .as_deref()
                        .filter(|name| req.tools.iter().any(|tool| tool.name == *name))
                    {
                        on_chunk(StreamChunk::ToolArguments {
                            name: &self.redact(name),
                            argument_bytes: call.arguments.as_ref().map_or(0, String::len),
                        });
                    }
                }
            }
        }
        if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
            return Err(ModelError::StreamInterrupted(
                self.redact(&format!("provider stream error: {err}")),
            ));
        }
        if let Some(reason) = value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
        {
            if reason == "error" {
                return Err(ModelError::StreamInterrupted(
                    "provider stream ended with finish_reason=error".into(),
                ));
            }
            if reason == "length" && !accum.raw.ends_with(TRUNC_NOTE) {
                accum.raw.push_str(TRUNC_NOTE);
            }
            accum.finished |= !reason.is_empty();
        }
        apply_openai_usage(&value, &mut accum.usage);
        Ok(true)
    }

    fn stream_via_channel(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<Response, ModelError> {
        let mut body = self.request_body(req, None);
        body["stream"] = json!(true);
        body["stream_options"] = json!({"include_usage": true});
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let mut http_retries = HttpRetries::default();
        let mut active_key = self.auth.current().map_err(ModelError::Other)?.secret;
        let mut refreshed_401 = false;
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(ModelError::Cancelled);
            }
            self.pacer.wait(cancel)?;
            let client = self.client.clone();
            let req_url = url.clone();
            let key = active_key.clone();
            let payload = body.clone();
            let rx = spawn_http_json(cancel, move |tx| {
                let mut call = client.post(&req_url);
                if !key.is_empty() {
                    call = call.set("Authorization", &format!("Bearer {key}"));
                }
                drive_ureq_response(call.send_json(payload), true, tx);
            });
            match rx.recv()? {
                Some(HttpEvent::Json(value)) => {
                    return parse_chat_completion(&value, req).map(|(response, _)| response);
                }
                Some(HttpEvent::Status { code: 400, .. }) => {
                    return self.complete_cancellable(req, cancel);
                }
                Some(HttpEvent::Status {
                    code: 401,
                    retry_after,
                    body,
                }) => {
                    if !refreshed_401 {
                        if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&active_key) {
                            active_key = fresh.secret;
                            refreshed_401 = true;
                            continue;
                        }
                    }
                    http_retries.pause(
                        401,
                        retry_after,
                        ModelError::http(401, self.redact(&body)),
                        true,
                        cancel,
                    )?;
                }
                Some(HttpEvent::Status {
                    code,
                    retry_after,
                    body,
                }) => {
                    http_retries.pause(
                        code,
                        retry_after,
                        ModelError::http(code, self.redact(&body)),
                        true,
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
                    let mut accum = StreamAccum {
                        raw: String::new(),
                        reasoning: String::new(),
                        calls: BTreeMap::new(),
                        usage: Usage::default(),
                        finished: false,
                        redact: RedactTail::new(&active_key),
                        reasoning_redact: RedactTail::new(&active_key),
                    };
                    let mut done = false;
                    let mut current = Some(first);
                    while let Some(ev) = current {
                        match ev {
                            HttpEvent::Bytes(chunk) => {
                                let keep_going = parser.push(&chunk, &mut |_event, data| {
                                    self.on_sse_data(data, req, &mut accum, on_chunk)
                                })?;
                                if !keep_going {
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
                        done = !parser.finish(&mut |_event, data| {
                            self.on_sse_data(data, req, &mut accum, on_chunk)
                        })?;
                    }
                    if !done && !accum.finished {
                        return Err(ModelError::StreamInterrupted(
                            "stream ended before completion marker".into(),
                        ));
                    }
                    accum
                        .reasoning_redact
                        .finish(&mut |piece| on_chunk(StreamChunk::Reasoning(piece)));
                    accum
                        .redact
                        .finish(&mut |piece| on_chunk(StreamChunk::Text(piece)));
                    return assemble_stream(
                        req,
                        accum.raw,
                        accum.reasoning,
                        accum.calls,
                        accum.usage,
                    );
                }
                None => return Err(ModelError::Network("unexpected end of response".into())),
            }
        }
    }
}

impl Model for OpenAiCompat {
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
        self.complete_inner(req, None, true, cancel)
            .map(|(response, _)| response)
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
            let resp = self.complete_cancellable(req, cancel)?;
            if let Some(text) = &resp.text {
                let redacted = self.redact(text);
                on_chunk(StreamChunk::Text(&redacted));
            }
            return Ok(resp);
        }
        self.stream_via_channel(req, cancel, on_chunk)
    }
    fn list_models(&self) -> Result<Vec<String>, ModelError> {
        Ok(self
            .list_model_entries()?
            .into_iter()
            .map(|entry| entry.id)
            .collect())
    }

    fn list_model_entries(&self) -> Result<Vec<crate::model_catalog::ModelEntry>, ModelError> {
        let url = format!("{}/models", self.config.base_url.trim_end_matches('/'));
        let mut active_key = self.auth.current().map_err(ModelError::Other)?.secret;
        let mut refreshed_401 = false;
        let value: Value = loop {
            let mut call = self.client.get(&url);
            if !active_key.is_empty() {
                call = call.set("Authorization", &format!("Bearer {active_key}"));
            }
            match call.call() {
                Ok(response) => {
                    break response
                        .into_json()
                        .map_err(|e| ModelError::FormatError(self.redact(&e.to_string())))?;
                }
                Err(ureq::Error::Status(401, response)) if !refreshed_401 => {
                    if let Ok(Some(fresh)) = self.auth.refresh_on_unauthorized(&active_key) {
                        active_key = fresh.secret;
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
        let mut entries = model_entries(&value)?;
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        entries.dedup_by(|a, b| a.id == b.id);
        Ok(entries)
    }
}

fn model_entries(value: &Value) -> Result<Vec<crate::model_catalog::ModelEntry>, ModelError> {
    Ok(value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| ModelError::FormatError("model list has no data array".into()))?
        .iter()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            // Gemini's compatibility endpoint prefixes ids with "models/".
            let id = id.strip_prefix("models/").unwrap_or(id).to_owned();
            Some(crate::model_catalog::ModelEntry {
                id,
                context_window: positive_int(model, &CONTEXT_WINDOW_FIELDS),
                max_output_tokens: positive_int(model, &OUTPUT_TOKEN_FIELDS),
                pricing: parse_catalog_pricing(model),
                capabilities: parse_catalog_capabilities(model),
            })
        })
        .collect())
}

/// Catalog fields seen in the wild: OpenAI-compatible gateways, vLLM, NIM, OpenRouter.
const CONTEXT_WINDOW_FIELDS: [&str; 5] = [
    "context_window",
    "context_length",
    "max_context_length",
    "max_model_len",
    "max_sequence_length",
];
const OUTPUT_TOKEN_FIELDS: [&str; 3] = ["max_output_tokens", "max_completion_tokens", "max_tokens"];

fn parse_catalog_capabilities(model: &Value) -> crate::model_catalog::ModelCapabilities {
    use crate::model_catalog::{ModelCapabilities, SupportState};
    let mut caps = ModelCapabilities::default();

    if let Some(kind) = model.get("type").and_then(Value::as_str) {
        let lower = kind.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "embedding" | "embeddings" | "rerank" | "moderation" | "audio" | "tts" | "image"
        ) {
            caps.chat = SupportState::Unsupported;
        }
    }
    if let Some(out_mods) = model
        .pointer("/architecture/output_modalities")
        .and_then(Value::as_array)
    {
        let has_text = out_mods.iter().any(|v| v.as_str() == Some("text"));
        if !out_mods.is_empty() && !has_text {
            caps.chat = SupportState::Unsupported;
        }
    }
    if let Some(in_mods) = model
        .pointer("/architecture/input_modalities")
        .and_then(Value::as_array)
    {
        if in_mods
            .iter()
            .any(|v| matches!(v.as_str(), Some("image" | "audio" | "video" | "file")))
        {
            caps.multimodal = SupportState::Supported;
        } else if !in_mods.is_empty() {
            caps.multimodal = SupportState::Unsupported;
        }
    } else if let Some(modality) = model
        .pointer("/architecture/modality")
        .and_then(Value::as_str)
    {
        if modality.contains("image") || modality.contains("audio") || modality.contains("video") {
            caps.multimodal = SupportState::Supported;
        } else if modality == "text->text" {
            caps.multimodal = SupportState::Unsupported;
        }
    }
    if let Some(params) = model.get("supported_parameters").and_then(Value::as_array) {
        let has = |name: &str| params.iter().any(|v| v.as_str() == Some(name));
        if has("tools") || has("tool_choice") {
            caps.tools = SupportState::Supported;
        }
        if has("reasoning") || has("include_reasoning") || has("reasoning_effort") {
            caps.reasoning = SupportState::Supported;
        }
    }
    if let Some(obj) = model.get("capabilities").and_then(Value::as_object) {
        let map_bool = |key: &str, cur: &mut SupportState| {
            if let Some(b) = obj.get(key).and_then(Value::as_bool) {
                *cur = if b {
                    SupportState::Supported
                } else {
                    SupportState::Unsupported
                };
            }
        };
        map_bool("chat", &mut caps.chat);
        map_bool("tools", &mut caps.tools);
        map_bool("streaming", &mut caps.streaming);
        map_bool("reasoning", &mut caps.reasoning);
        map_bool("vision", &mut caps.multimodal);
        map_bool("multimodal", &mut caps.multimodal);
    }
    caps
}

fn parse_catalog_pricing(model: &Value) -> Option<crate::model_catalog::ModelPricing> {
    let pricing = model.get("pricing")?;
    let as_str = |k: &str| pricing.get(k).and_then(Value::as_str);
    crate::model_catalog::ModelPricing::from_per_token_usd_strs(
        as_str("prompt"),
        as_str("input_cache_read"),
        as_str("input_cache_write"),
        as_str("completion"),
        "catalog",
    )
}

fn apply_openai_usage(value: &Value, usage: &mut Usage) {
    let Some(usage_obj) = value.get("usage").filter(|v| v.is_object()) else {
        return;
    };
    if let Some(prompt) = usage_obj.get("prompt_tokens").and_then(Value::as_u64) {
        usage.input_tokens = prompt;
        usage.reported = true;
    } else if let Some(input) = usage_obj.get("input_tokens").and_then(Value::as_u64) {
        usage.input_tokens = input;
        usage.reported = true;
    }
    if let Some(completion) = usage_obj.get("completion_tokens").and_then(Value::as_u64) {
        usage.output_tokens = completion;
        usage.reported = true;
    } else if let Some(output) = usage_obj.get("output_tokens").and_then(Value::as_u64) {
        usage.output_tokens = output;
        usage.reported = true;
    }
    if let Some(cached) = usage_obj
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .or_else(|| {
            usage_obj
                .pointer("/input_tokens_details/cached_tokens")
                .and_then(Value::as_u64)
        })
        .or_else(|| {
            usage_obj
                .get("prompt_cache_hit_tokens")
                .and_then(Value::as_u64)
        })
    {
        usage.cached_input_tokens = Some(cached);
        usage.reported = true;
    }
    if let Some(reasoning) = usage_obj
        .pointer("/completion_tokens_details/reasoning_tokens")
        .and_then(Value::as_u64)
        .or_else(|| {
            usage_obj
                .pointer("/output_tokens_details/reasoning_tokens")
                .and_then(Value::as_u64)
        })
    {
        usage.reasoning_tokens = Some(reasoning);
        usage.reported = true;
    }
}

fn positive_int(value: &Value, fields: &[&str]) -> Option<u64> {
    fields
        .iter()
        .find_map(|field| value.get(field).and_then(Value::as_u64))
        .filter(|n| *n > 0)
}

#[derive(Default)]
struct PartialTool {
    id: String,
    name: Option<String>,
    arguments: Option<String>,
    thought_signature: Option<String>,
}

struct StreamAccum {
    raw: String,
    reasoning: String,
    calls: BTreeMap<u64, PartialTool>,
    usage: Usage,
    finished: bool,
    redact: RedactTail,
    reasoning_redact: RedactTail,
}

fn parse_chat_completion(
    value: &Value,
    req: &Request,
) -> Result<(Response, Option<String>), ModelError> {
    let message = value
        .pointer("/choices/0/message")
        .ok_or_else(|| ModelError::FormatError("missing message".into()))?;
    let mut text = message
        .get("content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let mut calls = Vec::new();
    let reasoning = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{}{}", crate::agent::model::OPENAI_REASONING_TAG, s));
    if let Some(items) = message.get("tool_calls").and_then(Value::as_array) {
        for item in items {
            calls.push(validated_tool(
                req,
                item.get("id").and_then(Value::as_str),
                item.pointer("/function/name").and_then(Value::as_str),
                item.pointer("/function/arguments").and_then(Value::as_str),
                item.pointer("/extra_content/google/thought_signature")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| reasoning.clone()),
            )?);
        }
    }
    let finish_reason = value
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if finish_reason.as_deref() == Some("length") {
        text.get_or_insert_default().push_str(TRUNC_NOTE);
    }
    let mut usage = Usage::default();
    apply_openai_usage(value, &mut usage);
    finish_response(text, calls, usage, finish_reason)
}

fn validated_tool(
    req: &Request,
    id: Option<&str>,
    name: Option<&str>,
    arguments: Option<&str>,
    thought_signature: Option<String>,
) -> Result<ToolCall, ModelError> {
    let name = name.ok_or_else(|| ModelError::FormatError("missing tool name".into()))?;
    if !req.tools.iter().any(|tool| tool.name == name) {
        return Err(ModelError::FormatError("unknown tool name".into()));
    }
    let arguments =
        arguments.ok_or_else(|| ModelError::FormatError("missing tool arguments".into()))?;
    let value = serde_json::from_str::<Value>(arguments)
        .map_err(|_| ModelError::FormatError("invalid tool arguments JSON".into()))?;
    crate::agent::model::validate_adapter_tool_call(
        req,
        id,
        Some(name),
        &value,
        arguments,
        thought_signature,
    )
}

fn finish_response(
    text: Option<String>,
    tool_calls: Vec<ToolCall>,
    usage: Usage,
    finish_reason: Option<String>,
) -> Result<(Response, Option<String>), ModelError> {
    if text.is_none() && tool_calls.is_empty() {
        return Err(ModelError::FormatError(
            "response has no text or tool calls; model may lack tool-calling support".into(),
        ));
    }
    Ok((
        Response {
            text,
            tool_calls,
            usage,
        },
        finish_reason,
    ))
}

fn assemble_stream(
    req: &Request,
    raw_text: String,
    reasoning: String,
    calls: BTreeMap<u64, PartialTool>,
    usage: Usage,
) -> Result<Response, ModelError> {
    let text = (!raw_text.is_empty()).then_some(raw_text);
    let mut tool_calls = Vec::with_capacity(calls.len());
    let reasoning_tag = (!reasoning.is_empty())
        .then(|| format!("{}{}", crate::agent::model::OPENAI_REASONING_TAG, reasoning));
    for (_, call) in calls {
        let id = (!call.id.is_empty()).then_some(call.id);
        // A streamed no-argument call can finish with "" or no arguments chunk at all.
        let arguments = match call.arguments.as_deref() {
            Some(a) if !a.trim().is_empty() => a,
            _ => "{}",
        };
        tool_calls.push(validated_tool(
            req,
            id.as_deref(),
            call.name.as_deref(),
            Some(arguments),
            call.thought_signature.or_else(|| reasoning_tag.clone()),
        )?);
    }
    finish_response(text, tool_calls, usage, None).map(|(response, _)| response)
}

fn apply_tool_call(item: &Value, calls: &mut BTreeMap<u64, PartialTool>) -> Result<(), ModelError> {
    let index = item
        .get("index")
        .and_then(Value::as_u64)
        .ok_or_else(|| ModelError::FormatError("missing tool call index".into()))?;
    let call = calls.entry(index).or_default();
    if let Some(id) = item.get("id").and_then(Value::as_str) {
        if call.id.is_empty() && !id.is_empty() {
            call.id = id.to_owned();
        }
    }
    if let Some(name) = item.pointer("/function/name").and_then(Value::as_str) {
        append_piece(&mut call.name, name);
    }
    if let Some(arguments) = item.pointer("/function/arguments").and_then(Value::as_str) {
        append_piece(&mut call.arguments, arguments);
    }
    if let Some(sig) = item
        .pointer("/extra_content/google/thought_signature")
        .and_then(Value::as_str)
    {
        call.thought_signature = Some(sig.to_owned());
    }
    Ok(())
}

fn append_piece(slot: &mut Option<String>, piece: &str) {
    match slot {
        Some(existing) => existing.push_str(piece),
        None => *slot = Some(piece.to_owned()),
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::model_entries;
    use serde_json::json;

    #[test]
    fn model_list_reads_window_fields_from_gateways() {
        let value = json!({"data": [
            {"id": "models/gemini-3-flash-preview", "context_length": 1_048_576, "max_output_tokens": 65_536},
            {"id": "nvidia/nemotron-3.5-super-vl-120b-a12b", "max_model_len": 131_072},
            {"id": "mystery", "context_window": 0, "max_tokens": 8_192}
        ]});
        let entries = model_entries(&value).unwrap();
        assert_eq!(entries[0].id, "gemini-3-flash-preview");
        assert_eq!(entries[0].context_window, Some(1_048_576));
        assert_eq!(entries[0].max_output_tokens, Some(65_536));
        assert_eq!(entries[1].context_window, Some(131_072));
        // A zero is not a real window; max_tokens is the output ceiling.
        assert_eq!(entries[2].context_window, None);
        assert_eq!(entries[2].max_output_tokens, Some(8_192));
    }

    #[test]
    fn non_streaming_length_stop_marks_the_text_as_truncated() {
        let req = crate::agent::Request {
            system_prompt: String::new(),
            messages: Vec::new(),
            tools: Vec::new(),
        };
        let text_for = |reason: &str| {
            let value = json!({"choices": [{
                "message": {"content": "partial"},
                "finish_reason": reason
            }]});
            super::parse_chat_completion(&value, &req).unwrap().0.text
        };
        assert_eq!(text_for("stop").as_deref(), Some("partial"));
        assert_eq!(
            text_for("length"),
            Some(format!("partial{}", super::TRUNC_NOTE))
        );
    }

    #[test]
    fn model_list_without_data_is_an_error() {
        assert!(model_entries(&json!({"object": "list"})).is_err());
    }

    #[test]
    fn request_body_encodes_image_url_parts_for_multimodal_user_turns() {
        let client = super::OpenAiCompat::new(crate::config::ProviderConfig {
            kind: crate::config::ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:9".into(),
            api_key_env: String::new(),
            connector: None,
            model: "gpt-4o".into(),
            context_window: 0,
            max_rpm: None,
            extra_body: Default::default(),
            capabilities: None,
            pricing: None,
        })
        .unwrap();
        let req = crate::agent::Request {
            system_prompt: String::new(),
            messages: vec![crate::agent::Message::user_with_images(
                "see screenshot",
                vec![crate::agent::ImageAttachment {
                    media_type: "image/png".into(),
                    data: "AQID".into(),
                    label: None,
                }],
            )],
            tools: Vec::new(),
        };
        let body = client.request_body(&req, None);
        let parts = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts[0], json!({"type": "text", "text": "see screenshot"}));
        assert_eq!(
            parts[1],
            json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,AQID"}})
        );
    }

    #[test]
    fn non_streaming_fallback_redacts_api_key_in_emitted_chunk() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let secret = "sk-test-redact-secret-99999";
        std::env::set_var("DEVCODE_L3_TEST_KEY", secret);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            drop(reader);
            let body = format!(
                r#"{{"id":"c1","choices":[{{"index":0,"message":{{"role":"assistant","content":"key is {secret}"}},"finish_reason":"stop"}}]}}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });
        let client = super::OpenAiCompat::new(crate::config::ProviderConfig {
            kind: crate::config::ProviderKind::OpenaiCompat,
            base_url: format!("http://{addr}/v1"),
            api_key_env: "DEVCODE_L3_TEST_KEY".into(),
            connector: None,
            model: "no-stream-model".into(),
            context_window: 0,
            max_rpm: None,
            extra_body: Default::default(),
            capabilities: Some(crate::model_catalog::ModelCapabilities {
                streaming: crate::model_catalog::SupportState::Unsupported,
                ..Default::default()
            }),
            pricing: None,
        })
        .unwrap();
        let req = crate::agent::Request {
            system_prompt: String::new(),
            messages: vec![crate::agent::Message::user("hi")],
            tools: Vec::new(),
        };
        let mut seen = String::new();
        use crate::agent::Model;
        let _ = client
            .complete_stream_cancellable(&req, None, &mut |chunk| {
                if let crate::agent::StreamChunk::Text(t) = chunk {
                    seen.push_str(t);
                }
            })
            .unwrap();
        handle.join().unwrap();
        assert!(
            !seen.contains(secret),
            "non-streaming fallback leaked secret in chunk: {seen}"
        );
    }
}
