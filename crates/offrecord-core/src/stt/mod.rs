//! Speech-to-text providers behind one interface.

mod openai;
mod openrouter;
mod xai;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use crate::transcript::Segment;

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    #[error("{provider} returned HTTP {status}: {message}")]
    Api {
        provider: &'static str,
        status: u16,
        message: String,
    },
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("could not read audio: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected response from {provider}: {message}")]
    Parse {
        provider: &'static str,
        message: String,
    },
    #[error("{0} is not a speech-to-text provider")]
    Unsupported(String),
    #[error("no answer in {0} seconds")]
    TimedOut(u64),
}

impl SttError {
    /// Whether another provider might succeed where this one failed.
    pub fn should_failover(&self) -> bool {
        match self {
            Self::Api { status, .. } => crate::providers::is_failover_status(*status),
            Self::Http(_) | Self::Parse { .. } | Self::Unsupported(_) | Self::TimedOut(_) => true,
            Self::Io(_) => false,
        }
    }

    /// Whether the same request may work a moment later. A spent quota comes
    /// with the status of a rate limit but does not pass by itself.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Api {
                status, message, ..
            } => {
                (matches!(*status, 408 | 429) || *status >= 500)
                    && !message.to_lowercase().contains("quota")
            }
            // No connection, or one that broke off in the middle.
            Self::Http(e) => !e.is_builder(),
            Self::TimedOut(_) => true,
            _ => false,
        }
    }

    /// Whether the provider turned down this request and not the account: the
    /// audio or a parameter is not to its liking.
    pub fn is_refusal(&self) -> bool {
        matches!(
            self,
            Self::Api {
                status: 400 | 413 | 415 | 422,
                ..
            }
        )
    }

    /// Whether the provider turned the audio down as too long or too large
    /// for one request (its limits are lower than we know, or changed).
    pub fn is_too_long(&self) -> bool {
        let Self::Api {
            status, message, ..
        } = self
        else {
            return false;
        };
        let m = message.to_lowercase();
        // 408/504/524: the provider ran out of time on it (OpenRouter's
        // upstreams give up after 60 s).
        matches!(*status, 408 | 413 | 504 | 524)
            || m.contains("timed out")
            || m.contains("timeout")
            || (*status == 400
                && [
                    "longer than",
                    "too long",
                    "too large",
                    "duration",
                    "exceeds",
                    "exceeded",
                    "file size",
                ]
                .iter()
                .any(|w| m.contains(w)))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    /// Returns speaker labels.
    pub diarization: bool,
    /// Says when each line was spoken. The recording goes to a model that
    /// does not one stretch of speech at a time (see [`crate::speech`]).
    pub timestamps: bool,
    /// Largest file accepted in one request.
    pub max_upload_bytes: u64,
    /// Longest audio accepted in one request, when the provider has a limit.
    pub max_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct SttRequest {
    /// Language hint (`None` = auto-detect).
    pub language: Option<String>,
    /// Languages heard elsewhere in the recording, for models that take
    /// several: a short "yes" alone is easily taken for another language.
    pub expected: Vec<String>,
    /// Ask for speaker labels when the provider supports them.
    pub diarize: bool,
}

/// Normalized provider output. Speaker ids are `s1`, `s2`... in order of
/// first appearance.
#[derive(Debug, Clone)]
pub struct SttResult {
    pub language: Option<String>,
    pub segments: Vec<Segment>,
    /// The provider's JSON response, kept for re-processing.
    pub raw: serde_json::Value,
}

pub enum Transcriber {
    Xai(xai::Client),
    OpenAi(openai::Client),
    OpenRouter(openrouter::Client),
}

impl Transcriber {
    pub fn new(
        provider: &str,
        model: &str,
        base_url: &str,
        api_key: &str,
    ) -> Result<Self, SttError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30 * 60))
            .connect_timeout(Duration::from_secs(20))
            .build()?;
        match provider {
            "xai" => Ok(Self::Xai(xai::Client::new(http, base_url, api_key, model))),
            "openai" => Ok(Self::OpenAi(openai::Client::new(
                http, base_url, api_key, model,
            ))),
            "openrouter" => Ok(Self::OpenRouter(openrouter::Client::new(
                http, base_url, api_key, model,
            ))),
            other => Err(SttError::Unsupported(other.to_string())),
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        match self {
            Self::Xai(_) => xai::CAPABILITIES,
            Self::OpenAi(c) => openai::capabilities(c.model()),
            Self::OpenRouter(c) => openrouter::capabilities(c.model()),
        }
    }

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        match self {
            Self::Xai(c) => c.transcribe(audio, req).await,
            Self::OpenAi(c) => c.transcribe(audio, req).await,
            Self::OpenRouter(c) => c.transcribe(audio, req).await,
        }
    }
}

/// What a provider's model can do, without a key or a request; `None` for
/// providers that don't transcribe.
pub fn capabilities(provider: &str, model: &str) -> Option<Capabilities> {
    match provider {
        "xai" => Some(xai::CAPABILITIES),
        "openai" => Some(openai::capabilities(model)),
        "openrouter" => Some(openrouter::capabilities(model)),
        _ => None,
    }
}

/// Maps raw provider speaker labels to `s1`, `s2`... in order of appearance.
pub(crate) struct SpeakerIds(HashMap<String, String>);

impl SpeakerIds {
    pub fn new() -> Self {
        Self(HashMap::new())
    }

    pub fn get(&mut self, raw: &str) -> String {
        let next = self.0.len() + 1;
        self.0
            .entry(raw.to_string())
            .or_insert_with(|| format!("s{next}"))
            .clone()
    }
}

pub(crate) fn secs_to_ms(s: f64) -> u64 {
    if s.is_finite() && s > 0.0 {
        (s * 1000.0).round() as u64
    } else {
        0
    }
}

pub(crate) async fn audio_part(path: &Path) -> Result<reqwest::multipart::Part, SttError> {
    let bytes = tokio::fs::read(path).await?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio.ogg".into());
    let mime = match path.extension().and_then(|e| e.to_str()) {
        Some("ogg" | "opus") => "audio/ogg",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "mp4") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("webm") => "audio/webm",
        _ => "application/octet-stream",
    };
    Ok(reqwest::multipart::Part::bytes(bytes)
        .file_name(name)
        .mime_str(mime)?)
}

/// Extracts a readable error message from a provider error body.
pub(crate) fn error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("error"))
                .or_else(|| v.get("message"))
                .and_then(|m| m.as_str().map(String::from))
        })
        .unwrap_or_else(|| body.chars().take(500).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, message: &str) -> SttError {
        SttError::Api {
            provider: "openai",
            status,
            message: message.into(),
        }
    }

    #[test]
    fn only_passing_troubles_are_tried_again() {
        assert!(answer(429, "Rate limit reached for gpt-transcribe").is_transient());
        for status in [408, 500, 503, 504, 520, 524, 529] {
            assert!(answer(status, "overloaded").is_transient(), "{status}");
        }
        assert!(SttError::TimedOut(60).is_transient());
        assert!(
            !answer(
                429,
                "You exceeded your current quota, please check your plan and billing details."
            )
            .is_transient()
        );
        assert!(!answer(401, "bad key").is_transient());
        let refused = answer(400, "unsupported file");
        assert!(!refused.is_transient() && refused.is_refusal());
        assert!(!answer(401, "bad key").is_refusal());
    }

    #[test]
    fn capabilities_are_known_without_a_key() {
        let caps = |p, m| capabilities(p, m).unwrap();
        assert!(caps("xai", "grok-voice-transcribe-2.0").diarization);
        assert!(caps("openrouter", "elevenlabs/scribe-v2").diarization);
        let openai = caps("openai", "gpt-transcribe");
        assert!(!openai.diarization && !openai.timestamps);
        // Servers of the user's own.
        for model in ["whisper-1", "Systran/faster-whisper-large-v3", "large-v3"] {
            assert!(caps("openai", model).timestamps, "{model}");
        }
        assert!(capabilities("anthropic", "claude-opus-5-5").is_none());
    }
}
