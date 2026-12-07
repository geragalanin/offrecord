//! Provider failover for transcription and notes, against mocked APIs.

use std::path::Path;
use std::process::Command;

use chrono::Utc;
use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::meeting::{Media, MediaKind, Meeting, Source, StageStatus};
use offrecord_core::notes::summarize_meeting;
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::secrets;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn audio_meeting(ff: &Ffmpeg, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let ok = Command::new(&ff.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("sine=frequency=300:duration=2")
        .args(["-c:a", "aac"])
        .arg(dir.join("a.m4a"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut m = Meeting::new("Imported call", Source::Imported, Utc::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "a.m4a".into(),
        width: None,
        height: None,
    });
    m.save(dir).unwrap();
}

async fn out_of_balance() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(402)
                .set_body_json(json!({"error": {"message": "Insufficient balance"}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn transcription_and_notes_fall_back_to_the_next_provider() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    for p in ["xai", "openai", "anthropic"] {
        secrets::set_api_key(p, "k").unwrap();
    }

    let xai = out_of_balance().await;
    let anthropic = out_of_balance().await;
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "segments": [
                {"speaker": "A", "start": 0.0, "end": 1.0, "text": "We ship on Friday."},
                {"speaker": "B", "start": 1.2, "end": 1.9, "text": "I'll write the release notes."}
            ]
        })))
        .expect(1)
        .mount(&openai)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt-6.2-sol",
            "choices": [{"finish_reason": "stop", "message": {"content": json!({
                "title": "Release planning",
                "overview": "The team agreed to ship on Friday.",
                "notes_markdown": "## Decisions\n\n- Ship on Friday",
                "action_items": [{"task": "Write the release notes", "owner": "Speaker 2", "due": "", "timestamp": "00:01"}]
            }).to_string()}}]
        })))
        .expect(1)
        .mount(&openai)
        .await;

    let mut cfg = Config::default();
    cfg.endpoints.insert("xai".into(), xai.uri());
    cfg.endpoints.insert("openai".into(), openai.uri());
    cfg.endpoints.insert("anthropic".into(), anthropic.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    audio_meeting(&ff, &dir);

    // Auto: xAI first (out of balance), then OpenAI.
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    let m = Meeting::load(&dir).unwrap();
    let info = m.transcription.unwrap();
    assert_eq!(info.provider, "openai");
    assert_eq!(info.failed.len(), 1);
    assert_eq!(info.failed[0].provider, "xai");
    assert!(info.failed[0].error.contains("Insufficient balance"));

    // Auto: Claude first (out of balance), then OpenAI.
    let notes = summarize_meeting(&dir, &cfg, None).await.unwrap();
    assert_eq!(notes.title, "Release planning");
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.summarize.status, StageStatus::Done);
    assert_eq!(
        m.title, "Release planning",
        "generated title replaces a non-custom one"
    );
    let info = m.summary.unwrap();
    assert_eq!(info.provider, "openai");
    assert_eq!(info.template.as_deref(), Some("general-notes"));
    assert_eq!(info.failed[0].provider, "anthropic");
    let md = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    assert!(md.contains("- [ ] Write the release notes — **Speaker 2** [00:01]"));
}

#[tokio::test]
async fn no_fallback_when_disabled() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    for p in ["xai", "openai"] {
        secrets::set_api_key(p, "k").unwrap();
    }
    let xai = out_of_balance().await;
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&openai)
        .await;

    let mut cfg = Config::default();
    cfg.transcription.provider = Some("xai".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("xai".into(), xai.uri());
    cfg.endpoints.insert("openai".into(), openai.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    audio_meeting(&ff, &dir);
    let err = transcribe_meeting(&dir, &cfg, &ff).await.unwrap_err();
    assert!(err.to_string().contains("402"), "{err}");
}
