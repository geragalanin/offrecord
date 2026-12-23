//! Every format the import offers, through all the app does with a recording.
//!
//! This guards the list of formats that Offrecord's own ffmpeg is built with
//! (`scripts/build-ffmpeg.sh`). That one can't write most of them, so
//! `OFFRECORD_TEST_FFMPEG` names the folder of a complete ffmpeg that makes
//! the files (docs/development.md). Without it, one ffmpeg does both, and what
//! it can't make is left out.

use std::path::Path;
use std::process::Command;

use offrecord_core::audio::{loudness_envelope, prepare_upload};
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::import::{ImportMode, MEDIA_EXTENSIONS, import_file};
use offrecord_core::meeting::{MediaKind, Meeting};

#[cfg(unix)]
mod common;

const H264: [&str; 4] = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];

/// Three seconds of a tone, with a picture unless the arguments drop it.
fn make(ff: &Ffmpeg, file: &Path, args: &[&str]) -> bool {
    let picture = "testsrc2=size=352x288:rate=15:duration=3";
    let inputs = ["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i"];
    let tone = ["sine=frequency=300:duration=3"];
    let file = [file.to_str().unwrap()];
    let made = ff
        .for_test_files()
        .run([&inputs[..], &tone, args, &file].concat());
    if let Err(e) = &made {
        // The complete one has to be complete.
        assert!(std::env::var_os("OFFRECORD_TEST_FFMPEG").is_none(), "{e}");
        eprintln!("{} is left out: {e}", file[0]);
    }
    made.is_ok()
}

fn goes_through(name: &str, args: &[&str]) {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let ext = name.rsplit('.').next().unwrap();
    assert!(MEDIA_EXTENSIONS.contains(&ext), "{name}");
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join(name);
    if !make(&ff, &src, args) {
        return;
    }
    let dir = import_file(&ff, &tmp.path().join("lib"), &src, ImportMode::Copy, None)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let meeting = Meeting::load(&dir).unwrap();
    let ms = meeting.duration_ms.unwrap();
    assert!((2800..3400).contains(&ms), "{name}: {ms} ms");
    let media = meeting.media.unwrap();
    let file = dir.join(&media.file);
    let video = !args.contains(&"-vn");
    assert_eq!(media.kind == MediaKind::Video, video, "{name}");
    assert_eq!(meeting.thumbnail.is_some(), video, "{name}: a picture");
    if ["mkv", "avi", "wma"].contains(&ext) {
        let converted = if video { "mp4" } else { "m4a" };
        assert_eq!(file.extension().unwrap(), converted, "{name}");
    }
    if ext == "avi" {
        // Always encoded again. Baseline looks worse at the same size.
        let profile = Command::new(&ff.ffprobe)
            .args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"])
            .args(["-show_entries", "stream=profile"])
            .arg(&file)
            .output()
            .unwrap();
        let profile = String::from_utf8_lossy(&profile.stdout).trim().to_string();
        assert!(["Main", "High"].contains(&&*profile), "{name}: {profile}");
    }

    let loud = loudness_envelope(&ff, &file).unwrap();
    assert!(loud.iter().any(|l| *l > 0.02), "{name}: the tone is heard");
    let upload = prepare_upload(&ff, &file, tmp.path(), "upload", 24).unwrap();
    let ms = ff.probe(&upload).unwrap().duration_ms.unwrap();
    assert!((2800..3400).contains(&ms), "{name}: {ms} ms to transcribe");
}

#[test]
fn sound_files() {
    let phone = ["-vn", "-ar", "8000", "-ac", "1", "-c:a"];
    let cases: [(&str, &[&str]); 11] = [
        ("a.mp3", &["-c:a", "libmp3lame"]),
        ("a.m4a", &["-c:a", "aac"]),
        ("lossless.m4a", &["-c:a", "alac"]),
        ("a.aac", &["-c:a", "aac"]),
        ("a.wav", &["-c:a", "pcm_s16le"]),
        ("deep.wav", &["-c:a", "pcm_s24le"]),
        ("a.ogg", &["-c:a", "libvorbis"]),
        ("a.opus", &["-c:a", "libopus"]),
        ("a.oga", &["-c:a", "flac"]),
        ("a.flac", &["-c:a", "flac"]),
        ("a.wma", &["-c:a", "wmav2"]),
    ];
    for (name, args) in cases {
        goes_through(name, &[&["-vn"], args].concat());
    }
    goes_through("a.amr", &[&phone[..], &["libopencore_amrnb"]].concat());
}

#[test]
fn videos_that_play() {
    goes_through("a.mp4", &[&H264[..], &["-c:a", "aac"]].concat());
    goes_through("a.m4v", &[&H264[..], &["-c:a", "aac"]].concat());
    goes_through("a.mov", &[&H264[..], &["-c:a", "pcm_s16le"]].concat());
    goes_through("phone.3gp", &["-c:v", "h263", "-c:a", "aac"]);
    goes_through("a.webm", &["-c:v", "libvpx", "-c:a", "libopus"]);
    let vp9 = ["-c:v", "libvpx-vp9", "-deadline", "realtime"];
    goes_through("vp9.webm", &[&vp9[..], &["-c:a", "libopus"]].concat());
}

#[test]
fn videos_that_are_converted() {
    let Some(ff) = Ffmpeg::locate()
        .ok()
        .filter(|ff| ff.h264_encoder().is_some())
    else {
        // The one that ships has to have an encoder that works.
        assert!(std::env::var_os("OFFRECORD_TEST_FFMPEG").is_none());
        eprintln!("no ffmpeg with an H.264 encoder; skipping");
        return;
    };
    goes_through("a.mkv", &[&H264[..], &["-c:a", "aac"]].concat());
    goes_through("flac.mkv", &[&H264[..], &["-c:a", "flac"]].concat());
    let hevc = ["-c:v", "libx265", "-pix_fmt", "yuv420p"];
    goes_through("hevc.mkv", &[&hevc[..], &["-c:a", "aac"]].concat());
    // Not every ffmpeg has the same AV1 encoder.
    let av1 = ["libsvtav1", "libaom-av1"];
    if let Some(av1) = av1.iter().find(|e| ff.for_test_files().has_encoder(e)) {
        let args = ["-c:v", av1, "-pix_fmt", "yuv420p", "-c:a", "libopus"];
        goes_through("av1.mkv", &args);
    } else {
        assert!(std::env::var_os("OFFRECORD_TEST_FFMPEG").is_none(), "AV1");
    }
    goes_through("a.avi", &["-c:v", "mpeg4", "-c:a", "libmp3lame"]);
    goes_through("camera.avi", &["-c:v", "mjpeg", "-c:a", "pcm_s16le"]);
}

/// The converted file never reached the library's disk: the original is used.
#[cfg(unix)]
#[test]
fn a_conversion_the_disk_refused_is_not_used() {
    let Ok(ff) = Ffmpeg::locate() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("call.mkv");
    if !make(&ff, &src, &["-vn", "-c:a", "aac"]) {
        return;
    }
    let on_webdav = common::refusing(&ff, tmp.path(), "call.m4a");
    let lib = tmp.path().join("lib");
    let dir = import_file(&on_webdav, &lib, &src, ImportMode::Move, None).unwrap();
    assert_eq!(Meeting::load(&dir).unwrap().media.unwrap().file, "call.mkv");
    assert!(!dir.join("call.m4a").exists());
}
