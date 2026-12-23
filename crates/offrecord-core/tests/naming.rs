//! Naming speakers from the video, against a real video and mocked APIs.

use std::path::Path;
use std::process::Command;

use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::meeting::{
    ChosenBy, Media, MediaKind, Meeting, NameChange, NamesReview, Source, StageStatus, Why,
};
use offrecord_core::naming::{Choice, Mode, RAW_FILE, apply_review, name_speakers, wants_names};
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::secrets;
use offrecord_core::time::Timestamp;
use offrecord_core::transcript::{SCHEMA_VERSION, Segment, Transcript};
use offrecord_core::usage::UsageKind;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn seg(start_s: u64, end_s: u64, speaker: &str, text: &str) -> Segment {
    Segment {
        start_ms: start_s * 1000,
        end_ms: end_s * 1000,
        speaker: Some(speaker.into()),
        original_speaker: None,
        text: text.into(),
        words: vec![],
    }
}

/// A one-minute video meeting in which Anna talks first (s1), Boris next
/// (s2), and Anna again under a new id (s3), as a transcript in parts
/// gives someone silent where the parts meet.
fn video_meeting(ff: &Ffmpeg, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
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
        .arg("testsrc2=size=1280x720:rate=5:duration=60")
        .args(["-f", "lavfi", "-i"])
        .arg("sine=frequency=300:duration=60")
        .args(["-c:v", "mpeg4", "-g", "10", "-c:a", "aac", "-shortest"])
        .arg(dir.join("video.mp4"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut m = Meeting::new("Weekly sync", Source::Recorded, Timestamp::now());
    m.platform = Some("google-meet".into());
    m.media = Some(Media {
        kind: MediaKind::Video,
        file: "video.mp4".into(),
        width: Some(1280),
        height: Some(720),
    });
    m.stages.transcribe.set(StageStatus::Done, None);
    for id in ["s1", "s2", "s3"] {
        m.speakers.insert(
            id.into(),
            offrecord_core::meeting::Speaker::new(format!("Speaker {}", &id[1..]), false),
        );
    }
    m.save(dir).unwrap();
    Transcript {
        schema_version: SCHEMA_VERSION,
        language: Some("en".into()),
        provider: "xai".into(),
        model: "m".into(),
        segments: vec![
            seg(0, 20, "s1", "Let's start with the budget."),
            seg(22, 35, "s2", "The numbers are in the deck."),
            seg(40, 55, "s3", "Then we ship on Friday."),
        ],
    }
    .save(dir)
    .unwrap();
}

fn answer(frames: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "gpt-6.2-sol",
        "usage": {"prompt_tokens": 3600, "completion_tokens": 120},
        "choices": [{"finish_reason": "stop", "message": {"content": json!({"frames": frames}).to_string()}}]
    }))
}

#[tokio::test]
async fn speakers_are_named_and_joined_from_the_video() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    for p in ["anthropic", "openai"] {
        secrets::set_api_key(p, "k").unwrap();
    }
    // Claude comes first under Auto; this one can't see images.
    let anthropic = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "type": "error",
            "error": {"type": "invalid_request_error", "message": "images are not supported"}
        })))
        .expect(1)
        .mount(&anthropic)
        .await;
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(answer(json!([
            {"frame": 1, "speaker": "Anna Petrova", "is_self": false, "names": ["Anna Petrova", "Boris Ivanov"]},
            {"frame": 2, "speaker": "Boris Ivanov", "is_self": false, "names": ["Anna Petrova", "Boris Ivanov"]},
            {"frame": 3, "speaker": "Anna Petrova", "is_self": false, "names": ["Anna Petrova"]}
        ])))
        .expect(1)
        .mount(&openai)
        .await;

    let mut cfg = Config::default();
    cfg.endpoints.insert("anthropic".into(), anthropic.uri());
    cfg.endpoints.insert("openai".into(), openai.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    video_meeting(&ff, &dir);

    // An older reading still waits for review.
    let old: NamesReview = serde_json::from_value(json!({
        "info": {"provider": "openai", "model": "m", "at": offrecord_core::time::to_rfc3339(Timestamp::now())},
        "frames_read": 1,
        "changes": [{"kind": "rename", "speaker": "s1", "name": "Vera Sokolova"}]
    }))
    .unwrap();
    Meeting::update(&dir, |m| m.names_review = Some(old)).unwrap();

    assert!(wants_names(&dir, &Meeting::load(&dir).unwrap()));
    let (result, records) = name_speakers(&dir, &cfg, &ff, &Mode::Apply).await;
    let outcome = result.unwrap();
    assert!(
        !wants_names(&dir, &Meeting::load(&dir).unwrap()),
        "named now"
    );
    assert_eq!((outcome.frames, outcome.named, outcome.merged), (3, 2, 1));

    // One frame per speaker went out, as JPEG images in time order.
    let sent = openai.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&sent[0].body).unwrap();
    let parts = body["messages"][1]["content"].as_array().unwrap();
    let captions: Vec<&str> = parts
        .iter()
        .filter_map(|p| p["text"].as_str())
        .filter(|t| t.starts_with("Frame "))
        .collect();
    assert_eq!(
        captions,
        ["Frame 1 at 00:10", "Frame 2 at 00:28", "Frame 3 at 00:47"]
    );
    let images: Vec<&str> = parts
        .iter()
        .filter_map(|p| p["image_url"]["url"].as_str())
        .collect();
    assert_eq!(images.len(), 3);
    assert!(
        images
            .iter()
            .all(|u| u.starts_with("data:image/jpeg;base64,/9j/"))
    );
    assert_eq!(
        body["response_format"]["json_schema"]["name"],
        "speakers_in_frames"
    );

    let m = Meeting::load(&dir).unwrap();
    assert!(m.names_review.is_none(), "the older reading is out of date");
    assert_eq!(m.stages.speakers.status, StageStatus::Done);
    assert_eq!(m.speakers["s1"].name, "Anna Petrova");
    assert_eq!(m.speakers["s1"].named_by, Some(ChosenBy::Video));
    assert_eq!(m.speakers["s2"].name, "Boris Ivanov");
    assert!(!m.speakers.contains_key("s3"));
    assert_eq!(m.merges.len(), 1);
    assert_eq!(
        (m.merges[0].from.as_str(), m.merges[0].into.as_str()),
        ("s3", "s1")
    );
    assert_eq!(m.merges[0].by, ChosenBy::Video);
    let names: Vec<&str> = m.participants.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Anna Petrova", "Boris Ivanov"]);
    let info = m.naming.as_ref().unwrap();
    assert_eq!(info.provider, "openai");
    assert_eq!(info.failed[0].provider, "anthropic");

    let t = Transcript::load(&dir).unwrap();
    assert_eq!(t.speaker_ids(), ["s1", "s2"]);
    assert_eq!(t.segments[2].original_speaker.as_deref(), Some("s3"));
    let md = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
    assert!(
        md.contains("**Anna Petrova** [00:40]\nThen we ship on Friday."),
        "{md}"
    );
    assert!(dir.join(RAW_FILE).is_file());
    assert!(!dir.join(".work-names").exists(), "frames are not kept");

    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, UsageKind::SpeakerNames);
    assert_eq!(records[0].provider, "openai");
    assert_eq!(m.usage.len(), 1);

    // The user disagrees: Anna's second id is someone else.
    let (mut m, mut t) = (m, t);
    assert!(offrecord_core::speakers::separate(&mut m, &mut t, "s3"));
    assert_eq!(t.speaker_ids(), ["s1", "s2", "s3"]);
    assert_eq!(m.speakers["s3"].name, "Speaker 3");
}

/// A transcript by a model that doesn't tell voices apart: the user and
/// everyone else, taking turns.
fn split_transcript(dir: &Path) {
    let turns = [
        (0, 6, "me"),
        (8, 14, "remote"),
        (16, 22, "me"),
        (24, 30, "remote"),
        (32, 38, "remote"),
        (40, 46, "me"),
        (48, 58, "remote"),
    ];
    let mut t = Transcript::load(dir).unwrap();
    t.segments = turns.map(|(a, b, who)| seg(a, b, who, "Words.")).into();
    t.save(dir).unwrap();
    let mut m = Meeting::load(dir).unwrap();
    let person = offrecord_core::meeting::Speaker::new;
    m.speakers = [
        ("me".to_string(), person("Me", true)),
        ("remote".to_string(), person("Others", false)),
    ]
    .into();
    m.save(dir).unwrap();
}

#[tokio::test]
async fn the_other_side_is_named_when_the_video_shows_one_person() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    // Frames in time order: the user, them, the user, them, them, the
    // user, them. The user's own tile says "Georgy G.".
    let frames = |third: &str, names: &[&str]| {
        let own = json!({"speaker": "Georgy G.", "is_self": false, "names": names});
        let anna = json!({"speaker": "Anna", "is_self": false, "names": names});
        let third = json!({"speaker": third, "is_self": false, "names": [third, "Georgy G."]});
        let all = [&own, &anna, &own, &third, &anna, &own, &anna];
        let numbered = all.iter().enumerate().map(|(i, f)| {
            let mut f = (*f).clone();
            f["frame"] = json!(i + 1);
            f
        });
        answer(numbered.collect())
    };
    let two: &[&str] = &["Anna", "Georgy G."];
    let three: &[&str] = &["Anna", "Boris", "Georgy G."];
    for (third, names, expected) in [
        ("Anna", two, &["Anna", "Me"][..]),
        // Somebody no other frame shows: misread, or a second person. Only
        // that line stays open.
        ("Boris", two, &["Anna", "Me", "Others"]),
        ("Boris", three, &["Anna", "Boris", "Me"]),
    ] {
        let openai = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(frames(third, names))
            .expect(1)
            .mount(&openai)
            .await;
        let mut cfg = Config::default();
        cfg.summary.provider = Some("openai".into());
        cfg.summary.fallback = false;
        cfg.endpoints.insert("openai".into(), openai.uri());
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("m");
        video_meeting(&ff, &dir);
        split_transcript(&dir);
        let (result, _) = name_speakers(&dir, &cfg, &ff, &Mode::Apply).await;
        assert_eq!(result.unwrap().frames, 7);
        let m = Meeting::load(&dir).unwrap();
        let mut speakers: Vec<&str> = m.speakers.values().map(|s| s.name.as_str()).collect();
        speakers.sort();
        assert_eq!(speakers, expected);
        let t = Transcript::load(&dir).unwrap();
        let of = |name: &str| {
            let theirs = t.segments.iter().filter(|s| {
                let id = s.speaker.as_deref().unwrap();
                m.speakers[id].name == name
            });
            theirs.map(|s| s.start_ms / 1000).collect::<Vec<_>>()
        };
        if third == "Boris" {
            let other = if names == two { "Others" } else { "Boris" };
            assert_eq!((of("Anna"), of(other)), (vec![8, 32, 48], vec![24]));
        }
        // Frames never rename the user.
        assert_eq!(m.speakers["me"].name, "Me");
        assert!(m.speakers["me"].is_me);
    }
}

/// A model that reads who talks off the captions' times. It refuses requests
/// with more than `most` frames.
fn reader(
    who: impl Fn(u64) -> &'static str + Send + Sync + 'static,
    most: usize,
) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync {
    move |req: &Request| {
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
        let parts = body["messages"][1]["content"].as_array().unwrap();
        let times: Vec<u64> = parts
            .iter()
            .filter_map(|p| p["text"].as_str()?.strip_prefix("Frame "))
            .map(|t| t[t.len() - 2..].parse().unwrap())
            .collect();
        if times.len() > most {
            return ResponseTemplate::new(400).set_body_json(json!({
                "error": {"message": "too many images"}
            }));
        }
        let frames = times.iter().enumerate().map(|(i, t)| {
            json!({
                "frame": i + 1, "speaker": who(*t), "is_self": false,
                "names": ["Anna", "Boris", "Clara"]
            })
        });
        answer(frames.collect())
    }
}

/// Anna (s1), then Clara and Boris in turns under one speaker (s2), and a
/// word of somebody the frames don't mark (s3).
fn glued_transcript(dir: &Path) {
    let mut t = Transcript::load(dir).unwrap();
    t.segments = vec![seg(0, 4, "s1", "Hello.")];
    t.segments
        .extend((1..11).map(|i| seg(i * 5, i * 5 + 4, "s2", "Words.")));
    t.segments.push(seg(57, 58, "s3", "Bye."));
    t.save(dir).unwrap();
}

fn who_talks(at: u64) -> &'static str {
    match at {
        0..5 => "Anna",
        20..40 => "Boris",
        5..55 => "Clara",
        _ => "",
    }
}

#[tokio::test]
async fn a_voice_that_is_two_people_gets_one_more_look_and_is_split() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(reader(who_talks, 40))
        .mount(&openai)
        .await;
    let mut cfg = Config::default();
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    cfg.endpoints.insert("openai".into(), openai.uri());
    let tmp = tempfile::tempdir().unwrap();

    // Right after transcription everything goes in at once.
    let dir = tmp.path().join("new");
    video_meeting(&ff, &dir);
    glued_transcript(&dir);
    let (result, records) = name_speakers(&dir, &cfg, &ff, &Mode::Apply).await;
    let outcome = result.unwrap();
    // s1, s2 and s3 have 1, 3 and 1 frames; then s2's other seven lines.
    assert_eq!((outcome.frames, outcome.named, outcome.split), (12, 3, 1));
    assert_eq!(openai.received_requests().await.unwrap().len(), 2);
    assert_eq!(records.len(), 2, "both requests are paid for");
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.usage.len(), 2);
    let name = |id: &str| m.speakers[id].name.as_str();
    assert_eq!(
        [name("s1"), name("s2"), name("s2-2"), name("s3")],
        ["Anna", "Clara", "Boris", "Speaker 3"]
    );
    let t = Transcript::load(&dir).unwrap();
    let boris = t
        .segments
        .iter()
        .filter(|s| s.speaker.as_deref() == Some("s2-2"));
    let boris: Vec<u64> = boris.map(|s| s.start_ms / 1000).collect();
    assert_eq!(boris, [20, 25, 30, 35]);
    let md = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
    assert!(md.contains("**Boris** [00:20]"), "{md}");
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(RAW_FILE)).unwrap()).unwrap();
    let looks: Vec<u64> = raw["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["look"].as_u64().unwrap())
        .collect();
    assert_eq!(looks.iter().filter(|l| **l == 2).count(), 7);

    // An existing meeting waits for the user, with the frames of both.
    let dir = tmp.path().join("old");
    video_meeting(&ff, &dir);
    glued_transcript(&dir);
    let before = Transcript::load(&dir).unwrap();
    let frames_dir = tmp.path().join("review-frames");
    let mode = Mode::Review {
        frames_dir: frames_dir.clone(),
    };
    let (result, _) = name_speakers(&dir, &cfg, &ff, &mode).await;
    assert_eq!(result.unwrap().review, 3);
    assert_eq!(Transcript::load(&dir).unwrap(), before);
    let mut m = Meeting::load(&dir).unwrap();
    assert!(!m.speakers.contains_key("s2-2"));
    let review = m.names_review.clone().unwrap();
    assert_eq!(review.splits[0].id, "s2-2");
    assert_eq!(review.splits[0].lines.len(), 4);
    for change in &review.changes {
        let NameChange::Rename {
            speaker, frames, ..
        } = change
        else {
            panic!("{change:?}");
        };
        assert!(!frames.is_empty());
        for f in frames {
            assert!(frames_dir.join(&f.file).is_file());
            assert_eq!(speaker == "s2-2", who_talks(f.at_ms / 1000) == "Boris");
        }
    }
    let unclear = &review.unclear[0];
    assert_eq!((unclear.speaker.as_str(), unclear.why), ("s3", Why::Unread));
    assert!(frames_dir.join(&unclear.frames[0].file).is_file());
    // The user knows whose "Bye" it was.
    let mut t = before;
    let choice = Choice {
        splits: vec!["s2-2".into()],
        names: [("s1", "Anna"), ("s2", "Clara"), ("s2-2", "Boris")]
            .map(|(id, name)| (id.to_string(), name.to_string()))
            .into(),
        merges: [("s3".to_string(), "s2-2".to_string())].into(),
        ..Choice::default()
    };
    assert_eq!(apply_review(&mut m, &mut t, &choice), Some((3, 1)));
    assert_eq!(t.speaker_ids(), ["s1", "s2", "s2-2"]);
}

#[tokio::test]
async fn the_first_look_counts_when_the_second_fails() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(reader(who_talks, 5))
        .mount(&openai)
        .await;
    let mut cfg = Config::default();
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    cfg.endpoints.insert("openai".into(), openai.uri());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    video_meeting(&ff, &dir);
    glued_transcript(&dir);
    let (result, records) = name_speakers(&dir, &cfg, &ff, &Mode::Apply).await;
    assert_eq!(result.unwrap().frames, 5);
    assert_eq!(records.len(), 1);
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.speakers.status, StageStatus::Done);
    assert_eq!(m.speakers["s1"].name, "Anna");
    // Its frames show two people, too few to tell whose each line is.
    assert_eq!(m.speakers["s2"].name, "Speaker 2");
    assert_eq!(m.speakers.len(), 3);
}

#[tokio::test]
async fn a_meeting_without_video_is_refused() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    Meeting::new("Phone call", Source::Imported, Timestamp::now())
        .save(&dir)
        .unwrap();
    let (result, records) = name_speakers(&dir, &Config::default(), &ff, &Mode::Apply).await;
    assert!(result.unwrap_err().to_string().contains("no video"));
    assert!(records.is_empty());
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.speakers.status, StageStatus::Failed);
}

#[tokio::test]
async fn transcribing_again_forgets_what_the_video_said() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    let openrouter = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "segments": [
                {"speaker": "A", "start": 0.0, "end": 20.0, "text": "Let's start with the budget."},
                {"speaker": "B", "start": 22.0, "end": 35.0, "text": "The numbers are in the deck."},
                {"speaker": "C", "start": 40.0, "end": 55.0, "text": "Then we ship on Friday."}
            ]
        })))
        .expect(1)
        .mount(&openrouter)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openrouter".into(), openrouter.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    video_meeting(&ff, &dir);
    // As naming left it: s1 read from the video with s3 merged into it, and
    // s2 renamed by the user.
    let mut m = Meeting::load(&dir).unwrap();
    let mut t = Transcript::load(&dir).unwrap();
    offrecord_core::speakers::merge(&mut m, &mut t, Some("s3"), "s1", ChosenBy::Video);
    m.speakers.get_mut("s1").unwrap().name = "Anna Petrova".into();
    m.speakers.get_mut("s1").unwrap().named_by = Some(ChosenBy::Video);
    m.speakers.get_mut("s2").unwrap().name = "Bob".into();
    m.speakers.get_mut("s2").unwrap().named_by = Some(ChosenBy::User);
    m.stages.speakers.set(StageStatus::Done, None);
    m.save(&dir).unwrap();
    t.save(&dir).unwrap();

    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    let m = Meeting::load(&dir).unwrap();
    assert!(m.merges.is_empty());
    assert_eq!(m.speakers["s1"].name, "Speaker 1");
    assert_eq!(m.speakers["s1"].named_by, None);
    assert_eq!(
        m.speakers["s2"].name, "Bob",
        "a typed name stays with its id"
    );
    assert_eq!(m.speakers["s3"].name, "Speaker 3");
    assert_eq!(m.stages.speakers.status, StageStatus::Pending);
    let t = Transcript::load(&dir).unwrap();
    assert_eq!(t.speaker_ids(), ["s1", "s2", "s3"]);
    assert!(t.segments.iter().all(|s| s.original_speaker.is_none()));
}

#[tokio::test]
async fn an_existing_meeting_gets_a_review_and_only_what_the_user_picks_changes() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(answer(json!([
            {"frame": 1, "speaker": "Anna Petrova", "is_self": false, "names": ["Anna Petrova", "Boris Ivanov"]},
            {"frame": 2, "speaker": "Boris Ivanov", "is_self": false, "names": ["Anna Petrova", "Boris Ivanov"]},
            {"frame": 3, "speaker": "Anna Petrova", "is_self": false, "names": ["Anna Petrova"]}
        ])))
        .expect(1)
        .mount(&openai)
        .await;
    let mut cfg = Config::default();
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    cfg.endpoints.insert("openai".into(), openai.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    video_meeting(&ff, &dir);
    let frames_dir = tmp.path().join("review-frames");
    let before = Transcript::load(&dir).unwrap();

    let mode = Mode::Review {
        frames_dir: frames_dir.clone(),
    };
    let (result, records) = name_speakers(&dir, &cfg, &ff, &mode).await;
    let outcome = result.unwrap();
    assert_eq!((outcome.frames, outcome.review), (3, 3));
    assert_eq!((outcome.named, outcome.merged), (0, 0));
    assert_eq!(records.len(), 1, "the reading is paid for either way");

    // Nothing changed yet: the suggestions wait, with their frames.
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.speakers["s1"].name, "Speaker 1");
    assert!(m.merges.is_empty());
    assert_eq!(Transcript::load(&dir).unwrap(), before);
    assert_eq!(m.stages.speakers.status, StageStatus::Done);
    assert!(m.naming.is_none(), "set when the user applies the names");
    let review = m.names_review.clone().unwrap();
    assert_eq!(review.frames_read, 3);
    let kinds: Vec<String> = review
        .changes
        .iter()
        .map(|c| match c {
            NameChange::Rename { speaker, name, .. } => format!("{speaker}={name}"),
            NameChange::Merge { from, into, .. } => format!("{from}>{into}"),
            NameChange::Me { speaker, .. } => format!("me={speaker}"),
        })
        .collect();
    assert_eq!(kinds, ["s1=Anna Petrova", "s2=Boris Ivanov", "s3>s1"]);
    for change in &review.changes {
        let (NameChange::Rename { frames, .. }
        | NameChange::Merge { frames, .. }
        | NameChange::Me { frames, .. }) = change;
        assert_eq!(frames.len(), 1);
        assert!(frames_dir.join(&frames[0].file).is_file());
    }
    let names: Vec<&str> = review
        .participants
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["Anna Petrova", "Boris Ivanov"]);

    // The user takes Anna's name, corrects Boris's and says the third voice
    // is someone else.
    let (mut m, mut t) = (m, before);
    let choice = Choice {
        names: [
            ("s1".to_string(), "Anna Petrova".to_string()),
            ("s2".to_string(), "Boris I.".to_string()),
        ]
        .into(),
        ..Choice::default()
    };
    assert_eq!(apply_review(&mut m, &mut t, &choice), Some((2, 0)));
    assert_eq!(m.speakers["s1"].named_by, Some(ChosenBy::Video));
    assert_eq!(m.speakers["s2"].name, "Boris I.");
    assert_eq!(m.speakers["s2"].named_by, Some(ChosenBy::User));
    assert_eq!(t.speaker_ids(), ["s1", "s2", "s3"]);
    assert_eq!(m.kept_apart, [["s3".to_string(), "s1".to_string()]]);
    assert!(m.names_review.is_none() && m.naming.is_some());
    assert_eq!(m.participants.len(), 2);
    assert_eq!(apply_review(&mut m, &mut t, &choice), None, "applied once");
}

#[tokio::test]
async fn a_new_transcript_starts_speakers_over_and_typed_names_follow_their_voices() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    // The new transcript numbers speakers its own way: someone else says
    // "Hi" first, so the voice that was s1 is s2 now, and Bob's is s3.
    let openrouter = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "segments": [
                {"speaker": "C", "start": 0.0, "end": 1.0, "text": "Hi."},
                {"speaker": "A", "start": 1.0, "end": 20.0, "text": "Let's start with the budget."},
                {"speaker": "B", "start": 22.0, "end": 35.0, "text": "The numbers are in the deck."},
                {"speaker": "C", "start": 40.0, "end": 55.0, "text": "Then we ship on Friday."}
            ]
        })))
        .expect(1)
        .mount(&openrouter)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openrouter".into(), openrouter.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    video_meeting(&ff, &dir);
    let mut m = Meeting::load(&dir).unwrap();
    m.participants = vec![offrecord_core::meeting::Participant {
        name: "Georgy".into(),
        id: None,
        is_self: true,
    }];
    // s1 was the user (found by the microphone), s2 Bob, typed by the user.
    m.speakers.insert(
        "s1".into(),
        offrecord_core::meeting::Speaker::new("Georgy", true),
    );
    let mut bob = offrecord_core::meeting::Speaker::new("Bob", false);
    bob.named_by = Some(ChosenBy::User);
    m.speakers.insert("s2".into(), bob);
    m.save(&dir).unwrap();

    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    let m = Meeting::load(&dir).unwrap();
    // Bob's name went with his voice (22-35 s), now s3.
    assert_eq!(m.speakers["s3"].name, "Bob");
    assert_eq!(m.speakers["s3"].named_by, Some(ChosenBy::User));
    // Nothing else carries over by number: without tracks nobody is "me",
    // and s1 and s2 get the new transcript's own automatic names.
    assert!(m.speakers.values().all(|s| !s.is_me), "{:?}", m.speakers);
    assert_eq!(m.speakers["s1"].name, "Speaker 1");
    assert_eq!(m.speakers["s2"].name, "Speaker 2");
    assert_eq!(m.speakers.len(), 3);
}
