//! Long recordings go to providers in parts: cut by the provider's limits,
//! and cut again when a provider turns a part down as too long.

use std::path::Path;
use std::process::Command;

use offrecord_core::audio::{self, UploadLimits};
use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::meeting::{Media, MediaKind, Meeting, Source};
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::secrets;
use offrecord_core::time::Timestamp;
use offrecord_core::transcript::Transcript;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// `seconds` of tone, silent for one second every ten (pauses to cut in).
fn speechlike(ff: &Ffmpeg, out: &Path, seconds: u32) {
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
        .arg(format!(
            "sine=frequency=300:sample_rate=48000:duration={seconds}"
        ))
        .args([
            "-af",
            "volume='if(lt(mod(t,10),9),1,0)':eval=frame",
            "-c:a",
            "aac",
        ])
        .arg(out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

#[test]
fn parts_respect_the_limits_and_cover_the_recording() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("call.m4a");
    speechlike(&ff, &source, 300);
    let duration = ff.probe(&source).unwrap().duration_ms.unwrap();

    // A provider that takes at most 150 s per request.
    let limits = UploadLimits {
        max_bytes: 24 * 1024 * 1024,
        max_duration_ms: Some(150_000),
    };
    let count = audio::part_count(audio::upload_size(duration, 16), duration, limits);
    let envelope = audio::loudness_envelope(&ff, &source).unwrap();
    let parts: Vec<_> = audio::plan_parts(&envelope, duration, count)
        .into_iter()
        .map(|r| audio::encode_part(&ff, &source, tmp.path(), "mix", 16, r).unwrap())
        .collect();
    assert!(parts.len() >= 3, "{} parts", parts.len());
    assert_eq!(parts[0].start_ms, 0);
    assert_eq!(parts.last().unwrap().end_ms, duration);
    for pair in parts.windows(2) {
        // Each part runs into the next one (the overlap links speakers).
        assert!(pair[0].end_ms > pair[1].start_ms);
        assert!(pair[0].start_ms < pair[1].start_ms);
    }
    for p in &parts {
        let len = ff.probe(&p.path).unwrap().duration_ms.unwrap();
        assert!(len <= 150_000, "a part of {len} ms");
        assert!(
            len.abs_diff(p.end_ms - p.start_ms) < 200,
            "cut exactly: {len} vs {}",
            p.end_ms - p.start_ms
        );
    }
}

#[tokio::test]
async fn a_part_turned_down_as_too_long_is_halved_and_retried() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {"message": "audio duration 180 seconds is longer than 100 seconds which is the maximum for this model"}
        })))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "segments": [{"speaker": "A", "start": 1.0, "end": 3.0, "text": "Hello."}]
        })))
        .expect(2)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    speechlike(&ff, &dir.join("a.m4a"), 180);
    let mut m = Meeting::new("Long call", Source::Imported, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "a.m4a".into(),
        width: None,
        height: None,
    });
    m.save(&dir).unwrap();

    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.endpoints.insert("openrouter".into(), server.uri());
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();

    let t: Transcript =
        serde_json::from_str(&std::fs::read_to_string(dir.join("transcript.json")).unwrap())
            .unwrap();
    let starts: Vec<u64> = t.segments.iter().map(|s| s.start_ms).collect();
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(starts[0], 1_000);
    // The second half starts at a pause near the middle (90 s).
    assert!(
        (60_000..=120_000).contains(&(starts[1] - 1_000)),
        "{starts:?}"
    );
}

/// How long the mocked provider takes to answer: well over what a slow CI
/// machine needs to encode a part (4.4 s on the Intel Mac).
const ANSWER: std::time::Duration = std::time::Duration::from_secs(15);

/// Notes when each request arrives, then answers after a delay.
struct Arrivals(std::sync::Arc<std::sync::Mutex<Vec<std::time::Instant>>>);

impl wiremock::Respond for Arrivals {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        self.0.lock().unwrap().push(std::time::Instant::now());
        ResponseTemplate::new(200)
            .set_delay(ANSWER)
            .set_body_json(json!({
                "segments": [{"speaker": "A", "start": 1.0, "end": 3.0, "text": "Hello."}]
            }))
    }
}

#[tokio::test]
async fn parts_are_sent_at_the_same_time() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    let arrivals = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(Arrivals(arrivals.clone()))
        .mount(&server)
        .await;

    // 15 minutes: over the 10 OpenRouter takes per request, so two parts.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    speechlike(&ff, &dir.join("a.m4a"), 900);
    let mut m = Meeting::new("Long call", Source::Imported, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "a.m4a".into(),
        width: None,
        height: None,
    });
    m.save(&dir).unwrap();

    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.endpoints.insert("openrouter".into(), server.uri());
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();

    let times = arrivals.lock().unwrap().clone();
    assert_eq!(times.len(), 2);
    // Sent one after the other, the second would come only after the first
    // answer. Encoding a part alone takes seconds on a slow CI machine.
    let gap = times[1].duration_since(times[0]);
    assert!(gap < ANSWER, "parts sent {gap:?} apart");
}

#[tokio::test]
async fn a_short_recording_is_sent_again_after_a_timeout() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(504).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "segments": [{"speaker": "A", "start": 1.0, "end": 3.0, "text": "Hello."}]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    speechlike(&ff, &dir.join("a.m4a"), 10);
    let mut m = Meeting::new("Short call", Source::Imported, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "a.m4a".into(),
        width: None,
        height: None,
    });
    m.save(&dir).unwrap();

    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.endpoints.insert("openrouter".into(), server.uri());
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
}
