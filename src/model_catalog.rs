//! Model metadata: context window, output ceiling, and chat capability.
//!
//! Shape follows T3 Code's bundled `model-manifest.json` plus cached remote copy
//! (`apps/server/src/provider/ModelManifest.ts`): explicit configuration wins, provider
//! catalog data ranks next, a small built-in table covers models whose published limits are
//! stable, and an unknown model falls back to a conservative 128k window rather than a
//! guess that would trigger compaction on every step (DEVCODE-RES-015).
//!
//! The provider cache is a local file with `version`, `updated_at`, and a provider key;
//! a different provider or an age past the TTL invalidates it.

use crate::config::ProviderConfig;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Conservative window when neither configuration nor metadata names one.
/// T3 Code uses the same fallback (docs/user/portable-handoffs.md).
pub const DEFAULT_CONTEXT_WINDOW: u64 = 128_000;

/// Preset default written by releases before P11. It is treated as "unknown, ask the
/// catalog" when the model is known, so an upgrade does not pin every model to 32k.
pub const LEGACY_PRESET_WINDOW: u64 = 32_000;

/// Output reserve when the catalog has no maximum.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u64 = 16_384;

pub const CATALOG_VERSION: u32 = 1;
pub const CATALOG_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Where a resolved context window came from. Shown by `/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSource {
    Config,
    ProviderCatalog,
    Builtin,
    Default,
}

impl WindowSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::ProviderCatalog => "provider catalog",
            Self::Builtin => "built-in catalog",
            Self::Default => "default fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Verified USD microdollars per 1,000,000 uncached input tokens.
    pub input_micros_per_million: u64,
    /// Verified USD microdollars per 1,000,000 cached input tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_micros_per_million: Option<u64>,
    /// Verified USD microdollars per 1,000,000 cache-write tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_micros_per_million: Option<u64>,
    /// Verified USD microdollars per 1,000,000 output tokens.
    pub output_micros_per_million: u64,
    /// Verified pricing source label (`"config"`, `"catalog"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ModelPricing {
    /// Exact cost in picodollars (`1 USD = 1_000_000_000_000` pico-USD).
    /// Returns `None` if usage was not provider-reported so missing metrics never show as `$0`.
    pub fn cost_pico_usd(&self, usage: &crate::agent::Usage) -> Option<u128> {
        if !usage.is_reported() {
            return None;
        }
        let cached = usage
            .cached_input_tokens
            .unwrap_or(0)
            .min(usage.input_tokens);
        let remaining = usage.input_tokens.saturating_sub(cached);
        let cache_write = usage.cache_write_tokens.unwrap_or(0).min(remaining);
        let uncached = remaining.saturating_sub(cache_write);

        let cached_rate = self
            .cached_input_micros_per_million
            .unwrap_or(self.input_micros_per_million);
        let cache_write_rate = self
            .cache_write_micros_per_million
            .unwrap_or(self.input_micros_per_million);

        let total = (uncached as u128) * (self.input_micros_per_million as u128)
            + (cached as u128) * (cached_rate as u128)
            + (cache_write as u128) * (cache_write_rate as u128)
            + (usage.output_tokens as u128) * (self.output_micros_per_million as u128);
        Some(total)
    }

    pub fn from_per_token_usd_strs(
        prompt: Option<&str>,
        cached: Option<&str>,
        cache_write: Option<&str>,
        completion: Option<&str>,
        source: &str,
    ) -> Option<Self> {
        let parse_micros = |raw: &str| -> Option<u64> {
            let v: f64 = raw.trim().parse().ok()?;
            if !v.is_finite() || v < 0.0 {
                return None;
            }
            Some((v * 1_000_000_000_000.0).round() as u64)
        };
        let input = parse_micros(prompt?)?;
        let output = parse_micros(completion?)?;
        if input == 0 && output == 0 {
            return None;
        }
        Some(Self {
            input_micros_per_million: input,
            cached_input_micros_per_million: cached.and_then(parse_micros),
            cache_write_micros_per_million: cache_write.and_then(parse_micros),
            output_micros_per_million: output,
            source: Some(source.to_owned()),
        })
    }
}

pub fn format_usd_pico(pico: u128) -> String {
    // 1 USD = 1_000_000_000_000 picos; 1/10000 USD = 100_000_000 picos.
    let units = (pico + 50_000_000) / 100_000_000;
    let whole = units / 10_000;
    let frac = units % 10_000;
    format!("${whole}.{frac:04}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SupportState {
    Supported,
    Unsupported,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelCapabilities {
    #[serde(default)]
    pub chat: SupportState,
    #[serde(default)]
    pub tools: SupportState,
    #[serde(default)]
    pub streaming: SupportState,
    #[serde(default)]
    pub reasoning: SupportState,
    #[serde(default)]
    pub multimodal: SupportState,
}

impl ModelCapabilities {
    pub fn is_all_unknown(&self) -> bool {
        *self == Self::default()
    }

    /// Merges `self` (higher priority) over `fallback`: `Unknown` fields defer to `fallback`.
    pub fn merge(self, fallback: Self) -> Self {
        let pick = |a: SupportState, b: SupportState| match a {
            SupportState::Unknown => b,
            other => other,
        };
        Self {
            chat: pick(self.chat, fallback.chat),
            tools: pick(self.tools, fallback.tools),
            streaming: pick(self.streaming, fallback.streaming),
            reasoning: pick(self.reasoning, fallback.reasoning),
            multimodal: pick(self.multimodal, fallback.multimodal),
        }
    }
}

/// One model row. Absent fields mean the provider did not report them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricing>,
    #[serde(default, skip_serializing_if = "ModelCapabilities::is_all_unknown")]
    pub capabilities: ModelCapabilities,
}

impl ModelEntry {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            context_window: None,
            max_output_tokens: None,
            pricing: None,
            capabilities: ModelCapabilities::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModel {
    pub context_window: u64,
    pub max_output_tokens: u64,
    pub window_source: WindowSource,
    pub pricing: Option<ModelPricing>,
    pub capabilities: ModelCapabilities,
}

/// Local provider catalog cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogCache {
    pub version: u32,
    /// Unix seconds when the provider catalog was fetched.
    pub updated_at: u64,
    /// `connector|base_url`; a provider switch invalidates the cache.
    pub provider: String,
    pub entries: Vec<ModelEntry>,
}

impl CatalogCache {
    pub fn entry(&self, id: &str) -> Option<&ModelEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

pub fn provider_key(provider: &ProviderConfig) -> String {
    let connector = provider.connector.as_deref().unwrap_or("");
    let base = provider.base_url.trim_end_matches('/');
    format!("{connector}|{base}")
}

pub fn cache_path(dir: &Path) -> PathBuf {
    dir.join("model-catalog.json")
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Loads the cache when it matches `provider` and has not expired at `now`.
pub fn load_at(dir: &Path, provider: &ProviderConfig, now: u64) -> Option<CatalogCache> {
    let data = std::fs::read(cache_path(dir)).ok()?;
    let cache: CatalogCache = serde_json::from_slice(&data).ok()?;
    if cache.version != CATALOG_VERSION || cache.provider != provider_key(provider) {
        return None;
    }
    let fresh = cache.updated_at <= now && now - cache.updated_at <= CATALOG_TTL_SECS;
    fresh.then_some(cache)
}

pub fn load(dir: &Path, provider: &ProviderConfig) -> Option<CatalogCache> {
    load_at(dir, provider, now_secs())
}

/// Loads any cached catalog matching `provider` even past TTL (used during provider outages).
pub fn load_stale_fallback(dir: &Path, provider: &ProviderConfig) -> Option<CatalogCache> {
    let data = std::fs::read(cache_path(dir)).ok()?;
    let cache: CatalogCache = serde_json::from_slice(&data).ok()?;
    if cache.version == CATALOG_VERSION && cache.provider == provider_key(provider) {
        Some(cache)
    } else {
        None
    }
}

/// Writes the cache atomically. Best effort: a read-only home must not fail a model picker.
pub fn save(
    dir: &Path,
    provider: &ProviderConfig,
    entries: Vec<ModelEntry>,
) -> std::io::Result<()> {
    save_at(dir, provider, entries, now_secs())
}

pub fn save_at(
    dir: &Path,
    provider: &ProviderConfig,
    entries: Vec<ModelEntry>,
    now: u64,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let cache = CatalogCache {
        version: CATALOG_VERSION,
        updated_at: now,
        provider: provider_key(provider),
        entries,
    };
    let text = serde_json::to_string_pretty(&cache).map_err(std::io::Error::other)?;
    let path = cache_path(dir);
    let temp = dir.join(format!(".model-catalog-{}-{now}.tmp", std::process::id()));
    let result = (|| {
        std::fs::write(&temp, format!("{text}\n"))?;
        std::fs::rename(&temp, &path)?;
        std::fs::File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Resolves the window and capabilities for the provider's current model, loading cached
/// `/models` metadata from the active config directory when available.
pub fn resolve_cached(provider: &ProviderConfig) -> ResolvedModel {
    let cached = crate::credentials::config_dir()
        .ok()
        .and_then(|dir| load(&dir, provider));
    resolve(provider, cached.as_ref())
}

/// Resolves the window and output ceiling for the provider's current model.
pub fn resolve(provider: &ProviderConfig, cached: Option<&CatalogCache>) -> ResolvedModel {
    let ids = model_candidates(&provider.model);
    let cached_entry = cached.and_then(|cache| {
        ids.iter()
            .find_map(|id| cache.entries.iter().find(|entry| entry.id == *id))
    });
    let builtin_entry = ids.iter().find_map(|id| builtin_entry(id));

    let configured = provider.context_window;
    // An explicit non-zero value wins. The legacy preset default (32000) is overridden when
    // model metadata is known, but kept for unknown models (ARCH §7.1.1).
    let explicit = configured != 0 && configured != LEGACY_PRESET_WINDOW;
    let (context_window, window_source) = if explicit {
        (configured, WindowSource::Config)
    } else if let Some(window) = cached_entry.and_then(|entry| entry.context_window) {
        (window, WindowSource::ProviderCatalog)
    } else if let Some(window) = builtin_entry
        .as_ref()
        .and_then(|entry| entry.context_window)
    {
        (window, WindowSource::Builtin)
    } else if configured != 0 {
        (configured, WindowSource::Config)
    } else {
        (DEFAULT_CONTEXT_WINDOW, WindowSource::Default)
    };

    let max_output_tokens = cached_entry
        .and_then(|entry| entry.max_output_tokens)
        .or_else(|| {
            builtin_entry
                .as_ref()
                .and_then(|entry| entry.max_output_tokens)
        })
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);

    let pricing = provider
        .pricing
        .clone()
        .or_else(|| cached_entry.and_then(|entry| entry.pricing.clone()))
        .or_else(|| {
            builtin_entry
                .as_ref()
                .and_then(|entry| entry.pricing.clone())
        });

    let capabilities = provider
        .capabilities
        .unwrap_or_default()
        .merge(
            cached_entry
                .map(|entry| entry.capabilities)
                .unwrap_or_default(),
        )
        .merge(
            builtin_entry
                .as_ref()
                .map(|entry| entry.capabilities)
                .unwrap_or_default(),
        );

    ResolvedModel {
        context_window,
        max_output_tokens,
        window_source,
        pricing,
        capabilities,
    }
}

/// Ids to try, most specific first: the id as written, then without a `provider/` prefix.
fn model_candidates(model: &str) -> Vec<String> {
    let model = model.trim().to_ascii_lowercase();
    let mut ids = vec![model.clone()];
    if let Some((_, tail)) = model.rsplit_once('/') {
        if !tail.is_empty() {
            ids.push(tail.to_owned());
        }
    }
    ids
}

/// Published limits for model families with stable documentation. Kept small on purpose:
/// a wrong entry is worse than the conservative fallback.
pub fn builtin_entry(id: &str) -> Option<ModelEntry> {
    let id = id.to_ascii_lowercase();
    let (context_window, max_output_tokens, capabilities) = if id.contains("gemini-3")
        || id.contains("gemini-2.5")
    {
        (
            1_048_576,
            65_536,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Supported,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.contains("gemini-2.0") {
        (
            1_048_576,
            65_536,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unsupported,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.contains("claude-") && !id.contains("claude-instant") && !id.contains("claude-2") {
        let reasoning = if crate::config::claude_supports_thinking(&id) {
            SupportState::Supported
        } else {
            SupportState::Unsupported
        };
        (
            200_000,
            32_000,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.contains("gpt-5") {
        (
            400_000,
            128_000,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Supported,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.contains("gpt-4.1") {
        (
            1_047_576,
            32_768,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unsupported,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.contains("gpt-4o")
        || id.contains("gpt-4-turbo")
        || id.ends_with("gpt-4")
        || id.contains("/gpt-4")
    {
        (
            128_000,
            16_384,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unsupported,
                multimodal: SupportState::Supported,
            },
        )
    } else if id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("o4")
        || id.contains("/o1")
        || id.contains("/o3")
        || id.contains("/o4")
    {
        (
            200_000,
            100_000,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Supported,
                multimodal: SupportState::Unknown,
            },
        )
    } else if id.contains("deepseek-reasoner") || id.contains("deepseek-r1") {
        (
            64_000,
            8_192,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Supported,
                multimodal: SupportState::Unsupported,
            },
        )
    } else if id.contains("deepseek") {
        (
            128_000,
            8_192,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unsupported,
                multimodal: SupportState::Unsupported,
            },
        )
    } else if id.contains("qwen") {
        (
            131_072,
            8_192,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unknown,
                multimodal: SupportState::Unknown,
            },
        )
    } else if id.contains("llama") {
        (
            128_000,
            4_096,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unsupported,
                multimodal: SupportState::Unknown,
            },
        )
    } else if id.contains("mistral") || id.contains("magistral") || id.contains("mixtral") {
        (
            128_000,
            8_192,
            ModelCapabilities {
                chat: SupportState::Supported,
                tools: SupportState::Supported,
                streaming: SupportState::Supported,
                reasoning: SupportState::Unknown,
                multimodal: SupportState::Unknown,
            },
        )
    } else {
        return None;
    };
    Some(ModelEntry {
        id,
        context_window: Some(context_window),
        max_output_tokens: Some(max_output_tokens),
        pricing: None,
        capabilities,
    })
}

/// Non-chat catalog rows a model picker should hide. Typed ids still work via `/model <id>`.
pub fn is_chat_model(id: &str) -> bool {
    const NON_CHAT: [&str; 14] = [
        "embed",
        "rerank",
        "guard",
        "detector",
        "tts",
        "whisper",
        "safety",
        "moderation",
        "transcri",
        "speech",
        "ocr",
        "diffusion",
        "stable-diffusion",
        "clip",
    ];
    let id = id.to_ascii_lowercase();
    // `bge`/`e5` are embedding families, but only as a leading token.
    let leading_embedding =
        id.starts_with("bge-") || id.starts_with("bge/") || id.starts_with("e5-");
    !leading_embedding && !NON_CHAT.iter().any(|needle| id.contains(needle))
}

pub fn chat_models(entries: Vec<ModelEntry>) -> Vec<ModelEntry> {
    entries
        .into_iter()
        .filter(|entry| {
            entry.capabilities.chat != SupportState::Unsupported && is_chat_model(&entry.id)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{provider_from_preset, ProviderKind};

    fn provider(model: &str, window: u64) -> ProviderConfig {
        ProviderConfig {
            kind: ProviderKind::OpenaiCompat,
            base_url: "https://example.test/v1".into(),
            api_key_env: String::new(),
            connector: Some("test".into()),
            model: model.into(),
            context_window: window,
            max_rpm: None,
            extra_body: Default::default(),
            pricing: None,
            capabilities: None,
        }
    }

    #[test]
    fn known_model_beats_legacy_preset_window() {
        let p = provider("gemini-3-flash-preview", LEGACY_PRESET_WINDOW);
        let resolved = resolve(&p, None);
        assert_eq!(resolved.context_window, 1_048_576);
        assert_eq!(resolved.window_source, WindowSource::Builtin);
        assert!(!crate::discipline::compaction::should_compact(
            10_000,
            resolved.context_window
        ));
    }

    #[test]
    fn explicit_config_window_wins() {
        let p = provider("gemini-3-flash-preview", 123_456);
        let resolved = resolve(&p, None);
        assert_eq!(resolved.context_window, 123_456);
        assert_eq!(resolved.window_source, WindowSource::Config);
    }

    #[test]
    fn unknown_model_without_config_uses_conservative_default() {
        let p = provider("nvidia/nemotron-3.5-super-vl-120b-a12b", 0);
        let resolved = resolve(&p, None);
        assert_eq!(resolved.context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(resolved.window_source, WindowSource::Default);
    }

    #[test]
    fn unknown_model_with_legacy_window_keeps_it() {
        let p = provider(
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
            LEGACY_PRESET_WINDOW,
        );
        let resolved = resolve(&p, None);
        assert_eq!(resolved.context_window, LEGACY_PRESET_WINDOW);
        assert_eq!(resolved.window_source, WindowSource::Config);
    }

    #[test]
    fn provider_catalog_beats_builtin_and_legacy_window() {
        let p = provider(
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
            LEGACY_PRESET_WINDOW,
        );
        let cache = CatalogCache {
            version: CATALOG_VERSION,
            updated_at: 100,
            provider: provider_key(&p),
            entries: vec![ModelEntry {
                id: p.model.clone(),
                context_window: Some(131_072),
                max_output_tokens: Some(8_192),
                pricing: None,
                capabilities: Default::default(),
            }],
        };
        let resolved = resolve(&p, Some(&cache));
        assert_eq!(resolved.context_window, 131_072);
        assert_eq!(resolved.max_output_tokens, 8_192);
        assert_eq!(resolved.window_source, WindowSource::ProviderCatalog);
    }

    #[test]
    fn catalog_cache_expires_and_invalidates_on_provider_change() {
        let dir = tempfile::tempdir().unwrap();
        let p = provider("m", 0);
        save_at(
            dir.path(),
            &p,
            vec![ModelEntry {
                id: "m".into(),
                context_window: Some(99_000),
                max_output_tokens: None,
                pricing: None,
                capabilities: Default::default(),
            }],
            1_000,
        )
        .unwrap();
        assert!(load_at(dir.path(), &p, 1_000 + CATALOG_TTL_SECS).is_some());
        assert!(load_at(dir.path(), &p, 1_000 + CATALOG_TTL_SECS + 1).is_none());

        let mut other = p.clone();
        other.base_url = "https://other.test/v1".into();
        assert!(load_at(dir.path(), &other, 1_000).is_none());
    }

    #[test]
    fn preset_no_longer_stamps_32k() {
        let p = provider_from_preset("gemini").unwrap();
        assert_eq!(p.context_window, 0, "presets defer to the catalog");
    }

    #[test]
    fn non_chat_rows_are_hidden_but_chat_and_vision_rows_are_kept() {
        for id in [
            "nvidia/embed-qa-4",
            "nvidia/rerank-qa-mistral-4b",
            "nvidia/ai-safety-guard",
            "openai/whisper-large-v3",
            "bge-large-en",
            "e5-mistral-7b",
        ] {
            assert!(!is_chat_model(id), "{id}");
        }
        for id in [
            "nvidia/nemotron-3.5-super-vl-120b-a12b",
            "gemini-3-flash-preview",
            "claude-sonnet-4-20250514",
            "qwen/qwen3-235b",
            "gpt-4o",
        ] {
            assert!(is_chat_model(id), "{id}");
        }
    }
}
