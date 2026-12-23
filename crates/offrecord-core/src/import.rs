//! Bringing existing audio/video files into the library (recordings made with
//! other tools). Imported meetings are marked `source: imported`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::convert::{self, ConvertError};
use crate::ffmpeg::{Ffmpeg, FfmpegError, ProbeInfo, is_cut_short};
use crate::fsutil;
use crate::library::{INCOMING_DIR, incoming_dir, meeting_folder_path};
use crate::meeting::{ImportInfo, Media, MediaKind, Meeting, Source, Stage};
use crate::time::{self, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Copy,
    Move,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("it has no sound")]
    NoAudio,
    #[error("not enough disk space")]
    DiskFull,
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(io::Error),
}

impl From<io::Error> for ImportError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull => Self::DiskFull,
            _ => Self::Io(e),
        }
    }
}

/// File extensions offered in the import dialog.
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "m4a", "m4v", "mov", "mp3", "wav", "aac", "ogg", "opus", "oga", "flac", "webm", "mkv",
    "avi", "wma", "amr", "3gp",
];

/// When the file was last written to. Not when it was created: a recorder
/// creates it at the start of the recording.
fn file_time(path: &Path) -> Timestamp {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| Timestamp::try_from(t).ok())
        .unwrap_or_else(Timestamp::now)
}

fn move_or_copy(src: &Path, dst: &Path, mode: ImportMode) -> io::Result<()> {
    if mode == ImportMode::Move && fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fsutil::copy_whole(src, dst)?;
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
        // It replaces what may be the only copy.
        .and_then(|()| {
            fsutil::check_saved(&tmp)?;
            if is_cut_short(ff.sound_ms(&tmp), ff.sound_ms(file).unwrap_or(0)) {
                return Err(io::Error::other("the repaired file is too short").into());
            }
            Ok(())
        })
        .and_then(|()| Ok(fs::rename(&tmp, file)?));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Puts the file into `work` as `file_name`, in a format the app's player
/// opens. Returns the name of the result and what is in it.
fn bring_in(
    ff: &Ffmpeg,
    src: &Path,
    probe: ProbeInfo,
    work: &Path,
    file_name: &str,
    mode: ImportMode,
) -> Result<(String, ProbeInfo), ImportError> {
    let file = work.join(file_name);
    if !convert::is_needed(src) {
        move_or_copy(src, &file, mode)?;
        if let Err(e) = repair_audio_timestamps(ff, &file) {
            tracing::warn!(file = %file_name, "audio kept as imported: {e}");
        }
        return Ok((file_name.into(), probe));
    }
    // Converted from a copy: when a disk is pulled out, ffmpeg takes that for
    // the end of the recording and reports success. Until that is done, which
    // can take minutes, even a file to be moved stays where it is.
    fsutil::copy_whole(src, &file)?;
    let result = match convert::to_playable(ff, &file, &probe, work) {
        Ok(converted) => converted,
        // Better to say so than to keep a file that doesn't play.
        Err(ConvertError::Ffmpeg(e)) if e.disk_full() => return Err(ImportError::DiskFull),
        // It can still be transcribed, and opened in another player.
        Err(e) => {
            tracing::warn!(file = %file_name, "not converted, kept as imported: {e}");
            (file_name.into(), probe)
        }
    };
    if mode == ImportMode::Move {
        // The copy takes its place next to the new file: it may hold more
        // (better quality, other sound tracks).
        fs::remove_file(src)?;
    } else if result.0 != file_name
        && let Err(e) = fs::remove_file(&file)
    {
        tracing::warn!(file = %file_name, "the copy stays next to the new file: {e}");
    }
    Ok(result)
}

/// The file was last written to when the recording ended (or was downloaded);
/// with its length, that is the best guess for when the meeting started.
fn started_at(ended: Timestamp, probe: &ProbeInfo) -> Timestamp {
    time::minus_ms(ended, probe.duration_ms.unwrap_or(0))
}

/// Begins the name of the work folder when the original stays where it is.
const COPYING: &str = "copy-";

/// Deletes the work folders of imports that were cut off: the app quit while
/// a video was converted. Only copies are in them; a folder that a file was
/// moved into is never touched. One that changed within the last hour may
/// belong to an import that is still going on.
pub fn clean_up(library: &Path) {
    let Ok(entries) = fs::read_dir(library.join(INCOMING_DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(COPYING) {
            continue;
        }
        let dir = entry.path();
        let changed = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
        let files = fs::read_dir(&dir).into_iter().flatten().flatten();
        let last = files.map(|f| f.path()).chain([dir.clone()]);
        let old = SystemTime::now() - Duration::from_secs(3600);
        if last
            .filter_map(|p| changed(&p))
            .max()
            .is_some_and(|t| t < old)
        {
            tracing::info!(dir = %dir.display(), "deleting an unfinished import");
            if let Err(e) = fs::remove_dir_all(&dir) {
                tracing::warn!(dir = %dir.display(), "an unfinished import stays: {e}");
            }
        }
    }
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
        return Err(ImportError::NoAudio);
    }
    let stem = src
        .file_stem()
        .map(|s| fsutil::composed(&s.to_string_lossy()))
        .unwrap_or_else(|| "Imported recording".into());
    let title = title.map(str::to_string).unwrap_or(stem);
    let ended = file_time(src);
    let mut meeting = Meeting::new(title.clone(), Source::Imported, started_at(ended, &probe));
    let work = match mode {
        ImportMode::Copy => incoming_dir(library, &format!("{COPYING}{}", meeting.id)),
        ImportMode::Move => incoming_dir(library, &meeting.id),
    };
    fs::create_dir_all(&work)?;
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "recording".into());

    let result = (|| -> Result<PathBuf, ImportError> {
        let (file_name, probe) = bring_in(ff, src, probe, &work, &name, mode)?;
        // A recording that was cut off (people choose MKV because it survives
        // that) tells its length only after it is converted.
        meeting.started_at = started_at(ended, &probe);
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
                .is_ok()
                && fsutil::check_not_empty(&work.join("thumbnail.jpg")).is_ok();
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
            imported_at: Timestamp::now(),
            mode: match mode {
                ImportMode::Copy => "copy".into(),
                ImportMode::Move => "move".into(),
            },
        });
        meeting.stages.finalize = Stage::done();
        meeting.save(&work)?;
        let dest = meeting_folder_path(library, meeting.started_at, &title);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&work, &dest)?;
        Ok(dest)
    })();
    if result.is_err() {
        // A moved file is in the folder by now and nowhere else: it goes back
        // first, and if it can't, the folder stays.
        let moved = work.join(&name);
        let back = if moved.exists() && !src.exists() {
            move_or_copy(&moved, src, ImportMode::Move)
        } else {
            Ok(())
        };
        match back {
            Ok(()) => drop(fs::remove_dir_all(&work)),
            Err(e) => tracing::error!(dir = %work.display(), "the file could not go back: {e}"),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::encoder_options;
    use std::process::Command;

    #[test]
    fn imports_an_audio_file() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Customer call.m4a");
        let ok = Command::new(&ff.for_test_files().ffmpeg)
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

    /// Makes a test file; `false` when the ffmpeg for that can't.
    fn make(ff: &Ffmpeg, args: &[&str], out: &Path) -> bool {
        let inputs = [
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=15:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=300:duration=3",
        ];
        let mut all: Vec<String> = inputs.iter().chain(args).map(ToString::to_string).collect();
        if let Some(at) = args.iter().position(|a| *a == "-c:v") {
            all.extend(
                encoder_options(args[at + 1])
                    .iter()
                    .map(ToString::to_string),
            );
        }
        all.push(out.display().to_string());
        ff.for_test_files().run(&all).is_ok()
    }

    /// A checksum of every decoded picture of `file`.
    fn pictures(ff: &Ffmpeg, file: &Path) -> String {
        let sum = file.with_extension("md5");
        ff.for_test_files()
            .run([
                "-i",
                file.to_str().unwrap(),
                "-map",
                "0:v:0",
                "-f",
                "md5",
                sum.to_str().unwrap(),
            ])
            .unwrap();
        let text = fs::read_to_string(&sum).unwrap();
        fs::remove_file(sum).unwrap();
        text
    }

    /// What ffprobe says about `file`, a line for each stream, frame or packet.
    fn ask(ff: &Ffmpeg, file: &Path, question: &[&str]) -> Vec<String> {
        let out = Command::new(&ff.ffprobe)
            .args(["-v", "error", "-of", "csv=p=0"])
            .args(question)
            .arg(file)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| line.trim_end_matches(',').to_string())
            .filter(|line| !line.is_empty())
            .collect()
    }

    const TAGS: &[&str] = &["-show_entries", "stream=codec_tag_string"];

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn mkv_from_obs_becomes_mp4_without_loss() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let Some(h264) = ff.h264_encoder() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("2026-12-14 10-00-00.mkv");
        let mut args = vec!["-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac"];
        // OBS can record several sound tracks.
        args.extend(["-map", "0:v", "-map", "1:a", "-map", "1:a"]);
        assert!(make(&ff, &args, &src));
        let original = fs::read(&src).unwrap();

        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let name = "2026-12-14 10-00-00.mp4";
        assert_eq!(files(&dir), [name, "meeting.json", "thumbnail.jpg"]);
        let m = Meeting::load(&dir).unwrap();
        let media = m.media.unwrap();
        assert_eq!((media.kind, media.file.as_str()), (MediaKind::Video, name));
        assert_eq!((media.width, media.height), (Some(320), Some(180)));
        assert_eq!(pictures(&ff, &dir.join(name)), pictures(&ff, &src));
        assert_eq!(ask(&ff, &dir.join(name), TAGS), ["avc1", "mp4a"]);
        assert_eq!(fs::read(&src).unwrap(), original, "the original is kept");
    }

    /// Without the tag `hvc1` Apple's players show no picture.
    #[cfg(target_os = "macos")]
    #[test]
    fn hevc_is_copied_for_apple_players() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("hevc.mkv");
        let args = ["-c:v", "libx265", "-pix_fmt", "yuv420p", "-c:a", "aac"];
        if !make(&ff, &args, &src) {
            return;
        }
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let file = dir.join("hevc.mp4");
        assert_eq!(ask(&ff, &file, TAGS), ["hvc1", "mp4a"]);
        assert_eq!(pictures(&ff, &file), pictures(&ff, &src));
    }

    #[test]
    fn a_recording_that_was_cut_off_gets_its_length() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let Some(h264) = ff.h264_encoder() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("crash.mkv");
        // `live`: the length is never written, as when OBS doesn't get to it.
        let args = [
            "-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac", "-live", "1",
        ];
        assert!(make(&ff, &args, &src));
        let told = ["-show_entries", "format=duration"];
        assert_eq!(ask(&ff, &src, &told), ["N/A"]);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let m = Meeting::load(&dir).unwrap();
        let ms = m.duration_ms.unwrap();
        assert!((2900..3300).contains(&ms), "{ms} ms");
        let length = m.ended_at.unwrap() - m.started_at;
        assert_eq!(length.as_millis(), i128::from(ms));
    }

    #[test]
    fn formats_the_player_cannot_decode_are_encoded_again() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        if ff.h264_encoder().is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let small = (320, 180);
        let cases: [(&str, &[&str], (u32, u32)); 5] = [
            ("old.avi", &["-c:v", "mpeg4", "-c:a", "pcm_s16le"], small),
            ("vp8.mkv", &["-c:v", "libvpx", "-c:a", "libopus"], small),
            (
                "ten bit.mkv",
                &["-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-c:a", "aac"],
                small,
            ),
            (
                "odd.mkv",
                &["-vf", "scale=321:181", "-c:v", "libvpx", "-c:a", "libopus"],
                small,
            ),
            (
                "wide screen.avi",
                &[
                    "-vf",
                    "scale=5120:1440",
                    "-c:v",
                    "mpeg4",
                    "-c:a",
                    "pcm_s16le",
                ],
                (4096, 1152),
            ),
        ];
        for (name, args, size) in cases {
            let src = tmp.path().join(name);
            if !make(&ff, args, &src) {
                continue;
            }
            let dir =
                import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
            let file = dir.join(&Meeting::load(&dir).unwrap().media.unwrap().file);
            assert_eq!(file.extension().unwrap(), "mp4", "{name}");
            let probe = ff.probe(&file).unwrap();
            let video = probe.video.unwrap();
            assert_eq!(video.codec, "h264", "{name}");
            assert_eq!(video.pix_fmt.as_deref(), Some("yuv420p"), "{name}");
            assert_eq!((video.width, video.height), size, "{name}");
            assert_eq!(probe.audio.unwrap().codec, "aac", "{name}");
            let ms = probe.duration_ms.unwrap();
            assert!((2900..3300).contains(&ms), "{name}: {ms} ms");
        }
    }

    #[test]
    fn pictures_at_uneven_moments_do_not_multiply() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        if ff.h264_encoder().is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("uneven.mkv");
        // About 150 pictures, which ffmpeg takes for 1000 a second.
        let uneven = r"fps=1000,select=gt(random(0)\,0.95)";
        if !make(
            &ff,
            &["-vf", uneven, "-c:v", "libvpx", "-c:a", "libopus"],
            &src,
        ) {
            return;
        }
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let shown = ["-select_streams", "v:0", "-show_entries", "packet=pts"];
        let count = ask(&ff, &dir.join("uneven.mp4"), &shown).len();
        assert!((100..200).contains(&count), "{count} pictures");
    }

    #[test]
    fn a_picture_that_changes_its_size_is_encoded_again() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let Some(h264) = ff.h264_encoder() else {
            return;
        };
        // What a browser records when the shared window is resized.
        let tmp = tempfile::tempdir().unwrap();
        for (part, scale) in [("1.ts", "scale=320:180"), ("2.ts", "scale=240:136")] {
            let args = ["-vf", scale, "-c:v", h264, "-pix_fmt", "yuv420p"];
            assert!(make(&ff, &args, &tmp.path().join(part)));
        }
        let parts = ["1.ts", "2.ts"].map(|p| fs::read(tmp.path().join(p)).unwrap());
        fs::write(tmp.path().join("both.ts"), parts.concat()).unwrap();
        let src = tmp.path().join("resized.mkv");
        ff.for_test_files()
            .run([
                "-i",
                tmp.path().join("both.ts").to_str().unwrap(),
                "-c",
                "copy",
                src.to_str().unwrap(),
            ])
            .unwrap();

        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        assert_eq!(
            files(&dir),
            ["meeting.json", "resized.mp4", "thumbnail.jpg"]
        );
        let size = [
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=width,height",
        ];
        let mut sizes = ask(&ff, &dir.join("resized.mp4"), &size);
        sizes.dedup();
        assert_eq!(sizes, ["320,180"]);
    }

    #[test]
    fn a_wrong_length_in_the_file_does_not_stop_the_conversion() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let Some(h264) = ff.h264_encoder() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let convert = |src: &Path| {
            let dir =
                import_file(&ff, &tmp.path().join("lib"), src, ImportMode::Copy, None).unwrap();
            let m = Meeting::load(&dir).unwrap();
            (m.media.unwrap().file, m.duration_ms.unwrap())
        };
        let args = ["-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac"];

        // A part of a longer recording goes on counting: "10 min 3 s" long.
        let part = tmp.path().join("part 2.mkv");
        let offset = [&args[..], &["-output_ts_offset", "600"]].concat();
        assert!(make(&ff, &offset, &part));
        assert!(ff.probe(&part).unwrap().duration_ms.unwrap() > 600_000);
        let (name, ms) = convert(&part);
        assert_eq!(name, "part 2.mp4");
        assert!((2900..3300).contains(&ms), "{ms} ms");

        // A download that stopped half way still promises the whole file.
        let half = tmp.path().join("half.mkv");
        assert!(make(&ff, &args, &half));
        let whole = fs::read(&half).unwrap();
        fs::write(&half, &whole[..whole.len() / 2]).unwrap();
        assert!(ff.probe(&half).unwrap().duration_ms.unwrap() > 2900);
        let (name, ms) = convert(&half);
        assert_eq!(name, "half.mp4");
        assert!((500..2500).contains(&ms), "{ms} ms");
    }

    #[test]
    fn a_pause_without_sound_is_filled_and_the_picture_still_copied() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let Some(h264) = ff.h264_encoder() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("pause.mkv");
        let drop = "noise=drop='between(pts*tb,1,2)'";
        let mut args = vec!["-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac"];
        args.extend(["-bsf:a", drop]);
        if !make(&ff, &args, &src) {
            return;
        }
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let file = dir.join("pause.mp4");
        assert_eq!(pictures(&ff, &file), pictures(&ff, &src));
        let audio = ff.probe(&file).unwrap().audio.unwrap();
        let ms = audio.packets_ms.unwrap();
        assert!((2900..3300).contains(&ms), "{ms} ms of sound");
    }

    #[test]
    fn a_voice_recording_in_wma_becomes_m4a() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Dictation.WMA");
        assert!(make(&ff, &["-vn", "-c:a", "wmav2"], &src));
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        assert_eq!(files(&dir), ["Dictation.m4a", "meeting.json"]);
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.media.unwrap().kind, MediaKind::Audio);
        let probe = ff.probe(&dir.join("Dictation.m4a")).unwrap();
        assert!(probe.video.is_none());
        assert_eq!(probe.audio.unwrap().codec, "aac");
    }

    #[test]
    fn a_file_that_cannot_be_converted_is_imported_as_it_is() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("old.avi");
        assert!(make(&ff, &["-c:v", "mpeg4", "-c:a", "pcm_s16le"], &src));
        let ff = ff.without_encoders();
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        assert_eq!(files(&dir), ["meeting.json", "old.avi", "thumbnail.jpg"]);
        assert_eq!(Meeting::load(&dir).unwrap().media.unwrap().file, "old.avi");
    }

    #[test]
    fn a_moved_original_is_never_lost() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Dictation.wma");
        assert!(make(&ff, &["-vn", "-c:a", "wmav2"], &src));
        let original = fs::read(&src).unwrap();

        // The meeting folder can't be made: a file is in its place.
        let full = tmp.path().join("full");
        fs::create_dir(&full).unwrap();
        let year = meeting_folder_path(&full, file_time(&src), "x");
        let year = year.strip_prefix(&full).unwrap().components().next();
        fs::write(full.join(year.unwrap()), "").unwrap();
        assert!(import_file(&ff, &full, &src, ImportMode::Move, None).is_err());
        assert_eq!(fs::read(&src).unwrap(), original, "it is back");

        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Move, None).unwrap();
        assert!(!src.exists(), "it was moved");
        let names = ["Dictation.m4a", "Dictation.wma", "meeting.json"];
        assert_eq!(files(&dir), names);
        assert_eq!(fs::read(dir.join("Dictation.wma")).unwrap(), original);
        assert_eq!(
            Meeting::load(&dir).unwrap().media.unwrap().file,
            "Dictation.m4a"
        );
    }

    /// The same ffmpeg, but for each conversion or repair a shell script runs
    /// first. It gets the arguments and can end the run with `exit`.
    #[cfg(unix)]
    fn with_script(ff: &Ffmpeg, dir: &Path, script: &str) -> Ffmpeg {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;
        let path = dir.join("ffmpeg.sh");
        let real = ff.ffmpeg.display();
        let text = format!(
            "#!/bin/sh\ncase \"$*\" in *faststart*|*repairing*)\n{script}\n;; esac\nexec '{real}' \"$@\"\n"
        );
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        // Linux doesn't run a file that is open for writing, and a program
        // that another test starts right now holds it open for a moment.
        let mut version = Command::new(&path);
        version.arg("-version").stdout(Stdio::null());
        while let Err(e) = version.status() {
            assert_eq!(e.kind(), io::ErrorKind::ExecutableFileBusy, "{e}");
            std::thread::yield_now();
        }
        let mut ff = ff.clone();
        ff.ffmpeg = path;
        ff
    }

    /// An MKV to convert and the ffmpeg to do it with.
    #[cfg(unix)]
    fn mkv_to_convert(dir: &Path) -> Option<(Ffmpeg, PathBuf)> {
        let ff = Ffmpeg::locate().ok()?;
        let h264 = ff.h264_encoder()?;
        let src = dir.join("call.mkv");
        let args = ["-c:v", h264, "-pix_fmt", "yuv420p", "-c:a", "aac"];
        assert!(make(&ff, &args, &src));
        Some((ff, src))
    }

    #[cfg(unix)]
    #[test]
    fn a_disk_pulled_out_midway_does_not_cut_the_recording_short() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((ff, src)) = mkv_to_convert(tmp.path()) else {
            return;
        };
        let gone = format!("rm -f '{}'", src.display());
        let ff = with_script(&ff, tmp.path(), &gone);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        assert!(!src.exists());
        assert_eq!(files(&dir), ["call.mp4", "meeting.json", "thumbnail.jpg"]);
        let ms = Meeting::load(&dir).unwrap().duration_ms.unwrap();
        assert!((2900..3300).contains(&ms), "{ms} ms");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_to_be_moved_stays_until_it_is_converted() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((ff, src)) = mkv_to_convert(tmp.path()) else {
            return;
        };
        let seen = tmp.path().join("seen");
        let look = format!(
            "[ -e '{}' ] && echo yes > '{}'",
            src.display(),
            seen.display()
        );
        let ff = with_script(&ff, tmp.path(), &look);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Move, None).unwrap();
        assert!(seen.exists(), "the original was still there");
        assert!(!src.exists(), "now it is not");
        let names = ["call.mkv", "call.mp4", "meeting.json", "thumbnail.jpg"];
        assert_eq!(files(&dir), names);
    }

    #[cfg(unix)]
    #[test]
    fn a_full_disk_fails_the_import_and_leaves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((ff, src)) = mkv_to_convert(tmp.path()) else {
            return;
        };
        let full = "echo 'Error muxing a packet: No space left on device' >&2; exit 1";
        let ff = with_script(&ff, tmp.path(), full);
        let lib = tmp.path().join("lib");
        for mode in [ImportMode::Copy, ImportMode::Move] {
            let result = import_file(&ff, &lib, &src, mode, None);
            assert!(matches!(result, Err(ImportError::DiskFull)), "{result:?}");
            assert!(src.exists());
            assert_eq!(files(&lib.join(INCOMING_DIR)), [""; 0]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_half_made_file_does_not_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((ff, src)) = mkv_to_convert(tmp.path()) else {
            return;
        };
        let half = r#"for a; do case "$a" in *.mp4) echo half > "$a";; esac; done; exit 1"#;
        let ff = with_script(&ff, tmp.path(), half);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        assert_eq!(files(&dir), ["call.mkv", "meeting.json", "thumbnail.jpg"]);
        assert_eq!(Meeting::load(&dir).unwrap().media.unwrap().file, "call.mkv");
    }

    #[cfg(unix)]
    #[test]
    fn a_repair_that_left_an_empty_file_is_not_used() {
        let Some(ff) = Ffmpeg::locate().ok().filter(|f| f.has_encoder("libopus")) else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("call.webm");
        assert!(make(&ff, &["-vn", "-c:a", "libopus"], &src));
        let original = fs::read(&src).unwrap();
        // As on a disk that refused the upload: ffmpeg reports success.
        let empty = r#"for a; do case "$a" in *repairing*) : > "$a";; esac; done; exit 0"#;
        let ff = with_script(&ff, tmp.path(), empty);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Move, None).unwrap();
        assert!(!src.exists());
        assert_eq!(files(&dir), ["call.webm", "meeting.json"]);
        assert_eq!(fs::read(dir.join("call.webm")).unwrap(), original);
    }

    #[test]
    fn a_recording_is_dated_by_when_its_file_was_finished() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("call.m4a");
        assert!(make(&ff, &["-vn", "-c:a", "aac"], &src));
        // Created now, as at the start of a recording, and written to for an
        // hour.
        let end = SystemTime::now() + Duration::from_secs(3600);
        let file = fs::File::options().write(true).open(&src).unwrap();
        file.set_modified(end).unwrap();
        drop(file);
        let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None).unwrap();
        let m = Meeting::load(&dir).unwrap();
        let off = (m.ended_at.unwrap() - Timestamp::try_from(end).unwrap()).abs();
        assert!(off < jiff::SignedDuration::from_secs(2), "off by {off}");
        let length = m.ended_at.unwrap() - m.started_at;
        assert_eq!(length.as_millis(), i128::from(m.duration_ms.unwrap()));
    }

    // Only on Unix can the time of a folder be set without extra crates.
    #[cfg(unix)]
    #[test]
    fn only_old_unfinished_copies_are_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path();
        let set_age = |path: &Path, hours: u64| {
            let time = SystemTime::now() - Duration::from_secs(hours * 3600);
            fs::File::open(path).unwrap().set_modified(time).unwrap();
        };
        // The name, and how long ago its file and the folder itself changed.
        for (name, file_hours, dir_hours) in [
            ("copy-old", 2, 2),
            ("copy-converting", 0, 2),
            ("copy-of-an-old-file", 9000, 0),
            ("moved", 2, 2),
        ] {
            let dir = incoming_dir(lib, name);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("call.mp4");
            fs::write(&file, "").unwrap();
            set_age(&file, file_hours);
            set_age(&dir, dir_hours);
        }
        clean_up(lib);
        assert_eq!(
            files(&lib.join(INCOMING_DIR)),
            ["copy-converting", "copy-of-an-old-file", "moved"]
        );
        clean_up(&lib.join("no library here"));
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
        if !ff.has_encoder("libopus") || !ff.for_test_files().has_encoder("libvpx") {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Browser call.webm");
        let ok = Command::new(&ff.for_test_files().ffmpeg)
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
        ff.for_test_files()
            .run([Path::new("-i"), &imported, Path::new("-vn"), &audio])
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
