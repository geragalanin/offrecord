//! Speech-to-text providers behind one interface.

mod openai;
mod openrouter;
mod xai;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::llm::{MAX_RETRIES, retry_delay};
use crate::transcript::Segment;

/// How often one line of speech is asked again.
const LINE_RETRIES: u32 = 3;
/// A line is at most 45 s long and usually answered in a second or two. One
/// request that hangs must not hold up the hundreds around it.
const LINE_TIME_LIMIT: Duration = Duration::from_secs(60);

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
    #[error("no answer in {0} seconds")]
    TimedOut(u64),
}

impl SttError {
    /// Whether another provider might succeed where this one failed. Any
    /// answer from the provider counts, "bad request" included: each has its
    /// own limits, formats and languages, so what one turns down another may
    /// take. Only a file we cannot read stays unreadable.
    pub fn should_failover(&self) -> bool {
        !matches!(self, Self::Io(_))
    }

    /// Whether the same request may work in a moment. A spent quota comes
    /// with the status of a rate limit but does not pass by itself. Running
    /// out of time is no reason to ask again for a long recording, which has
    /// to be shorter then (`is_too_long`), unless it `is_short` already.
    fn is_transient(&self, line: bool, is_short: bool) -> bool {
        match self {
            Self::Api {
                status, message, ..
            } => {
                (matches!(*status, 408 | 429) || *status >= 500)
                    && !message.to_lowercase().contains("quota")
                    && (is_short || !self.is_too_long())
            }
            // No connection, or one that broke off in the middle.
            Self::Http(e) => !e.is_builder() && (line || e.is_connect() || !e.is_timeout()),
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

    /// Whether every other request would fail the same way: the key, the
    /// balance, the model's name. Anything else may be about one line.
    pub fn stops_everything(&self) -> bool {
        match self {
            Self::Api {
                status, message, ..
            } => matches!(*status, 401..=404) || message.to_lowercase().contains("quota"),
            Self::Io(_) | Self::Unsupported(_) => true,
            Self::Http(_) | Self::Parse { .. } | Self::TimedOut(_) => false,
        }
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

    /// Sends one file. A long recording goes in many requests, and one that
    /// fails discards the rest, so a busy provider is asked again first, as
    /// long as `stop` is not set (another request failed for good).
    pub async fn transcribe(
        &self,
        audio: &Path,
        req: &SttRequest,
        stop: &AtomicBool,
        can_halve: bool,
    ) -> Result<SttResult, SttError> {
        self.send_patiently(audio, req, stop, false, !can_halve)
            .await
    }

    /// Sends one line of speech (see [`crate::speech`]). An hour's call is
    /// hundreds of these, so one is asked again more often, also when it got
    /// no answer in time.
    pub async fn transcribe_line(
        &self,
        audio: &Path,
        req: &SttRequest,
        stop: &AtomicBool,
    ) -> Result<SttResult, SttError> {
        self.send_patiently(audio, req, stop, true, true).await
    }

    /// The one place where a request is repeated.
    async fn send_patiently(
        &self,
        audio: &Path,
        req: &SttRequest,
        stop: &AtomicBool,
        line: bool,
        is_short: bool,
    ) -> Result<SttResult, SttError> {
        let most = if line { LINE_RETRIES } else { MAX_RETRIES };
        let mut retries = 0;
        loop {
            let answer = if line {
                tokio::time::timeout(LINE_TIME_LIMIT, self.send(audio, req))
                    .await
                    .unwrap_or(Err(SttError::TimedOut(LINE_TIME_LIMIT.as_secs())))
            } else {
                self.send(audio, req).await
            };
            match answer {
                Err(e) if e.is_transient(line, is_short) && retries < most => {
                    retries += 1;
                    tracing::warn!("transcription failed, trying again: {e}");
                    let wait = match &e {
                        SttError::Api { retry_after, .. } => retry_after.as_deref(),
                        _ => None,
                    };
                    if !wait_unless(stop, retry_delay(retries, wait)).await {
                        return Err(e);
                    }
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

/// Waits for `wait`; returns false at once when `stop` is set meanwhile, so
/// that a job that failed doesn't sit out the waits of its other requests.
async fn wait_unless(stop: &AtomicBool, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    while !stop.load(Ordering::Relaxed) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        tokio::time::sleep(left.min(Duration::from_millis(200))).await;
    }
    false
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
        for status in [429, 500, 502, 503, 520, 529] {
            for line in [true, false] {
                assert!(api(status, "busy").is_transient(line, line), "{status}");
            }
        }
        // A bad request stays bad, and a spent quota stays spent.
        let quota = "You exceeded your current quota, please check your plan and billing details.";
        for e in [
            api(400, "no"),
            api(401, "no"),
            api(402, "no"),
            api(413, "no"),
            api(429, quota),
        ] {
            assert!(
                !e.is_transient(true, true) && !e.is_transient(false, false),
                "{e}"
            );
        }
        // Audio that took too long has to be shorter, unless it is a line or
        // another part that can't be halved.
        for e in [
            api(408, "no"),
            api(504, "no"),
            api(524, "no"),
            api(502, "Upstream request timed out"),
        ] {
            assert!(
                e.is_transient(true, true) && e.is_transient(false, true),
                "{e}"
            );
            assert!(!e.is_transient(false, false), "{e}");
        }
        assert!(SttError::TimedOut(60).is_transient(true, true));
    }

    #[test]
    fn only_the_account_and_the_model_stop_everything() {
        assert!(api(400, "unsupported file").is_refusal());
        assert!(!api(401, "bad key").is_refusal());
        for status in [401, 402, 403, 404] {
            assert!(api(status, "no").stops_everything(), "{status}");
        }
        assert!(api(429, "You exceeded your current quota").stops_everything());
        for status in [400, 413, 429, 500, 504] {
            assert!(!api(status, "no").stops_everything(), "{status}");
        }
        assert!(!SttError::TimedOut(60).stops_everything());
    }

    #[tokio::test]
    async fn a_failed_job_does_not_wait_to_ask_again() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "60"))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let audio = tmp.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let stt = Transcriber::new("openai", "gpt-transcribe", &server.uri(), "k").unwrap();
        let stop = AtomicBool::new(false);
        let req = SttRequest::default();
        let started = Instant::now();
        let (answer, ()) = tokio::join!(stt.transcribe_line(&audio, &req, &stop), async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            stop.store(true, Ordering::Relaxed);
        });
        assert!(answer.is_err());
        assert!(started.elapsed() < Duration::from_secs(30));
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
            .transcribe(
                &audio,
                &SttRequest::default(),
                &AtomicBool::new(false),
                true,
            )
            .await
            .unwrap();
        assert_eq!(r.segments[0].text, "Hi");
        // Our own first wait is 2 s; the provider said not to wait.
        assert!(started.elapsed() < Duration::from_secs(2));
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
        // OpenAI's model behind a proxy.
        assert!(!caps("openai", "openai/gpt-transcribe").timestamps);
        assert!(capabilities("anthropic", "claude-opus-5-5").is_none());
    }
}
