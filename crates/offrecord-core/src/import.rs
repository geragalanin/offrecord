//! Bringing existing audio/video files into the library (recordings made with
//! other tools). Imported meetings are marked `source: imported`.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::library::{incoming_dir, meeting_folder_path};
use crate::meeting::{ImportInfo, Media, MediaKind, Meeting, Source, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Copy,
    Move,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0} has no audio")]
    NoAudio(String),
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// File extensions offered in the import dialog.
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "m4a", "m4v", "mov", "mp3", "wav", "aac", "ogg", "opus", "oga", "flac", "webm", "mkv",
    "avi", "wma", "amr", "3gp",
];

fn file_time(path: &Path) -> DateTime<Utc> {
    fs::metadata(path)
        .and_then(|m| m.created().or_else(|_| m.modified()))
        .map(DateTime::<Utc>::from)
        .unwrap_or_else(|_| Utc::now())
}

fn move_or_copy(src: &Path, dst: &Path, mode: ImportMode) -> std::io::Result<()> {
    if mode == ImportMode::Move && fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst)?;
    if mode == ImportMode::Move {
        fs::remove_file(src)?;
    }
    Ok(())
}

/// Browser recordings in WebM (MediaRecorder, which Bluedot and similar
/// tools export) stamp audio packets a few milliseconds off: many overlap
/// the previous packet or leave a gap after it. A player that follows the
/// stamps closely can crackle, and the app's webview (WebKit on macOS) plays
/// these files worse than Chrome. Re-encoding puts the audio back to back;
/// real pauses (over 0.1 s) become silence, so it stays in sync with the
/// video, which is copied as is. Without an Opus encoder the file stays as
/// it was.
fn repair_audio_timestamps(ff: &Ffmpeg, file: &Path) -> Result<(), ImportError> {
    let is_webm = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("webm"));
    if !is_webm || !ff.has_encoder("libopus") {
        return Ok(());
    }
    let tmp = file.with_extension("repairing.webm");
    let result = ff
        .run([
            "-i".to_string(),
            file.display().to_string(),
            "-c:v".into(),
            "copy".into(),
            "-af".into(),
            "aresample=async=1:min_hard_comp=0.1".into(),
            "-c:a".into(),
            "libopus".into(),
            "-b:a".into(),
            "128k".into(),
            tmp.display().to_string(),
        ])
        .map_err(ImportError::from)
        .and_then(|()| Ok(fs::rename(&tmp, file)?));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Imports one media file and returns the new meeting folder.
pub fn import_file(
    ff: &Ffmpeg,
    library: &Path,
    src: &Path,
    mode: ImportMode,
    title: Option<&str>,
) -> Result<PathBuf, ImportError> {
    let probe = ff.probe(src)?;
    if probe.audio.is_none() {
        return Err(ImportError::NoAudio(src.display().to_string()));
    }
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Imported recording".into());
    let title = title.map(str::to_string).unwrap_or(stem);
    // The file's timestamp is when the recording ended (or was copied); the
    // best available guess for when the meeting started.
    let ended = file_time(src);
    let started_at = ended - chrono::Duration::milliseconds(probe.duration_ms.unwrap_or(0) as i64);

    let mut meeting = Meeting::new(title.clone(), Source::Imported, started_at);
    let work = incoming_dir(library, &meeting.id);
    fs::create_dir_all(&work)?;

    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "recording".into());
    let result = (|| -> Result<PathBuf, ImportError> {
        move_or_copy(src, &work.join(&file_name), mode)?;
        if let Err(e) = repair_audio_timestamps(ff, &work.join(&file_name)) {
            tracing::warn!(file = %file_name, "audio kept as imported: {e}");
        }
        let kind = if probe.video.is_some() {
            MediaKind::Video
        } else {
            MediaKind::Audio
        };
        if kind == MediaKind::Video {
            let at = probe.duration_ms.map(|d| (d / 10).min(20_000)).unwrap_or(0);
            let ok = ff
                .run([
                    "-ss".to_string(),
                    format!("{:.3}", at as f64 / 1000.0),
                    "-i".into(),
                    work.join(&file_name).display().to_string(),
                    "-frames:v".into(),
                    "1".into(),
                    "-vf".into(),
                    "scale=640:-2".into(),
                    "-q:v".into(),
                    "4".into(),
                    work.join("thumbnail.jpg").display().to_string(),
                ])
                .is_ok();
            if ok {
                meeting.thumbnail = Some("thumbnail.jpg".into());
            }
        }
        meeting.media = Some(Media {
            kind,
            file: file_name.clone(),
            width: probe.video.as_ref().map(|v| v.width),
            height: probe.video.as_ref().map(|v| v.height),
        });
        meeting.duration_ms = probe.duration_ms;
        meeting.ended_at = Some(ended);
        meeting.title_is_custom = true;
        meeting.import = Some(ImportInfo {
            original_path: src.display().to_string(),
            imported_at: Utc::now(),
            mode: match mode {
                ImportMode::Copy => "copy".into(),
                ImportMode::Move => "move".into(),
            },
        });
        meeting.stages.finalize = Stage::done();
        meeting.save(&work)?;
        let dest = meeting_folder_path(library, started_at, &title);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&work, &dest)?;
        Ok(dest)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&work);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn imports_an_audio_file() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Customer call.m4a");
        let ok = Command::new(&ff.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("sine=frequency=300:duration=2")
            .args(["-c:a", "aac"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let lib = tmp.path().join("lib");
        let dir = import_file(&ff, &lib, &src, ImportMode::Copy, None).unwrap();
        assert!(src.exists(), "copy keeps the original");
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.source, Source::Imported);
        assert_eq!(m.title, "Customer call");
        assert_eq!(m.media.as_ref().unwrap().kind, MediaKind::Audio);
        assert!(dir.join("Customer call.m4a").exists());
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("Customer call")
        );
    }

    /// Audio packets of `file` that do not start where the previous one ends.
    fn misplaced_packets(ff: &Ffmpeg, file: &Path) -> usize {
        let out = Command::new(&ff.ffprobe)
            .args(["-v", "error", "-select_streams", "a", "-of", "csv=p=0"])
            .args(["-show_entries", "packet=pts_time,duration_time"])
            .arg(file)
            .output()
            .unwrap();
        let packets: Vec<(f64, f64)> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let mut v = l.split(',').map(|n| n.trim().parse::<f64>());
                Some((v.next()?.ok()?, v.next()?.ok()?))
            })
            .collect();
        assert!(packets.len() > 50, "{} packets", packets.len());
        packets
            .windows(2)
            .filter(|w| (w[1].0 - w[0].0 - w[0].1).abs() > 0.002)
            .count()
    }

    #[test]
    fn evens_out_audio_timestamps_of_browser_recordings() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        if !ff.has_encoder("libopus") || !ff.has_encoder("libvpx") {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Browser call.webm");
        let ok = Command::new(&ff.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(["-f", "lavfi", "-i", "sine=frequency=300:duration=3"])
            .args(["-f", "lavfi", "-i", "color=c=gray:s=64x64:r=10:d=5"])
            .args([
                "-af",
                "asetpts=N/SR/TB+0.004*mod(floor(N/1024)\\,3)/TB+gte(N\\,72000)*2/TB",
            ])
            .args(["-c:a", "libopus", "-c:v", "libvpx", "-b:v", "50k"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        // 3 s of sound with jittery stamps and a 2 s pause in the middle.
        assert!(misplaced_packets(&ff, &src) > 50);
        let original = fs::read(&src).unwrap();

        let lib = tmp.path().join("lib");
        let dir = import_file(&ff, &lib, &src, ImportMode::Copy, None).unwrap();
        let imported = dir.join("Browser call.webm");
        assert_eq!(misplaced_packets(&ff, &imported), 0);
        let audio = tmp.path().join("audio.wav");
        ff.run([Path::new("-i"), &imported, Path::new("-vn"), &audio])
            .unwrap();
        let ms = ff.probe(&audio).unwrap().duration_ms.unwrap();
        assert!((4900..5200).contains(&ms), "the pause is kept: {ms} ms");
        assert_eq!(fs::read(&src).unwrap(), original, "the original is kept");
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.media.as_ref().unwrap().kind, MediaKind::Video);
        let files = fs::read_dir(&dir).unwrap().count();
        assert_eq!(files, 3, "media, thumbnail and meeting.json only");
    }
}
