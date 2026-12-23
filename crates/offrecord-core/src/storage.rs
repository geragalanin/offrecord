//! Disk space: how much the library takes, and keeping only the audio of a
//! video meeting to save space.
//!
//! Keeping audio only extracts the video's sound into an `.m4a` file (copied
//! as is when it is AAC, so it takes seconds and loses nothing), checks that
//! it is complete, and points `meeting.json` at it. The transcript, notes,
//! separate tracks and thumbnail stay. The video file itself is handed back to
//! the caller, which moves it to the Trash.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::ffmpeg::{Ffmpeg, FfmpegError, is_cut_short};
use crate::fsutil;
use crate::index;
use crate::meeting::{MEETING_FILE, Media, MediaKind, Meeting, VideoRemoved};
use crate::time::Timestamp;

/// Bitrate used when the video's sound is not AAC and has to be re-encoded.
const REENCODE_KBPS: u64 = 96;

#[derive(Debug, thiserror::Error)]
pub enum AudioOnlyError {
    #[error("This meeting has no video.")]
    NoVideo,
    #[error("The video file is missing from the meeting folder.")]
    MissingVideo,
    #[error("The video has no sound to keep.")]
    NoAudio,
    #[error(
        "The extracted audio is shorter than the video ({got_ms} of {want_ms} ms), so the video was kept."
    )]
    TooShort { got_ms: u64, want_ms: u64 },
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What keeping audio only would change, before doing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Estimate {
    pub video_bytes: u64,
    /// Expected size of the audio file.
    pub audio_bytes: u64,
}

/// Result of keeping audio only.
#[derive(Debug, Clone)]
pub struct Converted {
    /// The video file, no longer used by the meeting.
    pub video_path: PathBuf,
    pub video_bytes: u64,
    /// New media file, relative to the meeting folder.
    pub audio_file: String,
    pub audio_bytes: u64,
}

fn video_of(dir: &Path) -> Result<(Meeting, PathBuf), AudioOnlyError> {
    let meeting = Meeting::load(dir)?;
    let file = meeting
        .media
        .as_ref()
        .filter(|m| m.kind == MediaKind::Video)
        .map(|m| m.file.clone())
        .ok_or(AudioOnlyError::NoVideo)?;
    let path = dir.join(file);
    if !path.is_file() {
        return Err(AudioOnlyError::MissingVideo);
    }
    Ok((meeting, path))
}

/// Estimates the sizes before keeping audio only.
pub fn estimate(ff: &Ffmpeg, dir: &Path) -> Result<Estimate, AudioOnlyError> {
    let (_, video) = video_of(dir)?;
    let video_bytes = fs::metadata(&video)?.len();
    let probe = ff.probe(&video)?;
    let audio = probe.audio.ok_or(AudioOnlyError::NoAudio)?;
    let duration_ms = audio.duration_ms.or(probe.duration_ms).unwrap_or(0);
    let kbps = match (audio.codec.as_str(), audio.bit_rate) {
        ("aac", Some(bits)) => bits.div_ceil(1000),
        _ => REENCODE_KBPS,
    };
    // kbit/s × ms ÷ 8 = bytes.
    let audio_bytes = (kbps * duration_ms / 8).min(video_bytes);
    Ok(Estimate {
        video_bytes,
        audio_bytes,
    })
}

/// A free `.m4a` name next to the video: `audio.m4a` for Offrecord
/// recordings (`video.mp4`), `<name>.m4a` for imported files.
fn audio_name(dir: &Path, video_file: &str) -> String {
    let stem = Path::new(video_file)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && *s != "video")
        .unwrap_or("audio");
    let mut name = format!("{stem}.m4a");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem} ({n}).m4a");
        n += 1;
    }
    name
}

/// Replaces the meeting's video with its audio. On success `meeting.json`
/// points at the new audio file and the video is no longer used; the caller
/// decides what to do with it (the app moves it to the Trash). On failure
/// nothing changes.
pub fn keep_audio_only(ff: &Ffmpeg, dir: &Path) -> Result<Converted, AudioOnlyError> {
    let (meeting, video) = video_of(dir)?;
    let probe = ff.probe(&video)?;
    let audio = probe.audio.clone().ok_or(AudioOnlyError::NoAudio)?;
    let want_ms = audio.duration_ms.or(probe.duration_ms);
    let video_file = meeting
        .media
        .as_ref()
        .map(|m| m.file.clone())
        .unwrap_or_default();
    let name = audio_name(dir, &video_file);
    let part = dir.join(format!(".{name}.part"));

    // Left by a run that was cut off; see `fsutil::check_not_empty`.
    let _ = fs::remove_file(&part);
    let mut args: Vec<OsString> = vec![
        "-i".into(),
        video.clone().into_os_string(),
        "-map".into(),
        "0:a:0".into(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    if audio.codec == "aac" {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            format!("{REENCODE_KBPS}k").into(),
        ]);
    }
    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        // The .part name has no extension ffmpeg understands.
        "-f".into(),
        "ipod".into(),
        part.clone().into_os_string(),
    ]);

    let checked = ff.run(&args).map_err(AudioOnlyError::from).and_then(|()| {
        let got_ms = ff.probe(&part)?.duration_ms.unwrap_or(0);
        match want_ms {
            Some(want_ms) if is_cut_short(Some(got_ms), want_ms) => {
                Err(AudioOnlyError::TooShort { got_ms, want_ms })
            }
            // The user may delete the video for good right after this.
            _ => Ok(fsutil::check_saved(&part)?),
        }
    });
    if let Err(e) = checked {
        let _ = fs::remove_file(&part);
        return Err(e);
    }

    let audio_path = dir.join(&name);
    fs::rename(&part, &audio_path)?;
    let video_bytes = fs::metadata(&video)?.len();
    let audio_bytes = fs::metadata(&audio_path)?.len();
    let saved = Meeting::update_or(dir, meeting, |m| {
        m.media = Some(Media {
            kind: MediaKind::Audio,
            file: name.clone(),
            width: None,
            height: None,
        });
        m.video_removed = Some(VideoRemoved {
            at: Timestamp::now(),
            file: video_file,
            bytes: video_bytes,
        });
    });
    if let Err(e) = saved {
        let _ = fs::remove_file(&audio_path);
        return Err(e.into());
    }
    Ok(Converted {
        video_path: video,
        video_bytes,
        audio_file: name,
        audio_bytes,
    })
}

/// A video that its meeting no longer uses and that is still in its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftVideo {
    #[serde(skip)]
    pub path: PathBuf,
    /// The meeting's id.
    pub id: String,
    pub bytes: u64,
}

/// Why there is no [`LeftVideo`] in a meeting's folder.
#[derive(Debug, thiserror::Error)]
pub enum NotLeft {
    /// Somebody deleted or moved it.
    #[error("it is no longer in the meeting's folder")]
    Gone,
    #[error("the meeting's audio is missing")]
    NoAudio,
    /// The meeting uses the video again, or another file has its name.
    #[error("the meeting or the video has changed")]
    Changed,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// The video that keeping audio only left in the meeting's folder because the
/// Trash didn't take it.
///
/// It may be deleted for good, so this trusts `meeting.json` only as far as the
/// disk agrees: the name is a plain one of a file in this folder (not a link),
/// the file is the size the video had, and the meeting has its audio in
/// another file. Without the audio the video is all that is left of the call.
pub fn left_video(dir: &Path, meeting: &Meeting) -> Result<LeftVideo, NotLeft> {
    let removed = meeting.video_removed.as_ref().ok_or(NotLeft::Changed)?;
    let mut parts = Path::new(&removed.file).components();
    let (Some(Component::Normal(name)), None) = (parts.next(), parts.next()) else {
        return Err(NotLeft::Changed);
    };
    let path = dir.join(name);
    let found = path.symlink_metadata().map_err(|e| match e.kind() {
        // With the meeting: a network disk may have gone away with both.
        io::ErrorKind::NotFound if dir.join(MEETING_FILE).is_file() => NotLeft::Gone,
        _ => NotLeft::Io(e),
    })?;
    if !found.is_file() || found.len() != removed.bytes {
        return Err(NotLeft::Changed);
    }
    let media = meeting.media.as_ref().ok_or(NotLeft::NoAudio)?;
    if media.kind != MediaKind::Audio {
        return Err(NotLeft::Changed);
    }
    let audio = dir.join(&media.file);
    if !fs::metadata(&audio).is_ok_and(|f| f.is_file() && f.len() > 0) {
        return Err(NotLeft::NoAudio);
    }
    // Not by name: most disks don't tell `Call.mp4` from `call.mp4`.
    if audio.canonicalize()? == path.canonicalize()? {
        return Err(NotLeft::Changed);
    }
    Ok(LeftVideo {
        path,
        id: meeting.id.clone(),
        bytes: found.len(),
    })
}

/// Deletes a meeting's folder for good. `meeting.json` goes last: after an
/// error the meeting is still in the library, and the user can try again.
pub fn delete_permanently(dir: &Path) -> io::Result<()> {
    // Its files are in another place, perhaps for a reason, and deleting only
    // the link would leave them there after the app said they are gone.
    if dir.symlink_metadata()?.is_symlink() {
        return Err(io::Error::other(
            "its folder is a link to another folder, which you have to delete yourself",
        ));
    }
    let delete = |entry: &fs::DirEntry| {
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())
        } else {
            fs::remove_file(entry.path())
        }
    };
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == MEETING_FILE {
            continue;
        }
        match delete(&entry) {
            // On network and exFAT disks macOS keeps a file's attributes in
            // `._name` next to it, and deletes them together with `name` (not
            // the other way round, so `meeting.json` is safe here).
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    match fs::remove_dir_all(dir) {
        Err(e) if only_folder_left(dir) => {
            tracing::warn!(dir = %dir.display(), "a deleted meeting's folder stays: {e}");
            Ok(())
        }
        result => result,
    }
}

/// The meeting in `dir` is deleted, but its folder isn't. When the folder can't
/// be seen either, a network disk may have gone away with the meeting on it.
fn only_folder_left(dir: &Path) -> bool {
    dir.is_dir() && matches!(dir.join(MEETING_FILE).try_exists(), Ok(false))
}

/// Total size of the files under `path`.
pub fn dir_size(path: &Path) -> u64 {
    entries(path).map(|e| entry_size(&e)).sum()
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn entry_size(e: &fs::DirEntry) -> u64 {
    match e.file_type() {
        Ok(t) if t.is_dir() => dir_size(&e.path()),
        Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
        _ => 0,
    }
}

/// How much space one meeting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MeetingSize {
    /// The files in the meeting's folder.
    pub total_bytes: u64,
    /// The video's part of it, 0 without a video. A video that the meeting no
    /// longer uses (see [`left_video`]) counts too.
    pub video_bytes: u64,
}

/// Space used by the meeting in `dir`.
pub fn meeting_size(dir: &Path, meeting: &Meeting) -> MeetingSize {
    let video_bytes = meeting
        .media
        .as_ref()
        .filter(|m| m.kind == MediaKind::Video)
        .and_then(|m| fs::metadata(dir.join(&m.file)).ok())
        .map(|f| f.len())
        .or_else(|| left_video(dir, meeting).ok().map(|v| v.bytes))
        .unwrap_or(0);
    // A dot starts the names of temporary files: sound prepared for
    // transcription (`.work`), a file being written. They go away by themselves.
    let total_bytes = entries(dir)
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .map(|e| entry_size(&e))
        .sum();
    MeetingSize {
        total_bytes,
        video_bytes,
    }
}

/// A meeting whose video could be removed.
#[derive(Debug, Clone)]
pub struct VideoMeeting {
    pub dir: PathBuf,
    pub id: String,
    /// When the video came into the library: when the meeting started, or
    /// when it was imported if that was later. Its age counts from here, so
    /// a call from last year imported today keeps its video as long as one
    /// recorded today.
    pub since: Timestamp,
    pub video_bytes: u64,
}

/// How much space the library uses.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LibraryUsage {
    pub total_bytes: u64,
    pub meetings: usize,
    /// Space taken by video files, `left_videos` among them.
    pub video_bytes: u64,
    pub video_meetings: usize,
    /// Videos that keeping audio only could not move to the Trash.
    pub left_videos: Vec<LeftVideo>,
}

/// The meeting's video that is still in use, for [`video_meetings`].
fn video_meeting(dir: &Path, m: &Meeting) -> Option<VideoMeeting> {
    let media = m.media.as_ref().filter(|x| x.kind == MediaKind::Video)?;
    let video_bytes = fs::metadata(dir.join(&media.file)).ok()?.len();
    Some(VideoMeeting {
        id: m.id.clone(),
        since: m
            .import
            .as_ref()
            .map_or(m.started_at, |i| i.imported_at.max(m.started_at)),
        video_bytes,
        dir: dir.to_path_buf(),
    })
}

/// Meetings that still have their video, oldest first.
pub fn video_meetings(library: &Path) -> Vec<VideoMeeting> {
    let mut out: Vec<VideoMeeting> = index::scan_library(library)
        .into_iter()
        .filter_map(|dir| video_meeting(&dir, &Meeting::load(&dir).ok()?))
        .collect();
    out.sort_by_key(|v| v.since);
    out
}

/// Space used by the whole library and by its videos.
pub fn library_usage(library: &Path) -> LibraryUsage {
    let dirs = index::scan_library(library);
    let mut usage = LibraryUsage {
        total_bytes: dir_size(library),
        meetings: dirs.len(),
        ..LibraryUsage::default()
    };
    for dir in dirs {
        let Ok(meeting) = Meeting::load(&dir) else {
            continue;
        };
        if let Some(video) = video_meeting(&dir, &meeting) {
            usage.video_bytes += video.video_bytes;
            usage.video_meetings += 1;
        } else if let Ok(video) = left_video(&dir, &meeting) {
            usage.video_bytes += video.bytes;
            usage.video_meetings += 1;
            usage.left_videos.push(video);
        }
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::meeting_folder_path;
    use crate::meeting::{ImportInfo, Source};

    #[test]
    fn audio_names_do_not_clobber() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(audio_name(dir.path(), "video.mp4"), "audio.m4a");
        assert_eq!(
            audio_name(dir.path(), "Customer call.mov"),
            "Customer call.m4a"
        );
        fs::write(dir.path().join("audio.m4a"), b"x").unwrap();
        assert_eq!(audio_name(dir.path(), "video.webm"), "audio (2).m4a");
    }

    #[test]
    fn deletes_a_meeting_with_all_it_holds() {
        let library = tempfile::tempdir().unwrap();
        let dir = library.path().join("2026/call");
        fs::create_dir_all(dir.join("notes")).unwrap();
        for file in [MEETING_FILE, "video.mp4", "notes/email.md"] {
            fs::write(dir.join(file), "x").unwrap();
        }
        delete_permanently(&dir).unwrap();
        assert!(!dir.exists());
        assert!(library.path().join("2026").is_dir());
        assert!(delete_permanently(&dir).is_err());
    }

    /// Folders without write permission stand for files that can't be deleted.
    /// Root could, so there is nothing to see then.
    #[cfg(unix)]
    #[test]
    fn a_meeting_that_can_not_be_deleted_whole_stays_in_the_library() {
        use std::os::unix::fs::PermissionsExt;
        let allow = |dir: &Path, mode| {
            fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
        };
        let library = tempfile::tempdir().unwrap();
        // The disk lists files in an order of its own. With several names,
        // `meeting.json` comes before one of them, where it must not go first.
        for name in ["notes", "assets", "tracks", "raw", "a", "z"] {
            let dir = library.path().join("2026").join(name);
            let locked = dir.join(name);
            fs::create_dir_all(&locked).unwrap();
            fs::write(dir.join(MEETING_FILE), "x").unwrap();
            fs::write(locked.join("file"), "x").unwrap();
            allow(&locked, 0o500);
            let deleted = delete_permanently(&dir);
            if deleted.is_ok() {
                return;
            }
            assert!(dir.join(MEETING_FILE).is_file(), "{name}");
            allow(&locked, 0o700);
            delete_permanently(&dir).unwrap();
            assert!(!dir.exists());
        }

        // Only the folder itself stays: the meeting is gone all the same.
        let year = library.path().join("2025");
        let dir = year.join("call");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MEETING_FILE), "x").unwrap();
        allow(&year, 0o500);
        let deleted = delete_permanently(&dir);
        allow(&year, 0o700);
        deleted.unwrap();
        assert!(!dir.join(MEETING_FILE).exists());
    }

    #[test]
    fn a_folder_that_went_away_does_not_pass_for_a_deleted_meeting() {
        let library = tempfile::tempdir().unwrap();
        let dir = library.path().join("2026/call");
        assert!(!only_folder_left(&dir), "the disk is gone");
        fs::create_dir_all(&dir).unwrap();
        assert!(only_folder_left(&dir));
        fs::write(dir.join(MEETING_FILE), "x").unwrap();
        assert!(!only_folder_left(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn never_deletes_what_a_linked_folder_leads_to() {
        let library = tempfile::tempdir().unwrap();
        let elsewhere = library.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        for file in [MEETING_FILE, "video.mp4"] {
            fs::write(elsewhere.join(file), "x").unwrap();
        }
        let link = library.path().join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(delete_permanently(&link).is_err());
        assert!(link.is_symlink());
        assert!(elsewhere.join("video.mp4").is_file());
        assert!(elsewhere.join(MEETING_FILE).is_file());
    }

    #[test]
    fn sizes_add_up() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/one"), [0u8; 10]).unwrap();
        fs::write(dir.path().join("a/b/two"), [0u8; 5]).unwrap();
        assert_eq!(dir_size(dir.path()), 15);
        assert_eq!(dir_size(&dir.path().join("missing")), 0);
    }

    #[test]
    fn a_meeting_takes_its_whole_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("tracks")).unwrap();
        fs::write(dir.path().join("video.mp4"), [0u8; 100]).unwrap();
        fs::write(dir.path().join("tracks/mic.opus"), [0u8; 20]).unwrap();
        // Left out: what a running job keeps there.
        fs::create_dir_all(dir.path().join(".work")).unwrap();
        fs::write(dir.path().join(".work/upload.opus"), [0u8; 50]).unwrap();
        fs::write(dir.path().join(".audio.m4a.part"), [0u8; 7]).unwrap();
        let mut m = Meeting::new("M", Source::Recorded, Timestamp::now());
        let media = |kind, file: &str| {
            Some(Media {
                kind,
                file: file.into(),
                width: None,
                height: None,
            })
        };
        let size = |m: &Meeting| {
            let s = meeting_size(dir.path(), m);
            (s.total_bytes, s.video_bytes)
        };

        m.media = media(MediaKind::Video, "video.mp4");
        assert_eq!(size(&m), (120, 100));
        // Audio is not a video, and neither is a video that is gone.
        m.media = media(MediaKind::Audio, "tracks/mic.opus");
        assert_eq!(size(&m), (120, 0));
        m.media = media(MediaKind::Video, "missing.mp4");
        assert_eq!(size(&m), (120, 0));
        m.media = None;
        assert_eq!(size(&m), (120, 0));
    }

    /// A meeting whose video of ten bytes the Trash didn't take.
    fn with_left_video(dir: &Path) -> Meeting {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("video.mp4"), [0u8; 10]).unwrap();
        fs::write(dir.join("audio.m4a"), [0u8; 3]).unwrap();
        let mut m = Meeting::new("M", Source::Recorded, Timestamp::now());
        m.media = Some(Media {
            kind: MediaKind::Audio,
            file: "audio.m4a".into(),
            width: None,
            height: None,
        });
        m.video_removed = Some(VideoRemoved {
            at: Timestamp::now(),
            file: "video.mp4".into(),
            bytes: 10,
        });
        m
    }

    #[test]
    fn finds_the_video_that_the_trash_did_not_take() {
        let lib = tempfile::tempdir().unwrap();
        let dir = lib.path().join("2026/call");
        let m = with_left_video(&dir);
        m.save(&dir).unwrap();
        let left = left_video(&dir, &m).unwrap();
        assert_eq!(left.path, dir.join("video.mp4"));
        assert_eq!((&left.id, left.bytes), (&m.id, 10));
        assert_eq!(meeting_size(&dir, &m).video_bytes, 10);

        let usage = library_usage(lib.path());
        assert_eq!(usage.left_videos, [left]);
        assert_eq!((usage.video_meetings, usage.video_bytes), (1, 10));
        // Its audio is kept already.
        assert!(video_meetings(lib.path()).is_empty());

        fs::remove_file(dir.join("video.mp4")).unwrap();
        assert!(matches!(left_video(&dir, &m), Err(NotLeft::Gone)));
        let usage = library_usage(lib.path());
        assert!(usage.left_videos.is_empty());
        assert_eq!((usage.video_meetings, usage.video_bytes), (0, 0));

        // The whole disk went away: nobody knows about the video.
        fs::remove_file(dir.join(MEETING_FILE)).unwrap();
        assert!(matches!(left_video(&dir, &m), Err(NotLeft::Io(_))));
    }

    #[test]
    fn takes_no_other_file_for_the_left_video() {
        let lib = tempfile::tempdir().unwrap();
        let dir = lib.path().join("call");
        let good = with_left_video(&dir);
        fs::create_dir_all(dir.join("tracks")).unwrap();
        for file in ["tracks/mic.opus", "../outside.mp4"] {
            fs::write(dir.join(file), [0u8; 10]).unwrap();
        }
        let named = |file: &str| {
            let mut m = good.clone();
            m.video_removed.as_mut().unwrap().file = file.into();
            left_video(&dir, &m)
        };
        assert!(named("video.mp4").is_ok());
        let outside = lib.path().join("outside.mp4");
        for file in [
            "",
            ".",
            "..",
            "tracks",
            "tracks/mic.opus",
            "../outside.mp4",
            "../call/video.mp4",
            outside.to_str().unwrap(),
            "missing.mp4",
        ] {
            assert!(named(file).is_err(), "{file}");
        }

        // Another file took the name since.
        fs::write(dir.join("video.mp4"), [0u8; 11]).unwrap();
        assert!(matches!(left_video(&dir, &good), Err(NotLeft::Changed)));
    }

    #[test]
    fn a_video_that_is_all_there_is_stays() {
        let lib = tempfile::tempdir().unwrap();
        let dir = lib.path().join("call");
        let good = with_left_video(&dir);
        let with_media = |kind, file: &str| {
            let mut m = good.clone();
            m.media = Some(Media {
                kind,
                file: file.into(),
                width: None,
                height: None,
            });
            left_video(&dir, &m)
        };
        assert!(with_media(MediaKind::Audio, "audio.m4a").is_ok());
        assert!(with_media(MediaKind::Audio, "video.mp4").is_err());
        assert!(with_media(MediaKind::Audio, "./video.mp4").is_err());
        // The same file on a disk that doesn't tell the case, none on others.
        assert!(with_media(MediaKind::Audio, "VIDEO.mp4").is_err());
        assert!(with_media(MediaKind::Video, "audio.m4a").is_err());

        let no_audio = |m: &Meeting| matches!(left_video(&dir, m), Err(NotLeft::NoAudio));
        fs::write(dir.join("audio.m4a"), "").unwrap();
        assert!(no_audio(&good), "the audio is empty");
        fs::remove_file(dir.join("audio.m4a")).unwrap();
        assert!(no_audio(&good), "the audio is gone");
        let mut bare = good.clone();
        bare.media = None;
        assert!(no_audio(&bare));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_the_left_video() {
        let lib = tempfile::tempdir().unwrap();
        let dir = lib.path().join("call");
        let m = with_left_video(&dir);
        let elsewhere = lib.path().join("elsewhere.mp4");
        fs::rename(dir.join("video.mp4"), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("video.mp4")).unwrap();
        assert!(matches!(left_video(&dir, &m), Err(NotLeft::Changed)));
    }

    #[test]
    fn an_old_call_imported_today_is_new_to_the_library() {
        let lib = tempfile::tempdir().unwrap();
        let now = Timestamp::now();
        let days = |n: i64| now - jiff::SignedDuration::from_hours(24 * n);
        let add = |m: &Meeting| {
            let dir = meeting_folder_path(lib.path(), m.started_at, &m.title);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("video.mp4"), [0u8; 10]).unwrap();
            let mut m = m.clone();
            m.media = Some(Media {
                kind: MediaKind::Video,
                file: "video.mp4".into(),
                width: None,
                height: None,
            });
            m.save(&dir).unwrap();
        };
        let recorded = Meeting::new("Recorded", Source::Recorded, days(40));
        let mut imported = Meeting::new("Imported", Source::Imported, days(800));
        imported.import = Some(ImportInfo {
            original_path: "/tmp/call.mp4".into(),
            imported_at: now,
            mode: "copy".into(),
        });
        // An import from before `import` was written is as old as its date.
        let bare = Meeting::new("Bare", Source::Imported, days(60));
        for m in [&recorded, &imported, &bare] {
            add(m);
        }
        let found: Vec<_> = video_meetings(lib.path())
            .into_iter()
            .map(|v| (v.id, v.since))
            .collect();
        assert_eq!(
            found,
            [
                (bare.id, days(60)),
                (recorded.id, days(40)),
                (imported.id, now),
            ]
        );
    }
}
