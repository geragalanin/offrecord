//! Models that return text without times (`gpt-transcribe`) get a recording
//! one line of speech at a time, against a mocked OpenAI.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use offrecord_core::audio;
use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::meeting::{Media, MediaKind, Meeting, Source, StageStatus, Tracks};
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::secrets;
use offrecord_core::time::Timestamp;
use offrecord_core::transcript::Transcript;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// `seconds` of audio with a trembling tone (loudness moves as in speech)
/// in each of `talk`, in seconds.
fn talking(ff: &Ffmpeg, out: &Path, seconds: u32, talk: &[(f64, f64)]) {
    let on = if talk.is_empty() {
        "0".to_string()
    } else {
        talk.iter()
            .map(|(a, b)| format!("between(t,{a},{b})"))
            .collect::<Vec<_>>()
            .join("+")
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
        .arg(format!(
            "sine=frequency=330:sample_rate=48000:duration={seconds}"
        ))
        .args([
            "-af",
            &format!("tremolo=f=4:d=0.95,volume='{on}':eval=frame"),
        ])
        .args(["-c:a", "aac", "-b:a", "64k"])
        .arg(out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

/// Answers with the name of the file it got, which says where in which track
/// the audio is from ("mic-750-2250"); lines of `unclear` come back empty.
struct Echo {
    unclear: &'static str,
}

fn file_name(request: &Request) -> String {
    let body = String::from_utf8_lossy(&request.body);
    let from = body.find("filename=\"").expect("a file") + "filename=\"".len();
    let name = &body[from..];
    let name = &name[..name.find('"').unwrap()];
    name.split('.').next().unwrap().to_string()
}

impl Respond for Echo {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let name = file_name(request);
        let unclear = !self.unclear.is_empty() && name.starts_with(self.unclear);
        ResponseTemplate::new(200).set_body_json(json!({
            "text": if unclear { "" } else { &name },
            // The short first line is taken for another language.
            "languages": [{"code": if name.starts_with("mic-") { "en" } else { "de" }}],
        }))
    }
}

fn meeting(dir: &Path, source: Source, tracks: bool) {
    let mut m = Meeting::new("Sync", source, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Audio,
        file: "audio.m4a".into(),
        width: None,
        height: None,
    });
    if tracks {
        m.tracks = Some(Tracks {
            mic: "tracks/mic.m4a".into(),
            remote: "tracks/remote.m4a".into(),
        });
    }
    m.save(dir).unwrap();
}

fn config(server: &MockServer) -> Config {
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openai".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openai".into(), server.uri());
    cfg
}

fn near(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= 150
}

#[tokio::test]
async fn a_call_becomes_timed_lines_of_the_user_and_the_others() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(Echo { unclear: "" })
        .expect(3)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(dir.join("tracks")).unwrap();
    // The user asks, Anna answers, the user goes on.
    talking(
        &ff,
        &dir.join("tracks/mic.m4a"),
        16,
        &[(1.0, 4.0), (9.0, 14.0)],
    );
    talking(&ff, &dir.join("tracks/remote.m4a"), 16, &[(5.0, 7.0)]);
    std::fs::copy(dir.join("tracks/mic.m4a"), dir.join("audio.m4a")).unwrap();
    std::fs::write(
        dir.join("speaker-hints.jsonl"),
        r#"{"kind":"participants","t":1,"participants":[{"id":"a","name":"Anna","is_self":false},{"id":"g","name":"Georgy","is_self":true}],"others":1}"#,
    )
    .unwrap();
    meeting(&dir, Source::Recorded, true);

    let usage = transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap();

    let t = Transcript::load(&dir).unwrap();
    assert_eq!(t.model, "gpt-transcribe");
    let who: Vec<_> = t.segments.iter().map(|s| s.speaker.as_deref()).collect();
    assert_eq!(who, [Some("me"), Some("remote"), Some("me")]);
    for (s, (from, to)) in t
        .segments
        .iter()
        .zip([(1000, 4000), (5000, 7000), (9000, 14_000)])
    {
        assert!(near(s.start_ms, from) && near(s.end_ms, to), "{s:?}");
    }
    assert!(
        t.segments[1].text.starts_with("remote-"),
        "{:?}",
        t.segments[1]
    );
    // The language spoken longest, not the first one heard.
    assert_eq!(t.language.as_deref(), Some("en"));

    let m = Meeting::load(&dir).unwrap();
    assert!(m.speakers["me"].is_me);
    assert_eq!(m.speakers["me"].name, "Georgy");
    assert_eq!(m.speakers["remote"].name, "Anna");
    let md = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
    assert!(md.contains("**Anna** [00:05]"), "{md}");

    // Only the speech is sent and paid for: 10 s with a little room, not
    // two tracks of 16 s.
    let sent = usage.audio_ms.unwrap();
    assert!((10_000..12_500).contains(&sent), "{sent}");
    let expected = 0.27 * sent as f64 / 3_600_000.0;
    assert!((usage.cost_usd.unwrap() - expected).abs() < 1e-9);

    // The raw answers say which line each is for.
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("raw/stt-openai.json")).unwrap()).unwrap();
    assert_eq!(raw["strategy"], "split");
    assert_eq!(raw["responses"].as_array().unwrap().len(), 3);
    assert_eq!(raw["lines"][1]["speaker"], "remote");
}

#[tokio::test]
async fn an_import_gets_times_but_no_speakers() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Echo { unclear: "mix-0" })
        .expect(2)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    // The first sound turns out not to be words.
    talking(&ff, &dir.join("audio.m4a"), 12, &[(0.0, 1.0), (5.0, 8.0)]);
    meeting(&dir, Source::Imported, false);
    transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap();
    let t = Transcript::load(&dir).unwrap();
    assert_eq!(t.segments.len(), 1);
    assert_eq!(t.segments[0].speaker, None);
    assert!(near(t.segments[0].start_ms, 5000));
}

#[tokio::test]
async fn a_recording_nobody_speaks_in_costs_nothing() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(dir.join("tracks")).unwrap();
    talking(&ff, &dir.join("tracks/mic.m4a"), 5, &[]);
    talking(&ff, &dir.join("tracks/remote.m4a"), 5, &[]);
    talking(&ff, &dir.join("audio.m4a"), 5, &[]);
    meeting(&dir, Source::Recorded, true);
    let usage = transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap();
    assert_eq!(usage.cost_usd, Some(0.0));
    assert!(Transcript::load(&dir).unwrap().segments.is_empty());
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.transcribe.status, StageStatus::Done);
}

/// Busy for the first request, then answers.
struct BusyOnce(AtomicUsize);

impl Respond for BusyOnce {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            return ResponseTemplate::new(429)
                .set_body_json(json!({"error": {"message": "Rate limit reached"}}));
        }
        Echo { unclear: "" }.respond(request)
    }
}

#[tokio::test]
async fn a_busy_moment_does_not_fail_the_meeting() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(BusyOnce(AtomicUsize::new(0)))
        .expect(4)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk = [(0.0, 1.0), (4.0, 5.0), (8.0, 9.0)];
    talking(&ff, &dir.join("audio.m4a"), 12, &talk);
    meeting(&dir, Source::Imported, false);
    transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap();
    assert_eq!(Transcript::load(&dir).unwrap().segments.len(), 3);
}

/// The languages a request says to expect.
fn expected(request: &Request) -> Vec<String> {
    let body = String::from_utf8_lossy(&request.body);
    body.split("name=\"languages[]\"")
        .skip(1)
        .map(|rest| rest.trim_start().lines().next().unwrap().to_string())
        .collect()
}

/// Hears Russian in long lines, and in short ones only when told to.
struct Polyglot;

impl Respond for Polyglot {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let long = file_name(request).starts_with("mix-0-");
        let (text, code) = if long || expected(request) == ["ru"] {
            ("Да.", "ru")
        } else {
            ("Yeah.", "en")
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "text": text,
            "languages": [{"code": code}],
            "usage": {"type": "duration", "seconds": 2},
        }))
    }
}

#[tokio::test]
async fn short_lines_are_heard_in_the_language_of_the_long_ones() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Polyglot)
        .expect(3)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk = [(0.0, 5.0), (8.0, 8.5), (11.0, 11.5)];
    talking(&ff, &dir.join("audio.m4a"), 14, &talk);
    meeting(&dir, Source::Imported, false);
    let usage = transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap();
    let t = Transcript::load(&dir).unwrap();
    let texts: Vec<&str> = t.segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["Да.", "Да.", "Да."]);
    assert_eq!(t.language.as_deref(), Some("ru"));
    // Counted as billed, not as sent.
    assert_eq!(usage.audio_ms, Some(6_000));
}

/// Never answers for the line that starts at 6 s (with room: 5.75 s), or for
/// any, and says not to wait before asking again.
struct Picky {
    all: bool,
    status: u16,
}

impl Respond for Picky {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.all || file_name(request).starts_with("mix-57") {
            return ResponseTemplate::new(self.status)
                .insert_header("retry-after", "0")
                .set_body_json(json!({"error": {"message": "Audio file might be corrupted"}}));
        }
        Echo { unclear: "" }.respond(request)
    }
}

#[tokio::test]
async fn one_lost_line_does_not_lose_the_others() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk: Vec<(f64, f64)> = (0..12)
        .map(|i| (i as f64 * 3.0, i as f64 * 3.0 + 1.0))
        .collect();
    talking(&ff, &dir.join("audio.m4a"), 36, &talk);

    // Turned down, or failing however often it is asked.
    for status in [400, 500] {
        meeting(&dir, Source::Imported, false);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(Picky { all: false, status })
            .mount(&server)
            .await;
        transcribe_meeting(&dir, &config(&server), &ff)
            .await
            .unwrap();
        let t = Transcript::load(&dir).unwrap();
        assert_eq!(t.segments.len(), 12, "{status}");
        // The gap shows, at its time.
        assert_eq!(t.segments[2].text, "[not transcribed]");
        assert!(near(t.segments[2].start_ms, 6000));
        let other = |s: &offrecord_core::transcript::Segment| s.text.starts_with("mix-");
        assert_eq!(t.segments.iter().filter(|s| other(s)).count(), 11);

        // A provider that does so with everything has failed.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(Picky { all: true, status })
            .mount(&server)
            .await;
        let e = transcribe_meeting(&dir, &config(&server), &ff)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("corrupted"), "{e}");
    }
}

/// Away for a while: until the lines under way have used up their retries.
struct Away {
    asked: AtomicUsize,
    until: usize,
}

impl Respond for Away {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.asked.fetch_add(1, Ordering::SeqCst) < self.until {
            return ResponseTemplate::new(503).insert_header("retry-after", "0");
        }
        Echo { unclear: "" }.respond(request)
    }
}

#[tokio::test]
async fn lines_lost_while_the_service_was_away_are_asked_for_again() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk: Vec<(f64, f64)> = (0..40)
        .map(|i| (i as f64 * 3.0, i as f64 * 3.0 + 1.0))
        .collect();
    talking(&ff, &dir.join("audio.m4a"), 120, &talk);
    let run = async |until: usize| {
        let server = MockServer::start().await;
        let asked = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .respond_with(Away { asked, until })
            .mount(&server)
            .await;
        meeting(&dir, Source::Imported, false);
        let result = transcribe_meeting(&dir, &config(&server), &ff).await;
        (result, server.received_requests().await.unwrap().len())
    };
    // Sixteen lines at a time, four requests each: far more than the one line
    // in fifty that may be missing in the end.
    let (result, _) = run(16 * 4).await;
    result.unwrap();
    let t = Transcript::load(&dir).unwrap();
    let heard = t.segments.iter().filter(|s| s.text.starts_with("mix-"));
    assert_eq!(heard.count(), 40, "{:?}", t.segments);
    // Away for good: given up before every line was tried.
    let (result, asked) = run(usize::MAX).await;
    assert!(result.is_err());
    assert!(asked < 40 * 4, "{asked} requests");
}

/// The key stops working at the first request; the others are told to wait.
struct KeyRevoked(AtomicUsize);

impl Respond for KeyRevoked {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => ResponseTemplate::new(401)
                .set_delay(std::time::Duration::from_millis(500))
                .set_body_json(json!({"error": {"message": "Incorrect API key"}})),
            _ => ResponseTemplate::new(429).insert_header("retry-after", "60"),
        }
    }
}

#[tokio::test]
async fn a_bad_key_ends_it_without_waiting_for_the_rest() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(KeyRevoked(AtomicUsize::new(0)))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk: Vec<(f64, f64)> = (0..40)
        .map(|i| (i as f64 * 3.0, i as f64 * 3.0 + 1.0))
        .collect();
    talking(&ff, &dir.join("audio.m4a"), 120, &talk);
    meeting(&dir, Source::Imported, false);
    let started = std::time::Instant::now();
    let e = transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Incorrect API key"), "{e}");
    // Less than one such wait, with time to encode on a slow machine.
    assert!(started.elapsed().as_secs() < 50, "{:?}", started.elapsed());
    // Nobody asked twice.
    let asked = server.received_requests().await.unwrap().len();
    assert!(asked <= 16, "{asked} requests");
}

#[test]
fn an_upload_has_silence_until_the_sound_begins() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let file = |name: &str| tmp.path().join(name).display().to_string();
    // The sound begins 3 s into the video, with speech 2 s later.
    talking(&ff, &tmp.path().join("sound.m4a"), 8, &[(2.0, 4.0)]);
    let (sound, video) = (file("sound.m4a"), file("video.mp4"));
    let picture = "color=c=gray:s=160x90:r=5:d=11";
    let args = ["-f", "lavfi", "-i", picture, "-itsoffset", "3", "-i"];
    let codecs = ["-map", "0:v", "-map", "1:a", "-c:v", "mpeg4", "-c:a"];
    ff.for_test_files()
        .run([&args[..], &[&sound], &codecs, &["copy", &video]].concat())
        .unwrap();

    // Services read the samples, not when the file says they start.
    let heard_at = |start_ms, end_ms| {
        let range = audio::PartRange { start_ms, end_ms };
        let part = audio::encode_part(&ff, video.as_ref(), tmp.path(), "mix", 16, range);
        let (part, samples) = (part.unwrap().path.display().to_string(), file("raw"));
        ff.for_test_files()
            .run([
                "-i", &part, "-f", "s16le", "-ac", "1", "-ar", "16000", &samples,
            ])
            .unwrap();
        let bytes = std::fs::read(&samples).unwrap();
        let loud = |b: &[u8; 2]| i16::from_le_bytes(*b).unsigned_abs() > 1500;
        start_ms + bytes.as_chunks().0.iter().position(loud).unwrap() as u64 / 16
    };
    let whole = heard_at(0, 11_000);
    assert!(near(whole, 5000), "{whole}");
    let cut = heard_at(4_000, 11_000);
    assert!(near(cut, 5000), "{cut}");
}

/// Transcribes a video whose sound or picture starts late (seconds) and has
/// speech at `talk` of the sound. Returns where the line is and how many
/// loud frames (50 ms) of it were sent.
async fn late_video(ff: &Ffmpeg, sound: &str, picture: &str, talk: (f64, f64)) -> (u64, usize) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Echo { unclear: "" })
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let track = tmp.path().join("sound.m4a");
    talking(ff, &track, 8, &[talk]);
    let ok = Command::new(&ff.for_test_files().ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-itsoffset", picture, "-f", "lavfi", "-i"])
        .arg("color=c=gray:s=160x90:r=5:d=11")
        .args(["-itsoffset", sound, "-i"])
        .arg(&track)
        .args([
            "-map", "0:v", "-map", "1:a", "-c:v", "mpeg4", "-c:a", "copy",
        ])
        .arg(dir.join("video.mp4"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut m = Meeting::new("Import", Source::Imported, Timestamp::now());
    m.media = Some(Media {
        kind: MediaKind::Video,
        file: "video.mp4".into(),
        width: Some(160),
        height: Some(90),
    });
    m.save(&dir).unwrap();
    transcribe_meeting(&dir, &config(&server), ff)
        .await
        .unwrap();
    let sent = server.received_requests().await.unwrap();
    let body = &sent[0].body;
    let audio = body
        .windows(4)
        .position(|w| w == b"OggS" || w == b"ID3\x03")
        .expect("audio");
    let part = tmp.path().join("sent.ogg");
    std::fs::write(&part, &body[audio..]).unwrap();
    let heard = audio::loudness_envelope(ff, &part).unwrap();
    let loud = heard.iter().filter(|v| **v > 0.01).count();
    (Transcript::load(&dir).unwrap().segments[0].start_ms, loud)
}

#[tokio::test]
async fn sound_and_picture_that_start_apart_lose_no_words() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    // The sound begins 3 s into the video: two seconds of speech, 40 frames
    // (the tone trembles, so not all are loud), on the player's clock.
    let (start, loud) = late_video(&ff, "3", "0", (2.0, 4.0)).await;
    assert!(near(start, 5000), "{start}");
    assert!(loud > 25, "only {loud} loud frames were sent");
    // The picture begins 2 s into it, after the first words.
    let (start, loud) = late_video(&ff, "0", "2", (0.5, 2.5)).await;
    assert!(near(start, 500), "{start}");
    assert!(loud > 25, "only {loud} loud frames were sent");
}

#[tokio::test]
async fn a_spent_quota_stops_after_the_first_lines() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "error": {"message": "You exceeded your current quota, please check your plan and billing details."}
        })))
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let talk: Vec<(f64, f64)> = (0..60)
        .map(|i| (i as f64 * 3.0, i as f64 * 3.0 + 1.0))
        .collect();
    talking(&ff, &dir.join("audio.m4a"), 180, &talk);
    meeting(&dir, Source::Imported, false);
    let e = transcribe_meeting(&dir, &config(&server), &ff)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("quota"), "{e}");
    // Neither every line nor the same one again and again.
    let asked = server.received_requests().await.unwrap().len();
    assert!(asked < 40, "{asked} requests");
}
