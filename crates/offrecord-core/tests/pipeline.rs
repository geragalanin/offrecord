//! Transcription pipeline against a mocked xAI endpoint, with real ffmpeg
//! audio processing and speaker attribution. Skipped without ffmpeg.

use std::path::Path;
use std::process::Command;

use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::index;
use offrecord_core::meeting::{Media, MediaKind, Meeting, Source, StageStatus, Tracks};
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::secrets;
use offrecord_core::time::Timestamp;
use offrecord_core::transcript::Transcript;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// 4 s of audio: a tone in [0,2) s on `first`, in [2,4) s on `second`.
fn tone(ff: &Ffmpeg, out: &Path, first_half: bool) {
    let expr = if first_half {
        "volume='if(lt(t,2),1,0)':eval=frame"
    } else {
        "volume='if(lt(t,2),0,1)':eval=frame"
    };
    let ok = Command::new(&ff.for_test_files().ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("sine=frequency=330:sample_rate=48000:duration=4")
        .args(["-af", expr, "-c:a", "aac", "-b:a", "64k"])
        .arg(out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

const XAI_RESPONSE: &str = r#"{
  "text": "Hello Anna. Hi, how are you?",
  "language": "en",
  "duration": 4.0,
  "words": [
    {"text": "Hello", "start": 0.2, "end": 0.6, "speaker": 0},
    {"text": "Anna.", "start": 0.6, "end": 1.4, "speaker": 0},
    {"text": "Hi,", "start": 2.2, "end": 2.5, "speaker": 1},
    {"text": "how", "start": 2.5, "end": 2.8, "speaker": 1},
    {"text": "are", "start": 2.8, "end": 3.0, "speaker": 1},
    {"text": "you?", "start": 3.0, "end": 3.6, "speaker": 1}
  ]
}"#;

#[tokio::test]
async fn transcribes_and_attributes_a_recorded_meeting() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("xai", "test-key").unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/stt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(XAI_RESPONSE))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("lib");
    let dir = lib.join("2026").join("2026-12-08 10.00 Sync");
    std::fs::create_dir_all(dir.join("tracks")).unwrap();
    // Mic (the user) talks first, the meeting tab (Anna) second.
    tone(&ff, &dir.join("tracks/mic.m4a"), true);
    tone(&ff, &dir.join("tracks/remote.m4a"), false);
    std::fs::copy(dir.join("tracks/mic.m4a"), dir.join("audio.m4a")).unwrap();
    std::fs::write(
        dir.join("speaker-hints.jsonl"),
        r#"{"kind":"participants","t":1,"participants":[{"id":"a","name":"Anna","is_self":false},{"id":"g","name":"Georgy","is_self":true}],"others":1}"#,
    )
    .unwrap();

    let mut m = Meeting::new("Sync", Source::Recorded, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "audio.m4a".into(),
        width: None,
        height: None,
    });
    m.tracks = Some(Tracks {
        mic: "tracks/mic.m4a".into(),
        remote: "tracks/remote.m4a".into(),
    });
    m.duration_ms = Some(4000);
    m.save(&dir).unwrap();

    let mut cfg = Config::default();
    cfg.transcription.provider = Some("xai".into());
    cfg.transcription.base_url = Some(server.uri());

    let usage = transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    assert_eq!(usage.provider, "xai");
    assert!(usage.cost_usd.unwrap() > 0.0);

    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.usage.len(), 1);
    assert_eq!(m.stages.transcribe.status, StageStatus::Done);
    assert_eq!(m.language.as_deref(), Some("en"));
    assert_eq!(m.speakers["s1"].name, "Georgy");
    assert!(m.speakers["s1"].is_me);
    assert_eq!(m.speakers["s2"].name, "Anna");
    assert_eq!(m.participants.len(), 2);
    assert_eq!(m.transcription.as_ref().unwrap().provider, "xai");

    let t = Transcript::load(&dir).unwrap();
    assert_eq!(t.segments.len(), 2);
    let md = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
    assert!(md.contains("**Georgy** [00:00]\nHello Anna."), "{md}");
    assert!(md.contains("**Anna** [00:02]\nHi, how are you?"), "{md}");
    assert!(dir.join("raw/stt-xai.json").exists());
    assert!(!dir.join(".work").exists());

    let mut conn = index::open(&tmp.path().join("index.db")).unwrap();
    index::rebuild(&mut conn, &lib).unwrap();
    let hits = index::search(&conn, "how are", 5).unwrap();
    assert_eq!(hits[0].speaker.as_deref(), Some("Anna"));
}

#[tokio::test]
async fn failed_transcription_is_recorded_in_meeting_json() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("xai", "bad").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_string(r#"{"error":"bad key"}"#))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    tone(&ff, &dir.join("a.m4a"), true);
    let mut m = Meeting::new("X", Source::Imported, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "a.m4a".into(),
        width: None,
        height: None,
    });
    m.save(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("xai".into());
    cfg.transcription.base_url = Some(server.uri());

    let err = transcribe_meeting(&dir, &cfg, &ff).await.unwrap_err();
    assert!(err.to_string().contains("bad key"));
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.transcribe.status, StageStatus::Failed);
    assert!(m.stages.transcribe.error.unwrap().contains("401"));
}
