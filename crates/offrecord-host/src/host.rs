//! Message handling, independent of stdin/stdout so it can be tested.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use offrecord_core::protocol::{
    ClientMessage, ErrorCode, HostMessage, PROTOCOL_VERSION, RecordingMode,
};
use offrecord_core::staging::{AlreadySaved, Applied, SessionWriter};

/// Stop accepting media below this much free space on the staging volume.
const MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
/// Check free space every this many chunks (about once per 30 s).
const DISK_CHECK_EVERY: u64 = 30;

pub struct Host {
    staging: PathBuf,
    library: Option<PathBuf>,
    /// Video or audio only per service, reported in `status`.
    modes: BTreeMap<String, RecordingMode>,
    session: Option<SessionWriter>,
    /// The session a `stop` completed and released on this connection: later
    /// messages are acknowledged, and the log still names it.
    finished: Option<String>,
    chunks_since_check: u64,
    completed_now: bool,
}

fn error(
    code: ErrorCode,
    message: impl Into<String>,
    seq: Option<u64>,
    fatal: bool,
) -> HostMessage {
    HostMessage::Error {
        code,
        message: message.into(),
        seq,
        fatal,
    }
}

/// Answer to a message that comes after the recording completed: a mute
/// toggled while the extension waits for the stop's ack. There is nothing left
/// to change. An error would make the extension reconnect (`no_session`) and
/// open the session again while the app finalizes it, or show the user an
/// error (`already_completed`).
fn after_stop(seq: Option<u64>) -> HostMessage {
    HostMessage::Ack {
        seq: seq.unwrap_or(0),
    }
}

/// Free bytes on the volume holding `path` (or its nearest existing ancestor).
fn free_bytes(path: &Path) -> Option<u64> {
    let mut p = Some(path);
    while let Some(dir) = p {
        if dir.exists() {
            return fs4::available_space(dir).ok();
        }
        p = dir.parent();
    }
    None
}

impl Host {
    pub fn new(staging: PathBuf, library: Option<PathBuf>) -> Self {
        Self {
            staging,
            library,
            modes: BTreeMap::new(),
            session: None,
            finished: None,
            chunks_since_check: 0,
            completed_now: false,
        }
    }

    /// The per-service choice from Settings → Calls, so the extension can
    /// preselect it.
    pub fn with_modes(mut self, modes: BTreeMap<String, RecordingMode>) -> Self {
        self.modes = modes;
        self
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session
            .as_ref()
            .map(|s| s.id())
            .or(self.finished.as_deref())
    }

    /// True once after a `stop` message completed the session.
    pub fn take_completed(&mut self) -> bool {
        std::mem::take(&mut self.completed_now)
    }

    pub fn handle_bytes(&mut self, bytes: &[u8]) -> Vec<HostMessage> {
        match serde_json::from_slice::<ClientMessage>(bytes) {
            Ok(msg) => self.handle(msg),
            Err(e) => vec![error(
                ErrorCode::BadRequest,
                format!("invalid message: {e}"),
                None,
                false,
            )],
        }
    }

    pub fn handle(&mut self, msg: ClientMessage) -> Vec<HostMessage> {
        match msg {
            ClientMessage::Status => vec![self.status()],
            ClientMessage::Hello {
                protocol,
                session_id,
            } => vec![self.hello(protocol, &session_id)],
            other => vec![self.apply(other)],
        }
    }

    fn status(&self) -> HostMessage {
        let library_configured = self.library.as_ref().is_some_and(|l| l.is_dir());
        HostMessage::Status {
            protocol: PROTOCOL_VERSION,
            host_version: env!("CARGO_PKG_VERSION").to_string(),
            library_configured,
            staging_free_bytes: free_bytes(&self.staging),
            library_free_bytes: self.library.as_deref().and_then(free_bytes),
            modes: self.modes.clone(),
        }
    }

    fn hello(&mut self, protocol: u32, session_id: &str) -> HostMessage {
        if protocol != PROTOCOL_VERSION {
            return error(
                ErrorCode::ProtocolMismatch,
                format!("host speaks protocol {PROTOCOL_VERSION}, extension sent {protocol}"),
                None,
                true,
            );
        }
        if self.session.as_ref().is_some_and(|s| s.id() == session_id) {
            let s = self.session.as_ref().expect("checked");
            return HostMessage::Ready {
                protocol: PROTOCOL_VERSION,
                session_id: session_id.to_string(),
                next_seq: s.next_seq(),
                resumed: true,
                completed: s.is_completed(),
            };
        }
        // Release any previous session before opening another one.
        self.session = None;
        self.finished = None;

        // A previous host process may still be exiting and holding the lock.
        let mut attempt = 0;
        let opened = loop {
            match SessionWriter::open(&self.staging, session_id) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && attempt < 20 => {
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                other => break other,
            }
        };
        match opened {
            Ok((writer, resumed)) => {
                tracing::info!(
                    session_id,
                    resumed,
                    next_seq = writer.next_seq(),
                    "session opened"
                );
                let reply = HostMessage::Ready {
                    protocol: PROTOCOL_VERSION,
                    session_id: session_id.to_string(),
                    next_seq: writer.next_seq(),
                    resumed,
                    completed: writer.is_completed(),
                };
                self.session = Some(writer);
                reply
            }
            Err(e) => {
                if let Some(saved) = AlreadySaved::from_io(&e) {
                    tracing::info!(session_id, "session already saved: {saved}");
                    let code = match saved {
                        // The extension takes `already_saved` for saved.
                        AlreadySaved::Empty => ErrorCode::NoSession,
                        _ => ErrorCode::AlreadySaved,
                    };
                    let fatal = saved != AlreadySaved::Completed;
                    return error(code, saved.to_string(), None, fatal);
                }
                tracing::warn!(session_id, "cannot open session: {e}");
                let fatal = e.kind() == std::io::ErrorKind::InvalidInput;
                let code = if fatal {
                    ErrorCode::BadRequest
                } else if e.kind() == std::io::ErrorKind::WouldBlock {
                    ErrorCode::SessionBusy
                } else {
                    ErrorCode::Io
                };
                error(code, e.to_string(), None, fatal)
            }
        }
    }

    fn apply(&mut self, msg: ClientMessage) -> HostMessage {
        let seq = msg.seq();
        let Some(session) = self.session.as_mut() else {
            if self.finished.is_some() {
                return after_stop(seq);
            }
            return error(ErrorCode::NoSession, "send hello first", seq, false);
        };
        let is_stop = matches!(msg, ClientMessage::Stop { .. });
        if session.is_completed() && !is_stop {
            // The same mute, resent after a reconnect to the completed
            // session.
            return after_stop(seq);
        }

        if matches!(msg, ClientMessage::Chunk { .. }) {
            self.chunks_since_check += 1;
            if self.chunks_since_check >= DISK_CHECK_EVERY {
                self.chunks_since_check = 0;
                if free_bytes(session.dir()).is_some_and(|b| b < MIN_FREE_BYTES) {
                    tracing::warn!("low disk space");
                    return error(
                        ErrorCode::LowDiskSpace,
                        "less than 500 MB of free disk space left",
                        seq,
                        true,
                    );
                }
            }
        }

        match session.apply(&msg) {
            Ok(applied) => {
                if is_stop && applied == Applied::New {
                    tracing::info!(session = session.id(), "recording completed");
                    self.completed_now = true;
                }
                if is_stop && session.is_completed() {
                    // Release the session lock now: the app finalizes a
                    // completed session at once, while this process will
                    // still wake the app and wait for the extension to hang
                    // up.
                    self.finished = Some(session.id().to_string());
                    self.session = None;
                }
                HostMessage::Ack {
                    seq: seq.unwrap_or(0),
                }
            }
            Err(e) => {
                tracing::warn!(?seq, code = ?e.code, "{}", e.message);
                error(e.code, e.message, seq, e.fatal)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use offrecord_core::staging::{SessionState, StagedSession};

    const ID: &str = "01jf3k9w2x7c4v5b6n8m0q1r2s";

    fn send(host: &mut Host, json: &str) -> HostMessage {
        let mut out = host.handle_bytes(json.as_bytes());
        assert_eq!(out.len(), 1);
        out.remove(0)
    }

    fn start_json(seq: u64) -> String {
        format!(
            r#"{{"type":"start","seq":{seq},"info":{{"platform":"google-meet","started_at_ms":1,"mode":"video","mime_type":"video/webm","mic_captured":true}}}}"#
        )
    }

    #[test]
    fn full_session_and_reconnect() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = tmp.path().join("staging");

        let mut h = Host::new(staging.clone(), None);
        assert!(matches!(
            send(&mut h, r#"{"type":"chunk","seq":1,"segment":0,"data":""}"#),
            HostMessage::Error {
                code: ErrorCode::NoSession,
                ..
            }
        ));
        let ready = send(
            &mut h,
            &format!(r#"{{"type":"hello","protocol":1,"session_id":"{ID}"}}"#),
        );
        assert!(matches!(
            ready,
            HostMessage::Ready {
                next_seq: 1,
                resumed: false,
                ..
            }
        ));
        assert_eq!(send(&mut h, &start_json(1)), HostMessage::Ack { seq: 1 });
        assert_eq!(
            send(
                &mut h,
                r#"{"type":"chunk","seq":2,"segment":0,"data":"AAEC"}"#
            ),
            HostMessage::Ack { seq: 2 }
        );
        drop(h); // connection lost (service worker restart)

        let mut h = Host::new(staging.clone(), None);
        let ready = send(
            &mut h,
            &format!(r#"{{"type":"hello","protocol":1,"session_id":"{ID}"}}"#),
        );
        assert!(matches!(
            ready,
            HostMessage::Ready {
                next_seq: 3,
                resumed: true,
                ..
            }
        ));
        // The extension resends the unacknowledged tail; duplicates are acked.
        assert_eq!(
            send(
                &mut h,
                r#"{"type":"chunk","seq":2,"segment":0,"data":"AAEC"}"#
            ),
            HostMessage::Ack { seq: 2 }
        );
        assert_eq!(
            send(
                &mut h,
                r#"{"type":"stop","seq":3,"ended_at_ms":2,"reason":"user"}"#
            ),
            HostMessage::Ack { seq: 3 }
        );
        assert!(h.take_completed());
        assert!(!h.take_completed());
        // The app can finalize while this host still runs.
        let s = StagedSession::read(&staging.join(ID)).unwrap();
        let _finalizing = s.lock().unwrap();
        assert_eq!(h.session_id(), Some(ID));
        // A mute after the stop is acknowledged, not answered with
        // `no_session`, which would make the extension reconnect.
        let mute = r#"{"type":"timeline","seq":4,"event":{"kind":"mute","muted":true}}"#;
        assert_eq!(send(&mut h, mute), HostMessage::Ack { seq: 4 });
        drop(_finalizing);

        // The same mute, resent to the completed session after a reconnect.
        let mut h2 = Host::new(staging.clone(), None);
        let ready = send(
            &mut h2,
            &format!(r#"{{"type":"hello","protocol":1,"session_id":"{ID}"}}"#),
        );
        assert!(matches!(
            ready,
            HostMessage::Ready {
                completed: true,
                ..
            }
        ));
        assert_eq!(send(&mut h2, mute), HostMessage::Ack { seq: 4 });
        drop(h2);

        // A new hello forgets the finished session: if it fails, later
        // messages are refused, not acknowledged and dropped.
        let other = "01jf3k9w2x7c4v5b6n8m0q1r2t";
        let held = SessionWriter::open(&staging, other).unwrap();
        let refused = send(
            &mut h,
            &format!(r#"{{"type":"hello","protocol":1,"session_id":"{other}"}}"#),
        );
        assert!(matches!(refused, HostMessage::Error { .. }));
        drop(held);
        assert!(matches!(
            send(&mut h, &start_json(1)),
            HostMessage::Error {
                code: ErrorCode::NoSession,
                ..
            }
        ));
        drop(h);

        let s = StagedSession::read(&staging.join(ID)).unwrap();
        assert_eq!(s.state, SessionState::Completed);
        assert_eq!(
            std::fs::read(staging.join(ID).join("segment-000.webm")).unwrap(),
            [0, 1, 2]
        );
    }

    #[test]
    fn a_reconnect_after_the_app_saved_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let hello = format!(r#"{{"type":"hello","protocol":1,"session_id":"{ID}"}}"#);
        for (ended, expected, fatal) in [
            (AlreadySaved::Completed, ErrorCode::AlreadySaved, false),
            (AlreadySaved::Interrupted, ErrorCode::AlreadySaved, true),
            (AlreadySaved::Empty, ErrorCode::NoSession, true),
        ] {
            offrecord_core::staging::mark_finalized(tmp.path(), ID, ended).unwrap();
            let mut h = Host::new(tmp.path().to_path_buf(), None);
            assert!(matches!(
                send(&mut h, &hello),
                HostMessage::Error {
                    code,
                    fatal: f,
                    ..
                } if f == fatal && code == expected
            ));
            assert!(!tmp.path().join(ID).exists());
        }
    }

    #[test]
    fn a_session_another_process_holds_is_busy() {
        let tmp = tempfile::tempdir().unwrap();
        let _app = SessionWriter::open(tmp.path(), ID).unwrap();
        let mut h = Host::new(tmp.path().to_path_buf(), None);
        let hello = format!(r#"{{"type":"hello","protocol":1,"session_id":"{ID}"}}"#);
        assert!(matches!(
            send(&mut h, &hello),
            HostMessage::Error {
                code: ErrorCode::SessionBusy,
                fatal: false,
                ..
            }
        ));
    }

    #[test]
    fn rejects_wrong_protocol_and_bad_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = Host::new(tmp.path().to_path_buf(), None);
        assert!(matches!(
            send(
                &mut h,
                &format!(r#"{{"type":"hello","protocol":99,"session_id":"{ID}"}}"#)
            ),
            HostMessage::Error {
                code: ErrorCode::ProtocolMismatch,
                fatal: true,
                ..
            }
        ));
        assert!(matches!(
            send(
                &mut h,
                r#"{"type":"hello","protocol":1,"session_id":"../../../etc"}"#
            ),
            HostMessage::Error { fatal: true, .. }
        ));
        assert!(matches!(
            send(&mut h, "not json"),
            HostMessage::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
    }

    #[test]
    fn status_reports_library_space_and_modes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h =
            Host::new(tmp.path().join("staging"), Some(tmp.path().to_path_buf())).with_modes(
                BTreeMap::from([("google-meet".to_string(), RecordingMode::Audio)]),
            );
        match send(&mut h, r#"{"type":"status"}"#) {
            HostMessage::Status {
                library_configured,
                staging_free_bytes,
                modes,
                ..
            } => {
                assert!(library_configured);
                assert!(staging_free_bytes.unwrap() > 0);
                assert_eq!(modes.get("google-meet"), Some(&RecordingMode::Audio));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
