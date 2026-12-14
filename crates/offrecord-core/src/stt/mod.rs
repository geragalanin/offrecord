//! Speech-to-text providers behind one interface.

mod openai;
mod openrouter;
mod xai;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use crate::llm::{MAX_RETRIES, retry_delay};
use crate::transcript::Segment;

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    #[error("{provider} returned HTTP {status}: {message}")]
    Api {
        provider: &'static str,
        status: u16,
        message: String,
        /// The `Retry-After` header: how long to wait before asking again.
        retry_after: Option<String>,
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
}

impl SttError {
    /// Whether another provider might succeed where this one failed. Any
    /// answer from the provider counts, "bad request" included: each has its
    /// own limits, formats and languages, so what one turns down another may
    /// take. Only a file we cannot read stays unreadable.
    pub fn should_failover(&self) -> bool {
        !matches!(self, Self::Io(_))
    }

    /// Whether the same request may work in a moment. Running out of time is
    /// not such a case: that audio has to be shorter (`is_too_long`).
    fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Api {
                status: 429 | 500 | 502 | 503 | 529,
                ..
            }
        ) && !self.is_too_long()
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
    /// Largest file accepted in one request.
    pub max_upload_bytes: u64,
    /// Longest audio accepted in one request, when the provider has a limit.
    pub max_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct SttRequest {
    /// Language hint (`None` = auto-detect).
    pub language: Option<String>,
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
            Self::Xai(_) => Capabilities {
                diarization: true,
                max_upload_bytes: 480 * 1024 * 1024,
                max_duration_ms: None,
            },
            Self::OpenAi(c) => Capabilities {
                diarization: c.diarizes(),
                max_upload_bytes: 24 * 1024 * 1024,
                max_duration_ms: c.max_duration_ms(),
            },
            Self::OpenRouter(c) => Capabilities {
                diarization: c.diarizes(),
                max_upload_bytes: 24 * 1024 * 1024,
                max_duration_ms: c.max_duration_ms(),
            },
        }
    }

    /// Sends one file. A long recording goes in many requests, and one that
    /// fails discards the rest, so a busy provider is asked again first.
    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let mut retries = 0;
        loop {
            match self.send(audio, req).await {
                Err(e) if e.is_transient() && retries < MAX_RETRIES => {
                    retries += 1;
                    tracing::warn!("transcription failed, trying again: {e}");
                    let wait = match &e {
                        SttError::Api { retry_after, .. } => retry_after.as_deref(),
                        _ => None,
                    };
                    tokio::time::sleep(retry_delay(retries, wait)).await;
                }
                result => return result,
            }
        }
    }

    async fn send(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        match self {
            Self::Xai(c) => c.transcribe(audio, req).await,
            Self::OpenAi(c) => c.transcribe(audio, req).await,
            Self::OpenRouter(c) => c.transcribe(audio, req).await,
        }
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

/// The body of a provider's answer, or the error it reports.
pub(crate) async fn answer_body(
    provider: &'static str,
    resp: reqwest::Response,
) -> Result<String, SttError> {
    let status = resp.status();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let body = resp.text().await?;
    if status.is_success() {
        return Ok(body);
    }
    Err(SttError::Api {
        provider,
        status: status.as_u16(),
        message: error_message(&body),
        retry_after,
    })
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
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn api(status: u16, message: &str) -> SttError {
        SttError::Api {
            provider: "openrouter",
            status,
            message: message.into(),
            retry_after: None,
        }
    }

    #[test]
    fn whatever_a_provider_turns_down_another_may_take() {
        for status in [400, 401, 402, 404, 413, 422, 429, 500, 503] {
            assert!(api(status, "no").should_failover(), "{status}");
        }
        assert!(!SttError::Io(std::io::Error::other("gone")).should_failover());
    }

    #[test]
    fn only_a_busy_provider_is_asked_again() {
        for status in [429, 500, 502, 503, 529] {
            assert!(api(status, "busy").is_transient(), "{status}");
        }
        // A bad request stays bad, and audio that took too long has to be
        // shorter.
        for status in [400, 401, 402, 413, 504, 524] {
            assert!(!api(status, "no").is_transient(), "{status}");
        }
        assert!(!api(502, "Upstream request timed out").is_transient());
    }

    #[tokio::test]
    async fn a_busy_provider_is_asked_again() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
            .up_to_n_times(1)
            .with_priority(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "words": [{"word": "Hi", "start": 0.0, "end": 0.5, "speaker": 0}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let audio = tmp.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let stt =
            Transcriber::new("openrouter", "elevenlabs/scribe-v2", &server.uri(), "k").unwrap();
        let started = std::time::Instant::now();
        let r = stt
            .transcribe(&audio, &SttRequest::default())
            .await
            .unwrap();
        assert_eq!(r.segments[0].text, "Hi");
        // Our own first wait is 2 s; the provider said not to wait.
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
