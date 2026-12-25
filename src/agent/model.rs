use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
    /// Opaque provider token that must be echoed back with the call: a Gemini
    /// `thought_signature`, or Anthropic thinking blocks prefixed with `ANTHROPIC_THINKING_TAG`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

/// Prefix marking `ToolCall::thought_signature` as a JSON array of Anthropic thinking blocks.
pub const ANTHROPIC_THINKING_TAG: &str = "anthropic-thinking:";
/// Prefix marking `ToolCall::thought_signature` as DeepSeek/OpenAI-compatible `reasoning_content`.
pub const OPENAI_REASONING_TAG: &str = "openai-reasoning:";
/// Appended to answer text that the provider cut at the output limit.
pub(crate) const TRUNC_NOTE: &str = "\n[output truncated: max_tokens limit reached]";

/// Rejects an answer that the provider cut at the output limit when nothing usable is left. A tool
/// call in a cut answer can be incomplete even when its JSON parses, so it is rejected instead of
/// run. A cut answer without text is no answer.
pub(crate) fn check_truncation(
    truncated: bool,
    has_tools: bool,
    has_text: bool,
    usage: &Usage,
) -> Result<(), ModelError> {
    if !truncated || (has_text && !has_tools) {
        return Ok(());
    }
    let message = if has_tools {
        "tool call truncated: max_tokens limit reached; send smaller arguments"
    } else {
        "answer truncated before any text: max_tokens limit reached"
    };
    Err(ModelError::Truncated {
        message: message.into(),
        usage: usage.clone(),
    })
}

impl ToolCall {
    /// The Gemini thought signature, ignoring Anthropic thinking and OpenAI reasoning data stored
    /// in the same slot (possible after a mid-session provider switch).
    pub fn gemini_signature(&self) -> Option<&str> {
        self.thought_signature.as_deref().filter(|sig| {
            !sig.starts_with(ANTHROPIC_THINKING_TAG) && !sig.starts_with(OPENAI_REASONING_TAG)
        })
    }

    pub fn openai_reasoning(&self) -> Option<&str> {
        self.thought_signature
            .as_deref()
            .and_then(|sig| sig.strip_prefix(OPENAI_REASONING_TAG))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub media_type: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageAttachment>,
    /// For a user-role message: true when the loop wrote it, false when the user sent it. Absent
    /// in records from older versions, where only the text can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_loop: Option<bool>,
}

impl Message {
    pub fn user(content: impl Into<String>) -> Self {
        Self::user_with_images(content, Vec::new())
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<ImageAttachment>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            images,
            from_loop: Some(false),
        }
    }

    /// A user-role message that the loop wrote itself.
    pub(crate) fn nudge(content: impl Into<String>) -> Self {
        Self {
            from_loop: Some(true),
            ..Self::user(content)
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            images: Vec::new(),
            from_loop: None,
        }
    }

    pub fn tool(content: impl Into<String>, tool_call_id: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            images: Vec::new(),
            from_loop: None,
        }
    }
}

pub(crate) fn ensure_multimodal_supported(
    config: &crate::config::ProviderConfig,
    req: &Request,
) -> Result<(), ModelError> {
    ensure_multimodal_supported_in(
        config,
        req,
        crate::credentials::config_dir().ok().as_deref(),
    )
}

pub(crate) fn ensure_multimodal_supported_in(
    config: &crate::config::ProviderConfig,
    req: &Request,
    config_dir: Option<&std::path::Path>,
) -> Result<(), ModelError> {
    if !req.messages.iter().any(|m| !m.images.is_empty()) {
        return Ok(());
    }
    let cached = config_dir.and_then(|dir| crate::model_catalog::load(dir, config));
    let caps = crate::model_catalog::resolve(config, cached.as_ref()).capabilities;
    if caps.multimodal == crate::model_catalog::SupportState::Unsupported {
        return Err(ModelError::Other(format!(
            "model '{}' does not support image attachments",
            config.model
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// True when the provider explicitly supplied usage metrics (even if zero).
    #[serde(default)]
    pub reported: bool,
}

impl Usage {
    pub fn reported(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
            reported: true,
            ..Default::default()
        }
    }

    pub fn is_reported(&self) -> bool {
        self.reported
            || self.input_tokens > 0
            || self.output_tokens > 0
            || self.cached_input_tokens.is_some()
            || self.cache_write_tokens.is_some()
            || self.reasoning_tokens.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RequestOverhead {
    pub system_prompt_tokens: u64,
    pub tool_schema_tokens: u64,
    pub message_tokens: u64,
    pub estimated_total_input_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RequestUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_output_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_callback_us: Option<u64>,
    pub usage: Usage,
    pub estimated_input_tokens: u64,
    pub estimated_output_tokens: u64,
    pub overhead: RequestOverhead,
    pub cost_pico_usd: Option<u128>,
    pub provider_reported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UsageTotals {
    pub requests: u64,
    pub reported_requests: u64,
    pub unreported_requests: u64,
    pub retries: u64,
    pub compactions: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub cached_input_reported_requests: u64,
    pub cache_write_tokens: u64,
    pub cache_write_reported_requests: u64,
    pub reasoning_tokens: u64,
    pub reasoning_reported_requests: u64,
    pub estimated_input_tokens: u64,
    pub estimated_output_tokens: u64,
    pub cost_pico_usd: u128,
    pub cost_known_requests: u64,
    pub cost_unknown_requests: u64,
}

impl UsageTotals {
    pub fn record_request(&mut self, req: &RequestUsage) {
        self.requests += 1;
        if req.provider_reported {
            self.reported_requests += 1;
            self.input_tokens += req.usage.input_tokens;
            self.output_tokens += req.usage.output_tokens;
            if let Some(c) = req.usage.cached_input_tokens {
                self.cached_input_tokens += c;
                self.cached_input_reported_requests += 1;
            }
            if let Some(cw) = req.usage.cache_write_tokens {
                self.cache_write_tokens += cw;
                self.cache_write_reported_requests += 1;
            }
            if let Some(r) = req.usage.reasoning_tokens {
                self.reasoning_tokens += r;
                self.reasoning_reported_requests += 1;
            }
        } else {
            self.unreported_requests += 1;
            self.estimated_input_tokens += req.estimated_input_tokens;
            self.estimated_output_tokens += req.estimated_output_tokens;
        }
        match req.cost_pico_usd {
            Some(pico) => {
                self.cost_pico_usd += pico;
                self.cost_known_requests += 1;
            }
            None => self.cost_unknown_requests += 1,
        }
    }

    pub fn merge(&mut self, other: &UsageTotals) {
        self.requests += other.requests;
        self.reported_requests += other.reported_requests;
        self.unreported_requests += other.unreported_requests;
        self.retries += other.retries;
        self.compactions += other.compactions;
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.cached_input_reported_requests += other.cached_input_reported_requests;
        self.cache_write_tokens += other.cache_write_tokens;
        self.cache_write_reported_requests += other.cache_write_reported_requests;
        self.reasoning_tokens += other.reasoning_tokens;
        self.reasoning_reported_requests += other.reasoning_reported_requests;
        self.estimated_input_tokens += other.estimated_input_tokens;
        self.estimated_output_tokens += other.estimated_output_tokens;
        self.cost_pico_usd += other.cost_pico_usd;
        self.cost_known_requests += other.cost_known_requests;
        self.cost_unknown_requests += other.cost_unknown_requests;
    }

    pub fn effective_input_tokens(&self) -> u64 {
        self.input_tokens + self.estimated_input_tokens
    }

    pub fn effective_output_tokens(&self) -> u64 {
        self.output_tokens + self.estimated_output_tokens
    }

    pub fn format_cost(&self) -> String {
        if self.requests == 0 {
            return "none (no requests)".into();
        }
        if self.cost_known_requests == 0 {
            return "unavailable (no verified pricing or unreported usage)".into();
        }
        let known = crate::model_catalog::format_usd_pico(self.cost_pico_usd);
        if self.cost_unknown_requests > 0 {
            format!(
                "{known} (+ {} unpriced/unreported req)",
                self.cost_unknown_requests
            )
        } else {
            known
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub system_prompt: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSchema>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub text: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
}

#[derive(Debug)]
pub enum ModelError {
    FormatError(String),
    /// The provider cut the answer at its output limit and nothing usable is left. The tokens were
    /// still billed.
    Truncated {
        message: String,
        usage: Usage,
    },
    Network(String),
    Authentication(String),
    Http {
        status: u16,
        message: String,
    },
    Timeout(String),
    StreamInterrupted(String),
    EmptyScript,
    RateLimited,
    Cancelled,
    Other(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelError::FormatError(msg) | ModelError::Truncated { message: msg, .. } => {
                write!(f, "model format error: {}", msg)
            }
            ModelError::Network(msg) => write!(f, "model network error: {}", msg),
            ModelError::Authentication(msg) => write!(
                f,
                "model authentication failed: {msg}; check selected account or API key"
            ),
            ModelError::Http { status, message } => write!(f, "model HTTP {status}: {message}"),
            ModelError::Timeout(msg) => write!(f, "model request timed out: {msg}"),
            ModelError::StreamInterrupted(msg) => {
                write!(f, "model stream interrupted (not retried): {msg}")
            }
            ModelError::RateLimited => write!(f, "rate limited"),
            ModelError::Cancelled => write!(f, "request cancelled"),
            ModelError::EmptyScript => write!(f, "scripted model has no remaining responses"),
            ModelError::Other(msg) => write!(f, "model error: {}", msg),
        }
    }
}

impl std::error::Error for ModelError {}

impl ModelError {
    pub(crate) fn transport(message: String, timed_out: bool) -> Self {
        if timed_out {
            Self::Timeout(message)
        } else {
            Self::Network(message)
        }
    }

    pub(crate) fn http(status: u16, message: String) -> Self {
        if matches!(status, 401 | 403) {
            Self::Authentication(format!("HTTP {status}: {message}"))
        } else {
            Self::Http { status, message }
        }
    }
}

pub fn validate_tool_arguments(schema: &serde_json::Value, raw_args: &str) -> Result<(), String> {
    let parsed: serde_json::Value =
        serde_json::from_str(raw_args).map_err(|_| "invalid tool arguments JSON".to_owned())?;
    validate_tool_arguments_value(schema, &parsed)
}

pub fn validate_tool_arguments_value(
    schema: &serde_json::Value,
    parsed: &serde_json::Value,
) -> Result<(), String> {
    if schema.get("type").and_then(serde_json::Value::as_str) != Some("object") {
        return Ok(());
    }
    validate_schema_node(schema, parsed, "")
}

fn validate_schema_node(
    schema: &serde_json::Value,
    value: &serde_json::Value,
    path: &str,
) -> Result<(), String> {
    let label = |name: &str| {
        if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path}.{name}")
        }
    };
    if let Some(allowed) = schema.get("enum").and_then(serde_json::Value::as_array) {
        if !allowed.contains(value) {
            let field = if path.is_empty() { "value" } else { path };
            return Err(format!("parameter '{field}' has unsupported enum value"));
        }
    }
    match schema.get("type").and_then(serde_json::Value::as_str) {
        Some("object") => {
            let Some(obj) = value.as_object() else {
                let msg = if path.is_empty() {
                    "tool arguments must be a JSON object".to_owned()
                } else {
                    format!("parameter '{path}' must be an object")
                };
                return Err(msg);
            };
            let required: Vec<&str> = schema
                .get("required")
                .and_then(serde_json::Value::as_array)
                .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).collect())
                .unwrap_or_default();
            for req_key in &required {
                match obj.get(*req_key) {
                    None | Some(serde_json::Value::Null) => {
                        return Err(format!("missing required parameter '{}'", label(req_key)));
                    }
                    Some(_) => {}
                }
            }
            if let Some(props) = schema
                .get("properties")
                .and_then(serde_json::Value::as_object)
            {
                for (key, prop_val) in obj {
                    let Some(prop_schema) = props.get(key) else {
                        continue;
                    };
                    if prop_val.is_null() && !required.contains(&key.as_str()) {
                        continue;
                    }
                    validate_schema_node(prop_schema, prop_val, &label(key))?;
                }
            }
        }
        Some("string") => {
            if !value.is_string() {
                return Err(format!("parameter '{path}' must be a string"));
            }
        }
        Some("boolean") => {
            if !value.is_boolean() {
                return Err(format!("parameter '{path}' must be a boolean"));
            }
        }
        Some("integer") => {
            let Some(n) = value.as_i64() else {
                if value.as_u64().is_none() {
                    return Err(format!("parameter '{path}' must be an integer"));
                }
                return Ok(());
            };
            if let Some(min) = schema.get("minimum").and_then(serde_json::Value::as_i64) {
                if n < min {
                    return Err(format!("parameter '{path}' must be >= {min}"));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(serde_json::Value::as_i64) {
                if n > max {
                    return Err(format!("parameter '{path}' must be <= {max}"));
                }
            }
        }
        Some("number") => {
            let Some(n) = value.as_f64() else {
                return Err(format!("parameter '{path}' must be a number"));
            };
            if let Some(min) = schema.get("minimum").and_then(serde_json::Value::as_f64) {
                if n < min {
                    return Err(format!("parameter '{path}' must be >= {min}"));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(serde_json::Value::as_f64) {
                if n > max {
                    return Err(format!("parameter '{path}' must be <= {max}"));
                }
            }
        }
        Some("array") => {
            let Some(items) = value.as_array() else {
                return Err(format!("parameter '{path}' must be an array"));
            };
            if let Some(item_schema) = schema.get("items") {
                for (idx, item) in items.iter().enumerate() {
                    validate_schema_node(item_schema, item, &format!("{path}[{idx}]"))?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn validate_adapter_tool_call(
    req: &Request,
    id: Option<&str>,
    name: Option<&str>,
    args_value: &serde_json::Value,
    raw_arguments: &str,
    thought_signature: Option<String>,
) -> Result<ToolCall, ModelError> {
    let name = name.ok_or_else(|| ModelError::FormatError("missing tool name".into()))?;
    let schema = req
        .tools
        .iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| ModelError::FormatError("unknown tool name".into()))?;
    let id = id
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ModelError::FormatError("missing tool call id".into()))?;
    if !args_value.is_object() {
        return Err(ModelError::FormatError(
            "tool arguments must be a JSON object".into(),
        ));
    }
    validate_tool_arguments_value(&schema.parameters, args_value).map_err(|err| {
        ModelError::FormatError(format!("invalid tool arguments for '{name}': {err}"))
    })?;
    Ok(ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments: raw_arguments.to_owned(),
        thought_signature,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamChunk<'a> {
    Text(&'a str),
    Reasoning(&'a str),
    ToolArguments {
        name: &'a str,
        argument_bytes: usize,
    },
}

type CancelHook = Box<dyn Fn() + Send + Sync>;

struct CancelInner {
    cancelled: AtomicBool,
    sleep_gate: (Mutex<()>, Condvar),
    hooks: Mutex<Vec<Weak<CancelHook>>>,
}

#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
    deadline: Option<std::time::Instant>,
}

impl Default for CancelInner {
    fn default() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            sleep_gate: (Mutex::new(()), Condvar::new()),
            hooks: Mutex::new(Vec::new()),
        }
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl CancelToken {
    /// Shares user cancellation while bounding only this clone's request lifetime.
    pub(crate) fn until(&self, deadline: std::time::Instant) -> Self {
        Self {
            inner: self.inner.clone(),
            deadline: Some(self.deadline.map_or(deadline, |old| old.min(deadline))),
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        {
            let _guard = self
                .inner
                .sleep_gate
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.inner.sleep_gate.1.notify_all();
        }
        let mut hooks = self.inner.hooks.lock().unwrap_or_else(|e| e.into_inner());
        hooks.retain(|weak| {
            if let Some(cb) = weak.upgrade() {
                cb();
                true
            } else {
                false
            }
        });
    }

    pub fn reset(&self) {
        self.inner.cancelled.store(false, Ordering::SeqCst);
        let mut hooks = self.inner.hooks.lock().unwrap_or_else(|e| e.into_inner());
        hooks.retain(|weak| weak.strong_count() > 0);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
            || self
                .deadline
                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
    }

    pub fn sleep(&self, duration: Duration) -> bool {
        if self.is_cancelled() {
            return true;
        }
        if duration.is_zero() {
            return self.is_cancelled();
        }
        let deadline = std::time::Instant::now().checked_add(duration);
        let deadline = match (deadline, self.deadline) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return true,
        };
        let mut guard = self
            .inner
            .sleep_gate
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            if self.is_cancelled() {
                return true;
            }
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return self.is_cancelled();
            };
            if remaining.is_zero() {
                return self.is_cancelled();
            }
            let (next, _) = self
                .inner
                .sleep_gate
                .1
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
    }

    /// Registers a wakeup callback invoked on `cancel()`. If already cancelled, invokes it immediately.
    pub(crate) fn register_hook(&self, hook: CancelHook) -> Arc<CancelHook> {
        let arc = Arc::new(hook);
        {
            let mut hooks = self.inner.hooks.lock().unwrap_or_else(|e| e.into_inner());
            hooks.retain(|w| w.strong_count() > 0);
            hooks.push(Arc::downgrade(&arc));
        }
        if self.is_cancelled() {
            arc();
        }
        arc
    }
}

pub(crate) struct GateState<T> {
    pub cancelled: bool,
    pub closed: bool,
    pub queue: VecDeque<T>,
}

pub(crate) struct GateSender<T> {
    shared: Arc<(Mutex<GateState<T>>, Condvar)>,
}

impl<T> GateSender<T> {
    pub fn send(&self, item: T) -> bool {
        let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed || guard.cancelled {
            return false;
        }
        guard.queue.push_back(item);
        self.shared.1.notify_all();
        true
    }

    pub fn is_closed(&self) -> bool {
        let guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed || guard.cancelled
    }
}

impl<T> Drop for GateSender<T> {
    fn drop(&mut self) {
        let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        self.shared.1.notify_all();
    }
}

pub(crate) struct GateReceiver<T> {
    shared: Arc<(Mutex<GateState<T>>, Condvar)>,
    _hook: Option<Arc<CancelHook>>,
    deadline: Option<std::time::Instant>,
}

impl<T> GateReceiver<T> {
    pub fn recv(&self) -> Result<Option<T>, ModelError> {
        let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if guard.cancelled
                || self
                    .deadline
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline)
            {
                return Err(ModelError::Cancelled);
            }
            if let Some(item) = guard.queue.pop_front() {
                return Ok(Some(item));
            }
            if guard.closed {
                return Ok(None);
            }
            guard = if let Some(deadline) = self.deadline {
                self.shared
                    .1
                    .wait_timeout(
                        guard,
                        deadline.saturating_duration_since(std::time::Instant::now()),
                    )
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            } else {
                self.shared.1.wait(guard).unwrap_or_else(|e| e.into_inner())
            };
        }
    }
}

impl<T> Drop for GateReceiver<T> {
    fn drop(&mut self) {
        let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        self.shared.1.notify_all();
    }
}

pub(crate) fn cancel_channel<T: Send + 'static>(
    cancel: Option<&CancelToken>,
) -> (GateSender<T>, GateReceiver<T>) {
    let shared = Arc::new((
        Mutex::new(GateState {
            cancelled: cancel.is_some_and(CancelToken::is_cancelled),
            closed: false,
            queue: VecDeque::new(),
        }),
        Condvar::new(),
    ));
    let hook = cancel.map(|token| {
        let weak = Arc::downgrade(&shared);
        token.register_hook(Box::new(move || {
            if let Some(gate) = weak.upgrade() {
                let mut guard = gate.0.lock().unwrap_or_else(|e| e.into_inner());
                guard.cancelled = true;
                gate.1.notify_all();
            }
        }))
    });
    (
        GateSender {
            shared: Arc::clone(&shared),
        },
        GateReceiver {
            shared,
            _hook: hook,
            deadline: cancel.and_then(|token| token.deadline),
        },
    )
}

pub trait Model: Send + Sync {
    fn redact_sensitive(&self, text: &str) -> String {
        text.to_string()
    }
    fn complete(&self, req: &Request) -> Result<Response, ModelError>;
    fn complete_cancellable(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
    ) -> Result<Response, ModelError> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(ModelError::Cancelled);
        }
        self.complete(req)
    }
    /// Incremental completion. `on_delta` receives redacted text fragments whose
    /// concatenation equals `redact_sensitive` of the returned `Response.text`.
    /// The response body stays raw; the agent loop redacts it after the call.
    /// Backends that do not stream ignore `on_delta` and call `complete`.
    fn complete_stream(
        &self,
        req: &Request,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<Response, ModelError> {
        let _ = on_delta;
        self.complete(req)
    }
    fn complete_stream_cancellable(
        &self,
        req: &Request,
        cancel: Option<&CancelToken>,
        on_chunk: &mut dyn FnMut(StreamChunk<'_>),
    ) -> Result<Response, ModelError> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(ModelError::Cancelled);
        }
        self.complete_stream(req, &mut |delta| on_chunk(StreamChunk::Text(delta)))
    }
    fn list_models(&self) -> Result<Vec<String>, ModelError> {
        Err(ModelError::Other(
            "this backend cannot list models; type an id instead".into(),
        ))
    }
    /// Catalog rows with metadata the backend reports. Default: ids without metadata.
    fn list_model_entries(&self) -> Result<Vec<crate::model_catalog::ModelEntry>, ModelError> {
        self.list_models().map(|ids| {
            ids.into_iter()
                .map(crate::model_catalog::ModelEntry::new)
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_multimodal_supported_respects_cached_catalog_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let provider = crate::config::ProviderConfig {
            kind: crate::config::ProviderKind::OpenaiCompat,
            base_url: "http://127.0.0.1:9999/v1".into(),
            api_key_env: String::new(),
            connector: Some("custom-gw".into()),
            model: "cached-text-only".into(),
            context_window: 0,
            max_rpm: None,
            extra_body: Default::default(),
            pricing: None,
            capabilities: None,
        };
        let mut entry = crate::model_catalog::ModelEntry::new("cached-text-only");
        entry.capabilities.multimodal = crate::model_catalog::SupportState::Unsupported;
        crate::model_catalog::save(dir.path(), &provider, vec![entry]).unwrap();

        let req = Request {
            system_prompt: String::new(),
            messages: vec![Message::user_with_images(
                "describe",
                vec![ImageAttachment {
                    media_type: "image/png".into(),
                    data: "AQID".into(),
                    label: None,
                }],
            )],
            tools: Vec::new(),
        };
        let err = ensure_multimodal_supported_in(&provider, &req, Some(dir.path()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not support image attachments"), "{err}");
    }
}
