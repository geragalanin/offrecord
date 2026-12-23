//! Keeping only the audio of a video meeting, against a real ffmpeg.

use std::path::Path;
use std::process::Command;

use offrecord_core::ffmpeg::{Ffmpeg, encoder_options};
use offrecord_core::meeting::{Media, MediaKind, Meeting, Source};
use offrecord_core::storage::{self, AudioOnlyError};
use offrecord_core::time::{SignedDuration, Timestamp};

#[cfg(unix)]
mod common;

fn ffmpeg() -> Option<Ffmpeg> {
    let ff = Ffmpeg::locate().ok()?;
    ff.h264_encoder()?;
    Some(ff)
}

/// A meeting folder `<library>/2026/<name>/` with a 3-second video.
fn video_meeting(
    ff: &Ffmpeg,
    library: &Path,
    name: &str,
    file: &str,
    days_ago: i64,
) -> std::path::PathBuf {
    video_meeting_with(
        ff,
        library,
        name,
        file,
        days_ago,
        &["-c:a", "aac", "-b:a", "96k"],
    )
}

fn video_meeting_with(
    ff: &Ffmpeg,
    library: &Path,
    name: &str,
    file: &str,
    days_ago: i64,
    audio_args: &[&str],
) -> std::path::PathBuf {
    let dir = library.join("2026").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let encoder = ff.h264_encoder().unwrap();
    let ok = Command::new(&ff.for_test_files().ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=10:duration=3",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
        .args(["-c:v", encoder])
        .args(encoder_options(encoder))
        .args(["-pix_fmt", "yuv420p"])
        .args(audio_args)
        .arg("-shortest")
        .arg(dir.join(file))
        .status()
        .unwrap()
        .success();
    assert!(ok, "test video created");
    let mut m = Meeting::new(
        name,
        Source::Recorded,
        Timestamp::now() - SignedDuration::from_hours(24 * days_ago),
    );
    m.media = Some(Media {
        kind: MediaKind::Video,
        file: file.into(),
        width: Some(320),
        height: Some(240),
    });
    m.duration_ms = Some(3000);
    m.save(&dir).unwrap();
    dir
}

#[test]
fn keeps_audio_and_releases_the_video() {
    let Some(ff) = ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = video_meeting(&ff, tmp.path(), "Weekly sync", "video.mp4", 0);

    let estimate = storage::estimate(&ff, &dir).unwrap();
    assert!(estimate.video_bytes > 0);
    assert!(estimate.audio_bytes > 0 && estimate.audio_bytes <= estimate.video_bytes);

    let done = storage::keep_audio_only(&ff, &dir).unwrap();
    assert_eq!(done.audio_file, "audio.m4a");
    assert_eq!(done.video_path, dir.join("video.mp4"));
    assert!(done.video_path.exists(), "the caller disposes of the video");
    assert!(!dir.join(".audio.m4a.part").exists());

    let m = Meeting::load(&dir).unwrap();
    let media = m.media.unwrap();
    assert_eq!(media.kind, MediaKind::Audio);
    assert_eq!(media.file, "audio.m4a");
    let removed = m.video_removed.unwrap();
    assert_eq!(removed.file, "video.mp4");
    assert_eq!(removed.bytes, done.video_bytes);

    let probe = ff.probe(&dir.join("audio.m4a")).unwrap();
    assert!(probe.video.is_none());
    assert_eq!(probe.audio.unwrap().codec, "aac");
    assert!(probe.duration_ms.unwrap() >= 2500);

    // Doing it again is refused: there is no video any more.
    assert!(matches!(
        storage::keep_audio_only(&ff, &dir),
        Err(AudioOnlyError::NoVideo)
    ));
}

#[test]
fn lists_videos_oldest_first_and_counts_space() {
    let Some(ff) = ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    video_meeting(&ff, tmp.path(), "Recent", "video.mp4", 1);
    let old = video_meeting(&ff, tmp.path(), "Old", "Old talk.mov", 40);

    let videos = storage::video_meetings(tmp.path());
    assert_eq!(videos.len(), 2);
    assert_eq!(videos[0].dir, old, "oldest first");

    let usage = storage::library_usage(tmp.path());
    assert_eq!(usage.meetings, 2);
    assert_eq!(usage.video_meetings, 2);
    assert!(usage.total_bytes >= usage.video_bytes);

    let done = storage::keep_audio_only(&ff, &old).unwrap();
    assert_eq!(
        done.audio_file, "Old talk.m4a",
        "imported files keep their name"
    );
    std::fs::remove_file(&done.video_path).unwrap();
    assert_eq!(storage::video_meetings(tmp.path()).len(), 1);
}

/// On WebDAV ffprobe sees nothing wrong with audio that never got there.
#[cfg(unix)]
#[test]
fn audio_the_disk_refused_does_not_replace_the_video() {
    let Some(ff) = ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = video_meeting(&ff, tmp.path(), "Weekly sync", "video.mp4", 0);
    let on_webdav = common::refusing(&ff, tmp.path(), ".m4a.part");
    let e = storage::keep_audio_only(&on_webdav, &dir).unwrap_err();
    assert!(e.to_string().contains("could not be written"), "{e}");
    let m = Meeting::load(&dir).unwrap();
    assert_eq!(m.media.unwrap().file, "video.mp4");
    assert!(m.video_removed.is_none());
    assert!(!dir.join("audio.m4a").exists());
}

#[test]
fn missing_video_changes_nothing() {
    let Some(ff) = ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = video_meeting(&ff, tmp.path(), "Gone", "video.mp4", 0);
    std::fs::remove_file(dir.join("video.mp4")).unwrap();
    let before = std::fs::read_to_string(dir.join("meeting.json")).unwrap();
    assert!(matches!(
        storage::keep_audio_only(&ff, &dir),
        Err(AudioOnlyError::MissingVideo)
    ));
    assert_eq!(
        std::fs::read_to_string(dir.join("meeting.json")).unwrap(),
        before
    );
}

#[test]
fn reencodes_sound_that_is_not_aac() {
    let Some(ff) = ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = video_meeting_with(&ff, tmp.path(), "Flac", "talk.mkv", 0, &["-c:a", "flac"]);
    let done = storage::keep_audio_only(&ff, &dir).unwrap();
    assert_eq!(done.audio_file, "talk.m4a");
    let probe = ff.probe(&dir.join("talk.m4a")).unwrap();
    assert_eq!(probe.audio.unwrap().codec, "aac");
    assert!(probe.duration_ms.unwrap() >= 2500);
}
