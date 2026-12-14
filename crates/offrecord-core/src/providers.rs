//! Catalog of AI providers, automatic selection, and failover order.
//!
//! - **Auto** (no provider configured): the best provider the user has a key
//!   for, then the others as fallbacks.
//! - **Explicit** provider (and optionally model): that provider first, then
//!   the other providers with keys as fallbacks.
//!
//! With fallback turned off only the first of them is used, in Auto too: the
//! recording then goes to one company and no other.
//!
//! Every provider works on its own: with only an OpenAI, xAI or OpenRouter
//! key, that provider does both transcription and notes. Anthropic, Gemini
//! and local models only write notes.

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmApi {
    /// Anthropic Messages API.
    Anthropic,
    /// OpenAI-compatible Chat Completions.
    OpenAiCompatible,
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderSpec {
    pub id: &'static str,
    pub name: &'static str,
    /// Speech-to-text models; the first is the default.
    pub stt_models: &'static [&'static str],
    /// Approximate speech-to-text price per hour of audio (USD), for estimates.
    pub stt_usd_per_hour: Option<f64>,
    /// Models for notes; the first is the default.
    pub llm_models: &'static [&'static str],
    pub llm_api: Option<LlmApi>,
    pub base_url: &'static str,
    /// Local servers need no key.
    pub needs_key: bool,
    /// Where to get a key.
    pub key_url: &'static str,
}

impl ProviderSpec {
    pub fn stt_default(&self) -> Option<&'static str> {
        self.stt_models.first().copied()
    }

    pub fn llm_default(&self) -> Option<&'static str> {
        self.llm_models.first().copied()
    }
}

impl PartialEq for ProviderSpec {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ProviderSpec {}

pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        id: "xai",
        name: "xAI (Grok)",
        stt_models: &["grok-voice-transcribe-2.0"],
        stt_usd_per_hour: Some(0.10),
        llm_models: &["grok-4.7"],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://api.x.ai/v1",
        needs_key: true,
        key_url: "https://console.x.ai/team/default/api-keys",
    },
    ProviderSpec {
        id: "openai",
        name: "OpenAI",
        stt_models: &["gpt-transcribe"],
        stt_usd_per_hour: Some(0.27),
        llm_models: &["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6-luna"],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://api.openai.com/v1",
        needs_key: true,
        key_url: "https://platform.openai.com/api-keys",
    },
    ProviderSpec {
        id: "anthropic",
        name: "Anthropic (Claude)",
        stt_models: &[],
        stt_usd_per_hour: None,
        // Sonnet first: notes and names from the video at half of Opus's
        // price. Whoever wants Opus chooses it in Settings.
        llm_models: &[
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "claude-fable-5-2",
        ],
        llm_api: Some(LlmApi::Anthropic),
        base_url: "https://api.anthropic.com/v1",
        needs_key: true,
        key_url: "https://platform.claude.com/settings/keys",
    },
    ProviderSpec {
        id: "gemini",
        name: "Google Gemini",
        stt_models: &[],
        stt_usd_per_hour: None,
        llm_models: &[
            "gemini-3.8-flash",
            "gemini-3.6-flash",
            "gemini-3.5-flash-lite",
        ],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        needs_key: true,
        key_url: "https://aistudio.google.com/apikey",
    },
    ProviderSpec {
        id: "openrouter",
        name: "OpenRouter",
        // Fast, labels speakers, 90+ languages. Deepgram Nova-3 returned one
        // speaker for two clearly different voices through OpenRouter, and
        // NVIDIA Nemotron diarizes on only one of its endpoints.
        stt_models: &["elevenlabs/scribe-v2"],
        // Scribe v2's price; the others are within a few cents per hour.
        stt_usd_per_hour: Some(0.22),
        llm_models: &["openrouter/auto"],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://openrouter.ai/api/v1",
        needs_key: true,
        key_url: "https://openrouter.ai/settings/keys",
    },
    ProviderSpec {
        id: "ollama",
        name: "Ollama (local)",
        stt_models: &[],
        stt_usd_per_hour: None,
        llm_models: &["llama3.3"],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "http://127.0.0.1:11434/v1",
        needs_key: false,
        key_url: "",
    },
    ProviderSpec {
        id: "lmstudio",
        name: "LM Studio (local)",
        stt_models: &[],
        stt_usd_per_hour: None,
        llm_models: &[],
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "http://127.0.0.1:1234/v1",
        needs_key: false,
        key_url: "",
    },
];

/// Auto order for transcription (best first). OpenRouter runs ElevenLabs
/// Scribe v2, which has the fewest errors of the three when words and speakers
/// count together; docs/ARCHITECTURE.md ("Choosing providers") has the numbers.
pub const STT_ORDER: &[&str] = &["openrouter", "xai", "openai"];
/// Auto order for notes (best first). Local servers are used only when chosen.
pub const LLM_ORDER: &[&str] = &["anthropic", "openai", "xai", "gemini", "openrouter"];

pub fn spec(id: &str) -> Option<&'static ProviderSpec> {
    PROVIDERS.iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("unknown provider `{0}`")]
    Unknown(String),
    #[error(
        "{0} does not transcribe audio; add an xAI, OpenAI or OpenRouter key for transcription"
    )]
    NoStt(String),
    #[error("{0} has no language model for notes")]
    NoLlm(String),
    #[error("no API key for {0}")]
    MissingKey(String),
    #[error("choose a model for {0}")]
    NoModel(String),
    #[error("add an xAI, OpenAI or OpenRouter API key to transcribe meetings")]
    NoSttProvider,
    #[error(
        "add an API key for notes (Anthropic, OpenAI, xAI, Gemini or OpenRouter) or set up a local model"
    )]
    NoLlmProvider,
}

/// A provider + model to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub provider: &'static ProviderSpec,
    pub model: String,
    pub base_url: String,
}

/// Base URL for a provider: the user's custom endpoint or the default.
fn endpoint(cfg: &Config, p: &ProviderSpec) -> String {
    cfg.endpoints
        .get(p.id)
        .cloned()
        .unwrap_or_else(|| p.base_url.to_string())
}

/// Transcription models their service shut down or is about to (OpenAI's on
/// 2027-02-26). Servers of the user's own go on running models by the same
/// names, so this is about the service's own address only.
fn is_retired_stt(provider: &str, model: &str) -> bool {
    provider == "openai"
        && (model == "whisper-1" || (model.starts_with("gpt-4o-") && model.contains("transcribe")))
}

/// Whether an address is the provider's own service (OpenAI also has regional
/// ones, such as `eu.api.openai.com`) and not a server of the user's.
fn is_own_service(p: &ProviderSpec, address: &str) -> bool {
    let host = |url: &str| {
        let url = reqwest::Url::parse(url).ok()?;
        url.host_str().map(str::to_string)
    };
    match (host(address), host(p.base_url)) {
        (Some(host), Some(own)) => host == own || host.ends_with(&format!(".{own}")),
        _ => false,
    }
}

/// Forgets a retired transcription model the user once chose, so Settings
/// shows the model that is really used. Returns whether the config changed.
pub fn forget_retired_models(cfg: &mut Config) -> bool {
    let t = &cfg.transcription;
    let retired = t.provider.as_deref().and_then(spec).is_some_and(|p| {
        let url = t.base_url.clone().unwrap_or_else(|| endpoint(cfg, p));
        t.model.as_deref().is_some_and(|m| is_retired_stt(p.id, m)) && is_own_service(p, &url)
    });
    if retired {
        cfg.transcription.model = None;
    }
    retired
}

fn usable(p: &ProviderSpec, has_key: &dyn Fn(&str) -> bool) -> bool {
    !p.needs_key || has_key(p.id)
}

/// Transcription providers to try, in order.
pub fn stt_candidates(
    cfg: &Config,
    has_key: &dyn Fn(&str) -> bool,
) -> Result<Vec<Resolved>, ResolveError> {
    let t = &cfg.transcription;
    let mut out = Vec::new();
    if let Some(id) = &t.provider {
        let p = spec(id).ok_or_else(|| ResolveError::Unknown(id.clone()))?;
        if p.stt_models.is_empty() {
            return Err(ResolveError::NoStt(p.name.into()));
        }
        if !usable(p, has_key) {
            return Err(ResolveError::MissingKey(p.name.into()));
        }
        let base_url = t.base_url.clone().unwrap_or_else(|| endpoint(cfg, p));
        let model = t
            .model
            .clone()
            .filter(|m| !is_retired_stt(p.id, m) || !is_own_service(p, &base_url))
            .unwrap_or_else(|| p.stt_default().unwrap_or_default().to_string());
        out.push(Resolved {
            provider: p,
            model,
            base_url,
        });
    }
    for p in STT_ORDER.iter().filter_map(|id| spec(id)) {
        if usable(p, has_key) && !out.iter().any(|r| r.provider == p) {
            out.push(Resolved {
                provider: p,
                model: p.stt_default().unwrap_or_default().to_string(),
                base_url: endpoint(cfg, p),
            });
        }
    }
    if out.is_empty() {
        return Err(ResolveError::NoSttProvider);
    }
    if !t.fallback {
        out.truncate(1);
    }
    Ok(out)
}

/// Notes providers to try, in order.
pub fn llm_candidates(
    cfg: &Config,
    has_key: &dyn Fn(&str) -> bool,
) -> Result<Vec<Resolved>, ResolveError> {
    let s = &cfg.summary;
    let mut out = Vec::new();
    if let Some(id) = &s.provider {
        let p = spec(id).ok_or_else(|| ResolveError::Unknown(id.clone()))?;
        if p.llm_api.is_none() {
            return Err(ResolveError::NoLlm(p.name.into()));
        }
        if !usable(p, has_key) {
            return Err(ResolveError::MissingKey(p.name.into()));
        }
        let model = s
            .model
            .clone()
            .or_else(|| p.llm_default().map(String::from))
            .ok_or_else(|| ResolveError::NoModel(p.name.into()))?;
        out.push(Resolved {
            provider: p,
            model,
            base_url: s.base_url.clone().unwrap_or_else(|| endpoint(cfg, p)),
        });
    }
    for p in LLM_ORDER.iter().filter_map(|id| spec(id)) {
        if usable(p, has_key) && !out.iter().any(|r| r.provider == p) {
            out.push(Resolved {
                provider: p,
                model: p.llm_default().unwrap_or_default().to_string(),
                base_url: endpoint(cfg, p),
            });
        }
    }
    if out.is_empty() {
        return Err(ResolveError::NoLlmProvider);
    }
    if !s.fallback {
        out.truncate(1);
    }
    Ok(out)
}

/// The provider that will be tried first for transcription.
pub fn resolve_stt(cfg: &Config, has_key: &dyn Fn(&str) -> bool) -> Result<Resolved, ResolveError> {
    stt_candidates(cfg, has_key).map(|mut v| v.remove(0))
}

/// The provider that will be tried first for notes.
pub fn resolve_llm(cfg: &Config, has_key: &dyn Fn(&str) -> bool) -> Result<Resolved, ResolveError> {
    llm_candidates(cfg, has_key).map(|mut v| v.remove(0))
}

/// Whether an HTTP status means "try another provider" for notes: bad or
/// missing key, no balance/quota, rate limits that outlived retries, outages.
/// Transcription hands over on any status (`SttError::should_failover`).
pub fn is_failover_status(status: u16) -> bool {
    matches!(status, 401 | 402 | 403 | 404 | 408 | 429) || status >= 500
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |id| list.contains(&id)
    }

    fn ids(v: &[Resolved]) -> Vec<&str> {
        v.iter().map(|r| r.provider.id).collect()
    }

    #[test]
    fn single_openai_key_does_everything() {
        let cfg = Config::default();
        let has = keys(&["openai"]);
        assert_eq!(resolve_stt(&cfg, &has).unwrap().provider.id, "openai");
        assert_eq!(resolve_llm(&cfg, &has).unwrap().provider.id, "openai");
    }

    #[test]
    fn single_xai_key_does_everything() {
        let cfg = Config::default();
        let has = keys(&["xai"]);
        assert_eq!(resolve_stt(&cfg, &has).unwrap().provider.id, "xai");
        let llm = resolve_llm(&cfg, &has).unwrap();
        assert_eq!(llm.provider.id, "xai");
        assert_eq!(llm.base_url, "https://api.x.ai/v1");
    }

    #[test]
    fn anthropic_alone_writes_notes_but_cannot_transcribe() {
        let cfg = Config::default();
        let has = keys(&["anthropic"]);
        assert_eq!(resolve_stt(&cfg, &has), Err(ResolveError::NoSttProvider));
        assert_eq!(resolve_llm(&cfg, &has).unwrap().model, "claude-sonnet-5-5");
        // Opus is a choice.
        let mut cfg = cfg;
        cfg.summary.provider = Some("anthropic".into());
        cfg.summary.model = Some("claude-opus-5-5".into());
        assert_eq!(resolve_llm(&cfg, &has).unwrap().model, "claude-opus-5-5");
    }

    #[test]
    fn auto_picks_the_best_and_keeps_the_rest_as_fallbacks() {
        let cfg = Config::default();
        let has = keys(&["openai", "xai", "anthropic", "openrouter"]);
        let stt = stt_candidates(&cfg, &has).unwrap();
        assert_eq!(ids(&stt), ["openrouter", "xai", "openai"]);
        assert_eq!(stt[0].model, "elevenlabs/scribe-v2");
        assert_eq!(
            ids(&llm_candidates(&cfg, &has).unwrap()),
            ["anthropic", "openai", "xai", "openrouter"]
        );
    }

    #[test]
    fn auto_without_fallback_uses_only_the_best() {
        let mut cfg = Config::default();
        cfg.transcription.fallback = false;
        cfg.summary.fallback = false;
        let has = keys(&["openai", "xai", "anthropic", "openrouter"]);
        assert_eq!(ids(&stt_candidates(&cfg, &has).unwrap()), ["openrouter"]);
        assert_eq!(ids(&llm_candidates(&cfg, &has).unwrap()), ["anthropic"]);
    }

    #[test]
    fn explicit_choice_first_then_fallbacks_unless_disabled() {
        let mut cfg = Config::default();
        cfg.transcription.provider = Some("openai".into());
        cfg.summary.provider = Some("xai".into());
        cfg.summary.model = Some("grok-custom".into());
        let has = keys(&["xai", "openai", "anthropic"]);
        assert_eq!(ids(&stt_candidates(&cfg, &has).unwrap()), ["openai", "xai"]);
        let llm = llm_candidates(&cfg, &has).unwrap();
        assert_eq!(ids(&llm), ["xai", "anthropic", "openai"]);
        assert_eq!(llm[0].model, "grok-custom");
        assert_eq!(llm[1].model, "claude-sonnet-5-5");

        cfg.summary.fallback = false;
        assert_eq!(ids(&llm_candidates(&cfg, &has).unwrap()), ["xai"]);
    }

    #[test]
    fn invalid_choices_are_reported() {
        let mut cfg = Config::default();
        let has = keys(&["xai"]);
        cfg.transcription.provider = Some("anthropic".into());
        assert!(matches!(
            resolve_stt(&cfg, &has),
            Err(ResolveError::NoStt(_))
        ));
        cfg.transcription.provider = Some("openai".into());
        assert!(matches!(
            resolve_stt(&cfg, &has),
            Err(ResolveError::MissingKey(_))
        ));
        cfg.summary.provider = Some("lmstudio".into());
        assert!(matches!(
            resolve_llm(&cfg, &has),
            Err(ResolveError::NoModel(_))
        ));
        cfg.summary.model = Some("qwen3".into());
        assert_eq!(resolve_llm(&cfg, &has).unwrap().provider.id, "lmstudio");
    }

    #[test]
    fn retired_transcription_models_give_way_to_the_default() {
        let has = keys(&["openai"]);
        let chosen = |model: &str| {
            let mut cfg = Config::default();
            cfg.transcription.provider = Some("openai".into());
            cfg.transcription.model = Some(model.into());
            cfg
        };
        for old in [
            "whisper-1",
            "gpt-4o-transcribe-diarize",
            "gpt-4o-transcribe",
            "gpt-4o-mini-transcribe-2025-12-15",
        ] {
            let mut cfg = chosen(old);
            assert_eq!(resolve_stt(&cfg, &has).unwrap().model, "gpt-transcribe");
            assert!(forget_retired_models(&mut cfg), "{old}");
            assert_eq!(cfg.transcription.model, None);
            assert_eq!(cfg.transcription.provider.as_deref(), Some("openai"));
            assert!(!forget_retired_models(&mut cfg));
        }

        // A model typed in that is not retired stays.
        let mut cfg = chosen("gpt-transcribe-2");
        assert_eq!(resolve_stt(&cfg, &has).unwrap().model, "gpt-transcribe-2");
        assert!(!forget_retired_models(&mut cfg));

        // So does one a server of the user's own runs, however it is set.
        let mut cfg = chosen("whisper-1");
        cfg.transcription.base_url = Some("http://127.0.0.1:8000/v1".into());
        assert_eq!(resolve_stt(&cfg, &has).unwrap().model, "whisper-1");
        assert!(!forget_retired_models(&mut cfg));
        let mut cfg = chosen("whisper-1");
        cfg.endpoints
            .insert("openai".into(), "http://127.0.0.1:8000/v1".into());
        assert_eq!(resolve_stt(&cfg, &has).unwrap().model, "whisper-1");
        assert!(!forget_retired_models(&mut cfg));
        // OpenAI's own addresses written out are still OpenAI.
        for own in [
            "https://api.openai.com/v1/",
            "https://API.openai.com/v1",
            "https://eu.api.openai.com/v1",
        ] {
            let mut cfg = cfg.clone();
            cfg.endpoints.insert("openai".into(), own.into());
            assert_eq!(resolve_stt(&cfg, &has).unwrap().model, "gpt-transcribe");
            assert!(forget_retired_models(&mut cfg), "{own}");
        }
        cfg.endpoints.insert(
            "openai".into(),
            "https://api.openai.com.example.org/v1".into(),
        );
        assert!(!forget_retired_models(&mut cfg));
    }

    #[test]
    fn failover_statuses() {
        for s in [401, 402, 403, 429, 500, 529] {
            assert!(is_failover_status(s), "{s}");
        }
        assert!(!is_failover_status(400));
    }
}
