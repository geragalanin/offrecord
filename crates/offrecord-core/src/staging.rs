//! In-progress recordings in `<app data>/staging/<session id>/`.
//!
//! The native messaging host is the only writer of a session while it is
//! connected (it holds an exclusive lock on `lock`). Every applied message
//! commits the new byte length of the file it touched to `progress.json`, so
//! after a crash the files can be truncated back to the last acknowledged state.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::protocol::{ClientMessage, ErrorCode, StartInfo, is_valid_session_id};
use crate::time::Timestamp;

pub const SESSION_FILE: &str = "session.json";
pub const PROGRESS_FILE: &str = "progress.json";
pub const LOCK_FILE: &str = "lock";
pub const TIMELINE_FILE: &str = "timeline.jsonl";
pub const HINTS_FILE: &str = "speaker-hints.jsonl";
pub const FINALIZE_ERROR_FILE: &str = "finalize-error.txt";
/// Folder in the staging root with a small file per session the app moved
/// into the library. A recorder that reconnects after that finds the file
/// instead of a missing folder, which it would take for a new session.
pub const FINALIZED_DIR: &str = ".finalized";
/// How long those files are kept: a reconnect comes within seconds or
/// minutes.
const FINALIZED_KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a disconnected, unfinished session may stay silent before it is
/// treated as interrupted (the extension may still reconnect within this time).
pub const RESUME_GRACE: Duration = Duration::from_secs(30);
/// How long finalizing waits for the session lock. Recorders release it when
/// a session completes, but a lock freed a moment ago can still look held: a
/// child process that is starting inherits the open lock file and keeps it
/// until it starts its program, and checks of a session's state take the lock
/// for a moment.
const LOCK_GRACE: Duration = Duration::from_millis(200);
const LOCK_RETRY: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopInfo {
    pub ended_at_ms: i64,
    pub reason: String,
}

/// Durable state of a session, rewritten atomically after every applied message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub last_seq: u64,
    /// Committed byte length of every data file in the session directory.
    pub files: BTreeMap<String, u64>,
    /// Media segment file names, in recording order.
    pub segments: Vec<String>,
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<StopInfo>,
    #[serde(with = "crate::time::rfc3339")]
    pub updated_at: Timestamp,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            last_seq: 0,
            files: BTreeMap::new(),
            segments: Vec::new(),
            completed: false,
            stop: None,
            updated_at: Timestamp::now(),
        }
    }
}

/// `session.json`: what the extension told us when the recording started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionFile {
    pub session_id: String,
    #[serde(with = "crate::time::rfc3339")]
    pub created_at: Timestamp,
    pub info: StartInfo,
}

/// Why a message could not be applied.
#[derive(Debug)]
pub struct ApplyError {
    pub code: ErrorCode,
    pub message: String,
    pub fatal: bool,
}

impl ApplyError {
    fn new(code: ErrorCode, message: impl Into<String>, fatal: bool) -> Self {
        Self {
            code,
            message: message.into(),
            fatal,
        }
    }
}

impl From<io::Error> for ApplyError {
    fn from(e: io::Error) -> Self {
        Self::new(ErrorCode::Io, e.to_string(), true)
    }
}

/// Result of applying a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    /// The message changed the session.
    New,
    /// The message was already applied before (resent after a reconnect).
    Duplicate,
}

/// File extension for media segments, derived from the recorder MIME type.
pub fn segment_extension(mime_type: &str) -> &'static str {
    let mime = mime_type.to_ascii_lowercase();
    if mime.contains("mp4") {
        "mp4"
    } else if mime.contains("ogg") {
        "ogg"
    } else {
        "webm"
    }
}

/// Exclusive writer of one session directory, held by the native host.
pub struct SessionWriter {
    id: String,
    dir: PathBuf,
    progress: Progress,
    session: Option<SessionFile>,
    // Held for the lifetime of the writer; dropping it releases the lock.
    _lock: File,
}

impl SessionWriter {
    /// Opens (or creates) a session. Returns `(writer, resumed)`.
    ///
    /// Fails with `WouldBlock` if another process holds the session.
    pub fn open(staging_root: &Path, session_id: &str) -> io::Result<(Self, bool)> {
        if !is_valid_session_id(session_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid session id",
            ));
        }
        let dir = staging_root.join(session_id);
        if let Some(saved) = finalized(staging_root, session_id) {
            return Err(io::Error::other(saved));
        }
        fs::create_dir_all(&dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))?;
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "session is open elsewhere")
            }
            fs::TryLockError::Error(e) => e,
        })?;
        // The app may have finalized the session between the check above and
        // the lock: it marks it before removing the folder, and holds the
        // lock until then.
        if let Some(saved) = finalized(staging_root, session_id) {
            // Created here after the app removed it, or left from that
            // removal: the recording is in the library. A folder with
            // progress is never removed.
            if !dir.join(PROGRESS_FILE).exists() {
                let _ = fs::remove_dir_all(&dir);
            }
            return Err(io::Error::other(saved));
        }

        let progress_path = dir.join(PROGRESS_FILE);
        let resumed = progress_path.exists();
        let progress: Progress = if resumed {
            fsutil::read_json(&progress_path)?
        } else {
            Progress::default()
        };
        let session = match fsutil::read_json::<SessionFile>(&dir.join(SESSION_FILE)) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };

        // Drop bytes written after the last committed (acknowledged) state.
        for (name, len) in &progress.files {
            let path = dir.join(name);
            if let Ok(meta) = fs::metadata(&path)
                && meta.len() > *len
            {
                OpenOptions::new().write(true).open(&path)?.set_len(*len)?;
            }
        }

        let writer = Self {
            id: session_id.to_string(),
            dir,
            progress,
            session,
            _lock: lock,
        };
        if !resumed {
            writer.commit()?;
        }
        Ok((writer, resumed))
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn next_seq(&self) -> u64 {
        self.progress.last_seq + 1
    }

    pub fn is_completed(&self) -> bool {
        self.progress.completed
    }

    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    /// Applies one sequenced message.
    pub fn apply(&mut self, msg: &ClientMessage) -> Result<Applied, ApplyError> {
        let Some(seq) = msg.seq() else {
            return Err(ApplyError::new(
                ErrorCode::BadRequest,
                "message has no sequence number",
                false,
            ));
        };
        if seq <= self.progress.last_seq {
            return Ok(Applied::Duplicate);
        }
        if seq != self.progress.last_seq + 1 {
            return Err(ApplyError::new(
                ErrorCode::SequenceGap,
                format!("expected seq {}, got {seq}", self.progress.last_seq + 1),
                false,
            ));
        }
        if self.progress.completed {
            return Err(ApplyError::new(
                ErrorCode::AlreadyCompleted,
                "session already completed",
                true,
            ));
        }

        match msg {
            ClientMessage::Start { info, .. } => {
                if self.session.is_none() {
                    let file = SessionFile {
                        session_id: self.id.clone(),
                        created_at: Timestamp::now(),
                        info: info.clone(),
                    };
                    fsutil::write_json_atomic(&self.dir.join(SESSION_FILE), &file)?;
                    self.session = Some(file);
                }
            }
            ClientMessage::Chunk { segment, data, .. } => {
                let Some(session) = &self.session else {
                    return Err(ApplyError::new(
                        ErrorCode::NotStarted,
                        "chunk before start",
                        true,
                    ));
                };
                let bytes = BASE64.decode(data).map_err(|e| {
                    ApplyError::new(ErrorCode::BadRequest, format!("bad base64: {e}"), false)
                })?;
                let ext = segment_extension(&session.info.mime_type);
                let name = format!("segment-{segment:03}.{ext}");
                match self.progress.segments.last() {
                    Some(last) if *last == name => {}
                    Some(last) if name < *last => {
                        return Err(ApplyError::new(
                            ErrorCode::BadRequest,
                            format!("segment {segment} is older than {last}"),
                            false,
                        ));
                    }
                    _ => self.progress.segments.push(name.clone()),
                }
                self.append(&name, &bytes)?;
            }
            ClientMessage::Timeline { event, .. } => self.append_json_line(TIMELINE_FILE, event)?,
            ClientMessage::Hint { event, .. } => self.append_json_line(HINTS_FILE, event)?,
            ClientMessage::Stop {
                ended_at_ms,
                reason,
                ..
            } => {
                self.progress.completed = true;
                self.progress.stop = Some(StopInfo {
                    ended_at_ms: *ended_at_ms,
                    reason: reason.clone(),
                });
            }
            ClientMessage::Hello { .. } | ClientMessage::Status => unreachable!("no seq"),
        }

        self.progress.last_seq = seq;
        self.commit()?;
        Ok(Applied::New)
    }

    fn append_json_line(&mut self, file: &str, event: &serde_json::Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(event).map_err(io::Error::other)?;
        line.push(b'\n');
        self.append(file, &line)
    }

    fn append(&mut self, file: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.dir.join(file);
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(bytes)?;
        fsutil::sync_data(&f)?;
        *self.progress.files.entry(file.to_string()).or_insert(0) += bytes.len() as u64;
        Ok(())
    }

    fn commit(&self) -> io::Result<()> {
        let mut p = self.progress.clone();
        p.updated_at = Timestamp::now();
        fsutil::write_json_atomic(&self.dir.join(PROGRESS_FILE), &p)
    }
}

/// State of a staged session as seen by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// A host is connected or may still reconnect.
    Recording,
    /// Stopped normally; ready to finalize.
    Completed,
    /// The connection was lost and the grace period passed; finalize what exists.
    Interrupted,
    /// Finalization was attempted and failed (see `finalize-error.txt`).
    Failed,
}

/// A session directory read from disk (without taking the lock).
#[derive(Debug, Clone)]
pub struct StagedSession {
    pub id: String,
    pub dir: PathBuf,
    pub session: Option<SessionFile>,
    pub progress: Progress,
    pub state: SessionState,
}

impl StagedSession {
    pub fn read(dir: &Path) -> io::Result<Self> {
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let progress: Progress = fsutil::read_json(&dir.join(PROGRESS_FILE))?;
        let session = fsutil::read_json::<SessionFile>(&dir.join(SESSION_FILE)).ok();
        let state = if dir.join(FINALIZE_ERROR_FILE).exists() {
            SessionState::Failed
        } else if progress.completed {
            SessionState::Completed
        } else if is_locked(dir)? {
            SessionState::Recording
        } else {
            let silent_for =
                Duration::try_from(Timestamp::now() - progress.updated_at).unwrap_or_default();
            if silent_for >= RESUME_GRACE {
                SessionState::Interrupted
            } else {
                SessionState::Recording
            }
        };
        Ok(Self {
            id,
            dir: dir.to_path_buf(),
            session,
            progress,
            state,
        })
    }

    /// Paths of the media segments that contain data, in order.
    pub fn segment_paths(&self) -> Vec<PathBuf> {
        self.progress
            .segments
            .iter()
            .filter(|name| self.progress.files.get(*name).copied().unwrap_or(0) > 0)
            .map(|name| self.dir.join(name))
            .collect()
    }

    /// Whether a media file on the disk has anything in it, also one that
    /// `progress.json` doesn't know about.
    pub fn has_media(&self) -> bool {
        fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|f| {
                f.file_name().to_string_lossy().starts_with("segment-")
                    && f.metadata().is_ok_and(|m| m.len() > 0)
            })
    }

    /// Whether the left channel has the user's microphone, from the start or
    /// from when one was connected: a desktop recording that began without a
    /// microphone records the first that turns up, and notes it in the
    /// timeline (`mic_device`). `session.json` says only how it began.
    pub fn has_mic(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.info.mic_captured)
            || fs::read_to_string(self.dir.join(TIMELINE_FILE)).is_ok_and(|timeline| {
                timeline
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .any(|event| event["kind"] == "mic_device")
            })
    }

    /// Takes the session lock so no host can resume it while it is finalized.
    pub fn lock(&self) -> io::Result<File> {
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK_FILE))?;
        let started = Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_GRACE => {
                    std::thread::sleep(LOCK_RETRY);
                }
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "session is in use",
                    ));
                }
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
    }
}

fn is_locked(dir: &Path) -> io::Result<bool> {
    let path = dir.join(LOCK_FILE);
    let f = match OpenOptions::new().write(true).open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match f.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// A session the app already moved into the library: `SessionWriter::open`
/// fails with this (inside an `io::Error`) rather than start it again empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlreadySaved {
    /// The recording ended with a stop.
    Completed,
    /// The app saved it after the recorder went silent, without what came
    /// later.
    Interrupted,
    /// Nothing had been recorded, and there is nothing in the library.
    Empty,
}

impl std::fmt::Display for AlreadySaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Completed => "This recording is already saved.",
            Self::Interrupted => {
                "The Offrecord app saved this recording when the connection was lost. The rest couldn't be added."
            }
            Self::Empty => "The connection was lost before anything was recorded.",
        })
    }
}

impl std::error::Error for AlreadySaved {}

impl AlreadySaved {
    /// The [`AlreadySaved`] inside an error from `SessionWriter::open`.
    pub fn from_io(e: &io::Error) -> Option<Self> {
        e.get_ref()?.downcast_ref::<Self>().copied()
    }
}

/// Records that a session was moved into the library, before its folder is
/// removed. Files older than a day are removed here too.
pub fn mark_finalized(
    staging_root: &Path,
    session_id: &str,
    ended: AlreadySaved,
) -> io::Result<()> {
    let dir = staging_root.join(FINALIZED_DIR);
    fs::create_dir_all(&dir)?;
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > FINALIZED_KEPT_FOR);
            // As long as something of the session is left, the file is what
            // keeps it from being saved again.
            if old && !staging_root.join(entry.file_name()).exists() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let state: &[u8] = match ended {
        AlreadySaved::Completed => b"completed",
        AlreadySaved::Interrupted => b"interrupted",
        AlreadySaved::Empty => b"empty",
    };
    fsutil::write_atomic(&dir.join(session_id), state)
}

fn finalized(staging_root: &Path, session_id: &str) -> Option<AlreadySaved> {
    let state = fs::read(staging_root.join(FINALIZED_DIR).join(session_id)).ok()?;
    Some(match state.as_slice() {
        b"completed" => AlreadySaved::Completed,
        b"empty" => AlreadySaved::Empty,
        _ => AlreadySaved::Interrupted,
    })
}

/// All session directories under the staging root, oldest first. What is left
/// of a session in the library (the app was closed before its folder was gone,
/// or a file in it can't be deleted) is not one: it is removed here, or at
/// least not saved a second time.
pub fn list_sessions(staging_root: &Path) -> io::Result<Vec<StagedSession>> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(staging_root) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name() == FINALIZED_DIR {
            continue;
        }
        if finalized(staging_root, &entry.file_name().to_string_lossy()).is_some() {
            let _ = fs::remove_dir_all(entry.path());
            continue;
        }
        match StagedSession::read(&entry.path()) {
            Ok(s) => out.push(s),
            Err(e) => tracing::warn!(dir = %entry.path().display(), "skipping session: {e}"),
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::RecordingMode;

    const ID: &str = "01jf3k9w2x7c4v5b6n8m0q1r2s";

    fn start(seq: u64) -> ClientMessage {
        ClientMessage::Start {
            seq,
            info: StartInfo {
                platform: "google-meet".into(),
                meeting_url: None,
                meeting_code: Some("abc-defg-hij".into()),
                title: None,
                started_at_ms: 1_700_000_000_000,
                mode: RecordingMode::Video,
                mime_type: "video/webm;codecs=vp9,opus".into(),
                language: None,
                mic_captured: true,
                client: None,
            },
        }
    }

    fn chunk(seq: u64, segment: u32, bytes: &[u8]) -> ClientMessage {
        ClientMessage::Chunk {
            seq,
            segment,
            data: BASE64.encode(bytes),
        }
    }

    #[test]
    fn applies_in_order_dedups_and_rejects_gaps() {
        let root = tempfile::tempdir().unwrap();
        let (mut w, resumed) = SessionWriter::open(root.path(), ID).unwrap();
        assert!(!resumed);
        assert_eq!(w.apply(&start(1)).unwrap(), Applied::New);
        assert_eq!(w.apply(&chunk(2, 0, b"abc")).unwrap(), Applied::New);
        assert_eq!(w.apply(&chunk(2, 0, b"abc")).unwrap(), Applied::Duplicate);
        let err = w.apply(&chunk(5, 0, b"x")).unwrap_err();
        assert_eq!(err.code, ErrorCode::SequenceGap);
        assert_eq!(w.apply(&chunk(3, 0, b"def")).unwrap(), Applied::New);
        assert_eq!(w.apply(&chunk(4, 1, b"NEW")).unwrap(), Applied::New);
        let ev = ClientMessage::Timeline {
            seq: 5,
            event: serde_json::json!({"kind": "mute", "muted": true}),
        };
        w.apply(&ev).unwrap();
        w.apply(&ClientMessage::Stop {
            seq: 6,
            ended_at_ms: 1_700_000_060_000,
            reason: "user".into(),
        })
        .unwrap();
        assert!(w.is_completed());

        let dir = w.dir().to_path_buf();
        assert_eq!(fs::read(dir.join("segment-000.webm")).unwrap(), b"abcdef");
        assert_eq!(fs::read(dir.join("segment-001.webm")).unwrap(), b"NEW");
        drop(w);

        let s = StagedSession::read(&dir).unwrap();
        assert_eq!(s.state, SessionState::Completed);
        assert_eq!(s.segment_paths().len(), 2);
    }

    #[test]
    fn chunk_before_start_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
        let err = w.apply(&chunk(1, 0, b"x")).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotStarted);
    }

    #[test]
    fn resume_truncates_uncommitted_bytes_and_locks() {
        let root = tempfile::tempdir().unwrap();
        let dir;
        {
            let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
            w.apply(&start(1)).unwrap();
            w.apply(&chunk(2, 0, b"12345")).unwrap();
            dir = w.dir().to_path_buf();
            // A second writer cannot open the session while the first holds it.
            let busy = SessionWriter::open(root.path(), ID).err().unwrap();
            assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
            assert_eq!(
                StagedSession::read(&dir).unwrap().state,
                SessionState::Recording
            );
        }
        // Simulate a crash after writing bytes but before committing progress.
        let mut f = OpenOptions::new()
            .append(true)
            .open(dir.join("segment-000.webm"))
            .unwrap();
        f.write_all(b"garbage").unwrap();
        drop(f);

        let (mut w, resumed) = SessionWriter::open(root.path(), ID).unwrap();
        assert!(resumed);
        assert_eq!(w.next_seq(), 3);
        assert_eq!(fs::read(dir.join("segment-000.webm")).unwrap(), b"12345");
        w.apply(&chunk(3, 0, b"678")).unwrap();
        assert_eq!(fs::read(dir.join("segment-000.webm")).unwrap(), b"12345678");
    }

    #[test]
    fn finalizing_waits_a_moment_for_the_session_lock() {
        let root = tempfile::tempdir().unwrap();
        let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
        w.apply(&start(1)).unwrap();
        let dir = w.dir().to_path_buf();
        drop(w);
        let session = StagedSession::read(&dir).unwrap();

        // Held for good: the lock is refused after the grace.
        let held = session.lock().unwrap();
        let started = Instant::now();
        let busy = session.lock().unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
        assert!(started.elapsed() >= LOCK_GRACE);

        // Held a moment longer, as by a child process that is starting: the
        // lock is taken once it is free.
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                drop(held);
            });
            session.lock().unwrap();
        });
    }

    #[test]
    fn a_saved_session_is_not_started_again() {
        let root = tempfile::tempdir().unwrap();
        mark_finalized(root.path(), ID, AlreadySaved::Interrupted).unwrap();
        let err = SessionWriter::open(root.path(), ID).err().unwrap();
        assert_eq!(AlreadySaved::from_io(&err), Some(AlreadySaved::Interrupted));
        assert!(!root.path().join(ID).exists());
        assert!(list_sessions(root.path()).unwrap().is_empty());

        // Marks are kept for a day; others start as usual.
        let old = root.path().join(FINALIZED_DIR).join(ID);
        let day_ago = std::time::SystemTime::now() - FINALIZED_KEPT_FOR - Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(day_ago)
            .unwrap();
        let other = "01jf3k9w2x7c4v5b6n8m0q1r2t";
        mark_finalized(root.path(), other, AlreadySaved::Completed).unwrap();
        assert!(!old.exists());
        SessionWriter::open(root.path(), ID).unwrap();
    }

    #[test]
    fn a_session_written_by_chrono_reads_and_resumes() {
        // As an Offrecord that wrote times with chrono left a session it was
        // recording when it was updated.
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(ID);
        fs::create_dir_all(&dir).unwrap();
        let progress = r#"{"last_seq":1,"files":{},"segments":[],"completed":false,"updated_at":"2026-12-08T09:04:52.123456789Z"}"#;
        fs::write(dir.join(PROGRESS_FILE), progress).unwrap();
        let session = format!(
            r#"{{"session_id":"{ID}","created_at":"2026-12-08T09:04:50.120Z","info":{{"platform":"google-meet","started_at_ms":1796720690120,"mode":"audio","mime_type":"audio/webm;codecs=opus"}}}}"#
        );
        fs::write(dir.join(SESSION_FILE), session).unwrap();

        let s = StagedSession::read(&dir).unwrap();
        let at = |s: &str| s.parse::<Timestamp>().unwrap();
        assert_eq!(s.progress.updated_at, at("2026-12-08T09:04:52.123456789Z"));
        let file = s.session.as_ref().expect("session.json is read");
        assert_eq!(file.created_at, at("2026-12-08T09:04:50.120Z"));
        // Silent for long: a session nobody records any more.
        assert_eq!(s.state, SessionState::Interrupted);

        // The recorder comes back and goes on where it was.
        let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
        assert_eq!(w.apply(&chunk(2, 0, b"abc")).unwrap(), Applied::New);
        let p: serde_json::Value = fsutil::read_json(&dir.join(PROGRESS_FILE)).unwrap();
        assert_eq!(p["last_seq"], 2);
        // In the form an older Offrecord reads and wrote itself.
        let t = p["updated_at"].as_str().unwrap();
        let digits = t
            .split_once('.')
            .map_or(0, |(_, f)| f.trim_end_matches('Z').len());
        assert!(t.ends_with('Z') && [0, 3, 6, 9].contains(&digits), "{t}");
    }

    #[test]
    fn unlocked_stale_session_is_interrupted() {
        let root = tempfile::tempdir().unwrap();
        let dir;
        {
            let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
            w.apply(&start(1)).unwrap();
            dir = w.dir().to_path_buf();
        }
        let mut p: Progress = fsutil::read_json(&dir.join(PROGRESS_FILE)).unwrap();
        p.updated_at = Timestamp::now() - jiff::SignedDuration::from_secs(120);
        fsutil::write_json_atomic(&dir.join(PROGRESS_FILE), &p).unwrap();
        let s = StagedSession::read(&dir).unwrap();
        assert_eq!(s.state, SessionState::Interrupted);
        let sessions = list_sessions(root.path()).unwrap();
        assert_eq!(sessions.len(), 1);
    }

    #[test]
    fn what_is_left_of_a_saved_session_is_not_saved_again() {
        let root = tempfile::tempdir().unwrap();
        let (mut w, _) = SessionWriter::open(root.path(), ID).unwrap();
        w.apply(&start(1)).unwrap();
        w.apply(&chunk(2, 0, b"abc")).unwrap();
        drop(w);
        assert_eq!(list_sessions(root.path()).unwrap().len(), 1);
        mark_finalized(root.path(), ID, AlreadySaved::Completed).unwrap();
        // The folder can't be deleted yet, and the mark is old by then.
        let mark = root.path().join(FINALIZED_DIR).join(ID);
        let long_ago = std::time::SystemTime::now() - 2 * FINALIZED_KEPT_FOR;
        let age = |f: &Path| {
            let f = File::options().write(true).open(f).unwrap();
            f.set_modified(long_ago).unwrap();
        };
        age(&mark);
        mark_finalized(
            root.path(),
            "01jf3k9w2x7c4v5b6n8m0q1r2t",
            AlreadySaved::Completed,
        )
        .unwrap();
        assert!(mark.exists());
        // It goes with the folder.
        assert!(list_sessions(root.path()).unwrap().is_empty());
        assert!(!root.path().join(ID).exists());
        age(&mark);
        mark_finalized(
            root.path(),
            "01jf3k9w2x7c4v5b6n8m0q1r2v",
            AlreadySaved::Completed,
        )
        .unwrap();
        assert!(!mark.exists());
    }
}
