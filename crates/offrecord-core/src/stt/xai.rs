//! xAI speech-to-text: `POST /v1/stt` (multipart), word-level speaker labels.

use std::path::Path;

use serde::Deserialize;

use super::{
    Capabilities, SpeakerIds, SttError, SttRequest, SttResult, audio_part, error_message,
    secs_to_ms,
};
use crate::transcript::{SpeakerWord, segments_from_words};

/// Languages for which xAI can format numbers/currency (`format=true`).
const FORMAT_LANGUAGES: &[&str] = &[
    "ar", "zh", "en", "fr", "de", "ja", "pt", "ru", "es", "sv", "vi",
];

pub const CAPABILITIES: Capabilities = Capabilities {
    diarization: true,
    timestamps: true,
    max_upload_bytes: 480 * 1024 * 1024,
    max_duration_ms: None,
};

pub struct Client {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    words: Vec<RawWord>,
}

#[derive(Deserialize)]
struct RawWord {
    text: String,
    start: f64,
    end: f64,
    #[serde(default)]
    speaker: Option<serde_json::Value>,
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

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let mut form = reqwest::multipart::Form::new().text("model", self.model.clone());
        if let Some(lang) = req.language.as_deref() {
            form = form.text("language", lang.to_string());
            let base = lang.split('-').next().unwrap_or(lang);
            if FORMAT_LANGUAGES.contains(&base) {
                form = form.text("format", "true");
            }
        }
        if req.diarize {
            form = form.text("diarize", "true");
        }
        // The file must be the last field.
        form = form.part("file", audio_part(audio).await?);

        let resp = self
            .http
            .post(format!("{}/stt", self.base_url))
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(SttError::Api {
                provider: "xai",
                status: status.as_u16(),
                message: error_message(&body),
            });
        }
        parse(&body)
    }
}

fn parse(body: &str) -> Result<SttResult, SttError> {
    let raw: serde_json::Value = serde_json::from_str(body).map_err(|e| SttError::Parse {
        provider: "xai",
        message: e.to_string(),
    })?;
    let resp: Response = serde_json::from_value(raw.clone()).map_err(|e| SttError::Parse {
        provider: "xai",
        message: e.to_string(),
    })?;
    let mut ids = SpeakerIds::new();
    let words: Vec<SpeakerWord> = resp
        .words
        .into_iter()
        .map(|w| SpeakerWord {
            start_ms: secs_to_ms(w.start),
            end_ms: secs_to_ms(w.end),
            text: w.text,
            speaker: w.speaker.map(|s| ids.get(&s.to_string())),
        })
        .collect();
    Ok(SttResult {
        language: resp.language,
        segments: segments_from_words(&words),
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const BODY: &str = r#"{
      "text": "Привет. Hi there.",
      "language": "ru",
      "duration": 3.1,
      "words": [
        {"text": "Привет.", "start": 0.2, "end": 0.8, "speaker": 0},
        {"text": "Hi", "start": 1.0, "end": 1.2, "speaker": 1},
        {"text": "there.", "start": 1.2, "end": 1.6, "speaker": 1}
      ]
    }"#;

    #[test]
    fn parses_words_into_speaker_segments() {
        let r = parse(BODY).unwrap();
        assert_eq!(r.language.as_deref(), Some("ru"));
        assert_eq!(r.segments.len(), 2);
        assert_eq!(r.segments[0].speaker.as_deref(), Some("s1"));
        assert_eq!(r.segments[1].text, "Hi there.");
        assert_eq!(r.segments[1].start_ms, 1000);
    }

    #[tokio::test]
    async fn sends_diarize_and_language() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/stt"))
            .and(header("authorization", "Bearer k"))
            .and(body_string_contains("diarize"))
            .and(body_string_contains("grok-voice-transcribe-2.0"))
            .respond_with(ResponseTemplate::new(200).set_body_string(BODY))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let client = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "k",
            "grok-voice-transcribe-2.0",
        );
        let r = client
            .transcribe(
                &audio,
                &SttRequest {
                    language: Some("ru".into()),
                    expected: Vec::new(),
                    diarize: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(r.segments.len(), 2);
    }

    #[tokio::test]
    async fn reports_api_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(r#"{"error":"Incorrect API key"}"#),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let client = Client::new(reqwest::Client::new(), &server.uri(), "bad", "m");
        let err = client
            .transcribe(&audio, &SttRequest::default())
            .await
            .unwrap_err();
        assert!(matches!(err, SttError::Api { status: 401, .. }), "{err}");
        assert!(err.to_string().contains("Incorrect API key"));
    }
}
