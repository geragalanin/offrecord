//! Provider failover for transcription and notes, against mocked APIs.

use std::path::Path;
use std::process::Command;

use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::meeting::{Media, MediaKind, Meeting, NotesFrom, Source, StageStatus};
use offrecord_core::note_files;
use offrecord_core::notes::summarize_meeting;
use offrecord_core::pipeline::{PipelineError, transcribe_meeting};
use offrecord_core::secrets;
use offrecord_core::time::Timestamp;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn audio_meeting(ff: &Ffmpeg, dir: &Path) {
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
        .arg("sine=frequency=300:duration=2")
        .args(["-c:a", "aac"])
        .arg(dir.join("a.m4a"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut m = Meeting::new("Imported call", Source::Imported, Timestamp::now());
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
    for p in ["openrouter", "xai", "openai", "anthropic"] {
        secrets::set_api_key(p, "k").unwrap();
    }

    // A refusal only this provider gives must not end the job either.
    let openrouter = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {"code": 400, "message": "diarize is not supported by this provider"}
        })))
        .expect(1)
        .mount(&openrouter)
        .await;
    let xai = out_of_balance().await;
    let anthropic = out_of_balance().await;
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "text": "We ship on Friday. I'll write the release notes.",
            "languages": [{"code": "en"}]
        })))
        .expect(1)
        .mount(&openai)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt-6.2-sol",
            "usage": {"prompt_tokens": 1500, "completion_tokens": 400, "prompt_tokens_details": {"cached_tokens": 300}},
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
    cfg.endpoints.insert("openrouter".into(), openrouter.uri());
    cfg.endpoints.insert("xai".into(), xai.uri());
    cfg.endpoints.insert("openai".into(), openai.uri());
    cfg.endpoints.insert("anthropic".into(), anthropic.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    audio_meeting(&ff, &dir);

    // Auto: OpenRouter (turns the request down), then xAI (out of balance),
    // then OpenAI.
    let stt_usage = transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    assert_eq!(stt_usage.provider, "openai");
    let audio_ms = stt_usage.audio_ms.unwrap();
    assert!((1_900..=2_200).contains(&audio_ms), "{audio_ms}");
    let expected = 0.27 * audio_ms as f64 / 3_600_000.0;
    assert!((stt_usage.cost_usd.unwrap() - expected).abs() < 1e-9);
    let m = Meeting::load(&dir).unwrap();
    let info = m.transcription.unwrap();
    assert_eq!(info.provider, "openai");
    let failed: Vec<&str> = info.failed.iter().map(|f| f.provider.as_str()).collect();
    assert_eq!(failed, ["openrouter", "xai"]);
    assert!(info.failed[0].error.contains("diarize is not supported"));
    assert!(info.failed[1].error.contains("Insufficient balance"));

    // Auto: Claude first (out of balance), then OpenAI.
    let (notes, records) = summarize_meeting(&dir, &cfg, None).await;
    let notes = notes.unwrap();
    assert_eq!(records.len(), 1);
    let notes_usage = records[0].clone();
    assert_eq!(notes.title, "Release planning");
    assert_eq!(notes_usage.provider, "openai");
    assert_eq!(notes_usage.input_tokens, Some(1200));
    assert_eq!(notes_usage.cache_read_tokens, Some(300));
    // 1200 input at $2/M, 300 cached at $0.10/M, 400 output at $10/M.
    let expected = (1200.0 * 2.0 + 300.0 * 0.10 + 400.0 * 10.0) / 1e6;
    assert!((notes_usage.cost_usd.unwrap() - expected).abs() < 1e-12);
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
    assert_eq!(
        m.usage.len(),
        2,
        "both requests are recorded on the meeting"
    );
}

#[tokio::test]
async fn transcribing_again_asks_for_the_language_in_settings() {
    let Ok(ff) = Ffmpeg::locate() else {
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openrouter", "k").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "language": "eng",
            "words": [{"word": "Hi", "start": 0.0, "end": 0.5, "speaker": 0}]
        })))
        .mount(&server)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openrouter".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openrouter".into(), server.uri());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    audio_meeting(&ff, &dir);
    // Picked for this recording.
    Meeting::update(&dir, |m| m.language = Some("de".into())).unwrap();
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    // From here on "eng" is only what the provider heard.
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.language.as_deref(), Some("eng"));
    cfg.transcription.language = Some("ru".into());
    transcribe_meeting(&dir, &cfg, &ff).await.unwrap();

    let asked: Vec<Option<String>> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.body_json::<serde_json::Value>().unwrap())
        .map(|b| b["language"].as_str().map(String::from))
        .collect();
    assert_eq!(asked, [Some("de".into()), None, Some("ru".into())]);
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

#[tokio::test]
async fn empty_notes_are_asked_for_again() {
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let notes = |title: &str, overview: &str| {
        ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt-6.2-sol",
            "usage": {"prompt_tokens": 1000, "completion_tokens": 30},
            "choices": [{"finish_reason": "stop", "message": {"content": json!({
                "title": title,
                "overview": overview,
                "notes_markdown": "",
                "action_items": []
            }).to_string()}}]
        }))
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(notes("", ""))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(notes("Release planning", "They agreed to ship on Friday."))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    Meeting::new("Imported call", Source::Imported, Timestamp::now())
        .save(&dir)
        .unwrap();
    offrecord_core::transcript::Transcript {
        schema_version: offrecord_core::transcript::SCHEMA_VERSION,
        language: None,
        provider: "openai".into(),
        model: "m".into(),
        segments: vec![offrecord_core::transcript::Segment {
            start_ms: 0,
            end_ms: 2_000,
            speaker: Some("s1".into()),
            original_speaker: None,
            text: "We ship on Friday.".into(),
            words: vec![],
        }],
    }
    .save(&dir)
    .unwrap();

    let mut cfg = Config::default();
    cfg.summary.provider = Some("openai".into());
    cfg.endpoints.insert("openai".into(), server.uri());
    let (notes, records) = summarize_meeting(&dir, &cfg, None).await;
    assert_eq!(notes.unwrap().title, "Release planning");
    // Both answers were paid for.
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].input_tokens, Some(2000));
    assert_eq!(records[0].output_tokens, Some(60));
}

#[tokio::test]
async fn empty_notes_that_never_fill_in_still_count() {
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt-6.2-sol",
            "usage": {"prompt_tokens": 1000, "completion_tokens": 30},
            "choices": [{"finish_reason": "stop", "message": {"content": json!({
                "title": "", "overview": "", "notes_markdown": "", "action_items": []
            }).to_string()}}]
        })))
        .expect(2)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    Meeting::new("Imported call", Source::Imported, Timestamp::now())
        .save(&dir)
        .unwrap();
    offrecord_core::transcript::Transcript {
        schema_version: offrecord_core::transcript::SCHEMA_VERSION,
        language: None,
        provider: "openai".into(),
        model: "m".into(),
        segments: vec![offrecord_core::transcript::Segment {
            start_ms: 0,
            end_ms: 2_000,
            speaker: Some("s1".into()),
            original_speaker: None,
            text: "We ship on Friday.".into(),
            words: vec![],
        }],
    }
    .save(&dir)
    .unwrap();

    let mut cfg = Config::default();
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    cfg.endpoints.insert("openai".into(), server.uri());
    let (notes, records) = summarize_meeting(&dir, &cfg, None).await;
    assert!(notes.unwrap_err().to_string().contains("empty notes"));
    // No notes, but both paid answers are in the usage log and the meeting.
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].input_tokens, Some(2000));
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.summarize.status, StageStatus::Failed);
    assert_eq!(m.usage.len(), 1);
}

/// A sync tool may be replacing `meeting.json` just when the answer arrives.
#[tokio::test]
async fn a_paid_transcription_counts_when_the_meeting_file_is_unreadable() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    audio_meeting(&ff, &dir);

    let server = MockServer::start().await;
    let file = dir.join("meeting.json");
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(move |_: &wiremock::Request| {
            std::fs::write(&file, "{\"id\":").unwrap();
            ResponseTemplate::new(200).set_body_json(json!({
                "text": "We ship on Friday.", "languages": [{"code": "en"}]
            }))
        })
        .expect(1)
        .mount(&server)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openai".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openai".into(), server.uri());

    let record = transcribe_meeting(&dir, &cfg, &ff).await.unwrap();
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.title, "Imported call");
    assert_eq!(m.stages.transcribe.status, StageStatus::Done);
    assert_eq!(m.usage, [record]);
}

/// A meeting with one line of transcript.
fn transcribed_meeting(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    Meeting::new("Imported call", Source::Imported, Timestamp::now())
        .save(dir)
        .unwrap();
    offrecord_core::transcript::Transcript {
        schema_version: offrecord_core::transcript::SCHEMA_VERSION,
        language: None,
        provider: "openai".into(),
        model: "m".into(),
        segments: vec![offrecord_core::transcript::Segment {
            start_ms: 0,
            end_ms: 2_000,
            speaker: Some("s1".into()),
            original_speaker: None,
            text: "We ship on Friday.".into(),
            words: vec![],
        }],
    }
    .save(dir)
    .unwrap();
}

#[tokio::test]
async fn a_meeting_keeps_notes_of_every_kind_and_their_versions() {
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let openai = MockServer::start().await;
    let notes = |title: &str| {
        let content = json!({
            "title": title, "overview": "", "notes_markdown": "Text.", "action_items": []
        });
        ResponseTemplate::new(200).set_body_json(json!({
            "usage": {"prompt_tokens": 100, "completion_tokens": 10},
            "choices": [{"finish_reason": "stop", "message": {"content": content.to_string()}}]
        }))
    };
    // What is asked for decides what comes back.
    for (asked, response) in [
        ("Template: Action items", notes("To do")),
        ("Write a poem about it.", notes("A poem")),
        ("Template: Key takeaways", ResponseTemplate::new(402)),
        ("Template: General notes", notes("Release planning")),
    ] {
        Mock::given(wiremock::matchers::body_string_contains(asked))
            .respond_with(response)
            .mount(&openai)
            .await;
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let mut m = Meeting::new("Call", Source::Recorded, Timestamp::now());
    m.stages.transcribe.set(StageStatus::Done, None);
    m.save(&dir).unwrap();
    let line = json!({
        "start_ms": 0, "end_ms": 1000, "speaker": "s1", "text": "We ship on Friday."
    });
    let transcript = json!({
        "schema_version": 1, "language": "en", "provider": "x", "model": "m", "segments": [line]
    });
    std::fs::write(dir.join("transcript.json"), transcript.to_string()).unwrap();
    let mut cfg = Config::default();
    cfg.endpoints.insert("openai".into(), openai.uri());
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    let template = |id: &str| Some(NotesFrom::Template(id.into()));
    let words = Some(NotesFrom::Instructions("Write a poem about it.\n".into()));

    // The one in Settings, two more kinds, and the first again.
    for from in [None, template("action-items"), words, None] {
        let (notes, records) = summarize_meeting(&dir, &cfg, from).await;
        notes.unwrap();
        // Usage lists the meeting under its own title, not that of a poem.
        let title = records[0].meeting_title.as_deref();
        assert_eq!(title, Some("Release planning"));
    }
    let transcript = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
    assert!(
        transcript.starts_with("# Release planning\n"),
        "{transcript}"
    );
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.title, "Release planning", "only the main notes name it");
    let mut versions = note_files::versions(&dir, &m);
    let kinds: Vec<(Option<&str>, bool)> = versions
        .iter()
        .map(|v| (v.written.by.template.as_deref(), v.main))
        .collect();
    assert_eq!(
        kinds,
        [
            (Some("general-notes"), false),
            (Some("action-items"), false),
            (None, false),
            (Some("general-notes"), true),
        ]
    );
    let custom = versions.remove(2);
    assert_eq!(
        custom.written.instructions.as_deref(),
        Some("Write a poem about it.")
    );
    assert_eq!(custom.markdown, "# A poem\n\nText.\n");
    assert_eq!(m.usage.len(), 4, "each is paid for");

    // One that fails says which it was, and leaves the others.
    let (failed, _) = summarize_meeting(&dir, &cfg, template("key-takeaways")).await;
    assert!(failed.unwrap_err().to_string().contains("402"));
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.stages.summarize.status, StageStatus::Failed);
    assert_eq!(m.stages.summarize_from, template("key-takeaways"));
    assert_eq!(note_files::versions(&dir, &m).len(), 4);
}

#[tokio::test]
async fn answers_that_are_not_notes_still_count() {
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let cases = [
        (
            "stop",
            json!({"content": "{\"summary\": 1}"}),
            "expected shape",
        ),
        ("stop", json!({"content": "Sorry, no."}), "not JSON"),
        ("stop", json!({"refusal": "No."}), "declined"),
        (
            "length",
            json!({"content": "{\"title\": \"We sh"}),
            "cut off",
        ),
    ];
    for (finish_reason, message, error) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "model": "gpt-6.2-sol",
                "usage": {"prompt_tokens": 1000, "completion_tokens": 30},
                "choices": [{"finish_reason": finish_reason, "message": message}]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("m");
        transcribed_meeting(&dir);
        let mut cfg = Config::default();
        cfg.summary.provider = Some("openai".into());
        cfg.summary.fallback = false;
        cfg.endpoints.insert("openai".into(), server.uri());
        let (notes, records) = summarize_meeting(&dir, &cfg, None).await;
        let e = notes.unwrap_err().to_string();
        assert!(e.contains(error), "{e}");
        assert_eq!(records.len(), 1, "{error}");
        assert_eq!(records[0].input_tokens, Some(1000));
        assert!(records[0].cost_usd.unwrap() > 0.0);
        assert_eq!(Meeting::load(&dir).unwrap().usage.len(), 1);
    }
}

#[tokio::test]
async fn notes_go_to_the_next_provider_at_a_spending_limit_and_cost_what_they_cost() {
    secrets::init_mock();
    for p in ["openai", "anthropic"] {
        secrets::set_api_key(p, "k").unwrap();
    }
    // Claude's answer when the limit set for the account is reached.
    let anthropic = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "type": "error",
            "error": {"type": "invalid_request_error", "message": "You have reached your specified API usage limits."}
        })))
        .expect(1)
        .mount(&anthropic)
        .await;
    let openai = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            // The model by its dated name, which has no price of its own.
            "model": "gpt-6.2-sol-2026-11-03",
            "usage": {"prompt_tokens": 1_000_000, "completion_tokens": 0},
            "choices": [{"finish_reason": "stop", "message": {"content": json!({
                "title": "Release", "overview": "Friday.", "notes_markdown": "-", "action_items": []
            }).to_string()}}]
        })))
        .expect(1)
        .mount(&openai)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("m");
    transcribed_meeting(&dir);
    let mut cfg = Config::default();
    cfg.endpoints.insert("anthropic".into(), anthropic.uri());
    cfg.endpoints.insert("openai".into(), openai.uri());
    let (notes, records) = summarize_meeting(&dir, &cfg, None).await;
    assert_eq!(notes.unwrap().title, "Release");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].model, "gpt-6.2-sol-2026-11-03");
    assert_eq!(records[0].cost_usd, Some(2.0));
    let summary = Meeting::load(&dir).unwrap().summary.unwrap();
    assert!(summary.failed[0].error.contains("usage limits"));
}

/// What happens to the meeting's folder while the provider works.
struct Meanwhile<F>(F, serde_json::Value);

impl<F: Fn() + Send + Sync> wiremock::Respond for Meanwhile<F> {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        (self.0)();
        ResponseTemplate::new(200).set_body_json(self.1.clone())
    }
}

#[tokio::test]
async fn results_follow_a_folder_that_was_renamed_meanwhile() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let year = tmp.path().join("lib/2026");
    let names = ["Call", "Renamed once", "Renamed twice"].map(|n| year.join(n));
    audio_meeting(&ff, &names[0]);

    let server = MockServer::start().await;
    let rename = |from: usize, to: usize| {
        let (from, to) = (names[from].clone(), names[to].clone());
        move || std::fs::rename(&from, &to).unwrap()
    };
    Mock::given(path("/audio/transcriptions"))
        .respond_with(Meanwhile(
            rename(0, 1),
            json!({"text": "We ship on Friday.", "languages": [{"code": "en"}]}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/chat/completions"))
        .respond_with(Meanwhile(
            rename(1, 2),
            json!({
                "model": "gpt-6.2-sol",
                "usage": {"prompt_tokens": 1000, "completion_tokens": 10},
                "choices": [{"finish_reason": "stop", "message": {"content": json!({
                    "title": "Release", "overview": "Friday.", "notes_markdown": "-", "action_items": []
                }).to_string()}}]
            }),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openai".into());
    cfg.summary.provider = Some("openai".into());
    cfg.summary.fallback = false;
    cfg.endpoints.insert("openai".into(), server.uri());

    let record = transcribe_meeting(&names[0], &cfg, &ff).await.unwrap();
    assert!(record.audio_ms.unwrap() > 0);
    assert!(!names[0].exists(), "the old folder doesn't come back");
    let m = Meeting::load(&names[1]).unwrap();
    assert_eq!(m.stages.transcribe.status, StageStatus::Done);
    assert!(names[1].join("transcript.json").is_file());

    let (notes, records) = summarize_meeting(&names[1], &cfg, None).await;
    notes.unwrap();
    assert_eq!(records.len(), 1);
    assert!(!names[1].exists());
    assert!(names[2].join("summary.md").is_file());
    assert_eq!(Meeting::load(&names[2]).unwrap().usage.len(), 2);
}

#[tokio::test]
async fn work_on_a_meeting_deleted_meanwhile_is_still_counted() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    secrets::init_mock();
    secrets::set_api_key("openai", "k").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("lib/2026/Call");
    audio_meeting(&ff, &dir);
    let server = MockServer::start().await;
    let deleted = dir.clone();
    Mock::given(path("/audio/transcriptions"))
        .respond_with(Meanwhile(
            move || std::fs::remove_dir_all(&deleted).unwrap(),
            json!({"text": "We ship on Friday."}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let mut cfg = Config::default();
    cfg.transcription.provider = Some("openai".into());
    cfg.transcription.fallback = false;
    cfg.endpoints.insert("openai".into(), server.uri());
    let Err(PipelineError::Gone(record)) = transcribe_meeting(&dir, &cfg, &ff).await else {
        panic!("the meeting is gone");
    };
    assert!(record.cost_usd.unwrap() > 0.0);
    assert!(!dir.exists());
}
