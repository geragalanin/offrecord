//! Language-model clients for meeting notes. Two wire formats cover every
//! supported provider: Anthropic Messages, and OpenAI-compatible Chat
//! Completions (OpenAI, xAI, Gemini, OpenRouter, Ollama, LM Studio).
//!
//! Everything goes through `LlmClient::complete_json`, so the transport can be
//! swapped (for example for an SDK-based sidecar) without touching callers.

mod anthropic;
mod openai_compat;

use std::time::Duration;

use crate::pricing::TokenUsage;
use crate::providers::{LlmApi, Resolved};

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("{provider} returned HTTP {status}: {message}")]
    Api {
        provider: String,
        status: u16,
        message: String,
    },
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("the model declined to write notes for this meeting ({0})")]
    Refusal(String),
    #[error("the model's answer was cut off (max tokens reached)")]
    Truncated,
    #[error("unexpected response from {provider}: {message}")]
    Parse { provider: String, message: String },
}

/// One request: a stable system prompt, a large document (the transcript,
/// cached where supported), pictures, and the instruction for this run.
#[derive(Debug, Clone)]
pub struct JsonRequest {
    pub system: String,
    pub document: String,
    /// Shown after the document, each after its caption; the model must
    /// be able to see images.
    pub images: Vec<Image>,
    pub instruction: String,
    /// Name of the answer's format (OpenAI-compatible `json_schema.name`).
    pub schema_name: &'static str,
    /// JSON Schema the answer must follow (all objects `additionalProperties: false`).
    pub schema: serde_json::Value,
    pub max_tokens: u32,
}

/// A JPEG picture with the line of text that introduces it.
#[derive(Debug, Clone)]
pub struct Image {
    pub caption: String,
    pub jpeg: Vec<u8>,
}

impl Image {
    pub(crate) fn base64(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&self.jpeg)
    }
}

#[derive(Debug, Clone)]
pub struct JsonResponse {
    pub value: serde_json::Value,
    /// The model that actually answered (may differ after a fallback).
    pub model: String,
}

pub enum LlmClient {
    Anthropic(anthropic::Client),
    OpenAiCompat(openai_compat::Client),
}

impl LlmClient {
    pub fn new(resolved: &Resolved, api_key: Option<String>) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15 * 60))
            .connect_timeout(Duration::from_secs(20))
            .build()?;
        let api = resolved
            .provider
            .llm_api
            .unwrap_or(LlmApi::OpenAiCompatible);
        Ok(match api {
            LlmApi::Anthropic => Self::Anthropic(anthropic::Client::new(
                http,
                &resolved.base_url,
                api_key.unwrap_or_default(),
                &resolved.model,
            )),
            LlmApi::OpenAiCompatible => Self::OpenAiCompat(openai_compat::Client::new(
                http,
                resolved.provider.id,
                &resolved.base_url,
                api_key,
                &resolved.model,
            )),
        })
    }

    /// Sends the request. What the answer cost is added to `spent` also when
    /// it can't be used (cut off, refused, not JSON): it is billed all the same.
    pub async fn complete_json(
        &self,
        req: &JsonRequest,
        spent: &mut TokenUsage,
    ) -> Result<JsonResponse, LlmError> {
        match self {
            Self::Anthropic(c) => c.complete_json(req, spent).await,
            Self::OpenAiCompat(c) => c.complete_json(req, spent).await,
        }
    }
}

/// Extracts a JSON object from model text that may be wrapped in a code fence.
pub(crate) fn parse_json_text(text: &str) -> Option<serde_json::Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str(t) {
        return Some(v);
    }
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    // `get`: in text that is not JSON the brackets may come the other way round.
    serde_json::from_str(t.get(start..=end)?).ok()
}

/// Readable message from a provider error body.
pub(crate) fn error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("error").filter(|e| e.is_string()))
                .or_else(|| v.get("message"))
                .and_then(|m| m.as_str().map(String::from))
        })
        .unwrap_or_else(|| body.chars().take(500).collect())
}

/// Delay before retrying a rate-limited or overloaded request.
pub(crate) fn retry_delay(attempt: u32, retry_after: Option<&str>) -> Duration {
    retry_after
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|s| Duration::from_secs(s.min(60)))
        .unwrap_or_else(|| Duration::from_secs(2u64.pow(attempt).min(30)))
}

pub(crate) fn is_retryable(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529)
}

pub(crate) const MAX_RETRIES: u32 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_json() {
        let v = parse_json_text("Here:\n```json\n{\"a\": 1}\n```").unwrap();
        assert_eq!(v["a"], 1);
        for text in ["no json", "} and then {", "{", ""] {
            assert!(parse_json_text(text).is_none(), "{text}");
        }
    }

    #[test]
    fn retry_policy() {
        assert!(is_retryable(529));
        assert!(!is_retryable(400));
        assert_eq!(retry_delay(0, Some("3")), Duration::from_secs(3));
        assert_eq!(retry_delay(2, None), Duration::from_secs(4));
    }
}
