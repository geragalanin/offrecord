//! End-to-end test of staging + finalization with synthetic recordings.
//! Skipped when ffmpeg is not installed.

use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::finalize::finalize_session;
use offrecord_core::meeting::{MediaKind, Meeting, Source, StageStatus};
use offrecord_core::protocol::{ClientMessage, RecordingMode, StartInfo};
use offrecord_core::staging::{AlreadySaved, SessionState, SessionWriter, StagedSession};

const ID: &str = "01jf3k9w2x7c4v5b6n8m0q1r2s";

/// Writes a synthetic "recording": test video, left channel = tone (the user's
/// microphone), right channel = silence (nobody else talking).
fn make_segment(ff: &Ffmpeg, out: &Path, mp4: bool) {
    // A browser writes pictures at uneven moments into WebM and no frame rate:
    // these are about 20 a second, which ffmpeg takes for 1000.
    let pictures = if mp4 {
        "testsrc=size=320x240:rate=15"
    } else {
        r"testsrc=size=320x240:rate=1000,select=gt(random(0)\,0.98)"
    };
    let mut cmd = Command::new(&ff.for_test_files().ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", pictures])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono"])
        .args([
            "-filter_complex",
            "[1:a][2:a]join=inputs=2:channel_layout=stereo[a]",
            "-map",
            "0:v",
            "-map",
            "[a]",
            "-t",
            "2",
        ]);
    if mp4 {
        cmd.args([
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
        ]);
    } else {
        cmd.args([
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-c:a",
            "libopus",
            "-b:a",
            "128k",
        ]);
    }
    let status = cmd.arg(out).status().unwrap();
    assert!(status.success(), "failed to generate test segment");
}

/// How many pictures a video has.
fn pictures(ff: &Ffmpeg, file: &Path) -> usize {
    let out = Command::new(&ff.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"])
        .args(["-show_entries", "packet=pts"])
        .arg(file)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

fn mean_volume_db(ff: &Ffmpeg, file: &Path) -> f64 {
    let out = Command::new(&ff.for_test_files().ffmpeg)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(file)
        .args(["-af", "volumedetect", "-f", "null", "-"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find(|l| l.contains("mean_volume:"))
        .unwrap_or_else(|| panic!("no volumedetect output: {stderr}"));
    line.split("mean_volume:")
        .nth(1)
        .unwrap()
        .trim()
        .trim_end_matches(" dB")
        .parse()
        .unwrap()
}

/// How the microphone took part in a recording.
#[derive(Clone, Copy, PartialEq)]
enum Mic {
    FromTheStart,
    /// None was connected when the recording began.
    Later,
    Never,
}

fn record(staging: &Path, segments: &[&Path], mime: &str, mic: Mic) {
    let (mut w, _) = SessionWriter::open(staging, ID).unwrap();
    let mut seq = 1;
    w.apply(&ClientMessage::Start {
        seq,
        info: StartInfo {
            platform: "google-meet".into(),
            meeting_url: Some("https://meet.google.com/abc-defg-hij".into()),
            meeting_code: Some("abc-defg-hij".into()),
            title: Some("Meet – Design review".into()),
            started_at_ms: 1_765_200_000_000,
            mode: RecordingMode::Video,
            mime_type: mime.into(),
            language: Some("auto".into()),
            mic_captured: mic == Mic::FromTheStart,
            client: Some("test".into()),
        },
    })
    .unwrap();
    if mic == Mic::Later {
        seq += 1;
        w.apply(&ClientMessage::Timeline {
            seq,
            event: serde_json::json!({"kind": "mic_device", "name": "Headset"}),
        })
        .unwrap();
    }
    for (i, seg) in segments.iter().enumerate() {
        let bytes = std::fs::read(seg).unwrap();
        // Split each segment into ~4 KB chunks, like 1-second recorder slices.
        for piece in bytes.chunks(4096) {
            seq += 1;
            w.apply(&ClientMessage::Chunk {
                seq,
                segment: i as u32,
                data: BASE64.encode(piece),
            })
            .unwrap();
        }
    }
    seq += 1;
    w.apply(&ClientMessage::Hint {
        seq,
        event: serde_json::json!({"kind": "speaker", "name": "Anna", "t": 1_765_200_000_500_i64}),
    })
    .unwrap();
    seq += 1;
    w.apply(&ClientMessage::Stop {
        seq,
        ended_at_ms: 1_765_200_004_000,
        reason: "user".into(),
    })
    .unwrap();
}

fn run_case(mp4: bool) {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let ext = if mp4 { "mp4" } else { "webm" };
    let mime = if mp4 {
        "video/mp4;codecs=avc1,mp4a.40.2"
    } else {
        "video/webm;codecs=vp9,opus"
    };
    let encoder = if mp4 { "libx264" } else { "libvpx-vp9" };
    if !ff.for_test_files().has_encoder(encoder) {
        eprintln!("test encoder missing; skipping");
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let library = tmp.path().join("library");
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let seg0 = src.join(format!("a.{ext}"));
    let seg1 = src.join(format!("b.{ext}"));
    make_segment(&ff, &seg0, mp4);
    make_segment(&ff, &seg1, mp4);
    record(&staging, &[&seg0, &seg1], mime, Mic::FromTheStart);

    let session = StagedSession::read(&staging.join(ID)).unwrap();
    assert_eq!(session.state, SessionState::Completed);
    let dir = finalize_session(&ff, &session, &library).unwrap();

    assert!(!staging.join(ID).exists(), "staging dir is removed");
    // A recorder that reconnects now is told it was saved, and the session
    // isn't started again empty.
    let again = SessionWriter::open(&staging, ID).err().unwrap();
    assert_eq!(AlreadySaved::from_io(&again), Some(AlreadySaved::Completed));
    assert!(!staging.join(ID).exists());
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with("Design review"), "{name}");

    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.id, ID);
    assert_eq!(m.source, Source::Recorded);
    assert_eq!(m.title, "Design review");
    assert_eq!(m.stages.finalize.status, StageStatus::Done);
    assert_eq!(m.stages.transcribe.status, StageStatus::Pending);
    let media = m.media.as_ref().unwrap();
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(media.file, "video.mp4");
    let dur = m.duration_ms.unwrap();
    assert!(
        (3_500..=4_600).contains(&dur),
        "two 2s segments joined, got {dur} ms"
    );
    assert!(dir.join("thumbnail.jpg").exists());
    assert!(dir.join("speaker-hints.jsonl").exists());
    let count = pictures(&ff, &dir.join("video.mp4"));
    assert!((50..150).contains(&count), "{count} pictures in 4 s");

    let tracks = m.tracks.as_ref().unwrap();
    let mic = mean_volume_db(&ff, &dir.join(&tracks.mic));
    let remote = mean_volume_db(&ff, &dir.join(&tracks.remote));
    assert!(mic > -30.0, "mic track has the tone: {mic} dB");
    assert!(remote < -60.0, "remote track is silent: {remote} dB");
}

#[test]
fn finalizes_fragmented_mp4_recording() {
    run_case(true);
}

#[test]
fn finalizes_webm_recording() {
    run_case(false);
}

/// Finalizes a recording whose left channel has a tone.
fn finalize_with(ff: &Ffmpeg, mic: Mic) -> (tempfile::TempDir, std::path::PathBuf, Meeting) {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let seg = tmp.path().join("a.webm");
    make_segment(ff, &seg, false);
    record(&staging, &[&seg], "video/webm;codecs=vp9,opus", mic);
    let session = StagedSession::read(&staging.join(ID)).unwrap();
    let dir = finalize_session(ff, &session, &tmp.path().join("library")).unwrap();
    let meeting = Meeting::load(&dir).unwrap();
    (tmp, dir, meeting)
}

#[test]
fn a_microphone_connected_during_the_call_is_kept() {
    let Some(ff) = Ffmpeg::locate()
        .ok()
        .filter(|ff| ff.for_test_files().has_encoder("libvpx-vp9"))
    else {
        eprintln!("ffmpeg or its test encoder not found; skipping");
        return;
    };
    let (_tmp, dir, m) = finalize_with(&ff, Mic::Later);
    assert!(m.recording.unwrap().mic_captured);
    let mic = mean_volume_db(&ff, &dir.join(m.tracks.unwrap().mic));
    assert!(mic > -30.0, "mic track has the tone: {mic} dB");
    let mix = mean_volume_db(&ff, &dir.join(m.media.unwrap().file));
    assert!(mix > -30.0, "and so has the playback: {mix} dB");

    let (_tmp, dir, m) = finalize_with(&ff, Mic::Never);
    assert!(!m.recording.unwrap().mic_captured);
    assert!(m.tracks.is_none());
    let mix = mean_volume_db(&ff, &dir.join(m.media.unwrap().file));
    assert!(
        mix < -60.0,
        "a channel without a microphone stays out: {mix} dB"
    );
}

/// As on a disk that refused the upload: ffmpeg reports success, and the file
/// is empty. The staged recording is the only one left.
#[cfg(unix)]
#[test]
fn a_track_that_was_not_saved_keeps_the_staged_recording() {
    use std::os::unix::fs::PermissionsExt;
    let Some(real) = Ffmpeg::locate()
        .ok()
        .filter(|ff| ff.for_test_files().has_encoder("libvpx-vp9"))
    else {
        eprintln!("ffmpeg or its test encoder not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let seg = tmp.path().join("a.webm");
    make_segment(&real, &seg, false);
    record(
        &staging,
        &[&seg],
        "video/webm;codecs=vp9,opus",
        Mic::FromTheStart,
    );

    let script = tmp.path().join("ffmpeg.sh");
    let text = format!(
        "#!/bin/sh\nfor a; do case \"$a\" in */tracks/mic.*) : > \"$a\"; exit 0;; esac; done\n\
         exec '{}' \"$@\"\n",
        real.ffmpeg.display()
    );
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Linux doesn't run a file that is open for writing, and a program that
    // another test starts right now holds it open for a moment.
    let mut version = Command::new(&script);
    version.arg("-version").stdout(std::process::Stdio::null());
    while version.status().is_err() {
        std::thread::yield_now();
    }
    let mut ff = real.clone();
    ff.ffmpeg = script;

    let library = tmp.path().join("library");
    let session = StagedSession::read(&staging.join(ID)).unwrap();
    let e = finalize_session(&ff, &session, &library).unwrap_err();
    assert!(e.to_string().starts_with("mic."), "{e}");
    let session = StagedSession::read(&staging.join(ID)).unwrap();
    assert!(session.has_media());
    // Nothing is in the way of the next try.
    finalize_session(&real, &session, &library).unwrap();
    assert!(!staging.join(ID).exists());
}

#[test]
fn a_recording_without_any_media_leaves_nothing_behind() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    // Started and stopped before the first second; and a tab closed even
    // before that, so that only the stop arrived.
    record(&staging, &[], "video/webm", Mic::FromTheStart);
    let unstarted = "01jf3k9w2x7c4v5b6n8m0q1r2t";
    let (mut w, _) = SessionWriter::open(&staging, unstarted).unwrap();
    w.apply(&ClientMessage::Stop {
        seq: 1,
        ended_at_ms: 1,
        reason: "tab-closed".into(),
    })
    .unwrap();
    drop(w);
    for id in [ID, unstarted] {
        let session = StagedSession::read(&staging.join(id)).unwrap();
        assert!(finalize_session(&ff, &session, &tmp.path().join("library")).is_err());
        assert!(!staging.join(id).exists(), "{id}");
        // A recorder that comes back is told, and doesn't begin anew.
        let again = SessionWriter::open(&staging, id).err().unwrap();
        assert_eq!(AlreadySaved::from_io(&again), Some(AlreadySaved::Empty));
    }
}

#[test]
fn a_hole_in_the_sound_becomes_silence() {
    let Some(ff) = Ffmpeg::locate()
        .ok()
        .filter(|ff| ff.for_test_files().has_encoder("libvpx-vp9"))
    else {
        eprintln!("ffmpeg or its test encoder not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let holed = tmp.path().join("a.webm");
    // Eight seconds, with no sound from 2 s to 5 s.
    let args = |out: &Path| {
        let mut a: Vec<String> = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=15:duration=8",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=8",
            "-filter_complex",
            "[1:a]aselect=not(between(t\\,2\\,5)),aformat=channel_layouts=stereo[a]",
            "-map",
            "0:v",
            "-map",
            "[a]",
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-c:a",
            "libopus",
        ]
        .map(String::from)
        .to_vec();
        a.push(out.display().to_string());
        a
    };
    ff.for_test_files().run(args(&holed)).unwrap();
    record(
        &staging,
        &[&holed],
        "video/webm;codecs=vp9,opus",
        Mic::FromTheStart,
    );
    let session = StagedSession::read(&staging.join(ID)).unwrap();
    let dir = finalize_session(&ff, &session, &tmp.path().join("library")).unwrap();
    let m = Meeting::load(&dir).unwrap();
    let tracks = m.tracks.unwrap();
    for file in [&m.media.unwrap().file, &tracks.mic, &tracks.remote] {
        // Decoded the way a player does that ignores the times.
        let wav = tmp.path().join("decoded.s16");
        let input = dir.join(file).display().to_string();
        let raw = wav.display().to_string();
        ff.for_test_files()
            .run([
                "-i", &input, "-map", "0:a", "-ac", "1", "-ar", "8000", "-f", "s16le", &raw,
            ])
            .unwrap();
        let seconds = std::fs::metadata(&wav).unwrap().len() as f64 / 16_000.0;
        assert!(
            (7.7..8.3).contains(&seconds),
            "{file}: {seconds} s of sound"
        );
    }
}

/// Offrecord's own ffmpeg encodes H.264 only through the system. Where that
/// refuses, a recording must still come out whole: as the browser made it.
#[cfg(unix)]
#[test]
fn without_an_h264_encoder_the_recording_stays_webm() {
    use std::os::unix::fs::PermissionsExt;
    let Some(mut ff) = Ffmpeg::locate()
        .ok()
        .filter(|ff| ff.for_test_files().has_encoder("libvpx-vp9"))
    else {
        eprintln!("ffmpeg or its test encoder not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let refusing = tmp.path().join("ffmpeg.sh");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *h264_*|*libx264*|*libopenh264*) exit 1;; esac\nexec '{}' \"$@\"\n",
        ff.ffmpeg.display()
    );
    std::fs::write(&refusing, script).unwrap();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Linux doesn't run a file that is open for writing, and a program that
    // another test starts right now holds it open for a moment.
    while let Err(e) = Command::new(&refusing).arg("-version").output() {
        assert_eq!(e.kind(), std::io::ErrorKind::ExecutableFileBusy, "{e}");
        std::thread::yield_now();
    }
    let seg = tmp.path().join("a.webm");
    make_segment(&ff, &seg, false);
    ff.ffmpeg = refusing;
    assert_eq!(ff.h264_encoder(), None);

    let staging = tmp.path().join("staging");
    let mime = "video/webm;codecs=vp9,opus";
    record(&staging, &[&seg], mime, Mic::FromTheStart);
    let session = StagedSession::read(&staging.join(ID)).unwrap();
    let dir = finalize_session(&ff, &session, &tmp.path().join("library")).unwrap();
    let m = Meeting::load(&dir).unwrap();
    let media = m.media.unwrap();
    assert_eq!((media.kind, &*media.file), (MediaKind::Video, "video.webm"));
    assert!(m.thumbnail.is_some() && m.tracks.is_some());
    let made = ff.probe(&dir.join("video.webm")).unwrap();
    assert_eq!(made.video.unwrap().codec, "vp9");
    assert_eq!(made.audio.unwrap().codec, "opus");
    assert!((1_800..2_300).contains(&made.duration_ms.unwrap()));
}
