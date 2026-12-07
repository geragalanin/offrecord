//! Catalog of AI providers and automatic selection from the keys the user set.
//!
//! Every provider works on its own: with only an OpenAI key, OpenAI does both
//! transcription and notes; with only an xAI key, Grok does both. Providers
//! without speech-to-text (Anthropic, Gemini via OpenAI-compatible API,
//! OpenRouter, local models) can only write notes.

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
    /// Default speech-to-text model, if the provider transcribes audio.
    pub stt_model: Option<&'static str>,
    /// Approximate speech-to-text price per hour of audio (USD), for estimates.
    pub stt_usd_per_hour: Option<f64>,
    /// Default model for notes, if the provider offers a language model.
    pub llm_model: Option<&'static str>,
    pub llm_api: Option<LlmApi>,
    pub base_url: &'static str,
    /// Local servers need no key.
    pub needs_key: bool,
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
        stt_model: Some("grok-voice-transcribe-2.0"),
        stt_usd_per_hour: Some(0.10),
        llm_model: Some("grok-4.7"),
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://api.x.ai/v1",
        needs_key: true,
    },
    ProviderSpec {
        id: "openai",
        name: "OpenAI",
        stt_model: Some("gpt-4o-transcribe-diarize"),
        stt_usd_per_hour: Some(0.36),
        llm_model: Some("gpt-6.2-sol"),
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://api.openai.com/v1",
        needs_key: true,
    },
    ProviderSpec {
        id: "anthropic",
        name: "Anthropic (Claude)",
        stt_model: None,
        stt_usd_per_hour: None,
        llm_model: Some("claude-sonnet-5-5"),
        llm_api: Some(LlmApi::Anthropic),
        base_url: "https://api.anthropic.com/v1",
        needs_key: true,
    },
    ProviderSpec {
        id: "gemini",
        name: "Google Gemini",
        stt_model: None,
        stt_usd_per_hour: None,
        llm_model: Some("gemini-3.8-flash"),
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        needs_key: true,
    },
    ProviderSpec {
        id: "openrouter",
        name: "OpenRouter",
        stt_model: None,
        stt_usd_per_hour: None,
        llm_model: Some("anthropic/claude-sonnet-5.5"),
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "https://openrouter.ai/api/v1",
        needs_key: true,
    },
    ProviderSpec {
        id: "ollama",
        name: "Ollama (local)",
        stt_model: None,
        stt_usd_per_hour: None,
        llm_model: Some("llama3.3"),
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "http://127.0.0.1:11434/v1",
        needs_key: false,
    },
    ProviderSpec {
        id: "lmstudio",
        name: "LM Studio (local)",
        stt_model: None,
        stt_usd_per_hour: None,
        llm_model: None,
        llm_api: Some(LlmApi::OpenAiCompatible),
        base_url: "http://127.0.0.1:1234/v1",
        needs_key: false,
    },
];

/// Automatic order for transcription.
const STT_ORDER: &[&str] = &["xai", "openai"];
/// Automatic order for notes when the transcription provider has no LLM key.
const LLM_ORDER: &[&str] = &["anthropic", "openai", "xai", "gemini", "openrouter"];

pub fn spec(id: &str) -> Option<&'static ProviderSpec> {
    PROVIDERS.iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("unknown provider `{0}`")]
    Unknown(String),
    #[error("{0} does not transcribe audio; add an OpenAI or xAI key for transcription")]
    NoStt(String),
    #[error("{0} has no language model for notes")]
    NoLlm(String),
    #[error("no API key for {0}")]
    MissingKey(String),
    #[error("add an OpenAI or xAI API key to transcribe meetings")]
    NoSttProvider,
    #[error(
        "add an API key for notes (Anthropic, OpenAI, xAI, Gemini or OpenRouter) or set up a local model"
    )]
    NoLlmProvider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub provider: &'static ProviderSpec,
    pub model: String,
    pub base_url: String,
}

/// Picks the transcription provider: the configured one, else the first with a key.
pub fn resolve_stt(cfg: &Config, has_key: &dyn Fn(&str) -> bool) -> Result<Resolved, ResolveError> {
    let pick = |p: &'static ProviderSpec| Resolved {
        provider: p,
        model: cfg
            .transcription
            .model
            .clone()
            .unwrap_or_else(|| p.stt_model.unwrap_or_default().to_string()),
        base_url: cfg
            .transcription
            .base_url
            .clone()
            .filter(|_| cfg.transcription.provider.as_deref() == Some(p.id))
            .unwrap_or_else(|| p.base_url.to_string()),
    };
    if let Some(id) = &cfg.transcription.provider {
        let p = spec(id).ok_or_else(|| ResolveError::Unknown(id.clone()))?;
        if p.stt_model.is_none() {
            return Err(ResolveError::NoStt(p.name.into()));
        }
        if p.needs_key && !has_key(p.id) {
            return Err(ResolveError::MissingKey(p.name.into()));
        }
        return Ok(pick(p));
    }
    STT_ORDER
        .iter()
        .filter_map(|id| spec(id))
        .find(|p| has_key(p.id))
        .map(pick)
        .ok_or(ResolveError::NoSttProvider)
}

/// Picks the notes provider: the configured one; else the transcription
/// provider if it has a language model; else the first provider with a key.
pub fn resolve_llm(cfg: &Config, has_key: &dyn Fn(&str) -> bool) -> Result<Resolved, ResolveError> {
    let pick = |p: &'static ProviderSpec, use_config_model: bool| Resolved {
        provider: p,
        model: cfg
            .summary
            .model
            .clone()
            .filter(|_| use_config_model)
            .unwrap_or_else(|| p.llm_model.unwrap_or_default().to_string()),
        base_url: cfg
            .summary
            .base_url
            .clone()
            .filter(|_| use_config_model)
            .unwrap_or_else(|| p.base_url.to_string()),
    };
    if let Some(id) = &cfg.summary.provider {
        let p = spec(id).ok_or_else(|| ResolveError::Unknown(id.clone()))?;
        if p.llm_api.is_none() {
            return Err(ResolveError::NoLlm(p.name.into()));
        }
        if p.needs_key && !has_key(p.id) {
            return Err(ResolveError::MissingKey(p.name.into()));
        }
        return Ok(pick(p, true));
    }
    if let Ok(stt) = resolve_stt(cfg, has_key)
        && stt.provider.llm_api.is_some()
    {
        return Ok(pick(stt.provider, false));
    }
    LLM_ORDER
        .iter()
        .filter_map(|id| spec(id))
        .find(|p| has_key(p.id))
        .map(|p| pick(p, false))
        .ok_or(ResolveError::NoLlmProvider)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |id| list.contains(&id)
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
        assert_eq!(resolve_llm(&cfg, &has).unwrap().provider.id, "anthropic");
    }

    #[test]
    fn explicit_choices_are_respected_and_checked() {
        let mut cfg = Config::default();
        cfg.transcription.provider = Some("openai".into());
        cfg.summary.provider = Some("anthropic".into());
        let has = keys(&["xai", "openai", "anthropic"]);
        assert_eq!(resolve_stt(&cfg, &has).unwrap().provider.id, "openai");
        assert_eq!(resolve_llm(&cfg, &has).unwrap().model, "claude-sonnet-5-5");

        cfg.transcription.provider = Some("anthropic".into());
        assert!(matches!(
            resolve_stt(&cfg, &has),
            Err(ResolveError::NoStt(_))
        ));
        cfg.summary.provider = Some("ollama".into());
        assert_eq!(resolve_llm(&cfg, &keys(&[])).unwrap().provider.id, "ollama");
    }
}
