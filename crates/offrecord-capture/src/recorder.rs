//! Writes a native recording into the staging format used by the browser
//! extension, so finalization, transcription and notes work unchanged.
//!
//! Capture sources push timestamped mono [`Block`]s; a mixer thread lines them
//! up as stereo (left = microphone, right = call app) and pipes raw PCM into
//! ffmpeg, which encodes Opus in a streaming WebM; a reader thread appends
//! ffmpeg's output to `segment-000.webm` through [`SessionWriter`], committing
//! progress after every write. If the app dies mid-call, the session is left
//! unfinished and is finalized as interrupted, like a lost extension
//! connection.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use offrecord_core::protocol::{ClientMessage, StartInfo};
use offrecord_core::staging::SessionWriter;
use serde::Serialize;

use crate::mixer::{Block, Mixer, RATE};

/// Refuse to start (and stop) below this much free space.
pub const MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
/// Differences up to this are treated as timing jitter between devices.
const TOLERANCE_MS: u64 = 20;
/// How far behind real time the mixer writes, so late blocks still fit.
const LATENCY_MS: u64 = 300;
const DRAIN_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("could not start ffmpeg: {0}")]
    Ffmpeg(io::Error),
    #[error("less than 500 MB of free disk space left")]
    LowDiskSpace,
    #[error("recording failed: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Session(String),
}

/// Host time in nanoseconds, the clock capture blocks are stamped with.
pub trait Clock: Send + Sync {
    fn now_ns(&self) -> u64;
}

/// A monotonic clock for tests and platforms without a host clock.
#[derive(Debug)]
pub struct InstantClock(Instant);

impl Default for InstantClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for InstantClock {
    fn now_ns(&self) -> u64 {
        self.0.elapsed().as_nanos() as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Opus,
    Aac,
}

impl AudioCodec {
    /// Opus when ffmpeg has libopus, AAC otherwise.
    pub fn pick(ff: &offrecord_core::ffmpeg::Ffmpeg) -> Self {
        if ff.has_encoder("libopus") {
            Self::Opus
        } else {
            Self::Aac
        }
    }

    /// Recorder MIME type stored in `session.json` (decides the segment file
    /// extension; ffmpeg reads either by content).
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Opus => "audio/webm;codecs=opus",
            Self::Aac => "audio/x-matroska;codecs=aac",
        }
    }

    fn args(self) -> &'static [&'static str] {
        // Two voices on two channels: keep the bitrate high enough that the
        // encoder never merges the channels.
        match self {
            Self::Opus => &["-c:a", "libopus", "-b:a", "96k"],
            Self::Aac => &["-c:a", "aac", "-b:a", "128k"],
        }
    }

    fn audio_codec_name(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }
}

/// The latest video frame (NV12, `width`×`height`), shared between the
/// capture and the writer thread, which repeats it at a constant frame rate.
#[derive(Clone)]
pub struct FrameSlot {
    frame: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
    len: usize,
}

impl FrameSlot {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            frame: Arc::default(),
            len: nv12_len(width, height),
        }
    }

    /// Replaces the frame; frames of the wrong size are ignored.
    pub fn put(&self, frame: Vec<u8>) {
        if frame.len() == self.len {
            *self.frame.lock().expect("frame lock") = Some(Arc::new(frame));
        }
    }

    fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.frame.lock().expect("frame lock").clone()
    }
}

fn nv12_len(width: u32, height: u32) -> usize {
    (width as usize * height as usize) * 3 / 2
}

/// Video of the call window, written next to the audio.
pub struct VideoInput {
    /// Even dimensions of every frame.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// ffmpeg H.264 encoder (`h264_videotoolbox`, `libx264`...).
    pub encoder: String,
    pub frames: FrameSlot,
}

impl VideoInput {
    fn encoder_args(&self) -> Vec<String> {
        let mut args: Vec<String> = vec!["-c:v".into(), self.encoder.clone()];
        match self.encoder.as_str() {
            "h264_videotoolbox" => {
                args.extend(["-b:v", "1200k", "-realtime", "1"].map(String::from))
            }
            "libx264" => args.extend(
                ["-preset", "veryfast", "-tune", "zerolatency", "-crf", "28"].map(String::from),
            ),
            _ => args.extend(["-b:v", "1200k"].map(String::from)),
        }
        // A keyframe every two seconds keeps an interrupted file usable.
        args.extend(["-g".into(), (self.fps * 2).to_string()]);
        args
    }
}

pub struct RecorderOptions {
    pub staging_root: PathBuf,
    pub session_id: String,
    pub ffmpeg: PathBuf,
    pub codec: AudioCodec,
    pub info: StartInfo,
    /// Also record video (only on Unix: ffmpeg reads it from fd 3).
    pub video: Option<VideoInput>,
}

impl RecorderOptions {
    /// MIME type for `session.json`, matching what ffmpeg writes.
    pub fn mime_type(codec: AudioCodec, video: bool) -> String {
        if video {
            format!("video/x-matroska;codecs=avc1,{}", codec.audio_codec_name())
        } else {
            codec.mime_type().to_string()
        }
    }
}

/// Live numbers for the recording indicator.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Levels {
    /// Peak level of the microphone and call app over the last 100 ms, 0..=1.
    pub mic: f32,
    pub remote: f32,
    /// Seconds of audio written.
    pub seconds: f64,
}

#[derive(Default)]
struct Shared {
    levels: Levels,
    error: Option<String>,
}

/// Sends captured audio to a [`Recorder`]. Cheap to clone; safe to use from
/// audio threads (sending never blocks).
#[derive(Clone)]
pub struct BlockSink {
    tx: Sender<(usize, Block)>,
}

impl BlockSink {
    pub fn send(&self, channel: usize, block: Block) {
        let _ = self.tx.send((channel, block));
    }
}

/// Receiving end of a [`BlockSink`], handed to [`Recorder::start`].
pub struct BlockSource {
    rx: Receiver<(usize, Block)>,
}

/// A connected sink and source: start the capture with the sink before the
/// recorder exists, so the session only claims what actually started.
pub fn block_channel() -> (BlockSink, BlockSource) {
    let (tx, rx) = mpsc::channel();
    (BlockSink { tx }, BlockSource { rx })
}

pub fn new_session_id() -> String {
    ulid::Ulid::generate().to_string().to_ascii_lowercase()
}

/// Free bytes on the volume holding `path` (or its nearest existing ancestor).
pub fn free_bytes(path: &Path) -> Option<u64> {
    path.ancestors()
        .find(|d| d.exists())
        .and_then(|d| fs4::available_space(d).ok())
}

pub struct Recorder {
    dir: PathBuf,
    writer: Arc<Mutex<SessionWriter>>,
    sink: BlockSink,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    child: Child,
    mixer: Option<JoinHandle<io::Result<()>>>,
    video: Option<JoinHandle<io::Result<()>>>,
    reader: Option<JoinHandle<io::Result<()>>>,
}

fn apply(writer: &Mutex<SessionWriter>, make: impl FnOnce(u64) -> ClientMessage) -> io::Result<()> {
    let mut w = writer.lock().expect("session lock");
    let msg = make(w.next_seq());
    w.apply(&msg)
        .map(|_| ())
        .map_err(|e| io::Error::other(e.message))
}

/// Creates the staging session and writes its start.
fn open_session(opts: &RecorderOptions) -> Result<Arc<Mutex<SessionWriter>>, RecordError> {
    let (writer, resumed) = SessionWriter::open(&opts.staging_root, &opts.session_id)?;
    if resumed {
        return Err(RecordError::Session(format!(
            "session {} already exists",
            opts.session_id
        )));
    }
    let writer = Arc::new(Mutex::new(writer));
    let info = opts.info.clone();
    apply(&writer, |seq| ClientMessage::Start { seq, info })?;
    apply(&writer, |seq| ClientMessage::Timeline {
        seq,
        event: serde_json::json!({
            "kind": "start",
            "t": opts.info.started_at_ms,
            "mime_type": opts.info.mime_type,
            "mode": match opts.info.mode {
                offrecord_core::protocol::RecordingMode::Video => "video",
                offrecord_core::protocol::RecordingMode::Audio => "audio",
            },
            "mic": opts.info.mic_captured,
            "segment": 0,
            "source": "desktop",
            "app": opts.info.platform,
            // The call app's own mute state is not read: the microphone is
            // recorded for the whole call.
            "mute_detection": false,
        }),
    })?;
    Ok(writer)
}

impl Recorder {
    /// Opens the staging session and starts the encoder. Audio is written
    /// from `clock.now_ns()` on.
    pub fn start(opts: RecorderOptions, clock: Arc<dyn Clock>) -> Result<Self, RecordError> {
        let (sink, source) = block_channel();
        Self::start_with(opts, clock, sink, source)
    }

    /// Like [`Recorder::start`], with audio arriving through `source`.
    pub fn start_with(
        opts: RecorderOptions,
        clock: Arc<dyn Clock>,
        sink: BlockSink,
        source: BlockSource,
    ) -> Result<Self, RecordError> {
        if free_bytes(&opts.staging_root).is_some_and(|b| b < MIN_FREE_BYTES) {
            return Err(RecordError::LowDiskSpace);
        }
        std::fs::create_dir_all(&opts.staging_root)?;

        // Start the encoder before creating the session, so a missing ffmpeg
        // leaves nothing behind in staging.
        let rate = RATE.to_string();
        let mut cmd = Command::new(&opts.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostats"])
            .args(["-f", "f32le", "-ar", &rate, "-ac", "2", "-i", "pipe:0"]);
        // Video frames arrive on a second pipe, which ffmpeg reads as fd 3.
        let video_pipe = match &opts.video {
            Some(v) => {
                let (reader, writer) = io::pipe()?;
                cmd.args(["-f", "rawvideo", "-pix_fmt", "nv12", "-s"])
                    .arg(format!("{}x{}", v.width, v.height))
                    .args(["-framerate", &v.fps.to_string(), "-i", "pipe:3"])
                    .args(["-map", "1:v:0", "-map", "0:a:0"])
                    .args(v.encoder_args());
                hand_over_as_fd3(&mut cmd, &reader)?;
                Some((reader, writer))
            }
            None => None,
        };
        cmd.args(opts.codec.args())
            .args([
                "-f",
                if opts.video.is_some() || opts.codec == AudioCodec::Aac {
                    "matroska"
                } else {
                    "webm"
                },
            ])
            .args([
                "-cluster_time_limit",
                "1000",
                "-flush_packets",
                "1",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(RecordError::Ffmpeg)?;
        // The child has its copy; ours must close so ffmpeg sees EOF later.
        let video_writer = video_pipe.map(|(reader, writer)| {
            drop(reader);
            writer
        });
        let start_ns = clock.now_ns();

        let writer = match open_session(&opts) {
            Ok(w) => w,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let dir = writer.lock().expect("session lock").dir().to_path_buf();
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");

        let rx = source.rx;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));

        let mixer = {
            let stop = stop.clone();
            let shared = shared.clone();
            let clock = clock.clone();
            std::thread::Builder::new()
                .name("offrecord-mixer".into())
                .spawn(move || {
                    let r = mix_loop(rx, stdin, start_ns, clock, stop, &shared);
                    if let Err(e) = &r {
                        shared
                            .lock()
                            .expect("lock")
                            .error
                            .get_or_insert(e.to_string());
                    }
                    r
                })?
        };
        let reader = {
            let writer = writer.clone();
            let shared = shared.clone();
            let dir = dir.clone();
            std::thread::Builder::new()
                .name("offrecord-writer".into())
                .spawn(move || {
                    let r = write_loop(stdout, &writer, &dir);
                    if let Err(e) = &r {
                        shared
                            .lock()
                            .expect("lock")
                            .error
                            .get_or_insert(e.to_string());
                    }
                    r
                })?
        };

        let video = match (video_writer, opts.video) {
            (Some(out), Some(v)) => {
                let stop = stop.clone();
                let shared = shared.clone();
                let clock = clock.clone();
                Some(
                    std::thread::Builder::new()
                        .name("offrecord-video".into())
                        .spawn(move || {
                            let r = video_loop(out, &v, start_ns, clock, &stop);
                            if let Err(e) = &r {
                                shared
                                    .lock()
                                    .expect("lock")
                                    .error
                                    .get_or_insert(e.to_string());
                            }
                            r
                        })?,
                )
            }
            _ => None,
        };

        Ok(Self {
            dir,
            writer,
            sink,
            stop,
            shared,
            child,
            mixer: Some(mixer),
            video,
            reader: Some(reader),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn sink(&self) -> BlockSink {
        self.sink.clone()
    }

    pub fn levels(&self) -> Levels {
        self.shared.lock().expect("lock").levels.clone()
    }

    /// Set when encoding or writing failed; the recording should be stopped.
    pub fn error(&self) -> Option<String> {
        self.shared.lock().expect("lock").error.clone()
    }

    /// Adds a line to `timeline.jsonl`.
    pub fn timeline(&self, event: serde_json::Value) {
        if let Err(e) = apply(&self.writer, |seq| ClientMessage::Timeline { seq, event }) {
            tracing::warn!("timeline: {e}");
        }
    }

    /// Ends the recording: writes what is left, closes the encoder and marks
    /// the session complete. Stop the capture sources first.
    pub fn stop(mut self, reason: &str) -> Result<PathBuf, RecordError> {
        self.stop.store(true, Ordering::SeqCst);
        let mixed = self.mixer.take().map(|h| h.join());
        let filmed = self.video.take().map(|h| h.join());
        let written = self.reader.take().map(|h| h.join());
        let _ = self.child.wait();
        let failed = |r: Option<std::thread::Result<io::Result<()>>>| match r {
            Some(Ok(Err(e))) => Some(e.to_string()),
            Some(Err(_)) => Some("recording thread panicked".to_string()),
            _ => None,
        };
        let error = failed(mixed).or(failed(filmed)).or(failed(written));

        let ended_at_ms = chrono::Utc::now().timestamp_millis();
        let reason = match &error {
            Some(_) => "error",
            None => reason,
        };
        apply(&self.writer, |seq| ClientMessage::Timeline {
            seq,
            event: serde_json::json!({ "kind": "stop", "t": ended_at_ms, "reason": reason }),
        })?;
        apply(&self.writer, |seq| ClientMessage::Stop {
            seq,
            ended_at_ms,
            reason: reason.to_string(),
        })?;
        if let Some(e) = error {
            tracing::warn!("recording ended with an error: {e}");
        }
        Ok(self.dir.clone())
    }
}

impl Recorder {
    /// Abandons the recording and deletes its staging folder (used when the
    /// capture could not start, so no empty meeting shows up).
    pub fn discard(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        if let Some(h) = self.mixer.take() {
            let _ = h.join();
        }
        if let Some(h) = self.video.take() {
            let _ = h.join();
        }
        if let Some(h) = self.reader.take() {
            let _ = h.join();
        }
        let _ = self.child.wait();
        let dir = self.dir.clone();
        drop(self);
        let _ = std::fs::remove_dir_all(dir);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Only reached without `stop` (e.g. a panic): end the encoder and
        // leave the session unfinished, so it is finalized as interrupted.
        if self.mixer.is_some() {
            self.stop.store(true, Ordering::SeqCst);
            let _ = self.child.kill();
        }
    }
}

fn write_pcm(stdin: &mut ChildStdin, frames: &[f32], bytes: &mut Vec<u8>) -> io::Result<()> {
    bytes.clear();
    bytes.reserve(frames.len() * 4);
    for s in frames {
        bytes.extend_from_slice(&s.clamp(-1.0, 1.0).to_le_bytes());
    }
    stdin.write_all(bytes)
}

fn mix_loop(
    rx: Receiver<(usize, Block)>,
    mut stdin: ChildStdin,
    start_ns: u64,
    clock: Arc<dyn Clock>,
    stop: Arc<AtomicBool>,
    shared: &Mutex<Shared>,
) -> io::Result<()> {
    let mut mixer = Mixer::new(start_ns, TOLERANCE_MS, LATENCY_MS);
    let mut frames = Vec::new();
    let mut bytes = Vec::new();
    let mut last_drain = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok((ch, block)) => mixer.push(ch, &block),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok((ch, block)) = rx.try_recv() {
            mixer.push(ch, &block);
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if last_drain.elapsed() >= DRAIN_EVERY {
            last_drain = Instant::now();
            frames.clear();
            mixer.drain_until(clock.now_ns(), &mut frames);
            write_pcm(&mut stdin, &frames, &mut bytes)?;
            let peaks = mixer.peaks();
            let mut s = shared.lock().expect("lock");
            s.levels = Levels {
                mic: peaks[0],
                remote: peaks[1],
                seconds: mixer.emitted() as f64 / f64::from(RATE),
            };
        }
    }
    frames.clear();
    // The sources are stopped: write up to now, and anything stamped later.
    mixer.drain_to(mixer.frames_at(clock.now_ns()), &mut frames);
    mixer.finish(&mut frames);
    write_pcm(&mut stdin, &frames, &mut bytes)?;
    stdin.flush()?;
    drop(stdin); // EOF: ffmpeg finishes the file and exits.
    Ok(())
}

/// Makes `reader` the child's fd 3 (ffmpeg's `pipe:3`).
#[cfg(unix)]
fn hand_over_as_fd3(cmd: &mut Command, reader: &io::PipeReader) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let fd = reader.as_raw_fd();
    // SAFETY: the closure runs in the forked child just before exec and only
    // calls async-signal-safe functions (dup2, fcntl). `fd` stays open in the
    // parent until `spawn` returns. A dup2'ed descriptor is not close-on-exec;
    // if the pipe already is fd 3, its close-on-exec flag is cleared instead.
    unsafe {
        cmd.pre_exec(move || {
            let r = if fd == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(fd, 3)
            };
            if r == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn hand_over_as_fd3(_cmd: &mut Command, _reader: &io::PipeReader) -> io::Result<()> {
    Err(io::Error::other(
        "video recording is not supported on this platform",
    ))
}

/// Writes the latest frame at a constant rate, frame `k` belonging to the
/// time `start_ns + k / fps`, the same clock the audio is placed on. Before
/// the first frame arrives, frames are black.
fn video_loop(
    mut out: io::PipeWriter,
    v: &VideoInput,
    start_ns: u64,
    clock: Arc<dyn Clock>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let frame_ns = 1_000_000_000 / u64::from(v.fps.max(1));
    let y = v.width as usize * v.height as usize;
    let mut black = vec![16u8; nv12_len(v.width, v.height)];
    black[y..].fill(128);
    let mut written = 0u64;
    loop {
        let stopping = stop.load(Ordering::SeqCst);
        let elapsed = clock.now_ns().saturating_sub(start_ns);
        let due = elapsed / frame_ns + 1;
        while written < due {
            let frame = v.frames.latest();
            out.write_all(frame.as_deref().map_or(&black[..], |f| &f[..]))?;
            written += 1;
        }
        if stopping {
            return Ok(()); // dropping `out` ends ffmpeg's video input
        }
        let next = (written * frame_ns).saturating_sub(elapsed);
        std::thread::sleep(Duration::from_nanos(next.clamp(2_000_000, frame_ns)));
    }
}

fn write_loop(mut stdout: impl Read, writer: &Mutex<SessionWriter>, dir: &Path) -> io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut checks = 0u32;
    loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let data = BASE64.encode(&buf[..n]);
        apply(writer, |seq| ClientMessage::Chunk {
            seq,
            segment: 0,
            data,
        })?;
        checks += 1;
        if checks.is_multiple_of(60) && free_bytes(dir).is_some_and(|b| b < MIN_FREE_BYTES) {
            return Err(io::Error::other(RecordError::LowDiskSpace.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use offrecord_core::ffmpeg::Ffmpeg;
    use offrecord_core::finalize::finalize_session;
    use offrecord_core::meeting::{MediaKind, Meeting};
    use offrecord_core::protocol::RecordingMode;
    use offrecord_core::staging::{SessionState, StagedSession};

    use super::*;
    use crate::mixer::{MIC, REMOTE};

    /// A clock the test moves by hand.
    #[derive(Default)]
    struct FakeClock(AtomicU64);

    impl Clock for FakeClock {
        fn now_ns(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn tone(freq: f32, start: usize, n: usize, rate: f32) -> Vec<f32> {
        (start..start + n)
            .map(|i| 0.4 * (2.0 * std::f32::consts::PI * freq * i as f32 / rate).sin())
            .collect()
    }

    fn info(mime: &str) -> StartInfo {
        StartInfo {
            platform: "microsoft-teams".into(),
            meeting_url: None,
            meeting_code: None,
            title: None,
            started_at_ms: 1_765_000_000_000,
            mode: RecordingMode::Audio,
            mime_type: mime.into(),
            language: None,
            mic_captured: true,
            client: Some("test".into()),
        }
    }

    /// Records three seconds of synthetic audio (440 Hz on the microphone at
    /// 48 kHz, 660 Hz from the call app at 24 kHz), then finalizes it into a
    /// library meeting with separate tracks.
    #[test]
    fn records_into_staging_and_finalizes() {
        let Ok(ff) = Ffmpeg::locate() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let staging = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::default());
        let codec = AudioCodec::pick(&ff);
        let rec = Recorder::start(
            RecorderOptions {
                staging_root: staging.path().to_path_buf(),
                session_id: new_session_id(),
                ffmpeg: ff.ffmpeg.clone(),
                codec,
                info: info(codec.mime_type()),
                video: None,
            },
            clock.clone(),
        )
        .unwrap();
        let sink = rec.sink();
        let ms = 1_000_000u64;
        for i in 0..300u64 {
            let at = i * 10 * ms;
            clock.0.store(at, Ordering::SeqCst);
            sink.send(
                MIC,
                Block {
                    host_ns: at,
                    rate: 48_000.0,
                    samples: tone(440.0, i as usize * 480, 480, 48_000.0),
                },
            );
            sink.send(
                REMOTE,
                Block {
                    host_ns: at,
                    rate: 24_000.0,
                    samples: tone(660.0, i as usize * 240, 240, 24_000.0),
                },
            );
            if i % 10 == 0 {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        clock.0.store(3_000 * ms, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(150));
        assert!(rec.error().is_none(), "{:?}", rec.error());
        rec.timeline(serde_json::json!({"kind": "note"}));
        let dir = rec.stop("call_ended").unwrap();

        let session = StagedSession::read(&dir).unwrap();
        assert_eq!(session.state, SessionState::Completed);
        assert_eq!(session.segment_paths().len(), 1);
        let probe = ff.probe(&session.segment_paths()[0]).unwrap();
        assert_eq!(probe.audio.as_ref().map(|a| a.channels), Some(2));

        let meeting_dir = finalize_session(&ff, &session, library.path()).unwrap();
        let m = Meeting::load(&meeting_dir).unwrap();
        assert_eq!(m.platform.as_deref(), Some("microsoft-teams"));
        assert_eq!(m.title, "Microsoft Teams call");
        assert_eq!(m.media.as_ref().map(|x| x.kind), Some(MediaKind::Audio));
        let tracks = m.tracks.expect("mic and remote tracks");
        let d = m.duration_ms.unwrap();
        assert!((2_700..=3_200).contains(&d), "duration {d} ms");
        for t in [&tracks.mic, &tracks.remote] {
            assert!(meeting_dir.join(t).is_file());
        }
        let timeline = std::fs::read_to_string(meeting_dir.join("timeline.jsonl")).unwrap();
        assert!(timeline.contains(r#""kind":"start""#));
        assert!(timeline.contains(r#""reason":"call_ended""#));
    }

    /// The first H.264 encoder that encodes on this machine. GitHub's Intel
    /// macOS runners are virtual machines without video encoding hardware:
    /// ffmpeg lists `h264_videotoolbox` there but can't open it.
    #[cfg(unix)]
    fn working_h264_encoder(ff: &Ffmpeg) -> Option<&'static str> {
        ["h264_videotoolbox", "libx264", "libopenh264", "h264_mf"]
            .into_iter()
            .filter(|e| ff.has_encoder(e))
            .find(|e| {
                ff.run([
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=320x180:rate=15:duration=0.2",
                    "-c:v",
                    e,
                    "-f",
                    "null",
                    "-",
                ])
                .is_ok()
            })
    }

    /// Records two seconds of video (a frame that changes once) with audio,
    /// then finalizes it into `video.mp4` with a thumbnail and both tracks.
    #[cfg(unix)]
    #[test]
    fn records_video_and_finalizes() {
        let Ok(ff) = Ffmpeg::locate() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let Some(encoder) = working_h264_encoder(&ff) else {
            eprintln!("no H.264 encoder, skipping");
            return;
        };
        let staging = tempfile::tempdir().unwrap();
        let library = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::default());
        let codec = AudioCodec::pick(&ff);
        let (w, h) = (320u32, 180u32);
        let frames = FrameSlot::new(w, h);
        let mut info = info(&RecorderOptions::mime_type(codec, true));
        info.mode = RecordingMode::Video;
        let rec = Recorder::start(
            RecorderOptions {
                staging_root: staging.path().to_path_buf(),
                session_id: new_session_id(),
                ffmpeg: ff.ffmpeg.clone(),
                codec,
                info,
                video: Some(VideoInput {
                    width: w,
                    height: h,
                    fps: 15,
                    encoder: encoder.to_string(),
                    frames: frames.clone(),
                }),
            },
            clock.clone(),
        )
        .unwrap();
        let sink = rec.sink();
        let ms = 1_000_000u64;
        let gray = |luma: u8| {
            let mut f = vec![luma; nv12_len(w, h)];
            f[(w * h) as usize..].fill(128);
            f
        };
        frames.put(gray(60));
        for i in 0..200u64 {
            let at = i * 10 * ms;
            if i == 100 {
                frames.put(gray(200));
            }
            clock.0.store(at, Ordering::SeqCst);
            for ch in [MIC, REMOTE] {
                sink.send(
                    ch,
                    Block {
                        host_ns: at,
                        rate: 48_000.0,
                        samples: tone(330.0 * (ch + 1) as f32, i as usize * 480, 480, 48_000.0),
                    },
                );
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        clock.0.store(2_000 * ms, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        let dir = rec.stop("user").unwrap();

        let session = StagedSession::read(&dir).unwrap();
        let probe = ff.probe(&session.segment_paths()[0]).unwrap();
        assert_eq!(
            probe.video.as_ref().map(|v| (v.width, v.height)),
            Some((w, h))
        );
        assert_eq!(probe.audio.as_ref().map(|a| a.channels), Some(2));

        let meeting_dir = finalize_session(&ff, &session, library.path()).unwrap();
        let m = Meeting::load(&meeting_dir).unwrap();
        let media = m.media.as_ref().unwrap();
        assert_eq!(
            (media.kind, media.file.as_str()),
            (MediaKind::Video, "video.mp4")
        );
        assert!(m.thumbnail.is_some());
        assert!(m.tracks.is_some());
        let d = m.duration_ms.unwrap();
        assert!((1_700..=2_300).contains(&d), "duration {d} ms");
    }

    #[test]
    fn missing_ffmpeg_is_reported_and_leaves_no_lock() {
        let staging = tempfile::tempdir().unwrap();
        let id = new_session_id();
        let err = Recorder::start(
            RecorderOptions {
                staging_root: staging.path().to_path_buf(),
                session_id: id.clone(),
                ffmpeg: PathBuf::from("/nonexistent/ffmpeg"),
                codec: AudioCodec::Opus,
                info: info("audio/webm;codecs=opus"),
                video: None,
            },
            Arc::new(InstantClock::default()),
        )
        .err()
        .unwrap();
        assert!(matches!(err, RecordError::Ffmpeg(_)));
        // Nothing is left behind for the staging watcher to finalize.
        assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
    }

    #[test]
    fn session_ids_are_valid() {
        let id = new_session_id();
        assert!(offrecord_core::protocol::is_valid_session_id(&id), "{id}");
    }
}
