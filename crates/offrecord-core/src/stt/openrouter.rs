//! OpenRouter speech-to-text: `POST /api/v1/audio/transcriptions` with a
//! JSON body (base64 audio), routed to the model's own provider (ElevenLabs
//! Scribe v2...). With diarization every word carries a speaker
//! label.
//!
//! Diarization is asked for twice: the top-level `diarize` flag (ElevenLabs
//! honours it) and the provider's own option under `provider.options`. Only
//! the JSON body can carry `provider`; the multipart form cannot. Deepgram
//! Nova-3 answered with one speaker for two clearly different voices either
//! way, so only Scribe v2 counts as labeling speakers here.
//!
//! Upstream providers give up after 60 s per request, so audio goes in
//! parts of a few minutes ([`MAX_PART_MS`]); the pipeline
//! sends them in parallel.

use std::path::Path;

use serde::Deserialize;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use super::{
    Capabilities, SpeakerIds, SttError, SttRequest, SttResult, answer_body, error_message,
    secs_to_ms,
};
use crate::transcript::{Segment, SpeakerWord, segments_from_words};

/// Models that label speakers, each with the option its provider reads
/// (`provider.options`). Others are used without speaker labels.
const DIARIZING: &[(&str, &str)] = &[("elevenlabs/scribe-v2", "elevenlabs")];

/// Longest audio per request. Providers answer in a fraction of real time,
/// but OpenRouter stops waiting after 60 s.
const MAX_PART_MS: u64 = 10 * 60_000;

/// The provider of a speaker-labeling model, for its options.
fn provider_slug(model: &str) -> Option<&'static str> {
    DIARIZING
        .iter()
        .find(|(m, _)| *m == model)
        .map(|(_, slug)| *slug)
}

pub fn capabilities(model: &str) -> Capabilities {
    Capabilities {
        diarization: provider_slug(model).is_some(),
        timestamps: true,
        max_upload_bytes: 24 * 1024 * 1024,
        max_duration_ms: Some(MAX_PART_MS),
    }
}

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

    pub fn model(&self) -> &str {
        &self.model
    }

    pub async fn transcribe(&self, audio: &Path, req: &SttRequest) -> Result<SttResult, SttError> {
        let bytes = tokio::fs::read(audio).await?;
        let format = audio
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| if e == "opus" { "ogg" } else { e })
            .unwrap_or("ogg");
        let mut body = json!({
            "model": self.model,
            "input_audio": { "data": BASE64.encode(&bytes), "format": format },
            "response_format": "verbose_json",
        });
        if let Some(slug) = provider_slug(&self.model).filter(|_| req.diarize) {
            body["diarize"] = json!(true);
            body["provider"] = json!({ "options": { slug: { "diarize": true } } });
        }
        if let Some(lang) = req.language.as_deref() {
            body["language"] = json!(lang.split('-').next().unwrap_or(lang));
        }

        let resp = self
            .http
            .post(format!("{}/audio/transcriptions", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await?;
        parse(&answer_body("openrouter", resp).await?)
    }
}

fn parse(body: &str) -> Result<SttResult, SttError> {
    let parse_error = |e: serde_json::Error| SttError::Parse {
        provider: "openrouter",
        message: e.to_string(),
    };
    let raw: serde_json::Value = serde_json::from_str(body).map_err(parse_error)?;
    // OpenRouter can report an upstream failure inside a 200 answer. Without
    // this check it would read as a recording without speech.
    if let Some(error) = raw.get("error").filter(|e| !e.is_null()) {
        let code = error.get("code").and_then(|c| c.as_u64());
        return Err(SttError::Api {
            provider: "openrouter",
            status: code.and_then(|c| u16::try_from(c).ok()).unwrap_or(502),
            message: error_message(body),
            retry_after: None,
        });
    }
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
                original_speaker: None,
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
                original_speaker: None,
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
    use wiremock::matchers::{body_partial_json, header, method, path};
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

    #[test]
    fn an_error_inside_a_200_answer_is_an_error() {
        let err =
            parse(r#"{"error": {"code": 503, "message": "Provider overloaded"}}"#).unwrap_err();
        assert!(matches!(err, SttError::Api { status: 503, .. }), "{err}");
        assert!(err.to_string().contains("Provider overloaded"), "{err}");
        assert!(parse(r#"{"error": "no luck"}"#).is_err());
        // Silence is a valid answer.
        assert!(
            parse(r#"{"text": "", "error": null}"#)
                .unwrap()
                .segments
                .is_empty()
        );
    }

    #[tokio::test]
    async fn asks_for_speakers_from_models_that_label_them() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/transcriptions"))
            .and(header("authorization", "Bearer k"))
            .and(body_partial_json(serde_json::json!({
                "model": "elevenlabs/scribe-v2",
                "response_format": "verbose_json",
                "diarize": true,
                "provider": {"options": {"elevenlabs": {"diarize": true}}},
                "input_audio": {"data": "T2dnUw==", "format": "ogg"}
            })))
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
            expected: Vec::new(),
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
            "openai/whisper-large-v3-turbo",
        );
        let err = client
            .transcribe(&audio, &SttRequest::default())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Insufficient credits"), "{err}");
        assert!(err.should_failover());
    }
}
