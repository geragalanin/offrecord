//! OpenAI speech-to-text: `POST /v1/audio/transcriptions`.
//!
//! `gpt-transcribe` returns text and the languages it heard, without times
//! or speakers, so the pipeline sends it one stretch of speech at a time
//! (see [`crate::speech`]). The models that returned either one
//! (`gpt-4o-transcribe-diarize`, `whisper-1`) shut down on 2027-02-26.
//! Servers of the user's own that speak this API run Whisper and the like,
//! which return timed segments (`verbose_json`), so that answer is read too.

use std::path::Path;

use serde::Deserialize;

use super::{Capabilities, SttError, SttRequest, SttResult, audio_part, error_message, secs_to_ms};
use crate::transcript::Segment;

pub struct Client {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

#[derive(Deserialize)]
struct Response {
    /// Whisper's single language.
    #[serde(default)]
    language: Option<String>,
    /// What `gpt-transcribe` heard; empty when it could not tell.
    #[serde(default)]
    languages: Vec<RawLanguage>,
    #[serde(default)]
    segments: Vec<RawSegment>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Deserialize)]
struct RawLanguage {
    code: String,
}

#[derive(Deserialize)]
struct RawSegment {
    start: f64,
    end: f64,
    text: String,
}

/// OpenAI's own models since Whisper (`gpt-transcribe`...) return only text.
/// Everything else here is a server of the user's own, whatever it calls its
/// model (`whisper-1`, `large-v3`...).
fn returns_only_text(model: &str) -> bool {
    model.starts_with("gpt-") && model.contains("transcribe")
}

pub fn capabilities(model: &str) -> Capabilities {
    Capabilities {
        diarization: false,
        timestamps: !returns_only_text(model),
        max_upload_bytes: 24 * 1024 * 1024,
        max_duration_ms: None,
    }
}

impl Client {
    pub fn new(http: reqwest::Client, base_url: &str, api_key: &str, model: &str) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            model: model.to_string(),
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let mut form = reqwest::multipart::Form::new().text("model", self.model.clone());
        form = if returns_only_text(&self.model) {
            form.text("response_format", "json")
        } else {
            form.text("response_format", "verbose_json")
                .text("timestamp_granularities[]", "segment")
        };
        let language = req
            .language
            .as_deref()
            .map(|lang| lang.split('-').next().unwrap_or(lang).to_string());
        if self.model.starts_with("gpt-transcribe") {
            // A list instead of the single field, which it refuses.
            let languages = language.map_or_else(|| req.expected.clone(), |l| vec![l]);
            for lang in languages {
                form = form.text("languages[]", lang);
            }
        } else if let Some(lang) = language {
            form = form.text("language", lang);
        }
        form = form.part("file", audio_part(audio).await?);

        let resp = self
            .http
            .post(format!("{}/audio/transcriptions", self.base_url))
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(SttError::Api {
                provider: "openai",
                status: status.as_u16(),
                message: error_message(&body),
            });
        }
        parse(&body)
    }
}

fn parse(body: &str) -> Result<SttResult, SttError> {
    let parse_error = |e: serde_json::Error| SttError::Parse {
        provider: "openai",
        message: e.to_string(),
    };
    let raw: serde_json::Value = serde_json::from_str(body).map_err(parse_error)?;
    let resp: Response = serde_json::from_value(raw.clone()).map_err(parse_error)?;
    let mut segments: Vec<Segment> = resp
        .segments
        .into_iter()
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| Segment {
            start_ms: secs_to_ms(s.start),
            end_ms: secs_to_ms(s.end),
            speaker: None,
            original_speaker: None,
            text: s.text.trim().to_string(),
            words: Vec::new(),
        })
        .collect();
    if segments.is_empty()
        && let Some(text) = resp.text.filter(|t| !t.trim().is_empty())
    {
        segments.push(Segment {
            start_ms: 0,
            end_ms: resp.duration.map(secs_to_ms).unwrap_or(0),
            speaker: None,
            original_speaker: None,
            text: text.trim().to_string(),
            words: Vec::new(),
        });
    }
    Ok(SttResult {
        language: resp
            .language
            .or_else(|| resp.languages.into_iter().next().map(|l| l.code)),
        segments,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// The answer from OpenAI's guide.
    const TEXT: &str = r#"{
      "text": "Bonjour, pouvez-vous m'entendre ?",
      "languages": [{"code": "fr"}]
    }"#;

    async fn transcribe(
        server: &MockServer,
        model: &str,
        language: Option<&str>,
    ) -> Result<SttResult, SttError> {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        Client::new(reqwest::Client::new(), &server.uri(), "k", model)
            .transcribe(
                &audio,
                &SttRequest {
                    language: language.map(String::from),
                    expected: vec!["de".into(), "it".into()],
                    diarize: false,
                },
            )
            .await
    }

    #[test]
    fn text_comes_back_as_one_line_with_its_language() {
        let r = parse(TEXT).unwrap();
        assert_eq!(r.segments.len(), 1);
        assert_eq!(r.segments[0].text, "Bonjour, pouvez-vous m'entendre ?");
        assert_eq!(r.segments[0].speaker, None);
        assert_eq!(r.language.as_deref(), Some("fr"));
        // Nothing said, and no language it was sure of.
        let r = parse(r#"{"text": " ", "languages": []}"#).unwrap();
        assert!(r.segments.is_empty());
        assert_eq!(r.language, None);
    }

    #[tokio::test]
    async fn asks_for_text_with_a_list_of_languages() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/transcriptions"))
            .and(body_string_contains("gpt-transcribe"))
            .and(body_string_contains("name=\"languages[]\""))
            .respond_with(ResponseTemplate::new(200).set_body_string(TEXT))
            .expect(2)
            .mount(&server)
            .await;
        let r = transcribe(&server, "gpt-transcribe", Some("fr-CA"))
            .await
            .unwrap();
        assert_eq!(r.segments.len(), 1);
        let sent: Vec<Request> = server.received_requests().await.unwrap();
        let body = String::from_utf8_lossy(&sent[0].body);
        // The single field and everything about times and speakers belong to
        // the retired models.
        for gone in [
            "name=\"language\"",
            "verbose_json",
            "diarized_json",
            "timestamp_granularities",
            "chunking_strategy",
            "fr-CA",
        ] {
            assert!(!body.contains(gone), "{gone}");
        }
        // The user chose the language, so what else was heard doesn't count.
        assert_eq!(body.matches("name=\"languages[]\"").count(), 1);
        transcribe(&server, "gpt-transcribe", None).await.unwrap();
        let sent: Vec<Request> = server.received_requests().await.unwrap();
        let body = String::from_utf8_lossy(&sent[1].body);
        assert_eq!(body.matches("name=\"languages[]\"").count(), 2);
    }

    #[tokio::test]
    async fn whisper_on_the_users_own_server_returns_timed_segments() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/transcriptions"))
            .and(body_string_contains("verbose_json"))
            .and(body_string_contains("name=\"language\""))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"language": "en", "duration": 3.0, "text": "Hello. Hi.", "segments": [
                    {"id": 0, "start": 0.0, "end": 1.4, "text": " Hello."},
                    {"id": 1, "start": 1.6, "end": 2.2, "text": " Hi."}
                ]}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;
        let r = transcribe(&server, "whisper-1", Some("en")).await.unwrap();
        assert_eq!(r.segments.len(), 2);
        assert_eq!(r.segments[1].start_ms, 1600);
        assert_eq!(r.segments[1].text, "Hi.");
        assert_eq!(r.language.as_deref(), Some("en"));
    }

    #[tokio::test]
    async fn errors_carry_openais_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error": {"message": "Invalid language code", "type": "invalid_request_error"}}"#,
            ))
            .mount(&server)
            .await;
        let e = transcribe(&server, "gpt-transcribe", None)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("Invalid language code"), "{e}");
        assert!(!e.should_failover());
    }
}
