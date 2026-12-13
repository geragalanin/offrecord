//! OpenAI speech-to-text: `POST /v1/audio/transcriptions`.
//!
//! `gpt-4o-transcribe-diarize` returns speaker-labeled segments
//! (`diarized_json`); `whisper-1` returns timestamped segments
//! (`verbose_json`) without speakers. OpenAI plans to shut both down on
//! 2027-02-26; its replacement (`gpt-transcribe`) returns text without
//! timestamps, so it is not used for meetings yet.

use std::path::Path;

use serde::Deserialize;

use super::{SpeakerIds, SttError, SttRequest, SttResult, audio_part, error_message, secs_to_ms};
use crate::transcript::Segment;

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
    segments: Vec<RawSegment>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Deserialize)]
struct RawSegment {
    #[serde(default)]
    speaker: Option<String>,
    start: f64,
    end: f64,
    text: String,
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

    pub fn diarizes(&self) -> bool {
        self.model.contains("diarize")
    }

    /// The gpt-4o transcription models take at most 1400 s of audio per
    /// request ("... longer than 1400 seconds which is the maximum for this
    /// model"); Whisper is limited by file size only.
    pub fn max_duration_ms(&self) -> Option<u64> {
        (!self.model.starts_with("whisper")).then_some(1_400_000)
    }

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let mut form = reqwest::multipart::Form::new().text("model", self.model.clone());
        if self.diarizes() {
            form = form
                .text("response_format", "diarized_json")
                .text("chunking_strategy", "auto");
        } else {
            form = form
                .text("response_format", "verbose_json")
                .text("timestamp_granularities[]", "segment");
        }
        if let Some(lang) = req.language.as_deref() {
            form = form.text(
                "language",
                lang.split('-').next().unwrap_or(lang).to_string(),
            );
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
    let raw: serde_json::Value = serde_json::from_str(body).map_err(|e| SttError::Parse {
        provider: "openai",
        message: e.to_string(),
    })?;
    let resp: Response = serde_json::from_value(raw.clone()).map_err(|e| SttError::Parse {
        provider: "openai",
        message: e.to_string(),
    })?;
    let mut ids = SpeakerIds::new();
    let mut segments: Vec<Segment> = resp
        .segments
        .into_iter()
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| Segment {
            start_ms: secs_to_ms(s.start),
            end_ms: secs_to_ms(s.end),
            speaker: s.speaker.map(|sp| ids.get(&sp)),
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
        language: resp.language,
        segments,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const DIARIZED: &str = r#"{
      "text": "Hello. Hi.",
      "segments": [
        {"type": "transcript.text.segment", "id": "seg_0", "speaker": "A", "start": 0.0, "end": 1.4, "text": " Hello."},
        {"type": "transcript.text.segment", "id": "seg_1", "speaker": "B", "start": 1.6, "end": 2.2, "text": "Hi."},
        {"type": "transcript.text.segment", "id": "seg_2", "speaker": "A", "start": 2.5, "end": 3.0, "text": "Bye."}
      ]
    }"#;

    #[test]
    fn parses_diarized_segments() {
        let r = parse(DIARIZED).unwrap();
        let speakers: Vec<_> = r
            .segments
            .iter()
            .map(|s| s.speaker.clone().unwrap())
            .collect();
        assert_eq!(speakers, ["s1", "s2", "s1"]);
        assert_eq!(r.segments[0].text, "Hello.");
        assert_eq!(r.segments[1].start_ms, 1600);
    }

    #[test]
    fn falls_back_to_plain_text() {
        let r = parse(r#"{"text":"Just text","duration":4.0}"#).unwrap();
        assert_eq!(r.segments.len(), 1);
        assert_eq!(r.segments[0].end_ms, 4000);
    }

    #[tokio::test]
    async fn requests_diarized_json() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/transcriptions"))
            .and(body_string_contains("diarized_json"))
            .and(body_string_contains("chunking_strategy"))
            .respond_with(ResponseTemplate::new(200).set_body_string(DIARIZED))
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
            "gpt-4o-transcribe-diarize",
        );
        assert!(client.diarizes());
        let r = client
            .transcribe(
                &audio,
                &SttRequest {
                    language: None,
                    diarize: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(r.segments.len(), 3);
    }
}
