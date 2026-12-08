//! OpenRouter speech-to-text: `POST /api/v1/audio/transcriptions`, the
//! OpenAI-style multipart form, routed to the model's own provider
//! (ElevenLabs Scribe, Deepgram Nova, NVIDIA Nemotron...). With `diarize`
//! every word carries a speaker label.
//!
//! Upstream providers give up after 60 s per request, so audio goes in
//! parts of a few minutes (see [`Client::max_duration_ms`]); the pipeline
//! sends them in parallel.

use std::path::Path;

use serde::Deserialize;

use super::{SpeakerIds, SttError, SttRequest, SttResult, audio_part, error_message, secs_to_ms};
use crate::transcript::{Segment, SpeakerWord, segments_from_words};

/// Models that label speakers (OpenRouter's catalog lists `diarize` for
/// them). Others are used without speaker labels.
const DIARIZING: &[&str] = &[
    "elevenlabs/scribe-v2",
    "deepgram/nova-3",
    "nvidia/nemotron-3.5-transcribe",
    "microsoft/mai-transcribe-2.5",
    "microsoft/mai-transcribe-2",
];

/// Longest audio per request. Providers answer in a fraction of real time,
/// but OpenRouter stops waiting after 60 s.
const MAX_PART_MS: u64 = 10 * 60_000;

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
    text: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    segments: Vec<RawSegment>,
    #[serde(default)]
    words: Vec<RawWord>,
}

#[derive(Deserialize)]
struct RawSegment {
    start: f64,
    end: f64,
    text: String,
    #[serde(default)]
    speaker: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawWord {
    #[serde(alias = "text")]
    word: String,
    start: f64,
    end: f64,
    #[serde(default)]
    speaker: Option<serde_json::Value>,
    #[serde(default)]
    speaker_label: Option<String>,
}

impl RawWord {
    fn label(&self) -> Option<String> {
        self.speaker_label
            .clone()
            .or_else(|| self.speaker.as_ref().map(label))
    }
}

/// A speaker index or name as a plain string (`0`, `"speaker_1"`).
fn label(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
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

    pub fn diarizes(&self) -> bool {
        DIARIZING.contains(&self.model.as_str())
    }

    pub fn max_duration_ms(&self) -> Option<u64> {
        Some(MAX_PART_MS)
    }

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let mut form = reqwest::multipart::Form::new()
            .text("model", self.model.clone())
            .text("response_format", "verbose_json");
        if req.diarize && self.diarizes() {
            // Labels every word with its speaker (and adds word timings).
            form = form.text("diarize", "true");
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
                provider: "openrouter",
                status: status.as_u16(),
                message: error_message(&body),
            });
        }
        parse(&body)
    }
}

fn parse(body: &str) -> Result<SttResult, SttError> {
    let parse_error = |e: serde_json::Error| SttError::Parse {
        provider: "openrouter",
        message: e.to_string(),
    };
    let raw: serde_json::Value = serde_json::from_str(body).map_err(parse_error)?;
    let resp: Response = serde_json::from_value(raw.clone()).map_err(parse_error)?;
    let mut ids = SpeakerIds::new();

    // Words carry the speakers when diarizing, and the best timings anyway.
    let segments = if !resp.words.is_empty()
        && (resp.words.iter().any(|w| w.label().is_some()) || resp.segments.is_empty())
    {
        let words: Vec<SpeakerWord> = resp
            .words
            .iter()
            .map(|w| SpeakerWord {
                start_ms: secs_to_ms(w.start),
                end_ms: secs_to_ms(w.end),
                text: w.word.clone(),
                speaker: w.label().map(|l| ids.get(&l)),
            })
            .collect();
        segments_from_words(&words)
    } else {
        resp.segments
            .iter()
            .filter(|s| !s.text.trim().is_empty())
            .map(|s| Segment {
                start_ms: secs_to_ms(s.start),
                end_ms: secs_to_ms(s.end),
                speaker: s.speaker.as_ref().map(|v| ids.get(&label(v))),
                text: s.text.trim().to_string(),
                words: Vec::new(),
            })
            .collect()
    };
    let segments = if segments.is_empty() {
        resp.text
            .filter(|t| !t.trim().is_empty())
            .map(|text| Segment {
                start_ms: 0,
                end_ms: resp.duration.map(secs_to_ms).unwrap_or(0),
                speaker: None,
                text: text.trim().to_string(),
                words: Vec::new(),
            })
            .into_iter()
            .collect()
    } else {
        segments
    };
    Ok(SttResult {
        language: resp.language,
        segments,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn speaker_labelled_words_become_segments() {
        let r = parse(
            r#"{
              "language": "en",
              "text": "Hello there. Hi, how are you?",
              "segments": [{"start": 0.0, "end": 3.1, "text": "Hello there. Hi, how are you?"}],
              "words": [
                {"word": "Hello", "start": 0.0, "end": 0.4, "speaker": 0},
                {"word": "there.", "start": 0.4, "end": 1.2, "speaker": 0},
                {"word": "Hi,", "start": 1.5, "end": 1.8, "speaker": 1},
                {"word": "how", "start": 1.9, "end": 2.1, "speaker": 1},
                {"word": "are", "start": 2.1, "end": 2.3, "speaker": 1},
                {"word": "you?", "start": 2.3, "end": 3.1, "speaker": 1}
              ],
              "usage": {"seconds": 3.1, "cost": 0.0002}
            }"#,
        )
        .unwrap();
        assert_eq!(r.language.as_deref(), Some("en"));
        let lines: Vec<(Option<&str>, &str)> = r
            .segments
            .iter()
            .map(|s| (s.speaker.as_deref(), s.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (Some("s1"), "Hello there."),
                (Some("s2"), "Hi, how are you?")
            ]
        );
        assert_eq!(r.segments[1].start_ms, 1_500);
        assert_eq!(r.segments[1].words.len(), 4);
    }

    #[test]
    fn named_speakers_and_segment_only_answers_work_too() {
        let r = parse(
            r#"{"words": [
                {"text": "Ja", "start": 0.0, "end": 0.3, "speaker_label": "speaker_1"},
                {"text": "nein", "start": 2.0, "end": 2.3, "speaker_label": "speaker_2"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(r.segments.len(), 2);
        assert_ne!(r.segments[0].speaker, r.segments[1].speaker);

        let r = parse(
            r#"{"segments": [{"start": 1.0, "end": 2.0, "text": " Hello. ", "speaker": "A"}]}"#,
        )
        .unwrap();
        assert_eq!(r.segments[0].text, "Hello.");
        assert_eq!(r.segments[0].speaker.as_deref(), Some("s1"));

        let r = parse(r#"{"text": "Just text.", "duration": 4.0}"#).unwrap();
        assert_eq!(r.segments[0].end_ms, 4_000);
    }

    #[tokio::test]
    async fn asks_for_speakers_from_models_that_label_them() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/transcriptions"))
            .and(header("authorization", "Bearer k"))
            .and(body_string_contains("elevenlabs/scribe-v2"))
            .and(body_string_contains("name=\"diarize\""))
            .and(body_string_contains("verbose_json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "words": [{"word": "Hi", "start": 0.0, "end": 0.5, "speaker": 0}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let audio = tmp.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let client = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "k",
            "elevenlabs/scribe-v2",
        );
        let req = SttRequest {
            language: None,
            diarize: true,
        };
        let r = client.transcribe(&audio, &req).await.unwrap();
        assert_eq!(r.segments[0].speaker.as_deref(), Some("s1"));
    }

    #[tokio::test]
    async fn errors_carry_the_provider_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(402).set_body_json(serde_json::json!({
                "error": {"message": "Insufficient credits"}
            })))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let audio = tmp.path().join("a.ogg");
        std::fs::write(&audio, b"OggS").unwrap();
        let client = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "k",
            "deepgram/nova-3",
        );
        let err = client
            .transcribe(&audio, &SttRequest::default())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Insufficient credits"), "{err}");
        assert!(err.should_failover());
    }
}
