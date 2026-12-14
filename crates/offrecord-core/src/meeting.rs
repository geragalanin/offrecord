//! `meeting.json`: the per-meeting metadata file that is the source of truth
//! for a meeting folder in the library.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fsutil;

/// File name of the metadata file inside a meeting folder.
pub const MEETING_FILE: &str = "meeting.json";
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl Stage {
    pub fn done() -> Self {
        Self {
            status: StageStatus::Done,
            error: None,
            updated_at: Some(Utc::now()),
        }
    }

    pub fn set(&mut self, status: StageStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        self.updated_at = Some(Utc::now());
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
    pub at: DateTime<Utc>,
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
    pub at: DateTime<Utc>,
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
    /// Participants seen in the frames, for a meeting whose call page listed
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<Participant>,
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
    pub imported_at: DateTime<Utc>,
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
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Providers that failed first (fallback happened).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FailedAttempt>,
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
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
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
    /// Requested transcription language (`None` = auto-detect).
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
}

impl Meeting {
    /// A new meeting with a fresh ULID.
    pub fn new(title: impl Into<String>, source: Source, started_at: DateTime<Utc>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: new_id(),
            title: title.into(),
            title_is_custom: false,
            source,
            platform: None,
            meeting_url: None,
            started_at,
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
        }
    }

    /// Loads `meeting.json` from a meeting folder.
    pub fn load(dir: &Path) -> std::io::Result<Self> {
        fsutil::read_json(&dir.join(MEETING_FILE))
    }

    /// Atomically writes `meeting.json` into a meeting folder.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fsutil::write_json_atomic(&dir.join(MEETING_FILE), self)
    }
}

/// A new sortable unique id (ULID, lowercase).
pub fn new_id() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_minimal_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Meeting::new("Weekly sync", Source::Recorded, Utc::now());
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
    fn ids_are_unique_and_lowercase() {
        let a = new_id();
        let b = new_id();
        assert_ne!(a, b);
        assert_eq!(a, a.to_lowercase());
        assert_eq!(a.len(), 26);
    }
}
