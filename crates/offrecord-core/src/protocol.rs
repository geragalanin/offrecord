//! Messages exchanged between the browser extension and `offrecord-host` over
//! Chrome native messaging. Mirrored in TypeScript by `packages/protocol`.
//!
//! Every message that changes state on disk carries a `seq` number. The host
//! applies `seq == last + 1`, re-acknowledges duplicates (`seq <= last`) without
//! applying them, and rejects gaps. The extension keeps every message until it
//! is acknowledged and resends from `next_seq` after reconnecting.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Bump when messages change incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;

/// Recording mode chosen by the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    /// Picture and sound; the default for every service.
    #[default]
    Video,
    /// Sound only.
    Audio,
}

/// Metadata sent once when a recording starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartInfo {
    /// e.g. `google-meet`.
    pub platform: String,
    #[serde(default)]
    pub meeting_url: Option<String>,
    #[serde(default)]
    pub meeting_code: Option<String>,
    /// Best-effort title read from the meeting page.
    #[serde(default)]
    pub title: Option<String>,
    /// Wall clock (Unix ms) at which the recorder started.
    pub started_at_ms: i64,
    pub mode: RecordingMode,
    /// MIME type used by `MediaRecorder`, e.g. `video/mp4;codecs=avc1,mp4a.40.2`.
    pub mime_type: String,
    /// Requested transcription language (`None` = auto).
    #[serde(default)]
    pub language: Option<String>,
    /// Whether the microphone is part of the recording (left channel).
    #[serde(default)]
    pub mic_captured: bool,
    /// Extension name/version, for diagnostics.
    #[serde(default)]
    pub client: Option<String>,
}

/// Messages from the extension to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Opens (or resumes) a session on this connection.
    Hello {
        protocol: u32,
        session_id: String,
    },
    /// Asks for host/library status; allowed before `hello`.
    Status,
    Start {
        seq: u64,
        info: StartInfo,
    },
    /// A piece of the media file. `segment` starts at 0 and increases each time
    /// the recorder restarts (each segment begins with a container header).
    Chunk {
        seq: u64,
        segment: u32,
        /// Base64-encoded bytes.
        data: String,
    },
    /// A line for `timeline.jsonl` (clock sync, pause/resume, mute changes...).
    Timeline {
        seq: u64,
        event: serde_json::Value,
    },
    /// A line for `speaker-hints.jsonl` (participants, active speaker).
    Hint {
        seq: u64,
        event: serde_json::Value,
    },
    /// Normal end of the recording.
    Stop {
        seq: u64,
        ended_at_ms: i64,
        reason: String,
    },
}

impl ClientMessage {
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Start { seq, .. }
            | Self::Chunk { seq, .. }
            | Self::Timeline { seq, .. }
            | Self::Hint { seq, .. }
            | Self::Stop { seq, .. } => Some(*seq),
            Self::Hello { .. } | Self::Status => None,
        }
    }
}

/// Error codes sent to the extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ProtocolMismatch,
    BadRequest,
    NoSession,
    SequenceGap,
    NotStarted,
    AlreadyCompleted,
    /// `hello` for a session the app already moved into the library. Not
    /// fatal: everything was saved, including the stop. Fatal: the app saved
    /// it after the recorder went silent, so later data has nowhere to go.
    AlreadySaved,
    /// `hello` for a session another process holds, most often the app
    /// finalizing it. Not fatal and worth retrying for as long as it lasts:
    /// once the app is done, `hello` gets `already_saved`.
    SessionBusy,
    Io,
    LowDiskSpace,
}

/// Messages from the host to the extension (each must stay well below 1 MB).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Ready {
        protocol: u32,
        session_id: String,
        /// The next `seq` the host expects.
        next_seq: u64,
        /// The session already existed on disk (reconnect).
        resumed: bool,
        completed: bool,
    },
    Ack {
        seq: u64,
    },
    Status {
        protocol: u32,
        host_version: String,
        library_configured: bool,
        /// Free bytes on the volume that holds in-progress recordings.
        staging_free_bytes: Option<u64>,
        /// Free bytes on the volume that holds the library.
        library_free_bytes: Option<u64>,
        /// Video or audio only per service (Settings → Calls), keyed like
        /// `StartInfo.platform`; services not listed record video. Always
        /// sent, so the extension can tell an older app (no field) from one
        /// where everything records video.
        #[serde(default)]
        modes: BTreeMap<String, RecordingMode>,
    },
    Error {
        code: ErrorCode,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
        /// The session cannot continue (the extension should stop recording).
        fatal: bool,
    },
}

/// Session ids are generated by the extension; accept only safe characters so
/// they can be used as directory names.
pub fn is_valid_session_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_matches_typescript_protocol() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"type":"chunk","seq":3,"segment":0,"data":"AAEC"}"#).unwrap();
        assert_eq!(m.seq(), Some(3));

        let ack = serde_json::to_string(&HostMessage::Ack { seq: 3 }).unwrap();
        assert_eq!(ack, r#"{"type":"ack","seq":3}"#);

        let status: ClientMessage = serde_json::from_str(r#"{"type":"status"}"#).unwrap();
        assert_eq!(status, ClientMessage::Status);
    }

    #[test]
    fn session_id_validation() {
        assert!(is_valid_session_id("01jf3k9w2x7c4v5b6n8m0q1r2s"));
        assert!(!is_valid_session_id("../../etc"));
        assert!(!is_valid_session_id("short"));
        assert!(!is_valid_session_id("UPPERCASE-NOT-ALLOWED"));
    }
}
