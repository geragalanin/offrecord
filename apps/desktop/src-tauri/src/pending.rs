//! Recordings that are not in the library yet: still recording, or stopped
//! and being turned into a meeting (that takes a minute or two for a long
//! call). The library shows them as cards right away, so a finished call
//! never looks lost while it is processed.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use offrecord_core::finalize::title_from_page;
use offrecord_core::protocol::RecordingMode;
use offrecord_core::staging::{SessionState, StagedSession};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingState {
    /// Still recording (or waiting for the recorder to reconnect).
    Recording,
    /// Stopped and queued or being saved into the library.
    Processing,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingRecording {
    /// Staging session id; the meeting keeps it.
    pub id: String,
    /// The title the meeting will get.
    pub title: String,
    pub platform: String,
    pub started_at: String,
    /// Known once the recording stopped.
    pub duration_ms: Option<u64>,
    pub media_kind: &'static str,
    pub state: PendingState,
}

/// Cards for staged sessions, newest first. `queued` holds the sessions the
/// finalize job has picked up (finalizing locks the session, which would
/// otherwise read as recording). Failed ones are left out: the library has
/// its own notice for them.
pub fn pending_recordings(
    sessions: &[StagedSession],
    queued: &BTreeSet<String>,
) -> Vec<PendingRecording> {
    let mut out: Vec<PendingRecording> = sessions
        .iter()
        .filter_map(|s| {
            let state = match s.state {
                SessionState::Failed => return None,
                _ if queued.contains(&s.id) => PendingState::Processing,
                SessionState::Recording => PendingState::Recording,
                SessionState::Completed | SessionState::Interrupted => PendingState::Processing,
            };
            let info = &s.session.as_ref()?.info;
            let ended_ms = match (&s.progress.stop, state) {
                (Some(stop), _) => Some(stop.ended_at_ms),
                (None, PendingState::Processing) => Some(s.progress.updated_at.timestamp_millis()),
                (None, PendingState::Recording) => None,
            };
            Some(PendingRecording {
                id: s.id.clone(),
                title: title_from_page(
                    &info.platform,
                    info.title.as_deref(),
                    info.meeting_code.as_deref(),
                ),
                platform: info.platform.clone(),
                started_at: DateTime::<Utc>::from_timestamp_millis(info.started_at_ms)
                    .unwrap_or_default()
                    .to_rfc3339(),
                duration_ms: ended_ms
                    .map(|end| end.saturating_sub(info.started_at_ms).max(0) as u64),
                media_kind: match info.mode {
                    RecordingMode::Video => "video",
                    RecordingMode::Audio => "audio",
                },
                state,
            })
        })
        .collect();
    out.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use offrecord_core::protocol::StartInfo;
    use offrecord_core::staging::{Progress, SessionFile, StopInfo};

    use super::*;

    const START_MS: i64 = 1_796_720_692_754;

    fn session(id: &str, state: SessionState, stop: Option<i64>, started: bool) -> StagedSession {
        StagedSession {
            id: id.into(),
            dir: PathBuf::from("/tmp").join(id),
            session: started.then(|| SessionFile {
                session_id: id.into(),
                created_at: Utc::now(),
                info: StartInfo {
                    platform: "microsoft-teams".into(),
                    meeting_url: None,
                    meeting_code: None,
                    title: Some("Weekly sync | Microsoft Teams".into()),
                    started_at_ms: START_MS,
                    mode: RecordingMode::Audio,
                    mime_type: "audio/webm;codecs=opus".into(),
                    language: None,
                    mic_captured: true,
                    client: None,
                },
            }),
            progress: Progress {
                completed: stop.is_some(),
                stop: stop.map(|ended_at_ms| StopInfo {
                    ended_at_ms,
                    reason: "call_ended".into(),
                }),
                ..Progress::default()
            },
            state,
        }
    }

    #[test]
    fn shows_recording_and_processing_sessions() {
        let sessions = [
            session("a", SessionState::Recording, None, true),
            session(
                "b",
                SessionState::Completed,
                Some(START_MS + 3_373_253),
                true,
            ),
            session("c", SessionState::Failed, Some(START_MS + 1_000), true),
            session("d", SessionState::Completed, Some(START_MS + 1_000), false),
        ];
        let cards = pending_recordings(&sessions, &BTreeSet::new());
        let states: Vec<_> = cards.iter().map(|c| (c.id.as_str(), c.state)).collect();
        assert_eq!(
            states,
            [
                ("a", PendingState::Recording),
                ("b", PendingState::Processing)
            ]
        );
        assert_eq!(cards[0].duration_ms, None);
        assert_eq!(cards[1].duration_ms, Some(3_373_253));
        assert_eq!(cards[1].title, "Weekly sync");
        assert_eq!(cards[1].media_kind, "audio");
    }

    #[test]
    fn a_session_being_finalized_is_processing() {
        // Finalizing an interrupted session holds its lock, so on disk it
        // looks like it is recording.
        let sessions = [session("a", SessionState::Recording, None, true)];
        let queued = BTreeSet::from(["a".to_string()]);
        let cards = pending_recordings(&sessions, &queued);
        assert_eq!(cards[0].state, PendingState::Processing);
        assert!(cards[0].duration_ms.is_some());
    }
}
