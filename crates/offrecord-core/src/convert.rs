//! Imported files the app's player can't open become MP4 or M4A, the formats
//! Offrecord records in.
//!
//! What plays is up to the web view. No web view the app runs in plays AVI or
//! WMA, and WebKit (macOS) doesn't play MKV, for years the default of OBS.
//! Streams that fit into MP4 are copied as they are: an hour of MKV from OBS
//! takes seconds and loses nothing. Only the rest is encoded again.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use crate::ffmpeg::{Ffmpeg, FfmpegError, ProbeInfo, VideoStream, encoder_options};
use crate::fsutil;

/// File extensions the import converts. WebM is not here: it plays, although
/// WebKit loads it whole.
const UNPLAYABLE: &[&str] = &["mkv", "avi", "wma"];

#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("this ffmpeg has no H.264 encoder that works here")]
    NoEncoder,
    #[error("the result has no {0}")]
    Missing(&'static str),
    #[error("the picture changes its size")]
    SizeChanges,
    #[error("the sound has gaps: {packets_ms} ms of it in {track_ms} ms")]
    Gaps { packets_ms: u64, track_ms: u64 },
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Whether the import has to convert `file` to play it in the app.
pub fn is_needed(file: &Path) -> bool {
    file.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| UNPLAYABLE.iter().any(|u| e.eq_ignore_ascii_case(u)))
}

/// Writes `src` into `dir` as `<name>.mp4`, or `<name>.m4a` when it has no
/// video, and returns the new file's name and what is in it. `src` is only
/// read, and has to be on a disk that stays: ffmpeg doesn't report that it
/// could not read on. On failure nothing is left in `dir`.
pub fn to_playable(
    ff: &Ffmpeg,
    src: &Path,
    probe: &ProbeInfo,
    dir: &Path,
) -> Result<(String, ProbeInfo), ConvertError> {
    let stem = src.file_stem().unwrap_or(OsStr::new("recording"));
    let ext = if probe.video.is_some() { "mp4" } else { "m4a" };
    let name = format!("{}.{ext}", stem.to_string_lossy());
    let out = dir.join(&name);
    let result = write(ff, src, probe, &out);
    if result.is_err() {
        let _ = fs::remove_file(&out);
    }
    result.map(|got| (name, got))
}

/// Which streams go into the new file as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Keep {
    video: bool,
    audio: bool,
}

fn write(
    ff: &Ffmpeg,
    src: &Path,
    probe: &ProbeInfo,
    out: &Path,
) -> Result<ProbeInfo, ConvertError> {
    let mut keep = Keep {
        video: probe.video.as_ref().is_some_and(|v| video_fits(src, v)),
        audio: probe.audio.as_ref().is_some_and(|a| a.codec == "aac"),
    };
    let nothing = Keep {
        video: false,
        audio: false,
    };
    loop {
        // The first try's file; see `fsutil::check_not_empty`.
        let _ = fs::remove_file(out);
        keep = match convert(ff, src, probe, keep, out) {
            // A full disk must not end in a smaller and worse video.
            Err(ConvertError::Ffmpeg(e)) if e.disk_full() => return Err(e.into()),
            // The disk failed; encoding would only write there again.
            Err(e @ ConvertError::Io(_)) => return Err(e),
            Err(e) if keep != nothing => {
                tracing::info!(file = %src.display(), "copying did not work: {e}");
                match e {
                    ConvertError::Gaps { .. } => Keep {
                        audio: false,
                        ..keep
                    },
                    // A stream can look right and still not fit (missing
                    // timestamps, a damaged header). Encoding reads it frame
                    // by frame, so it gets past that.
                    _ => nothing,
                }
            }
            done => return done,
        };
    }
}

fn convert(
    ff: &Ffmpeg,
    src: &Path,
    probe: &ProbeInfo,
    keep: Keep,
    out: &Path,
) -> Result<ProbeInfo, ConvertError> {
    // Not `-fflags +genpts`, which is often advised for AVI: with H.264 inside
    // it puts the pictures late and loses the last one.
    let mut args: Vec<OsString> = vec!["-i".into(), src.into()];
    if let Some(video) = &probe.video {
        // `V`: not a cover picture.
        args.extend(["-map", "0:V:0"].map(Into::into));
        if keep.video {
            args.extend(["-c:v", "copy"].map(Into::into));
            if video.codec == "hevc" {
                // The only tag Apple's players accept.
                args.extend(["-tag:v", "hvc1"].map(Into::into));
            }
        } else {
            let encoder = ff.h264_encoder().ok_or(ConvertError::NoEncoder)?;
            let kbps = video_kbps(video.width, video.height, source_kbps(src, probe)?);
            args.extend(["-c:v", encoder].map(Into::into));
            args.extend(encoder_options(encoder).iter().map(Into::into));
            args.push("-b:v".into());
            args.push(format!("{kbps}k").into());
            // VideoToolbox makes every 12th frame a key frame unless told
            // otherwise, which costs quality at the same size.
            args.extend(["-g", "250", "-pix_fmt", "yuv420p"].map(Into::into));
            // Pictures at uneven moments and no frame rate in the file, as
            // browsers record, look like 1000 frames a second to ffmpeg.
            // Before 7.1 it really made that many for MP4.
            args.extend(["-fpsmax", "60"].map(Into::into));
            if encoder == "libx264" {
                // Two to three times faster than the default, at this bitrate
                // without a visible difference.
                args.extend(["-preset", "veryfast"].map(Into::into));
            }
            if video.width.max(video.height) > 4096 {
                // A Mac's encoder takes no larger picture (a 5K screen).
                let fit =
                    "scale=4096:4096:force_original_aspect_ratio=decrease:force_divisible_by=2";
                args.extend(["-vf", fit].map(Into::into));
            } else if video.width % 2 == 1 || video.height % 2 == 1 {
                // H.264 in 4:2:0 needs even sides.
                args.extend(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"].map(Into::into));
            }
        }
    }
    // The first sound track, the one that is transcribed.
    args.extend(["-map", "0:a:0", "-sn", "-dn", "-map_chapters", "-1"].map(Into::into));
    if keep.audio {
        args.extend(["-c:a", "copy"].map(Into::into));
    } else {
        let mono = probe.audio.as_ref().is_some_and(|a| a.channels == 1);
        let (channels, bitrate) = if mono { ("1", "80k") } else { ("2", "128k") };
        args.extend(["-c:a", "aac", "-ac", channels, "-b:a", bitrate].map(Into::into));
        // Pauses without packets become silence, so the sound stays in step
        // with the picture (as in `import::repair_audio_timestamps`).
        args.extend(["-af", "aresample=async=1:min_hard_comp=0.1"].map(Into::into));
    }
    args.extend(["-movflags", "+faststart"].map(Into::into));
    args.push(out.into());
    let headers = keep.video.then(|| out.with_extension("headers"));
    if let (Some(list), Some(video)) = (&headers, &probe.video) {
        args.extend(list_headers(&video.codec, list));
    }
    let ran = ff.run(&args);
    let listed = headers.map(|list| {
        let read = fs::read(&list);
        let _ = fs::remove_file(&list);
        read
    });
    ran?;
    if let Some(list) = listed.transpose()?
        && !one_header(&list)
    {
        return Err(ConvertError::SizeChanges);
    }
    check(ff, probe, keep, out)
}

/// Arguments for a second output of the same run: the picture header (SPS) of
/// every key frame, which costs nothing next to the copying.
///
/// The picture can change its size in the middle: a browser records like that
/// when the shared window is resized. MP4 has room for one size, so a player
/// shows nothing after the change, and ffmpeg copies without a word.
fn list_headers(codec: &str, list: &Path) -> Vec<OsString> {
    let headers = if codec == "hevc" {
        "hevc_mp4toannexb,filter_units=pass_types=33"
    } else {
        "h264_mp4toannexb,filter_units=pass_types=7"
    };
    let mut args: Vec<OsString> = [
        "-map", "0:V:0", "-c:v", "copy", "-bsf:v", headers, "-f", "data",
    ]
    .map(Into::into)
    .into();
    args.push(list.into());
    args
}

/// Whether a list made with [`list_headers`] repeats one header.
fn one_header(list: &[u8]) -> bool {
    // Each begins with these bytes.
    let start = [0, 0, 0, 1];
    let length = list
        .windows(start.len())
        .skip(1)
        .position(|bytes| bytes == start)
        .map_or(list.len(), |i| i + 1);
    list.chunks(length.max(1)).all(|h| h == &list[..length])
}

/// Whether MP4 can hold the video as it is and the web view can decode it.
fn video_fits(src: &Path, video: &VideoStream) -> bool {
    // AVI has no real timestamps, which a copy would keep.
    if src
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("avi"))
    {
        return false;
    }
    let format = video.pix_fmt.as_deref().unwrap_or_default();
    match video.codec.as_str() {
        // Other formats (10 bit, 4:4:4) decode in ffmpeg, but not in the web views.
        "h264" => matches!(format, "yuv420p" | "yuvj420p"),
        // Every Mac the app runs on decodes HEVC. Windows needs an extension
        // from the store for it.
        "hevc" => cfg!(target_os = "macos") && matches!(format, "yuv420p" | "yuv420p10le"),
        _ => false,
    }
}

/// Bitrate of the whole source, when its duration is known.
fn source_kbps(src: &Path, probe: &ProbeInfo) -> std::io::Result<Option<u64>> {
    let bytes = fs::metadata(src)?.len();
    // MKV parts of a longer recording, as ffmpeg cuts them, go on counting
    // where the part before ended, and their duration includes that time.
    let ms = probe
        .duration_ms
        .map_or(0, |ms| ms.saturating_sub(probe.start_ms));
    // bytes × 8 ÷ ms = kbit/s.
    Ok((bytes * 8).checked_div(ms))
}

/// Bitrate for encoding again: 0.1 bit per pixel at 30 frames a second, which
/// keeps faces and slides sharp (2.8 Mbit/s for 720p), but not much more than
/// the source has.
fn video_kbps(width: u32, height: u32, source_kbps: Option<u64>) -> u64 {
    let by_size = u64::from(width) * u64::from(height) * 3 / 1000;
    let limit = source_kbps.map_or(u64::MAX, |kbps| kbps * 5 / 4);
    by_size.min(limit).clamp(300, 12_000)
}

/// Whether the new file will play as the source would. Their lengths are not
/// compared: what the source says about its own can be wrong (a part of a
/// longer recording, a download that stopped, subtitles that go on after the
/// end), so a shorter file may well be all there is.
fn check(
    ff: &Ffmpeg,
    source: &ProbeInfo,
    keep: Keep,
    out: &Path,
) -> Result<ProbeInfo, ConvertError> {
    fsutil::check_saved(out)?;
    let got = ff.probe(out)?;
    let Some(audio) = &got.audio else {
        return Err(ConvertError::Missing("sound"));
    };
    if source.video.is_some() && got.video.is_none() {
        return Err(ConvertError::Missing("picture"));
    }
    // Apple's player ignores a pause without packets and plays on, so from
    // there the sound is ahead of the picture. Encoding fills it with silence.
    if let (Some(packets_ms), Some(track_ms)) = (audio.packets_ms, audio.duration_ms)
        && keep.audio
        && packets_ms.abs_diff(track_ms) > 100
    {
        return Err(ConvertError::Gaps {
            packets_ms,
            track_ms,
        });
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_do_not_play_are_converted() {
        for file in ["call.mkv", "call.MKV", "a.b.avi", "voice.wma"] {
            assert!(is_needed(Path::new(file)), "{file}");
        }
        for file in [
            "call.mp4",
            "call.mov",
            "call.webm",
            "voice.m4a",
            "voice.mp3",
            "mkv",
            "call.mkv.mp4",
        ] {
            assert!(!is_needed(Path::new(file)), "{file}");
        }
    }

    #[test]
    fn a_second_header_means_another_size() {
        let (small, large) = ([0, 0, 0, 1, 0x67, 10], [0, 0, 0, 1, 0x67, 20, 0]);
        assert!(one_header(&[]));
        assert!(one_header(&small));
        assert!(one_header(&small.repeat(3)));
        assert!(!one_header(&[&small[..], &large].concat()));
        assert!(!one_header(&[&large[..], &large, &small].concat()));
        assert!(!one_header(&[&small[..], &small, &small[..5]].concat()));
    }

    #[test]
    fn bitrate_follows_the_picture_but_not_past_the_source() {
        assert_eq!(video_kbps(1280, 720, None), 2764);
        assert_eq!(video_kbps(1920, 1080, Some(50_000)), 6220);
        assert_eq!(video_kbps(1280, 720, Some(1000)), 1250);
        assert_eq!(video_kbps(160, 120, Some(20)), 300);
        assert_eq!(video_kbps(7680, 4320, None), 12_000);
    }
}
