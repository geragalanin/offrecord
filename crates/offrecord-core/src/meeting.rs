//! `meeting.json`: the per-meeting metadata file that is the source of truth
//! for a meeting folder in the library.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::time::{self, Timestamp};

/// File name of the metadata file inside a meeting folder.
pub const MEETING_FILE: &str = "meeting.json";
/// Empty file in a meeting folder that is locked while `meeting.json` is
/// changed. Not `meeting.json` itself: every save replaces that file, and a
/// lock stays with the replaced one. Never deleted, or two writers could hold
/// locks on two files of the same name.
pub const LOCK_FILE: &str = ".meeting.lock";
/// How long a change waits for another process. It needs milliseconds; a lock
/// held longer belongs to a process that hangs or to a network drive that lost
/// track of it, and UI commands wait on the main thread.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(10);
/// After giving up on a lock, changes of that meeting wait only [`LOCK_GRACE`]
/// for this long: otherwise each edit, and each thread in the queue, would
/// take another [`LOCK_WAIT`] while the other process hangs.
const LOCK_STUCK_FOR: Duration = Duration::from_secs(60);
/// How long a change waits in that time. Not zero: a child process that is
/// starting gets a copy of every open file, the lock file included, and keeps
/// it until it runs its program, so a lock freed a moment ago can still look
/// held for a few milliseconds.
const LOCK_GRACE: Duration = Duration::from_millis(200);
/// What a job says whose meeting is nowhere any more.
const GONE: &str = "the meeting's folder was moved or deleted";
/// Current schema version of `meeting.json`.
pub const SCHEMA_VERSION: u32 = 1;

/// Where a meeting came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Recorded by Offrecord (extension + host).
    Recorded,
    /// Added by the user from an existing file.
    Imported,
}

/// What kind of primary media file the meeting has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Video,
    Audio,
}

/// Status of one processing stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    #[default]
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Stage {
    pub status: StageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::time::rfc3339::option"
    )]
    pub updated_at: Option<Timestamp>,
    /// How many launches went on with it because the one before ended in the
    /// middle of it, and not because the user quit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub resumes: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// How many launches in a row go on with the same stage. One that makes the app
/// crash would otherwise do it again at each launch, and pay for its requests
/// each time.
const MAX_RESUMES: u8 = 2;

impl Stage {
    pub fn done() -> Self {
        let mut stage = Self::default();
        stage.set(StageStatus::Done, None);
        stage
    }

    pub fn set(&mut self, status: StageStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        self.updated_at = Some(Timestamp::now());
        if status != StageStatus::Running {
            self.resumes = 0;
        }
    }

    /// Whether a launch may go on with this stage after the app ended without
    /// quitting. One that was running each time fails instead; one that only
    /// waited for its turn has nothing to do with it.
    pub fn resume(&mut self) -> bool {
        if self.status != StageStatus::Running {
            return true;
        }
        if self.resumes >= MAX_RESUMES {
            let error = "Offrecord closed while it worked on this, several times in a row.";
            self.set(StageStatus::Failed, Some(error.into()));
            return false;
        }
        self.resumes += 1;
        true
    }
}

/// Processing stages, in pipeline order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Stages {
    #[serde(default)]
    pub finalize: Stage,
    #[serde(default)]
    pub transcribe: Stage,
    /// Naming speakers from the video ([`crate::naming`]); stays pending
    /// for meetings without video.
    #[serde(default)]
    pub speakers: Stage,
    #[serde(default)]
    pub summarize: Stage,
    /// What `summarize` is about: a meeting can have notes of several kinds,
    /// and one of them is written at a time. Tells which one failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summarize_from: Option<NotesFrom>,
    /// The user's own instructions, from when notes are asked for until they are
    /// written. They typed them for this meeting, so they stay when that fails,
    /// also while other notes are written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unwritten: Option<String>,
}

impl Stages {
    /// Sets the stage of notes that are written `from` this (`None` while
    /// nobody said from what).
    pub fn set_notes(
        &mut self,
        status: StageStatus,
        error: Option<String>,
        from: Option<NotesFrom>,
    ) {
        self.summarize.set(status, error);
        if let Some(NotesFrom::Instructions(words)) = &from {
            let is_written = status == StageStatus::Done;
            self.unwritten = (!is_written).then(|| words.trim().to_string());
        }
        self.summarize_from = from;
    }

    /// Whether notes are being written, or wait for it.
    pub fn are_notes_coming(&self) -> bool {
        matches!(
            self.summarize.status,
            StageStatus::Pending | StageStatus::Running
        )
    }
}

/// What notes are written from, which makes their kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotesFrom {
    /// A template, by its id.
    Template(String),
    /// The user's own words, for this meeting only.
    Instructions(String),
}

impl NotesFrom {
    /// Notes by the user's own instructions are one kind, whatever the words:
    /// changing them and trying again gives another version.
    pub fn is_same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Template(a), Self::Template(b)) => a == b,
            (Self::Instructions(_), Self::Instructions(_)) => true,
            _ => false,
        }
    }
}

/// Primary media file of the meeting, relative to the meeting folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Media {
    pub kind: MediaKind,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// The video was removed to save space and only its audio was kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoRemoved {
    #[serde(with = "crate::time::rfc3339")]
    pub at: Timestamp,
    /// File name the video had in the meeting folder.
    pub file: String,
    /// Size of the removed video.
    pub bytes: u64,
}

/// Separate audio tracks of a recorded meeting, relative to the meeting folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tracks {
    /// The user's own microphone (silent while muted in the meeting).
    pub mic: String,
    /// Audio of the meeting tab (everyone else).
    pub remote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_self: bool,
}

/// A speaker label used in the transcript, mapped to a display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Speaker {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_me: bool,
    /// Who gave the name, when it is not the automatic one ("Speaker 2",
    /// "Me", the one participant the call page listed). A name the user
    /// typed is never replaced by one read from the video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_by: Option<ChosenBy>,
}

impl Speaker {
    /// An automatic name.
    pub fn new(name: impl Into<String>, is_me: bool) -> Self {
        Self {
            name: name.into(),
            is_me,
            named_by: None,
        }
    }
}

/// Who made a decision about speakers: the user, or Offrecord from what the
/// video showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChosenBy {
    User,
    Video,
}

/// Two speakers made one person. Kept so that they can be separated again:
/// the moved lines remember their speaker in
/// [`crate::transcript::Segment::original_speaker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerMerge {
    /// The speaker whose lines moved.
    pub from: String,
    /// The speaker who has them now.
    pub into: String,
    /// `from`'s entry in `speakers`, given back when they are separated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<Speaker>,
    pub by: ChosenBy,
    #[serde(with = "crate::time::rfc3339")]
    pub at: Timestamp,
}

/// Names read from the video of a meeting that already had speakers,
/// waiting for the user: nothing changes until they apply them (see
/// [`crate::naming::apply_review`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamesReview {
    /// Who read the frames, and when.
    pub info: ProviderInfo,
    /// How many frames the model looked at.
    pub frames_read: usize,
    pub changes: Vec<NameChange>,
    /// Voices that are several people. A change for one of these ids gives
    /// its lines that speaker first; without one they stay where they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<VoiceSplit>,
    /// Voices the video did not settle, for the user to decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unclear: Vec<Unclear>,
    /// Participants seen in the frames, for a meeting whose call page listed
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<Participant>,
}

impl NamesReview {
    /// Every frame it shows; some more than once.
    pub fn frames(&self) -> impl Iterator<Item = &ReviewFrame> {
        let changes = self.changes.iter().flat_map(|c| match c {
            NameChange::Rename { frames, .. }
            | NameChange::Merge { frames, .. }
            | NameChange::Me { frames, .. } => frames,
        });
        changes.chain(self.unclear.iter().flat_map(|u| &u.frames))
    }
}

/// Lines of one speaker that are another person's: the transcript put both
/// under one voice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSplit {
    pub from: String,
    /// The speaker those lines get.
    pub id: String,
    /// When they start.
    pub lines: Vec<u64>,
    /// What the voice is called from then on, if not as before: it keeps lines
    /// that may be anybody's, and its name was read for all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<String>,
}

/// A voice that keeps its name although its frames were looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unclear {
    pub speaker: String,
    pub why: Why,
    /// Some of its frames, for the user to see who it is.
    #[serde(default)]
    pub frames: Vec<ReviewFrame>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Never talks long enough to be caught in a frame.
    Short,
    /// Its frames don't agree on a name that can be read.
    Unread,
    /// Its frames mark the user: somebody in the same room, who talks into
    /// the user's microphone.
    Room,
    /// Several people talk under it, and the frames don't tell whose the lines
    /// are that it still has.
    Unsure,
}

/// One change the video suggests, with the frames that show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NameChange {
    /// `speaker` is called `name`.
    Rename {
        speaker: String,
        name: String,
        #[serde(default)]
        frames: Vec<ReviewFrame>,
    },
    /// `from` is the same person as `into`.
    Merge {
        from: String,
        into: String,
        #[serde(default)]
        frames: Vec<ReviewFrame>,
    },
    /// `speaker` is the person who recorded the call (the name read on
    /// their tile, if any).
    Me {
        speaker: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default)]
        frames: Vec<ReviewFrame>,
    },
}

/// A frame kept to show in a review, in the app data cache (see
/// [`crate::naming::review_frames_dir`]): the library keeps only the
/// meeting's own files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFrame {
    pub file: String,
    pub at_ms: u64,
}

/// Details captured while recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RecordingInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// The connection to the browser was lost before a normal stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// Whether the user's microphone was captured at all.
    #[serde(default)]
    pub mic_captured: bool,
}

/// How an imported file was brought into the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportInfo {
    pub original_path: String,
    #[serde(with = "crate::time::rfc3339")]
    pub imported_at: Timestamp,
    /// `copy` or `move`.
    pub mode: String,
}

/// A provider that was tried and failed before another one succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedAttempt {
    pub provider: String,
    pub model: String,
    pub error: String,
}

/// Which provider/model produced a derived artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub provider: String,
    pub model: String,
    #[serde(with = "crate::time::rfc3339")]
    pub at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Providers that failed first (fallback happened).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FailedAttempt>,
}

/// Why a meeting's date can't be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DateError {
    #[error("Only an imported recording's date can be changed.")]
    Recorded,
    /// It would end after its file was added, which can't be: a slip such as
    /// this year for last year.
    #[error("It would end after it was added.")]
    TooLate,
}

/// Contents of `meeting.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meeting {
    pub schema_version: u32,
    pub id: String,
    pub title: String,
    /// The title was set by a person (not derived from the meeting code or AI).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_is_custom: bool,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_url: Option<String>,
    #[serde(with = "crate::time::rfc3339")]
    pub started_at: Timestamp,
    /// The start was set by a person. Until then an imported file is dated
    /// by when it was last written to, which for a download is the day it
    /// was downloaded (see [`Meeting::set_started_at`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started_at_is_custom: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::time::rfc3339::option"
    )]
    pub ended_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracks: Option<Tracks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Set when the video was removed and only the audio kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_removed: Option<VideoRemoved>,
    /// The language asked for when the call was recorded (`None` =
    /// auto-detect); once transcribed, the one the provider heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<Participant>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub speakers: BTreeMap<String, Speaker>,
    /// Speakers joined into one, in the order it was done; a new transcript
    /// clears them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merges: Vec<SpeakerMerge>,
    /// Speaker pairs the user separated: the video never merges them again.
    /// A new transcript clears them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_apart: Vec<[String; 2]>,
    #[serde(default)]
    pub stages: Stages,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RecordingInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcription: Option<ProviderInfo>,
    /// Who wrote the main notes, `summary.md`. The other kinds and earlier
    /// versions tell it themselves (see [`crate::note_files`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ProviderInfo>,
    /// Who read the speakers' names from the video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub naming: Option<ProviderInfo>,
    /// Names read from the video, waiting for the user's review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names_review: Option<NamesReview>,
    /// What processing this meeting cost (one record per billed request).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<crate::usage::UsageRecord>,
    /// The user's tags, sorted without regard to case (see [`crate::tags`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl Meeting {
    /// A new meeting with a fresh ULID.
    pub fn new(title: impl Into<String>, source: Source, started_at: Timestamp) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: new_id(),
            title: title.into(),
            title_is_custom: false,
            source,
            platform: None,
            meeting_url: None,
            started_at,
            started_at_is_custom: false,
            ended_at: None,
            duration_ms: None,
            media: None,
            tracks: None,
            thumbnail: None,
            video_removed: None,
            language: None,
            participants: Vec::new(),
            speakers: BTreeMap::new(),
            merges: Vec::new(),
            kept_apart: Vec::new(),
            stages: Stages::default(),
            recording: None,
            import: None,
            transcription: None,
            summary: None,
            naming: None,
            names_review: None,
            usage: Vec::new(),
            tags: Vec::new(),
        }
    }

    /// Sets when an imported meeting started, as the user knows it; the end
    /// moves along, so the length stays. A recording made by Offrecord keeps
    /// the time its recorder took. The folder keeps its name (a folder is
    /// named once), and the date the file was added stays in `import`.
    pub fn set_started_at(&mut self, at: Timestamp) -> Result<(), DateError> {
        if self.source != Source::Imported {
            return Err(DateError::Recorded);
        }
        if at > self.latest_start() {
            return Err(DateError::TooLate);
        }
        let moved = at - self.started_at;
        self.ended_at = self
            .ended_at
            .map(|end| end.saturating_add(moved).unwrap_or(end));
        self.started_at = at;
        self.started_at_is_custom = true;
        Ok(())
    }

    /// The latest start an import can have: the recording had ended when
    /// its file was added (or, without a record of that, by now).
    pub fn latest_start(&self) -> Timestamp {
        let added = self
            .import
            .as_ref()
            .map_or_else(Timestamp::now, |i| i.imported_at);
        time::minus_ms(added, self.duration_ms.unwrap_or(0))
    }

    /// Loads `meeting.json` from a meeting folder.
    pub fn load(dir: &Path) -> io::Result<Self> {
        fsutil::read_json(&dir.join(MEETING_FILE))
    }

    /// Atomically writes `meeting.json` into a meeting folder. For a meeting
    /// that is being created; one in the library is changed with
    /// [`Meeting::update`].
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fsutil::write_json_atomic(&dir.join(MEETING_FILE), self)
    }

    /// Changes `meeting.json` in a meeting folder: loads it, applies `change`
    /// and saves the result if it differs. Writers of one meeting take turns,
    /// across threads and processes (the app, the MCP server, the CLI), so
    /// none saves an older copy over another's change. Returns the meeting as
    /// it is now and what `change` returned.
    ///
    /// The others wait meanwhile: prepare everything slow (a provider's
    /// answer, an ffmpeg run) before the call. `change` must not update the
    /// same meeting itself, it would wait for its own turn forever.
    pub fn update<T>(dir: &Path, change: impl FnOnce(&mut Self) -> T) -> io::Result<(Self, T)> {
        Self::update_from(dir, None, change)
    }

    /// [`Meeting::update`] for the end of a job: when `meeting.json` can't be
    /// read (a sync tool is replacing it), the change is applied to
    /// `last_known`, so the result of paid work is still saved. Not when the
    /// whole folder is gone: somebody renamed or deleted it, and it would come
    /// back with nothing else in it.
    pub fn update_or<T>(
        dir: &Path,
        last_known: Self,
        change: impl FnOnce(&mut Self) -> T,
    ) -> io::Result<(Self, T)> {
        Self::update_from(dir, Some(last_known), change)
    }

    /// Fails when the folder of a meeting that was changed before is gone:
    /// renamed or deleted while a job worked on it. Jobs ask before they save
    /// files. The folder itself doesn't tell, it comes back with the first file
    /// written into it; the lock file stays in a meeting's folder for good.
    pub fn check_there(dir: &Path) -> io::Result<()> {
        if dir.join(LOCK_FILE).exists() || dir.join(MEETING_FILE).exists() {
            return Ok(());
        }
        Err(io::Error::new(io::ErrorKind::NotFound, GONE))
    }

    /// Where the meeting's folder is now: `dir`, or its new place in the
    /// library after it was renamed there (found by `id`), so that a job that
    /// took minutes, and money, saves its result all the same.
    pub fn whereabouts(dir: &Path, id: &str) -> io::Result<PathBuf> {
        match Self::load(dir) {
            Ok(m) if m.id == id => return Ok(dir.to_path_buf()),
            // Another meeting has taken the old name.
            Ok(_) => {}
            // Only being replaced by a sync tool.
            Err(_) if Self::check_there(dir).is_ok() => return Ok(dir.to_path_buf()),
            Err(_) => {}
        }
        let gone = || io::Error::new(io::ErrorKind::NotFound, GONE);
        dir.parent()
            .and_then(Path::parent)
            .map(crate::index::scan_library)
            .unwrap_or_default()
            .into_iter()
            .find(|d| Self::load(d).is_ok_and(|m| m.id == id))
            .ok_or_else(gone)
    }

    /// Removes what a job left in `dir` when the meeting isn't there any more.
    pub fn clear_old_place(dir: &Path) {
        if Self::check_there(dir).is_err() {
            // Only when it is empty: anything else is not the job's.
            let _ = std::fs::remove_dir(dir);
        }
    }

    fn update_from<T>(
        dir: &Path,
        last_known: Option<Self>,
        change: impl FnOnce(&mut Self) -> T,
    ) -> io::Result<(Self, T)> {
        if last_known.is_some() {
            // Before the lock below, which would leave its file there.
            Self::check_there(dir)?;
        }
        // Threads queue here first: this works on drives without file locks,
        // and only another process can make the file lock below wait.
        let turn = turn(dir);
        let mut gave_up = turn.lock().unwrap_or_else(PoisonError::into_inner);
        let _lock = lock_in_turn(dir, &mut gave_up, LOCK_WAIT);
        let (mut meeting, on_disk) = match (Self::load(dir), last_known) {
            (Ok(m), _) => (m.clone(), Some(m)),
            (Err(_), Some(m)) => (m, None),
            (Err(e), None) => return Err(e),
        };
        let out = change(&mut meeting);
        if on_disk.as_ref() != Some(&meeting) {
            meeting.save(dir)?;
        }
        Ok((meeting, out))
    }
}

/// The turn of this process's threads to change one meeting, holding when it
/// last gave up on another process's lock.
type Turn = Arc<Mutex<Option<Instant>>>;

/// One turn per folder, so renaming a tag across the library doesn't hold up
/// an edit of another meeting. Entries stay: a path per meeting changed since
/// launch.
fn turn(dir: &Path) -> Turn {
    static TURNS: Mutex<BTreeMap<PathBuf, Turn>> = Mutex::new(BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    turns.entry(dir.to_path_buf()).or_default().clone()
}

/// [`lock_folder`] that waits only once for a process that hangs. A lock that
/// is free again is still taken within [`LOCK_GRACE`].
fn lock_in_turn(dir: &Path, gave_up: &mut Option<Instant>, wait: Duration) -> Option<File> {
    let stuck = gave_up.is_some_and(|at| at.elapsed() < LOCK_STUCK_FOR);
    let lock = lock_folder(dir, if stuck { LOCK_GRACE.min(wait) } else { wait });
    *gave_up = lock.is_none().then(Instant::now);
    lock
}

/// Locks a meeting folder against other processes until the file is dropped.
/// `None` when that isn't possible (a network drive without locks, a lock
/// file that belongs to someone else, a process that hangs while holding it).
/// The change goes on then: a rare lost edit is better than a library on such
/// a drive that can't be edited.
fn lock_folder(dir: &Path, wait: Duration) -> Option<File> {
    let give_up = |reason: &dyn std::fmt::Display| {
        tracing::warn!(dir = %dir.display(), "changing meeting.json without a lock: {reason}");
    };
    // Nothing is ever written to it, so sync tools copy it only once.
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .inspect_err(|e| give_up(e))
        .ok()?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(LOCK_RETRY);
            }
            Err(e) => {
                give_up(&e);
                return None;
            }
        }
    }
}

/// A new sortable unique id (ULID, lowercase).
pub fn new_id() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;

    #[test]
    fn round_trip_and_minimal_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Meeting::new("Weekly sync", Source::Recorded, Timestamp::now());
        m.platform = Some("google-meet".into());
        m.speakers.insert("me".into(), Speaker::new("Me", true));
        m.stages.finalize = Stage::done();
        m.save(dir.path()).unwrap();
        let loaded = Meeting::load(dir.path()).unwrap();
        assert_eq!(loaded, m);

        let raw = std::fs::read_to_string(dir.path().join(MEETING_FILE)).unwrap();
        assert!(raw.contains("\"source\": \"recorded\""));
        assert!(!raw.contains("\"import\""), "empty optionals are omitted");
    }

    #[test]
    fn a_stage_that_ends_the_app_is_not_resumed_forever() {
        let mut stage = Stage::default();
        for _ in 0..5 {
            assert!(stage.resume(), "waiting is not its fault");
        }
        for _ in 0..MAX_RESUMES {
            // The job marks it when it starts, and the pipeline again.
            stage.set(StageStatus::Running, None);
            stage.set(StageStatus::Running, None);
            assert!(stage.resume());
        }
        assert!(!stage.resume());
        assert_eq!(stage.status, StageStatus::Failed);
        // Asked for by hand, it starts over.
        stage.set(StageStatus::Running, None);
        assert!(stage.resume());
        stage.set(StageStatus::Done, None);
        assert_eq!(stage.resumes, 0);
        let json = serde_json::to_string(&stage).unwrap();
        assert!(!json.contains("resumes"));
    }

    /// A `meeting.json` with every time in it, as chrono wrote them before
    /// Offrecord moved to jiff: a fraction of 0, 3, 6 or 9 digits.
    const WRITTEN_BY_CHRONO: &str = r#"{
  "schema_version": 1,
  "id": "01kc0000000000000000000000",
  "title": "Weekly sync",
  "source": "imported",
  "started_at": "2026-12-08T09:04:52.123456Z",
  "ended_at": "2026-12-08T10:04:52.123456Z",
  "duration_ms": 3600000,
  "video_removed": { "at": "2026-12-09T08:00:00Z", "file": "video.mp4", "bytes": 10 },
  "speakers": { "s1": { "name": "Ann", "named_by": "video" } },
  "merges": [
    { "from": "s2", "into": "s1", "by": "user", "at": "2026-12-08T11:00:00.500Z" }
  ],
  "stages": {
    "finalize": { "status": "done", "updated_at": "2026-12-08T10:05:00.123456789Z" },
    "transcribe": { "status": "done", "updated_at": "2026-12-08T10:06:00.120Z" },
    "speakers": { "status": "done", "updated_at": "2026-12-08T10:07:00.000001Z" },
    "summarize": { "status": "failed", "error": "No key", "updated_at": "2026-12-08T10:08:00Z" }
  },
  "import": {
    "original_path": "/tmp/call.mp4",
    "imported_at": "2026-12-08T10:04:53.000000001Z",
    "mode": "copy"
  },
  "transcription": { "provider": "openai", "model": "m", "at": "2026-12-08T10:06:00.123Z" },
  "summary": { "provider": "anthropic", "model": "m", "at": "2026-12-08T10:08:00.123400Z" },
  "naming": { "provider": "anthropic", "model": "m", "at": "2026-12-08T10:07:00.999999999Z" },
  "names_review": {
    "info": { "provider": "anthropic", "model": "m", "at": "2026-12-08T10:07:00.250Z" },
    "frames_read": 3,
    "changes": []
  },
  "usage": [
    {
      "at": "2026-12-08T10:06:00.120Z",
      "kind": "transcription",
      "provider": "openai",
      "model": "m",
      "audio_ms": 3600000,
      "cost_usd": 0.36
    }
  ]
}"#;

    #[test]
    fn a_meeting_written_by_chrono_loads_and_saves_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MEETING_FILE);
        std::fs::write(&path, WRITTEN_BY_CHRONO).unwrap();
        let m = Meeting::load(dir.path()).unwrap();
        let at = |s: &str| s.parse::<Timestamp>().unwrap();
        assert_eq!(m.started_at, at("2026-12-08T09:04:52.123456Z"));
        assert_eq!(m.ended_at, Some(at("2026-12-08T10:04:52.123456Z")));
        assert_eq!(
            m.stages.finalize.updated_at,
            Some(at("2026-12-08T10:05:00.123456789Z"))
        );
        assert_eq!(m.usage[0].at, at("2026-12-08T10:06:00.120Z"));

        // Every time is written back as it was.
        m.save(dir.path()).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let old: serde_json::Value = serde_json::from_str(WRITTEN_BY_CHRONO).unwrap();
        assert_eq!(saved, old);

        // So is every time but the one a change sets.
        std::fs::write(&path, WRITTEN_BY_CHRONO).unwrap();
        Meeting::update(dir.path(), |m| m.title = "Renamed".into()).unwrap();
        let mut saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["title"], "Renamed");
        saved["title"] = old["title"].clone();
        assert_eq!(saved, old);
    }

    #[test]
    fn a_time_with_an_offset_is_read_in_utc() {
        let raw = WRITTEN_BY_CHRONO.replace(
            r#""started_at": "2026-12-08T09:04:52.123456Z""#,
            r#""started_at": "2026-12-08T11:04:52.123456+02:00""#,
        );
        let m: Meeting = serde_json::from_str(&raw).unwrap();
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["started_at"], "2026-12-08T09:04:52.123456Z");
    }

    fn saved_meeting() -> (tempfile::TempDir, Meeting) {
        let dir = tempfile::tempdir().unwrap();
        let m = Meeting::new("M", Source::Recorded, Timestamp::now());
        m.save(dir.path()).unwrap();
        (dir, m)
    }

    #[test]
    fn threads_changing_different_fields_lose_nothing() {
        let (tmp, _) = saved_meeting();
        change_different_fields_at_once(tmp.path());
        // Nor on a drive without file locks, where only the threads' own
        // queue keeps them apart.
        let (tmp, _) = saved_meeting();
        std::fs::create_dir(tmp.path().join(LOCK_FILE)).unwrap();
        change_different_fields_at_once(tmp.path());
    }

    fn change_different_fields_at_once(dir: &Path) {
        const ROUNDS: usize = 10;
        let start = std::sync::Barrier::new(4);
        // Each writer adds to its own field, so a lost change shows as a
        // missing entry, not only in the last round.
        let writer = |change: fn(&mut Meeting, usize)| {
            let start = &start;
            move || {
                start.wait();
                for i in 0..ROUNDS {
                    Meeting::update(dir, |m| change(m, i)).unwrap();
                }
            }
        };
        std::thread::scope(|s| {
            s.spawn(writer(|m, i| m.title.push_str(&format!(" {i}"))));
            s.spawn(writer(|m, i| m.tags.push(format!("T{i}"))));
            s.spawn(writer(|m, i| {
                let name = format!("Speaker {i}");
                let speaker = Speaker::new(name, false);
                m.speakers.insert(format!("s{i}"), speaker);
            }));
            s.spawn(writer(|m, i| {
                m.stages
                    .transcribe
                    .set(StageStatus::Running, Some(i.to_string()));
                m.duration_ms = Some(m.duration_ms.unwrap_or(0) + 1);
            }));
        });
        let m = Meeting::load(dir).unwrap();
        assert_eq!(m.title, "M 0 1 2 3 4 5 6 7 8 9");
        assert_eq!(m.tags.len(), ROUNDS);
        assert_eq!(m.speakers.len(), ROUNDS);
        assert_eq!(m.duration_ms, Some(ROUNDS as u64));
        assert_eq!(m.stages.transcribe.error.as_deref(), Some("9"));
    }

    #[test]
    fn a_folder_renamed_during_a_job_does_not_come_back() {
        let (tmp, _) = saved_meeting();
        let dir = tmp.path().join("2026/Call");
        std::fs::create_dir_all(&dir).unwrap();
        Meeting::new("Call", Source::Recorded, Timestamp::now())
            .save(&dir)
            .unwrap();
        let (known, ()) = Meeting::update(&dir, |_| ()).unwrap();

        // Unreadable for a moment: the result is saved.
        std::fs::write(dir.join(MEETING_FILE), "{").unwrap();
        Meeting::update_or(&dir, known.clone(), |m| m.title = "Done".into()).unwrap();
        assert_eq!(Meeting::load(&dir).unwrap().title, "Done");

        let renamed = tmp.path().join("2026/Renamed");
        std::fs::rename(&dir, &renamed).unwrap();
        assert!(Meeting::update_or(&dir, known.clone(), |m| m.title = "Ghost".into()).is_err());
        assert!(!dir.exists());
        // Nor when a temp file of the job made the folder again.
        std::fs::create_dir_all(dir.join(".work")).unwrap();
        for _ in 0..2 {
            let ghost = Meeting::update_or(&dir, known.clone(), |m| m.title = "Ghost".into());
            assert!(ghost.is_err());
        }
        assert!(!dir.join(MEETING_FILE).exists());
        assert_eq!(Meeting::load(&renamed).unwrap().title, "Done");

        // The job finds it by its id, and puts its things away.
        let now = Meeting::whereabouts(&dir, &known.id).unwrap();
        assert_eq!(now, renamed);
        std::fs::remove_dir(dir.join(".work")).unwrap();
        Meeting::clear_old_place(&dir);
        Meeting::clear_old_place(&renamed);
        assert!(!dir.exists() && renamed.exists());
        // Another meeting that took the old name is left alone.
        let other = Meeting::new("Call", Source::Recorded, Timestamp::now());
        other.save(&dir).unwrap();
        assert_eq!(Meeting::whereabouts(&dir, &known.id).unwrap(), renamed);
        assert_eq!(Meeting::whereabouts(&dir, &other.id).unwrap(), dir);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&renamed).unwrap();
        assert!(Meeting::whereabouts(&dir, &known.id).is_err());
    }

    #[test]
    fn update_saves_only_changes() {
        let (tmp, m) = saved_meeting();
        let path = tmp.path().join(MEETING_FILE);
        // Formatted by hand: a save would rewrite it.
        let by_hand = serde_json::to_string(&m).unwrap();
        std::fs::write(&path, &by_hand).unwrap();
        let (same, out) = Meeting::update(tmp.path(), |m| m.title.len()).unwrap();
        assert_eq!((same, out), (m, 1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), by_hand);

        let (now, ()) = Meeting::update(tmp.path(), |m| m.title = "New".into()).unwrap();
        assert_eq!(now.title, "New");
        assert_eq!(Meeting::load(tmp.path()).unwrap(), now);
    }

    #[test]
    fn update_needs_a_meeting_unless_given_one() {
        let (tmp, m) = saved_meeting();
        let gone = tmp.path().join("gone");
        let err = Meeting::update(&gone, |_| ()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!gone.exists());

        std::fs::write(tmp.path().join(MEETING_FILE), "{\"id\":").unwrap();
        assert!(Meeting::update(tmp.path(), |_| ()).is_err());
        Meeting::update_or(tmp.path(), m, |m| m.tags.push("x".into())).unwrap();
        assert_eq!(Meeting::load(tmp.path()).unwrap().tags, ["x"]);
    }

    #[test]
    fn update_waits_for_the_lock_of_another_process() {
        let (tmp, _) = saved_meeting();
        // A lock belongs to the open file, so one taken here holds up the
        // update like another process's.
        let lock = lock_folder(tmp.path(), Duration::ZERO).unwrap();
        assert!(lock_folder(tmp.path(), Duration::from_millis(30)).is_none());
        std::thread::scope(|s| {
            let update =
                s.spawn(|| Meeting::update(tmp.path(), |m| m.tags.push("mine".into())).unwrap());
            std::thread::sleep(Duration::from_millis(100));
            let mut theirs = Meeting::load(tmp.path()).unwrap();
            assert!(theirs.tags.is_empty(), "the update waits");
            theirs.title = "Theirs".into();
            theirs.save(tmp.path()).unwrap();
            drop(lock);
            let (m, ()) = update.join().unwrap();
            assert_eq!((m.title.as_str(), m.tags.len()), ("Theirs", 1));
        });
    }

    #[test]
    fn a_process_that_hangs_is_waited_for_once() {
        let (tmp, _) = saved_meeting();
        let theirs = lock_folder(tmp.path(), Duration::ZERO).unwrap();
        let mut gave_up = None;
        let wait = Duration::from_millis(100);
        let started = Instant::now();
        assert!(lock_in_turn(tmp.path(), &mut gave_up, wait).is_none());
        assert!(started.elapsed() >= wait);
        let started = Instant::now();
        assert!(lock_in_turn(tmp.path(), &mut gave_up, LOCK_WAIT).is_none());
        assert!(started.elapsed() < LOCK_WAIT);

        drop(theirs);
        assert!(lock_in_turn(tmp.path(), &mut gave_up, wait).is_some());
        assert!(gave_up.is_none());
    }

    #[test]
    fn a_lock_freed_while_waiting_once_is_taken() {
        // A child process that is starting holds the lock a moment longer
        // than the process that dropped it.
        let (tmp, _) = saved_meeting();
        let mut gave_up = Some(Instant::now());
        let child = lock_folder(tmp.path(), Duration::ZERO).unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                drop(child);
            });
            assert!(lock_in_turn(tmp.path(), &mut gave_up, LOCK_WAIT).is_some());
        });
        assert!(gave_up.is_none());
    }

    #[test]
    fn update_works_where_locking_does_not() {
        let (tmp, _) = saved_meeting();
        std::fs::create_dir(tmp.path().join(LOCK_FILE)).unwrap();
        assert!(lock_folder(tmp.path(), LOCK_WAIT).is_none());
        Meeting::update(tmp.path(), |m| m.title = "New".into()).unwrap();
        assert_eq!(Meeting::load(tmp.path()).unwrap().title, "New");
    }

    #[test]
    fn an_imported_meeting_takes_the_date_it_was_recorded() {
        let added = Timestamp::now();
        let hour = SignedDuration::from_hours(1);
        let mut m = Meeting::new("Call", Source::Imported, added - hour);
        m.ended_at = Some(added);
        let at: Timestamp = "2025-03-04T10:00:00Z".parse().unwrap();
        m.set_started_at(at).unwrap();
        assert_eq!(m.started_at, at);
        assert_eq!(m.ended_at, Some(at + hour));
        assert!(m.started_at_is_custom);

        let raw = serde_json::to_string(&m).unwrap();
        assert!(raw.contains("\"started_at_is_custom\":true"));
        let untouched = Meeting::new("Call", Source::Imported, added);
        let raw = serde_json::to_string(&untouched).unwrap();
        assert!(!raw.contains("started_at_is_custom"), "left out until set");
    }

    #[test]
    fn a_date_is_refused_for_recordings_and_after_the_import() {
        let mut recorded = Meeting::new("Call", Source::Recorded, Timestamp::now());
        let at = recorded.started_at - SignedDuration::from_hours(3 * 24);
        assert_eq!(recorded.set_started_at(at), Err(DateError::Recorded));

        // An hour long, added a week ago: it ended by then.
        let hour = SignedDuration::from_hours(1);
        let added = Timestamp::now() - SignedDuration::from_hours(7 * 24);
        let mut imported = Meeting::new("Call", Source::Imported, added - hour);
        imported.duration_ms = Some(3_600_000);
        imported.import = Some(ImportInfo {
            original_path: "/tmp/call.m4a".into(),
            imported_at: added,
            mode: "copy".into(),
        });
        let before = imported.clone();
        let late = added - hour + SignedDuration::from_mins(1);
        assert_eq!(imported.set_started_at(late), Err(DateError::TooLate));
        assert_eq!(imported, before, "nothing changes");
        imported.set_started_at(added - hour).unwrap();

        // Without a record of the import, it ended by now.
        let mut bare = Meeting::new("Call", Source::Imported, Timestamp::now() - hour);
        bare.duration_ms = Some(60_000);
        let ahead = Timestamp::now() + SignedDuration::from_mins(5);
        assert_eq!(bare.set_started_at(ahead), Err(DateError::TooLate));
    }

    #[test]
    fn ids_are_unique_and_lowercase() {
        let a = new_id();
        let b = new_id();
        assert_ne!(a, b);
        assert_eq!(a, a.to_lowercase());
        assert_eq!(a.len(), 26);
    }
}
