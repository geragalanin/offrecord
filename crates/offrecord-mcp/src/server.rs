//! MCP tools over the user's Offrecord library (read-only).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use offrecord_core::config::Config;
use offrecord_core::index::{self, ListFilter, SUMMARY_MD};
use offrecord_core::meeting::{Meeting, StageStatus};
use offrecord_core::transcript::{TRANSCRIPT_MD, Transcript, format_timestamp, speaker_name};
use offrecord_core::{mcp_clients, paths};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CacheScope, Implementation, InitializeRequestParams, InitializeResult, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{
    ErrorData as McpError, Json, RoleServer, ServerHandler, tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const INSTRUCTIONS: &str = "Offrecord stores the user's recorded and imported meetings on their \
computer. Use `search_transcripts` to find where something was discussed, `list_recordings` to \
browse by date, `get_recording` for a meeting's details and AI notes, and `get_transcript` (with \
`start`/`end` to read around a search hit) for what was actually said. Speaker names come from \
the meeting; 'Me' or the user's own name is the user. Timestamps are positions in the recording.";

#[derive(Debug, Clone)]
pub struct OffrecordServer {
    /// Overrides for tests; `None` uses the app's real locations.
    index_path: Option<PathBuf>,
    library: Option<PathBuf>,
    tool_router: ToolRouter<Self>,
    /// The app that started this process is recorded (stdio: one app each).
    client_recorded: Arc<AtomicBool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListParams {
    /// Only meetings whose title, notes or transcript match these words.
    #[serde(default)]
    pub query: Option<String>,
    /// Earliest start date, `YYYY-MM-DD` (inclusive).
    #[serde(default)]
    pub from: Option<String>,
    /// Latest start date, `YYYY-MM-DD` (inclusive).
    #[serde(default)]
    pub to: Option<String>,
    /// `recorded` (by Offrecord) or `imported` (added from files).
    #[serde(default)]
    pub source: Option<String>,
    /// Maximum number of meetings (default 50).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingSummary {
    pub id: String,
    pub title: String,
    /// RFC 3339 start time.
    pub started_at: String,
    pub duration_minutes: Option<u32>,
    /// `recorded` or `imported`.
    pub source: String,
    pub platform: Option<String>,
    pub has_transcript: bool,
    pub has_notes: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingList {
    pub recordings: Vec<RecordingSummary>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdParams {
    /// Meeting id from `list_recordings` or `search_transcripts`.
    pub id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SpeakerInfo {
    pub id: String,
    pub name: String,
    pub is_me: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingDetails {
    pub id: String,
    pub title: String,
    pub started_at: String,
    pub duration_minutes: Option<u32>,
    pub source: String,
    pub platform: Option<String>,
    pub language: Option<String>,
    pub participants: Vec<String>,
    pub speakers: Vec<SpeakerInfo>,
    /// `pending`, `running`, `done`, `failed` or `skipped`.
    pub transcript_status: String,
    pub notes_status: String,
    /// AI notes in Markdown (`summary.md`), if written.
    pub notes_markdown: Option<String>,
    /// Absolute path of the meeting folder.
    pub folder: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TranscriptParams {
    pub id: String,
    /// Start position, `mm:ss`, `hh:mm:ss` or seconds.
    #[serde(default)]
    pub start: Option<String>,
    /// End position, `mm:ss`, `hh:mm:ss` or seconds.
    #[serde(default)]
    pub end: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Words to look for (any language).
    pub query: String,
    /// Maximum number of hits (default 20).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchHit {
    pub meeting_id: String,
    pub meeting_title: String,
    pub meeting_started_at: String,
    /// Position of the matching line, `mm:ss`; absent for title/notes matches.
    pub at: Option<String>,
    pub speaker: Option<String>,
    /// Matching text; «» marks the match.
    pub snippet: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingFiles {
    pub folder: String,
    /// Main video or audio file.
    pub media: Option<String>,
    /// The user's microphone only (recorded meetings).
    pub microphone_track: Option<String>,
    /// Everyone else (recorded meetings).
    pub meeting_track: Option<String>,
    pub transcript_markdown: Option<String>,
    pub transcript_json: Option<String>,
    pub notes_markdown: Option<String>,
    pub metadata_json: String,
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn minutes(ms: Option<u64>) -> Option<u32> {
    ms.map(|m| ((m + 30_000) / 60_000) as u32)
}

fn stage(s: StageStatus) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

fn source(m: &Meeting) -> String {
    serde_json::to_value(m.source)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// Parses `mm:ss`, `hh:mm:ss` or plain seconds into milliseconds.
pub fn parse_position(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    let mut secs = 0f64;
    for p in &parts {
        secs = secs * 60.0 + p.trim().parse::<f64>().ok()?;
    }
    (parts.len() <= 3 && secs >= 0.0).then_some((secs * 1000.0) as u64)
}

fn date_ms(s: &str, end_of_day: bool) -> Result<i64, String> {
    let d = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|_| format!("`{s}` is not a YYYY-MM-DD date"))?;
    let d = if end_of_day {
        d.succ_opt().unwrap_or(d)
    } else {
        d
    };
    Ok(Utc
        .from_utc_datetime(&d.and_hms_opt(0, 0, 0).expect("valid time"))
        .timestamp_millis())
}

impl OffrecordServer {
    pub fn new() -> Self {
        Self::with_locations(None, None)
    }

    pub fn with_locations(index_path: Option<PathBuf>, library: Option<PathBuf>) -> Self {
        Self {
            index_path,
            library,
            tool_router: Self::tool_router(),
            client_recorded: Arc::default(),
        }
    }

    /// Settings → Agents shows which apps load Offrecord (mcp_clients). Only
    /// the app's name and version: never what it asks.
    fn record_client(&self, client: Option<Implementation>) {
        let Some(client) = client else { return };
        if self.client_recorded.swap(true, Ordering::Relaxed) {
            return;
        }
        let seen = mcp_clients::ClientSeen {
            name: client.name,
            title: client.title,
            version: client.version,
            server: std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            last_seen_ms: Utc::now().timestamp_millis(),
        };
        if let Err(e) = mcp_clients::record(&mcp_clients::dir(), &seen) {
            tracing::warn!("couldn't record the MCP client: {e}");
        }
    }

    fn library(&self) -> Option<PathBuf> {
        self.library
            .clone()
            .or_else(|| Config::load().ok().and_then(|c| c.library_dir))
    }

    fn open_index(&self) -> Result<rusqlite_conn::Connection, String> {
        let path = self.index_path.clone().unwrap_or_else(paths::index_db);
        if !path.exists() {
            return Err(
                "The Offrecord search index does not exist yet. Open the Offrecord app once."
                    .into(),
            );
        }
        index::open_read_only(&path).map_err(|e| e.to_string())
    }

    /// Finds a meeting folder by id: the index first, then a library scan.
    fn meeting_dir(&self, id: &str) -> Result<PathBuf, String> {
        if let Ok(conn) = self.open_index()
            && let Ok(Some(row)) = index::get_meeting(&conn, id)
        {
            let dir = PathBuf::from(row.dir);
            if dir.is_dir() {
                return Ok(dir);
            }
        }
        let library = self
            .library()
            .ok_or("No library folder is configured in Offrecord.")?;
        index::scan_library(&library)
            .into_iter()
            .find(|d| Meeting::load(d).is_ok_and(|m| m.id == id))
            .ok_or_else(|| format!("No recording with id `{id}`."))
    }

    fn summary_of(m: &Meeting, dir: &Path) -> RecordingSummary {
        RecordingSummary {
            id: m.id.clone(),
            title: m.title.clone(),
            started_at: rfc3339(m.started_at),
            duration_minutes: minutes(m.duration_ms),
            source: source(m),
            platform: m.platform.clone(),
            has_transcript: dir.join("transcript.json").is_file(),
            has_notes: dir.join(SUMMARY_MD).is_file(),
        }
    }
}

impl Default for OffrecordServer {
    fn default() -> Self {
        Self::new()
    }
}

/// Re-export so the helper signature above stays readable.
mod rusqlite_conn {
    pub use offrecord_core::index::Connection;
}

#[tool_router(router = tool_router)]
impl OffrecordServer {
    /// List meetings, newest first, optionally filtered by words, dates or source.
    #[tool(name = "list_recordings")]
    pub async fn list_recordings(
        &self,
        Parameters(p): Parameters<ListParams>,
    ) -> Result<Json<RecordingList>, String> {
        let limit = p.limit.unwrap_or(50).clamp(1, 500) as usize;
        let from_ms = p.from.as_deref().map(|d| date_ms(d, false)).transpose()?;
        let to_ms = p.to.as_deref().map(|d| date_ms(d, true)).transpose()?;
        let source = p.source.filter(|s| !s.is_empty());

        // Matching meeting ids when a query is given.
        let matching: Option<Vec<String>> =
            match p.query.as_deref().filter(|q| !q.trim().is_empty()) {
                Some(q) => {
                    let conn = self.open_index()?;
                    let mut ids: Vec<String> = Vec::new();
                    for hit in index::search(&conn, q, 500).map_err(|e| e.to_string())? {
                        if !ids.contains(&hit.meeting_id) {
                            ids.push(hit.meeting_id);
                        }
                    }
                    Some(ids)
                }
                None => None,
            };

        let mut out = Vec::new();
        if let Ok(conn) = self.open_index() {
            let rows = index::list_meetings(
                &conn,
                &ListFilter {
                    source: source.clone(),
                    from_ms,
                    to_ms,
                    limit: None,
                },
            )
            .map_err(|e| e.to_string())?;
            for row in rows {
                if matching.as_ref().is_some_and(|ids| !ids.contains(&row.id)) {
                    continue;
                }
                let dir = PathBuf::from(&row.dir);
                if let Ok(m) = Meeting::load(&dir) {
                    out.push(Self::summary_of(&m, &dir));
                }
                if out.len() >= limit {
                    break;
                }
            }
        } else {
            // No index yet: read the folders directly.
            let library = self
                .library()
                .ok_or("No library folder is configured in Offrecord.")?;
            let mut all: Vec<(Meeting, PathBuf)> = index::scan_library(&library)
                .into_iter()
                .filter_map(|d| Meeting::load(&d).ok().map(|m| (m, d)))
                .filter(|(m, _)| {
                    let t = m.started_at.timestamp_millis();
                    from_ms.is_none_or(|f| t >= f)
                        && to_ms.is_none_or(|e| t < e)
                        && source.as_deref().is_none_or(|s| s == self::source(m))
                })
                .collect();
            all.sort_by_key(|(m, _)| std::cmp::Reverse(m.started_at));
            out = all
                .iter()
                .take(limit)
                .map(|(m, d)| Self::summary_of(m, d))
                .collect();
        }
        Ok(Json(RecordingList { recordings: out }))
    }

    /// Details of one meeting: participants, speakers, processing status and AI notes.
    #[tool(name = "get_recording")]
    pub async fn get_recording(
        &self,
        Parameters(p): Parameters<IdParams>,
    ) -> Result<Json<RecordingDetails>, String> {
        let dir = self.meeting_dir(&p.id)?;
        let m = Meeting::load(&dir).map_err(|e| e.to_string())?;
        Ok(Json(RecordingDetails {
            id: m.id.clone(),
            title: m.title.clone(),
            started_at: rfc3339(m.started_at),
            duration_minutes: minutes(m.duration_ms),
            source: source(&m),
            platform: m.platform.clone(),
            language: m.language.clone(),
            participants: m.participants.iter().map(|p| p.name.clone()).collect(),
            speakers: m
                .speakers
                .iter()
                .map(|(id, s)| SpeakerInfo {
                    id: id.clone(),
                    name: s.name.clone(),
                    is_me: s.is_me,
                })
                .collect(),
            transcript_status: stage(m.stages.transcribe.status),
            notes_status: stage(m.stages.summarize.status),
            notes_markdown: std::fs::read_to_string(dir.join(SUMMARY_MD)).ok(),
            folder: dir.display().to_string(),
        }))
    }

    /// What was said in a meeting, as `[time] Speaker: text` lines. Use
    /// `start`/`end` to read part of a long meeting.
    #[tool(name = "get_transcript")]
    pub async fn get_transcript(
        &self,
        Parameters(p): Parameters<TranscriptParams>,
    ) -> Result<String, String> {
        let dir = self.meeting_dir(&p.id)?;
        let m = Meeting::load(&dir).map_err(|e| e.to_string())?;
        let t = Transcript::load(&dir).map_err(|_| {
            format!(
                "`{}` has no transcript yet (status: {}).",
                m.title,
                stage(m.stages.transcribe.status)
            )
        })?;
        let start = p.start.as_deref().and_then(parse_position).unwrap_or(0);
        let end = p
            .end
            .as_deref()
            .and_then(parse_position)
            .unwrap_or(u64::MAX);
        let mut out = format!("# {}\n", m.title);
        for s in t
            .segments
            .iter()
            .filter(|s| s.end_ms >= start && s.start_ms <= end)
        {
            out.push_str(&format!(
                "[{}] {}: {}\n",
                format_timestamp(s.start_ms),
                speaker_name(&m.speakers, s.speaker.as_deref()),
                s.text
            ));
        }
        Ok(out)
    }

    /// Full-text search across all meeting transcripts, titles and notes.
    #[tool(name = "search_transcripts")]
    pub async fn search_transcripts(
        &self,
        Parameters(p): Parameters<SearchParams>,
    ) -> Result<Json<SearchResults>, String> {
        let conn = self.open_index()?;
        let limit = p.limit.unwrap_or(20).clamp(1, 200) as usize;
        let hits = index::search(&conn, &p.query, limit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|h| SearchHit {
                meeting_id: h.meeting_id,
                meeting_title: h.title,
                meeting_started_at: Utc
                    .timestamp_millis_opt(h.started_at_ms)
                    .single()
                    .map(rfc3339)
                    .unwrap_or_default(),
                at: h.start_ms.map(|ms| format_timestamp(ms.max(0) as u64)),
                speaker: h.speaker,
                snippet: h.snippet,
            })
            .collect();
        Ok(Json(SearchResults { hits }))
    }

    /// Absolute paths of a meeting's files (video/audio, separate tracks,
    /// transcript, notes), for tools that read files directly.
    #[tool(name = "get_recording_files")]
    pub async fn get_recording_files(
        &self,
        Parameters(p): Parameters<IdParams>,
    ) -> Result<Json<RecordingFiles>, String> {
        let dir = self.meeting_dir(&p.id)?;
        let m = Meeting::load(&dir).map_err(|e| e.to_string())?;
        let existing = |rel: &str| {
            let path = dir.join(rel);
            path.is_file().then(|| path.display().to_string())
        };
        Ok(Json(RecordingFiles {
            folder: dir.display().to_string(),
            media: m.media.as_ref().and_then(|x| existing(&x.file)),
            microphone_track: m.tracks.as_ref().and_then(|t| existing(&t.mic)),
            meeting_track: m.tracks.as_ref().and_then(|t| existing(&t.remote)),
            transcript_markdown: existing(TRANSCRIPT_MD),
            transcript_json: existing("transcript.json"),
            notes_markdown: existing(SUMMARY_MD),
            metadata_json: dir.join("meeting.json").display().to_string(),
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for OffrecordServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("offrecord", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        self.record_client(Some(request.client_info.clone()));
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }

    /// Protocol 2026-07-28 has no `initialize`: every request names the
    /// client, and an app asks for the tools before it can use them.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.record_client(context.client_info());
        // The rest is what `tool_handler` generates.
        let cache_hints = context
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        let mut result = ListToolsResult::with_all_items(self.tool_router.list_all());
        result.ttl_ms = cache_hints.then_some(0);
        result.cache_scope = cache_hints.then_some(CacheScope::Public);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use offrecord_core::meeting::{Source, Speaker};
    use offrecord_core::transcript::{SCHEMA_VERSION, Segment};

    fn fixture() -> (tempfile::TempDir, OffrecordServer, String) {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let mut m = Meeting::new(
            "Budget review",
            Source::Recorded,
            Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap(),
        );
        m.duration_ms = Some(125_000);
        m.speakers.insert(
            "s1".into(),
            Speaker {
                name: "Anna".into(),
                is_me: false,
            },
        );
        let dir = lib.join("2026").join("2026-12-01 10.00 Budget review");
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir).unwrap();
        Transcript {
            schema_version: SCHEMA_VERSION,
            language: Some("en".into()),
            provider: "x".into(),
            model: "m".into(),
            segments: vec![
                Segment {
                    start_ms: 0,
                    end_ms: 4000,
                    speaker: Some("s1".into()),
                    text: "Let's review the marketing budget.".into(),
                    words: vec![],
                },
                Segment {
                    start_ms: 65_000,
                    end_ms: 70_000,
                    speaker: Some("s1".into()),
                    text: "Approved.".into(),
                    words: vec![],
                },
            ],
        }
        .save(&dir)
        .unwrap();
        std::fs::write(dir.join(SUMMARY_MD), "# Budget review\n\nApproved.").unwrap();

        let index_path = tmp.path().join("index.db");
        let mut conn = index::open(&index_path).unwrap();
        index::rebuild(&mut conn, &lib).unwrap();
        let server = OffrecordServer::with_locations(Some(index_path), Some(lib));
        (tmp, server, m.id)
    }

    #[test]
    fn positions() {
        assert_eq!(parse_position("01:05"), Some(65_000));
        assert_eq!(parse_position("1:00:00"), Some(3_600_000));
        assert_eq!(parse_position("90"), Some(90_000));
        assert_eq!(parse_position("x"), None);
    }

    #[test]
    fn listed_tools_are_the_ones_served() {
        let mut served: Vec<String> = OffrecordServer::new()
            .tool_router
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        let mut listed: Vec<&str> = offrecord_core::mcp_tools::TOOLS
            .iter()
            .map(|(name, _)| *name)
            .collect();
        served.sort();
        listed.sort();
        assert_eq!(served, listed);
    }

    #[tokio::test]
    async fn list_search_and_read() {
        let (_tmp, server, id) = fixture();

        let Json(list) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: Some("2026-12-01".into()),
                to: Some("2026-12-01".into()),
                source: Some("recorded".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(list.recordings.len(), 1);
        assert_eq!(list.recordings[0].duration_minutes, Some(2));
        assert!(list.recordings[0].has_transcript && list.recordings[0].has_notes);

        let Json(none) = server
            .list_recordings(Parameters(ListParams {
                query: Some("nonexistentword".into()),
                from: None,
                to: None,
                source: None,
                limit: None,
            }))
            .await
            .unwrap();
        assert!(none.recordings.is_empty());

        let Json(found) = server
            .search_transcripts(Parameters(SearchParams {
                query: "marketing".into(),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(found.hits[0].meeting_id, id);
        assert_eq!(found.hits[0].speaker.as_deref(), Some("Anna"));
        assert_eq!(found.hits[0].at.as_deref(), Some("00:00"));

        let text = server
            .get_transcript(Parameters(TranscriptParams {
                id: id.clone(),
                start: Some("1:00".into()),
                end: None,
            }))
            .await
            .unwrap();
        assert!(text.contains("[01:05] Anna: Approved."));
        assert!(!text.contains("marketing"));

        let Json(details) = server
            .get_recording(Parameters(IdParams { id: id.clone() }))
            .await
            .unwrap();
        assert_eq!(details.transcript_status, "pending");
        assert!(details.notes_markdown.unwrap().contains("Approved"));

        let Json(files) = server
            .get_recording_files(Parameters(IdParams { id }))
            .await
            .unwrap();
        assert!(files.transcript_json.is_some());
        assert!(files.media.is_none());

        let Err(err) = server
            .get_recording(Parameters(IdParams {
                id: "missing".into(),
            }))
            .await
        else {
            panic!("expected an error");
        };
        assert!(err.contains("No recording"));
    }

    #[tokio::test]
    async fn works_without_an_index() {
        let (tmp, _server, id) = fixture();
        let server = OffrecordServer::with_locations(
            Some(tmp.path().join("missing.db")),
            Some(tmp.path().join("lib")),
        );
        let Json(list) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: None,
                to: None,
                source: None,
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(list.recordings[0].id, id);
        assert!(
            server
                .search_transcripts(Parameters(SearchParams {
                    query: "budget".into(),
                    limit: None
                }))
                .await
                .is_err()
        );
    }
}
