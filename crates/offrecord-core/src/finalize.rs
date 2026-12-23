//! Turns a staged recording into a meeting folder in the library.
//!
//! The extension records tab video plus stereo audio where the left channel is
//! the user's microphone (after the mute gate) and the right channel is the
//! meeting tab. Finalization joins the recorded segments, writes a playable
//! file with a mono mix, splits the two channels into separate tracks, creates
//! a thumbnail, and moves the result into the library with one rename.

use std::fs;
use std::path::{Path, PathBuf};

use crate::ffmpeg::{Ffmpeg, FfmpegError, encoder_options, is_cut_short};
use crate::fsutil;
use crate::library::{incoming_dir, meeting_folder_path};
use crate::meeting::{Media, MediaKind, Meeting, RecordingInfo, Source, Stage, Tracks};
use crate::protocol::RecordingMode;
use crate::staging::{
    AlreadySaved, FINALIZE_ERROR_FILE, HINTS_FILE, SessionState, StagedSession, TIMELINE_FILE,
    mark_finalized,
};
use crate::time::{self, Timestamp};

#[derive(Debug, thiserror::Error)]
pub enum FinalizeError {
    #[error("session {0} has no start information")]
    NotStarted(String),
    #[error("session {0} has no recorded media")]
    Empty(String),
    #[error("session {0} is still recording")]
    StillRecording(String),
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Title used when a Google Meet page did not provide a meaningful one.
pub const DEFAULT_MEET_TITLE: &str = "Google Meet call";

/// Title used when the call page or app did not provide a meaningful one.
pub fn default_title(platform: &str) -> &'static str {
    match platform {
        "google-meet" => DEFAULT_MEET_TITLE,
        "microsoft-teams" => "Microsoft Teams call",
        "zoom" => "Zoom meeting",
        "webex" => "Webex meeting",
        "slack" => "Slack huddle",
        _ => "Browser recording",
    }
}

const SEPARATORS: [char; 6] = [' ', '-', '–', '—', ':', '|'];

/// Removes a leading app name ("Meet – Weekly sync") but not a word that
/// merely starts with it ("Meeting notes").
fn strip_app_prefix<'a>(t: &'a str, app: &str) -> &'a str {
    match t.strip_prefix(app) {
        Some(rest) if rest.is_empty() || rest.starts_with(SEPARATORS) => {
            rest.trim_start_matches(SEPARATORS).trim()
        }
        _ => t,
    }
}

/// Removes a trailing app name ("Standup | Zoom") but not a word that merely
/// ends with it.
fn strip_app_suffix<'a>(t: &'a str, app: &str) -> &'a str {
    match t.strip_suffix(app) {
        Some(rest) if rest.is_empty() || rest.ends_with(SEPARATORS) => {
            rest.trim_end_matches(SEPARATORS).trim()
        }
        _ => t,
    }
}

/// Picks a folder/meeting title from what the page or call window reported.
pub fn title_from_page(platform: &str, title: Option<&str>, meeting_code: Option<&str>) -> String {
    let fallback = || default_title(platform).to_string();
    let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) else {
        return fallback();
    };
    let t = t
        .trim_end_matches("Microsoft Teams")
        .trim_end_matches(SEPARATORS)
        .trim();
    // Desktop call apps end their window titles with their name too.
    let t = ["Zoom", "Webex", "Slack"]
        .iter()
        .fold(t, |t, app| strip_app_suffix(t, app));
    let stripped = strip_app_prefix(t, "Meet");
    let looks_like_code = |s: &str| {
        let parts: Vec<&str> = s.split('-').collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_lowercase()))
            && [3, 4, 3] == [parts[0].len(), parts[1].len(), parts[2].len()]
    };
    if stripped.is_empty()
        || looks_like_code(stripped)
        || meeting_code.is_some_and(|c| c == stripped)
        || stripped.eq_ignore_ascii_case("Google Meet")
    {
        fallback()
    } else {
        stripped.to_string()
    }
}

fn ms_to_datetime(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap_or_else(|_| Timestamp::now())
}

/// Fills a pause without packets with silence. A player may skip it (Apple's
/// does), and the sound then runs ahead of the picture; in the tracks, what is
/// said after it would get times that are too early. Only from 0.3 s on: the
/// filter also drops sound to catch up when times go back, as they do after
/// packets that were stamped late in a burst, and up to that it leaves them.
const FILL_GAPS: &str = "aresample=async=1:min_hard_comp=0.3";

/// Finalizes one staged session into `library`. On success the staging
/// directory is removed and the new meeting folder is returned. On failure a
/// `finalize-error.txt` is written into the staging directory, unless nothing
/// was recorded: then there is nothing to try again with, and it is removed.
pub fn finalize_session(
    ff: &Ffmpeg,
    session: &StagedSession,
    library: &Path,
) -> Result<PathBuf, FinalizeError> {
    if session.state == SessionState::Recording {
        return Err(FinalizeError::StillRecording(session.id.clone()));
    }
    let _lock = session.lock()?;
    let work = incoming_dir(library, &session.id);
    let result = build(ff, session, library, &work);
    match &result {
        Ok(_) => {
            if let Some(root) = session.dir.parent() {
                // Not the state: the CLI also finalizes failed sessions.
                let ended = if session.progress.completed {
                    AlreadySaved::Completed
                } else {
                    AlreadySaved::Interrupted
                };
                if let Err(e) = mark_finalized(root, &session.id, ended) {
                    tracing::warn!(session = %session.id, "cannot mark the session saved: {e}");
                }
            }
            // The recording is in the library whatever happens here. The mark
            // keeps what is left from being saved again (`list_sessions`).
            if let Err(e) = fs::remove_dir_all(&session.dir)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(dir = %session.dir.display(), "cannot remove a saved session: {e}");
            }
        }
        // A tab closed while the recording was starting, or Chrome quit.
        Err(FinalizeError::NotStarted(_) | FinalizeError::Empty(_)) if !session.has_media() => {
            tracing::info!(session = %session.id, "nothing was recorded");
            // A recorder that comes back would begin the session anew, and
            // never get the rest of it in.
            if let Some(root) = session.dir.parent() {
                let _ = mark_finalized(root, &session.id, AlreadySaved::Empty);
            }
            fs::remove_dir_all(&session.dir)?;
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&work);
            let _ = fs::write(session.dir.join(FINALIZE_ERROR_FILE), e.to_string());
        }
    }
    result
}

/// The next try starts over from the staged recording.
fn cut_short(what: &str) -> FinalizeError {
    std::io::Error::other(format!("{what} came out too short")).into()
}

fn build(
    ff: &Ffmpeg,
    session: &StagedSession,
    library: &Path,
    work: &Path,
) -> Result<PathBuf, FinalizeError> {
    let file = session
        .session
        .as_ref()
        .ok_or_else(|| FinalizeError::NotStarted(session.id.clone()))?;
    let info = &file.info;
    let segments = session.segment_paths();
    if segments.is_empty() {
        return Err(FinalizeError::Empty(session.id.clone()));
    }

    if work.exists() {
        fs::remove_dir_all(work)?;
    }
    fs::create_dir_all(work)?;
    let tmp = work.join(".work");
    fs::create_dir_all(&tmp)?;

    // 1. Remux every segment into Matroska (fixes missing durations/cues), then join.
    let mut parts = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let part = tmp.join(format!("part-{i:03}.mkv"));
        ff.run([
            "-fflags".as_ref(),
            "+genpts".as_ref(),
            "-i".as_ref(),
            seg.as_os_str(),
            // Always in this order. Chrome's MP4 has the track first whose
            // data came first, which differs from segment to segment, and
            // joining goes by the order: the sound would end up as picture.
            "-map".as_ref(),
            "0:v:0?".as_ref(),
            "-map".as_ref(),
            "0:a:0?".as_ref(),
            "-c".as_ref(),
            "copy".as_ref(),
            part.as_os_str(),
        ])?;
        // Joining stops at a part that is empty and reports success.
        fsutil::check_not_empty(&part)?;
        parts.push(part);
    }
    let joined = if parts.len() == 1 {
        parts.remove(0)
    } else {
        let list = tmp.join("parts.txt");
        let body: String = parts
            .iter()
            .map(|p| {
                format!(
                    "file '{}'\n",
                    p.display().to_string().replace('\'', r"'\''")
                )
            })
            .collect();
        fs::write(&list, body)?;
        let joined = tmp.join("joined.mkv");
        ff.run([
            "-f".as_ref(),
            "concat".as_ref(),
            "-safe".as_ref(),
            "0".as_ref(),
            "-i".as_ref(),
            list.as_os_str(),
            "-c".as_ref(),
            "copy".as_ref(),
            joined.as_os_str(),
        ])?;
        fsutil::check_not_empty(&joined)?;
        let mut want_ms = 0;
        for part in &parts {
            want_ms += ff.probe(part)?.duration_ms.unwrap_or(0);
        }
        if is_cut_short(ff.probe(&joined)?.duration_ms, want_ms) {
            return Err(cut_short("the joined recording"));
        }
        joined
    };
    let probe = ff.probe(&joined)?;
    let stereo = probe.audio.as_ref().is_some_and(|a| a.channels >= 2);

    // Mono mix for playback: both channels, or only the meeting side if the
    // microphone was not captured.
    let has_mic = session.has_mic();
    let mix_filter = match (stereo, has_mic) {
        (true, true) => format!("pan=mono|c0=0.7*c0+0.7*c1,{FILL_GAPS}"),
        (true, false) => format!("pan=mono|c0=c1,{FILL_GAPS}"),
        (false, _) => FILL_GAPS.to_string(),
    };

    // 2. Primary media file.
    let want_video = info.mode == RecordingMode::Video && probe.video.is_some();
    let (media_file, media_kind) = if want_video {
        let video = probe.video.as_ref().expect("checked");
        let mut args: Vec<String> = vec![
            "-i".into(),
            joined.display().to_string(),
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "0:a:0?".into(),
        ];
        let name = if video.codec == "h264" {
            args.extend(["-c:v".into(), "copy".into()]);
            "video.mp4"
        } else if let Some(enc) = ff.h264_encoder() {
            args.extend(["-c:v".into(), enc.into()]);
            args.extend(encoder_options(enc).iter().map(ToString::to_string));
            args.extend([
                "-b:v".into(),
                "1500k".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                // The browser records at most 30 pictures a second, but at
                // uneven moments. ffmpeg takes that for 1000 a second, and
                // before 7.1 it really made that many for MP4.
                "-fpsmax".into(),
                "30".into(),
            ]);
            "video.mp4"
        } else {
            args.extend(["-c:v".into(), "copy".into()]);
            "video.webm"
        };
        args.extend(["-af".into(), mix_filter.clone()]);
        if name.ends_with(".mp4") {
            args.extend([
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                "96k".into(),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        } else {
            args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "64k".into()]);
        }
        args.push(work.join(name).display().to_string());
        ff.run(&args)?;
        (name, MediaKind::Video)
    } else {
        let mut args: Vec<String> = vec![
            "-i".into(),
            joined.display().to_string(),
            "-map".into(),
            "0:a:0".into(),
            "-vn".into(),
        ];
        args.extend(["-af".into(), mix_filter.clone()]);
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "96k".into(),
            "-movflags".into(),
            "+faststart".into(),
        ]);
        args.push(work.join("audio.m4a").display().to_string());
        ff.run(&args)?;
        ("audio.m4a", MediaKind::Audio)
    };
    let media_path = work.join(media_file);
    // The staged recording is deleted once this one is saved.
    fsutil::check_saved(&media_path)?;
    let final_probe = ff.probe(&media_path)?;
    // Without the picture the sound alone may well be shorter, and so may the
    // sound of a damaged file, whose end can't be decoded.
    if (want_video || probe.video.is_none())
        && is_cut_short(final_probe.duration_ms, probe.duration_ms.unwrap_or(0))
    {
        return Err(cut_short(media_file));
    }

    // 3. Separate tracks: left = microphone, right = meeting tab.
    let tracks = if stereo {
        let tracks_dir = work.join("tracks");
        fs::create_dir_all(&tracks_dir)?;
        let (ext, codec, bitrate) = if ff.has_encoder("libopus") {
            ("opus", "libopus", "32k")
        } else {
            ("m4a", "aac", "48k")
        };
        let split = |channel: &str, name: &str| -> Result<String, FinalizeError> {
            let rel = format!("tracks/{name}.{ext}");
            ff.run([
                "-i".to_string(),
                joined.display().to_string(),
                "-map".into(),
                "0:a:0".into(),
                "-vn".into(),
                "-af".into(),
                format!("pan=mono|c0={channel},{FILL_GAPS}"),
                "-c:a".into(),
                codec.into(),
                "-b:a".into(),
                bitrate.into(),
                work.join(&rel).display().to_string(),
            ])?;
            fsutil::check_saved(&work.join(&rel))?;
            Ok(rel)
        };
        let remote = split("c1", "remote")?;
        let mic = if has_mic {
            Some(split("c0", "mic")?)
        } else {
            None
        };
        mic.map(|mic| Tracks { mic, remote })
    } else {
        None
    };

    // 4. Thumbnail.
    let thumbnail = if media_kind == MediaKind::Video {
        let at = final_probe
            .duration_ms
            .map(|d| (d / 10).min(20_000))
            .unwrap_or(0);
        let thumb = work.join("thumbnail.jpg");
        let ok = ff
            .run([
                "-ss".to_string(),
                format!("{:.3}", at as f64 / 1000.0),
                "-i".into(),
                media_path.display().to_string(),
                "-frames:v".into(),
                "1".into(),
                "-vf".into(),
                "scale=640:-2".into(),
                "-q:v".into(),
                "4".into(),
                thumb.display().to_string(),
            ])
            .is_ok()
            && fsutil::check_not_empty(&thumb).is_ok();
        ok.then(|| "thumbnail.jpg".to_string())
    } else {
        None
    };

    // 5. Side files.
    for name in [TIMELINE_FILE, HINTS_FILE] {
        let src = session.dir.join(name);
        if src.exists() {
            fsutil::copy_whole(&src, &work.join(name))?;
        }
    }
    fs::remove_dir_all(&tmp)?;

    // 6. meeting.json.
    let started_at = ms_to_datetime(info.started_at_ms);
    let title = title_from_page(
        &info.platform,
        info.title.as_deref(),
        info.meeting_code.as_deref(),
    );
    let mut meeting = Meeting::new(title.clone(), Source::Recorded, started_at);
    meeting.id = session.id.clone();
    meeting.platform = Some(info.platform.clone());
    meeting.meeting_url = info.meeting_url.clone();
    meeting.language = info.language.clone().filter(|l| l != "auto");
    meeting.duration_ms = final_probe.duration_ms;
    meeting.ended_at = Some(
        session
            .progress
            .stop
            .as_ref()
            .map(|s| ms_to_datetime(s.ended_at_ms))
            .unwrap_or_else(|| time::plus_ms(started_at, final_probe.duration_ms.unwrap_or(0))),
    );
    meeting.media = Some(Media {
        kind: media_kind,
        file: media_file.to_string(),
        width: final_probe.video.as_ref().map(|v| v.width),
        height: final_probe.video.as_ref().map(|v| v.height),
    });
    meeting.tracks = tracks;
    meeting.thumbnail = thumbnail;
    meeting.recording = Some(RecordingInfo {
        client: info.client.clone(),
        mime_type: Some(info.mime_type.clone()),
        interrupted: session.state == SessionState::Interrupted,
        stop_reason: session.progress.stop.as_ref().map(|s| s.reason.clone()),
        mic_captured: has_mic,
    });
    meeting.stages.finalize = Stage::done();
    meeting.save(work)?;

    // 7. Move into place.
    let dest = meeting_folder_path(library, started_at, &title);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(work, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_titles() {
        let meet = |t: Option<&str>, code: Option<&str>| title_from_page("google-meet", t, code);
        assert_eq!(meet(None, None), DEFAULT_MEET_TITLE);
        assert_eq!(meet(Some("Meet - abc-defg-hij"), None), DEFAULT_MEET_TITLE);
        assert_eq!(
            meet(Some("abc-defg-hij"), Some("abc-defg-hij")),
            DEFAULT_MEET_TITLE
        );
        assert_eq!(meet(Some("Meet – Weekly sync"), None), "Weekly sync");
        assert_eq!(meet(Some("Meeting notes"), None), "Meeting notes");
        assert_eq!(meet(Some("Планёрка"), None), "Планёрка");

        let teams = |t: Option<&str>| title_from_page("microsoft-teams", t, None);
        assert_eq!(teams(None), "Microsoft Teams call");
        assert_eq!(teams(Some("Microsoft Teams")), "Microsoft Teams call");
        assert_eq!(
            teams(Some("Design review | Microsoft Teams")),
            "Design review"
        );
        assert_eq!(
            title_from_page("browser-tab", None, None),
            "Browser recording"
        );
    }

    #[test]
    fn app_titles() {
        let title = |platform: &str, t: &str| title_from_page(platform, Some(t), None);
        assert_eq!(
            title("microsoft-teams", "Weekly sync | Microsoft Teams"),
            "Weekly sync"
        );
        assert_eq!(title("zoom", "Zoom"), "Zoom meeting");
        assert_eq!(title("zoom", "  "), "Zoom meeting");
        assert_eq!(title("zoom", "Standup | Zoom"), "Standup");
        assert_eq!(title("zoom", "Daily Zoomers"), "Daily Zoomers");
        assert_eq!(title("slack", "Slack"), "Slack huddle");
        assert_eq!(title("webex", "Webex"), "Webex meeting");
    }
}
