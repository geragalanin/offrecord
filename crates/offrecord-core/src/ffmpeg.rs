//! Thin wrapper around the `ffmpeg` / `ffprobe` command-line tools.
//!
//! The macOS app and the Windows installer bring their own ffmpeg, next to
//! the app (`scripts/build-ffmpeg.sh`). It comes before any other on the
//! computer, so that a release always runs with the one it was tested with.
//! On Linux and in development it is the system's, found on `PATH`. GUI
//! apps on macOS do not inherit the shell `PATH`, so common Homebrew locations
//! are searched too; on Windows the folders where winget, Scoop and
//! Chocolatey put it, since an app started before the install still has the
//! old `PATH`.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};

use serde::Deserialize;

use crate::paths;

#[derive(Debug, thiserror::Error)]
pub enum FfmpegError {
    #[error("ffmpeg was not found (set OFFRECORD_FFMPEG or install ffmpeg)")]
    NotFound,
    #[error("failed to run {program}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("{program} failed: {stderr}")]
    Failed { program: String, stderr: String },
    #[error("could not parse ffprobe output: {0}")]
    Parse(String),
    #[error("{program} took longer than {secs} s")]
    TimedOut { program: String, secs: u64 },
}

impl FfmpegError {
    /// Whether ffmpeg stopped because the disk is full.
    pub fn disk_full(&self) -> bool {
        matches!(self, Self::Failed { stderr, .. } if stderr.contains("No space left on device"))
    }
}

pub type Result<T> = std::result::Result<T, FfmpegError>;

#[derive(Debug, Clone)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    encoders: HashSet<String>,
    /// The H.264 encoder that opened on this machine, found on first use.
    h264: Arc<OnceLock<Option<&'static str>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStream {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    /// How ffmpeg names the pixels, such as `yuv420p`.
    pub pix_fmt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStream {
    pub codec: String,
    pub channels: u32,
    /// Bits per second, when the container reports it.
    pub bit_rate: Option<u64>,
    pub duration_ms: Option<u64>,
    /// How long the packets last together: less than `duration_ms` when some
    /// are missing. Known for AAC in containers that count packets (MP4).
    pub packets_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProbeInfo {
    pub duration_ms: Option<u64>,
    /// The time of the first packet. Far from zero in a part that was cut out
    /// of a longer recording.
    pub start_ms: u64,
    pub video: Option<VideoStream>,
    pub audio: Option<AudioStream>,
}

/// Where to look for ffmpeg and ffprobe, apart from reading the environment
/// so that the order can be tested.
#[derive(Debug, Default)]
struct Places {
    /// The file the user names (`OFFRECORD_FFMPEG`, `OFFRECORD_FFPROBE`).
    chosen: Option<PathBuf>,
    /// The app data folder's `bin`, for one that the user puts there.
    app_data: PathBuf,
    /// Where this program is: releases for macOS and Windows have theirs here.
    beside_app: Option<PathBuf>,
    /// The folders on `PATH`.
    path: Vec<PathBuf>,
    /// Where package managers put it.
    packages: Vec<PathBuf>,
}

impl Places {
    fn read(env_var: &str) -> Self {
        Self {
            chosen: std::env::var_os(env_var).map(PathBuf::from),
            app_data: paths::bin_dir(),
            beside_app: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf)),
            path: std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
            packages: if cfg!(windows) {
                windows_package_dirs()
            } else {
                // Not /snap/bin: a snap's ffmpeg can't read hidden folders in
                // home (the staging folder) or the system's /tmp.
                ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
                    .map(PathBuf::from)
                    .into()
            },
        }
    }

    /// The first place that has the program.
    fn find(self, name: &str) -> Option<PathBuf> {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let dirs = [self.app_data]
            .into_iter()
            .chain(self.beside_app)
            .chain(self.path)
            .chain(self.packages);
        self.chosen
            .into_iter()
            .chain(dirs.map(|dir| dir.join(&file)))
            .find(|file| file.is_file())
    }
}

/// Where Windows package managers link the programs they install:
/// `winget install Gyan.FFmpeg`, `scoop install ffmpeg`, `choco install ffmpeg`.
fn windows_package_dirs() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(local) = var("LOCALAPPDATA") {
        out.push(local.join(r"Microsoft\WinGet\Links"));
    }
    if let Some(scoop) = var("SCOOP") {
        out.push(scoop.join("shims"));
    }
    if let Some(home) = var("USERPROFILE") {
        out.push(home.join(r"scoop\shims"));
    }
    if let Some(data) = var("ProgramData") {
        out.push(data.join(r"chocolatey\bin"));
    }
    out
}

/// A command for ffmpeg or ffprobe. On Windows it gets no console window:
/// the app has none, so each run would otherwise flash one on screen.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Options an encoder always gets, besides `-c:v <encoder>`.
pub fn encoder_options(encoder: &str) -> &'static [&'static str] {
    match encoder {
        // Apple's own software encoder steps in where the hardware can't: in
        // a virtual machine, or while other apps keep it busy. The ffmpeg
        // Offrecord brings has no other H.264 encoder to fall back to.
        "h264_videotoolbox" => &["-allow_sw", "1"],
        // High (by its number: this encoder knows no names). Windows' encoder
        // is asked for Baseline otherwise, which looks worse at the same size.
        "h264_mf" => &["-profile:v", "100"],
        _ => &[],
    }
}

impl Ffmpeg {
    /// Finds `ffmpeg` and `ffprobe` and reads the list of available encoders.
    pub fn locate() -> Result<Self> {
        let find = |name, env_var| {
            Places::read(env_var)
                .find(name)
                .ok_or(FfmpegError::NotFound)
        };
        Self::open(
            find("ffmpeg", "OFFRECORD_FFMPEG")?,
            find("ffprobe", "OFFRECORD_FFPROBE")?,
        )
    }

    fn open(ffmpeg: PathBuf, ffprobe: PathBuf) -> Result<Self> {
        let mut me = Self {
            ffmpeg,
            ffprobe,
            encoders: HashSet::new(),
            h264: Arc::default(),
        };
        let out = me.capture(&me.ffmpeg.clone(), ["-hide_banner", "-encoders"])?;
        me.encoders = parse_encoders(&out);
        Ok(me)
    }

    /// The ffmpeg that makes the files for the tests. The one Offrecord brings
    /// reads many formats and writes few, so to test with it,
    /// `OFFRECORD_TEST_FFMPEG` names the folder of a complete one.
    #[doc(hidden)]
    pub fn for_test_files(&self) -> Self {
        static COMPLETE: OnceLock<Option<Ffmpeg>> = OnceLock::new();
        COMPLETE
            .get_or_init(|| {
                let dir = PathBuf::from(std::env::var_os("OFFRECORD_TEST_FFMPEG")?);
                let file = |name| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                Some(Self::open(file("ffmpeg"), file("ffprobe")).expect("OFFRECORD_TEST_FFMPEG"))
            })
            .clone()
            .unwrap_or_else(|| self.clone())
    }

    /// The same ffmpeg as if it had no encoders.
    #[cfg(test)]
    pub fn without_encoders(mut self) -> Self {
        self.encoders.clear();
        self.h264 = Arc::default();
        self
    }

    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoders.contains(name)
    }

    /// Best H.264 encoder that works here (hardware first), if any.
    ///
    /// A listed encoder can still fail to open: ffmpeg lists `h264_mf` on
    /// Windows without Media Foundation (the N editions) too. Each candidate
    /// encodes a few test frames, once per `Ffmpeg`, and the first that
    /// succeeds wins. Use it with [`encoder_options`].
    pub fn h264_encoder(&self) -> Option<&'static str> {
        *self.h264.get_or_init(|| {
            ["h264_videotoolbox", "libx264", "libopenh264", "h264_mf"]
                .into_iter()
                .filter(|e| self.has_encoder(e))
                .find(|e| self.encodes_h264(e))
        })
    }

    fn encodes_h264(&self, encoder: &str) -> bool {
        let frames = "testsrc=size=320x180:rate=15:duration=0.2";
        let mut args = vec!["-f", "lavfi", "-i", frames, "-c:v", encoder];
        args.extend(encoder_options(encoder));
        args.extend(["-pix_fmt", "yuv420p", "-f", "null", "-"]);
        let ok = self.run(args).is_ok();
        if !ok {
            tracing::warn!(encoder, "H.264 encoder is listed but does not open");
        }
        ok
    }

    /// Runs ffmpeg with the given arguments (`-hide_banner -loglevel error -y` prepended).
    pub fn run<I, S>(&self, args: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = command(&self.ffmpeg);
        cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let output = cmd.output().map_err(|source| FfmpegError::Spawn {
            program: "ffmpeg".into(),
            source,
        })?;
        if !output.status.success() {
            return Err(FfmpegError::Failed {
                program: "ffmpeg".into(),
                stderr: tail(&String::from_utf8_lossy(&output.stderr), 2000),
            });
        }
        Ok(())
    }

    /// Like [`Ffmpeg::run`], but stops ffmpeg after `limit`: reading one
    /// frame should take a moment, but a video with few keyframes makes
    /// ffmpeg decode from far before the point it seeks to.
    pub fn run_within<I, S>(&self, args: I, limit: std::time::Duration) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut child = command(&self.ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| FfmpegError::Spawn {
                program: "ffmpeg".into(),
                source,
            })?;
        // Read stderr meanwhile: ffmpeg stops once the pipe is full (a
        // damaged stream prints an error per block it can't decode).
        let reader = child.stderr.take().map(|mut e| {
            std::thread::spawn(move || {
                use std::io::Read as _;
                let mut text = String::new();
                let _ = e.read_to_string(&mut text);
                text
            })
        });
        let stderr = move || reader.and_then(|r| r.join().ok()).unwrap_or_default();
        let started = std::time::Instant::now();
        let status = loop {
            let polled = child.try_wait().map_err(|source| FfmpegError::Spawn {
                program: "ffmpeg".into(),
                source,
            })?;
            if let Some(status) = polled {
                break status;
            }
            if started.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                drop(stderr());
                return Err(FfmpegError::TimedOut {
                    program: "ffmpeg".into(),
                    secs: limit.as_secs(),
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let stderr = stderr();
        if !status.success() {
            return Err(FfmpegError::Failed {
                program: "ffmpeg".into(),
                stderr: tail(&stderr, 2000),
            });
        }
        Ok(())
    }

    fn capture<I, S>(&self, program: &Path, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let name = program
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let output = command(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|source| FfmpegError::Spawn {
                program: name.clone(),
                source,
            })?;
        if !output.status.success() {
            return Err(FfmpegError::Failed {
                program: name,
                stderr: tail(&String::from_utf8_lossy(&output.stderr), 2000),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Reads duration and the first video/audio stream of a media file. The
    /// length is measured when the file doesn't tell it.
    pub fn probe(&self, file: &Path) -> Result<ProbeInfo> {
        let out = self.capture(
            &self.ffprobe,
            [
                OsStr::new("-v"),
                OsStr::new("error"),
                OsStr::new("-print_format"),
                OsStr::new("json"),
                OsStr::new("-show_format"),
                OsStr::new("-show_streams"),
                file.as_os_str(),
            ],
        )?;
        let (mut info, guessed) = parse_probe(&out)?;
        if (guessed || info.duration_ms.is_none())
            && let Some(ms) = self.measure(file, &info)
        {
            info.duration_ms = Some(ms);
            if let Some(audio) = info
                .audio
                .as_mut()
                .filter(|a| guessed && a.duration_ms.is_some())
            {
                audio.duration_ms = Some(ms);
            }
        }
        Ok(info)
    }

    /// How long the sound of a file goes on, by its packets. What the header
    /// says can be wrong (a download that stopped) or be the picture's length.
    pub(crate) fn sound_ms(&self, file: &Path) -> Option<u64> {
        let info = self.probe(file).ok()?;
        info.audio.as_ref()?;
        Some(self.measure(file, &info)?.saturating_sub(info.start_ms))
    }

    /// When the last packet of the sound (or the picture) ends. Reads the
    /// whole file but decodes nothing: well under a second for an hour of MP3.
    fn measure(&self, file: &Path, info: &ProbeInfo) -> Option<u64> {
        let stream = match info {
            ProbeInfo { audio: Some(_), .. } => "a:0",
            ProbeInfo { video: Some(_), .. } => "v:0",
            _ => return None,
        };
        let out = self
            .capture(
                &self.ffprobe,
                [
                    OsStr::new("-v"),
                    OsStr::new("error"),
                    OsStr::new("-select_streams"),
                    OsStr::new(stream),
                    OsStr::new("-show_entries"),
                    OsStr::new("packet=pts_time,duration_time"),
                    OsStr::new("-of"),
                    OsStr::new("csv=p=0"),
                    file.as_os_str(),
                ],
            )
            .inspect_err(|e| tracing::warn!(file = %file.display(), "length unknown: {e}"))
            .ok()?;
        last_packet_end(&out)
    }
}

/// Whether a file is shorter than what it was made from by more than codecs
/// and containers explain. ffmpeg takes a disk that went away for the end of
/// the recording and reports success.
pub(crate) fn is_cut_short(got_ms: Option<u64>, want_ms: u64) -> bool {
    got_ms.unwrap_or(0) + (want_ms / 100).max(1000) < want_ms
}

fn tail(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.len() <= max {
        return s.to_string();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &s[start..])
}

fn parse_encoders(out: &str) -> HashSet<String> {
    // Lines look like: " V....D libx264   libx264 H.264 / AVC ..."
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            let flags_ok =
                flags.len() == 6 && flags.chars().all(|c| c.is_ascii_alphabetic() || c == '.');
            let name_ok = name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            (flags_ok && name_ok).then(|| name.to_string())
        })
        .collect()
}

#[derive(Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}

#[derive(Deserialize)]
struct RawStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    channels: Option<u32>,
    profile: Option<String>,
    sample_rate: Option<String>,
    nb_frames: Option<String>,
    duration: Option<String>,
    bit_rate: Option<String>,
    disposition: Option<RawDisposition>,
}

#[derive(Deserialize)]
struct RawDisposition {
    #[serde(default)]
    attached_pic: u8,
}

impl RawStream {
    fn packets_ms(&self) -> Option<u64> {
        let samples = match (self.codec_name.as_deref()?, self.profile.as_deref()?) {
            ("aac", "LC") => 1024,
            ("aac", "HE-AAC" | "HE-AACv2") => 2048,
            _ => return None,
        };
        let packets: u64 = self.nb_frames.as_deref()?.parse().ok()?;
        let rate: u64 = self.sample_rate.as_deref()?.parse().ok()?;
        (packets * samples * 1000).checked_div(rate)
    }
}

/// Formats that are only a row of packets. When no header tells the length,
/// ffprobe guesses it from the size and the bitrate of the beginning without
/// saying so, and for speech, loud in one place and quiet in another, that can
/// be off by half.
const WITHOUT_LENGTH: &[&str] = &["mp3", "aac", "amr"];

#[derive(Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    duration: Option<String>,
    start_time: Option<String>,
}

fn secs_to_ms(s: &str) -> Option<u64> {
    let v: f64 = s.parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| (v * 1000.0).round() as u64)
}

/// The end of the last packet in lines of `start,length`, either of which may
/// be missing (`N/A`).
fn last_packet_end(packets: &str) -> Option<u64> {
    packets
        .lines()
        .filter_map(|line| {
            let mut times = line.split(',').map(secs_to_ms);
            Some(times.next()?? + times.next().flatten().unwrap_or(0))
        })
        .max()
}

/// What ffprobe says, and whether its length is a guess.
fn parse_probe(json: &str) -> Result<(ProbeInfo, bool)> {
    let raw: RawProbe =
        serde_json::from_str(json).map_err(|e| FfmpegError::Parse(e.to_string()))?;
    let format = raw.format.as_ref();
    let guessed = format
        .and_then(|f| f.format_name.as_deref())
        .is_some_and(|name| WITHOUT_LENGTH.contains(&name));
    let mut info = ProbeInfo {
        duration_ms: format
            .and_then(|f| f.duration.as_deref())
            .and_then(secs_to_ms),
        start_ms: format
            .and_then(|f| f.start_time.as_deref())
            .and_then(secs_to_ms)
            .unwrap_or(0),
        ..Default::default()
    };
    for s in raw.streams {
        match s.codec_type.as_deref() {
            // Cover art in audio files shows up as a one-frame video stream.
            Some("video") if s.disposition.as_ref().is_some_and(|d| d.attached_pic == 1) => {}
            Some("video") if info.video.is_none() => {
                info.video = Some(VideoStream {
                    codec: s.codec_name.unwrap_or_default(),
                    width: s.width.unwrap_or(0),
                    height: s.height.unwrap_or(0),
                    pix_fmt: s.pix_fmt,
                });
            }
            Some("audio") if info.audio.is_none() => {
                let duration_ms = s.duration.as_deref().and_then(secs_to_ms);
                let packets_ms = s.packets_ms();
                if info.duration_ms.is_none() {
                    info.duration_ms = duration_ms;
                }
                info.audio = Some(AudioStream {
                    codec: s.codec_name.unwrap_or_default(),
                    channels: s.channels.unwrap_or(0),
                    bit_rate: s.bit_rate.as_deref().and_then(|b| b.parse().ok()),
                    duration_ms,
                    packets_ms,
                });
            }
            _ => {}
        }
    }
    Ok((info, guessed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_choice_comes_first_then_the_one_that_came_with_the_app() {
        let tmp = tempfile::tempdir().unwrap();
        let program = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
        let dir = |name: &str| tmp.path().join(name);
        // In the order they are looked in; each has one.
        let names = ["chosen", "app data", "app", "path 1", "path 2", "packages"];
        for name in names {
            std::fs::create_dir(dir(name)).unwrap();
            std::fs::write(dir(name).join(&program), "").unwrap();
        }
        let found = || {
            Places {
                chosen: Some(dir("chosen").join(&program)),
                app_data: dir("app data"),
                beside_app: Some(dir("app")),
                path: vec![dir("path 1"), dir("path 2")],
                packages: vec![dir("packages")],
            }
            .find("ffmpeg")
        };
        for name in names {
            let file = dir(name).join(&program);
            assert_eq!(found().as_ref(), Some(&file));
            std::fs::remove_file(&file).unwrap();
        }
        assert_eq!(found(), None);
        // A folder with that name is not the program.
        std::fs::create_dir(dir("app").join(&program)).unwrap();
        assert_eq!(found(), None);
    }

    #[test]
    fn a_run_with_a_lot_of_error_output_does_not_stall() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let ff = ff.for_test_files();
        // `showinfo` logs every frame: about 180 KB, far more than a pipe holds.
        let r = ff.run_within(
            [
                "-v",
                "info",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=20:rate=25",
                "-vf",
                "showinfo",
                "-f",
                "null",
                "-",
            ],
            std::time::Duration::from_secs(20),
        );
        assert!(r.is_ok(), "{r:?}");
        let r = ff.run_within(
            ["-i", "/nonexistent.mp4"],
            std::time::Duration::from_secs(20),
        );
        assert!(
            matches!(r, Err(FfmpegError::Failed { ref stderr, .. }) if stderr.contains("nonexistent"))
        );
    }

    #[test]
    fn parses_encoder_list() {
        let out = "Encoders:\n V..... = Video\n ------\n V....D libx264              libx264 H.264\n A....D aac                  AAC (Advanced Audio Coding)\n A....D libopus              libopus Opus\n";
        let enc = parse_encoders(out);
        assert!(enc.contains("libx264"));
        assert!(enc.contains("aac"));
        assert!(enc.contains("libopus"));
        assert!(!enc.contains("="));
    }

    #[test]
    fn parses_probe_json() {
        let json = r#"{"streams":[
            {"codec_type":"video","codec_name":"h264","width":1280,"height":720},
            {"codec_type":"audio","codec_name":"aac","channels":2,"duration":"61.5","bit_rate":"96000",
             "profile":"LC","sample_rate":"48000","nb_frames":"2700"}],
            "format":{"duration":"61.523","start_time":"0.021"}}"#;
        let (p, guessed) = parse_probe(json).unwrap();
        assert!(!guessed);
        assert_eq!(p.duration_ms, Some(61_523));
        assert_eq!(p.start_ms, 21);
        assert_eq!(p.video.unwrap().width, 1280);
        let audio = p.audio.unwrap();
        assert_eq!(audio.channels, 2);
        assert_eq!(audio.bit_rate, Some(96_000));
        assert_eq!(audio.duration_ms, Some(61_500));
        assert_eq!(audio.packets_ms, Some(57_600), "some are missing");
    }

    #[test]
    fn cover_art_is_not_video() {
        let json = r#"{"streams":[
            {"codec_type":"audio","codec_name":"mp3","channels":2},
            {"codec_type":"video","codec_name":"mjpeg","width":600,"height":600,
             "disposition":{"default":0,"attached_pic":1}}],
            "format":{"duration":"10.0"}}"#;
        let (p, _) = parse_probe(json).unwrap();
        assert!(p.video.is_none());
        assert_eq!(p.audio.unwrap().codec, "mp3");
    }

    #[test]
    fn the_last_packet_tells_the_length() {
        assert_eq!(
            last_packet_end("0.000000,0.026122\n0.026122,0.026122\n"),
            Some(52)
        );
        // Pictures come out of order, and some files leave things out.
        assert_eq!(
            last_packet_end("0.0,0.04\n0.12,0.04\n0.08,N/A\nN/A,0.04\n"),
            Some(160)
        );
        assert_eq!(last_packet_end(""), None);
    }

    #[test]
    fn the_length_is_measured_where_ffprobe_only_guesses() {
        let Ok(ff) = Ffmpeg::locate() else {
            eprintln!("ffmpeg not found; skipping");
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        // 20 s of noise, which takes many bytes, then 40 s of a faint tone.
        let cases: [(&str, &str, &[&str]); 3] = [
            ("a.mp3", "libmp3lame", &["-q:a", "4", "-write_xing", "0"]),
            ("a.aac", "aac", &[]),
            ("a.webm", "libopus", &["-live", "1"]),
        ];
        for (name, codec, options) in cases {
            let complete = ff.for_test_files();
            if !complete.has_encoder(codec) {
                continue;
            }
            let file = tmp.path().join(name);
            let mut args: Vec<&str> = vec!["-f", "lavfi", "-i"];
            args.push("anoisesrc=d=20:a=0.5:r=44100");
            args.extend(["-f", "lavfi", "-i", "sine=f=200:d=40:r=44100"]);
            args.extend([
                "-filter_complex",
                "[1]volume=0.02[b];[0][b]concat=n=2:v=0:a=1",
            ]);
            args.extend(["-c:a", codec]);
            args.extend(options);
            let file_arg = file.display().to_string();
            args.push(&file_arg);
            complete.run(&args).unwrap();
            let ms = ff.probe(&file).unwrap().duration_ms.unwrap();
            assert!(ms.abs_diff(60_000) < 200, "{name}: {ms} ms");
        }
    }
}
