//! What the tests with a real ffmpeg share.
// Each test file is a program of its own and doesn't need all of it.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use offrecord_core::ffmpeg::Ffmpeg;

/// ffmpeg and ffprobe as they are on a WebDAV disk whose server refuses to
/// take a file with `refused` in its path. ffmpeg reports success and the
/// file is empty, but macOS still has all of it and shows that to ffprobe.
/// `dir` is for the scripts and for what they remember.
pub fn refusing(ff: &Ffmpeg, dir: &Path, refused: &str) -> Ffmpeg {
    let kept = dir.join("kept");
    std::fs::create_dir_all(&kept).unwrap();
    let last = "for last; do :; done";
    let kept = format!("'{}'/\"$(basename \"$last\")\"", kept.display());
    let mut out = ff.clone();
    out.ffmpeg = script(
        &dir.join("ffmpeg.sh"),
        &format!(
            "{last}\n'{}' \"$@\" || exit $?\ncase \"$last\" in *'{refused}'*)\n  \
             cp \"$last\" {kept} && : > \"$last\";;\nesac",
            ff.ffmpeg.display()
        ),
    );
    out.ffprobe = script(
        &dir.join("ffprobe.sh"),
        &format!(
            "{last}\nif [ ! -s \"$last\" ] && [ -e {kept} ]; then\n  \
             for a; do shift; [ \"$a\" = \"$last\" ] && a={kept}; set -- \"$@\" \"$a\"; done\n\
             fi\nexec '{}' \"$@\"",
            ff.ffprobe.display()
        ),
    );
    out
}

/// ffmpeg that stops after half a second of a file with `cut` in its path and
/// reports success, as it does when it can't read on.
pub fn stopping(ff: &Ffmpeg, dir: &Path, cut: &str) -> Ffmpeg {
    let mut out = ff.clone();
    out.ffmpeg = script(
        &dir.join("ffmpeg.sh"),
        &format!(
            "for last; do :; done\ncase \"$last\" in *'{cut}'*)\n  \
             for a; do shift; [ \"$a\" = \"$last\" ] && set -- \"$@\" -t 0.5; set -- \"$@\" \"$a\"; done;;\n\
             esac\nexec '{}' \"$@\"",
            ff.ffmpeg.display()
        ),
    );
    out
}

fn script(path: &Path, text: &str) -> std::path::PathBuf {
    std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Linux doesn't run a file that is open for writing, and a program that
    // another test starts right now holds it open for a moment.
    while let Err(e) = Command::new(path).arg("-version").output() {
        assert_eq!(e.kind(), std::io::ErrorKind::ExecutableFileBusy, "{e}");
        std::thread::yield_now();
    }
    path.to_path_buf()
}
