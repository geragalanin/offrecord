//! MCP tools over the user's Offrecord library (read-only).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use offrecord_core::config::Config;
use offrecord_core::index::{self, ListFilter, SUMMARY_MD};
use offrecord_core::meeting::{Meeting, StageStatus};
use offrecord_core::transcript::{TRANSCRIPT_MD, Transcript, format_timestamp};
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

use crate::parts;

const INSTRUCTIONS: &str = "Offrecord stores the user's recorded and imported meetings on their \
computer. Find a meeting with `list_recordings` (by date) or `search_transcripts` (by words). For \
what it was about or what was decided, read its AI notes with `get_recording` first. For a detail, \
use `search_transcripts` with `meeting_id` and `context`. Read `get_transcript` when the exact \
words or the whole conversation matter; a long one comes in parts, so read them all before you \
speak about the whole meeting. Speaker names come from the meeting; 'Me' or the user's own name \
is the user. Timestamps are positions in the recording.";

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
    /// Continue from this line, as the previous part says.
    #[serde(default)]
    pub from_line: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Words to look for (any language). A line matches when it has all of
    /// them, so use one or two words and try other forms of a word.
    pub query: String,
    /// Maximum number of hits (default 20).
    #[serde(default)]
    pub limit: Option<u32>,
    /// Search only this meeting.
    #[serde(default)]
    pub meeting_id: Option<String>,
    /// Also return this many lines before and after each matching line
    /// (default 0, at most 10).
    #[serde(default)]
    pub context: Option<u32>,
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
    /// The line and its neighbours as `[time] Speaker: text`, with `context`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    /// There are more hits than these: raise `limit` or use other words. When
    /// the answer is long already, use less `context` or a `meeting_id`.
    pub more: bool,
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

/// An optional `start` or `end`; a mistake is an error, because reading from
/// the beginning instead would look like the answer.
fn position(s: Option<&str>) -> Result<Option<u64>, String> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => parse_position(s)
            .map(Some)
            .ok_or_else(|| format!("`{s}` is not a position: use mm:ss, hh:mm:ss or seconds")),
    }
}

/// How many to return. Zero is an agent that fills in every parameter.
fn limit(asked: Option<u32>, default: u32, max: u32) -> usize {
    asked.filter(|&n| n > 0).unwrap_or(default).min(max) as usize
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
        let limit = limit(p.limit, 50, 500);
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
    /// `start`/`end` to read around a moment. A long transcript comes in
    /// parts: the answer says which lines it has and how to get the next ones.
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
        let start = position(p.start.as_deref())?.unwrap_or(0);
        // Nothing ends at zero: an agent that fills in every parameter.
        let end = position(p.end.as_deref())?.filter(|&ms| ms > 0);
        if end.is_some_and(|end| end < start) {
            return Err("`end` is before `start`.".into());
        }
        let lines = parts::lines(&t, &m.speakers, m.duration_ms);
        // Numbered from 1 for the agent.
        let from = p.from_line.map(|n| (n as usize).saturating_sub(1));
        let part = parts::part(
            &lines,
            from,
            start,
            end.unwrap_or(u64::MAX),
            parts::MAX_BYTES,
        );

        let mut out = format!("# {}\n", m.title);
        let whole_end = lines.iter().map(|l| l.end_ms).max().unwrap_or(0);
        let (Some(&first), Some(&last)) = (part.lines.first(), part.lines.last()) else {
            out.push_str(&match lines.first() {
                Some(line) => format!(
                    "No lines in that range. The transcript has {} lines, {}-{}.\n",
                    lines.len(),
                    format_timestamp(line.start_ms),
                    format_timestamp(whole_end),
                ),
                None => "The transcript is empty: no speech was recognized.\n".to_string(),
            });
            return Ok(out);
        };
        let next = part.next.map(|next| {
            let same_end = if end.is_some() {
                " and the same `end`"
            } else {
                ""
            };
            format!("from_line={}{same_end}", next + 1)
        });
        // Said before the text, because an app may cut the end, and after it,
        // where the agent decides what to do next.
        if next.is_some() || from.is_some() {
            out.push_str(&format!(
                "Lines {}-{} of {}, {}-{} of {}. {}\n\n",
                first + 1,
                last + 1,
                lines.len(),
                format_timestamp(lines[first].start_ms),
                format_timestamp(lines[last].end_ms),
                format_timestamp(whole_end),
                match &next {
                    Some(next) => format!(
                        "This is only a part: call get_transcript with {next} for the next one."
                    ),
                    None => "This is the last part.".to_string(),
                }
            ));
        }
        for i in part.lines {
            out.push_str(&lines[i].text);
            out.push('\n');
        }
        if let Some(next) = next {
            out.push_str(&format!("\n(More follows: {next}.)\n"));
        }
        Ok(out)
    }

    /// Full-text search in transcripts, titles and notes of all meetings, or
    /// of one with `meeting_id`. `context` adds the lines around each hit.
    #[tool(name = "search_transcripts")]
    pub async fn search_transcripts(
        &self,
        Parameters(p): Parameters<SearchParams>,
    ) -> Result<Json<SearchResults>, String> {
        let conn = self.open_index()?;
        let limit = limit(p.limit, 20, 200);
        let context = p.context.unwrap_or(0).min(10);
        // Some models return minutes of speech as one line.
        let max_line = parts::MAX_BYTES / (2 * context as usize + 1);
        let meeting_id = p.meeting_id.as_deref().filter(|id| !id.trim().is_empty());
        if let Some(id) = meeting_id {
            self.meeting_dir(id)?;
        }
        // One more than asked for tells whether there are more.
        let mut found =
            index::search_in(&conn, &p.query, meeting_id, limit + 1).map_err(|e| e.to_string())?;
        let mut more = found.len() > limit;
        found.truncate(limit);

        let mut hits = Vec::new();
        let mut bytes = 0;
        for h in found {
            let lines = match h.line {
                Some(line) if context > 0 => {
                    index::lines_around(&conn, &h.meeting_id, line, context)
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .map(|l| {
                            format!(
                                "[{}] {}: {}",
                                format_timestamp(l.start_ms.max(0) as u64),
                                l.speaker.as_deref().unwrap_or("Unknown"),
                                parts::shorten(&l.text, max_line)
                            )
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            let hit = SearchHit {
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
                lines,
            };
            bytes += serde_json::to_string(&hit).map_or(0, |s| s.len());
            if bytes > parts::MAX_BYTES && !hits.is_empty() {
                more = true;
                break;
            }
            hits.push(hit);
        }
        // An empty answer would look like "it was not said".
        if hits.is_empty()
            && let Some(id) = meeting_id
        {
            match index::get_meeting(&conn, id).map_err(|e| e.to_string())? {
                Some(m) if !m.has_transcript => {
                    return Err(format!(
                        "`{}` has no transcript (status: {}), so only its title and notes were \
                         searched.",
                        m.title, m.transcribe
                    ));
                }
                None => {
                    return Err(
                        "This meeting isn't in the search index yet: use `get_transcript`.".into(),
                    );
                }
                _ => {}
            }
        }
        Ok(Json(SearchResults { hits, more }))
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
                meeting_id: None,
                context: None,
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
                from_line: None,
            }))
            .await
            .unwrap();
        assert!(text.contains("[01:05] Anna: Approved."));
        assert!(!text.contains("marketing"));
        assert!(!text.contains("part"), "a range that fits says nothing");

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

    /// Adds a three-hour meeting with a line every ten seconds.
    fn long_meeting(tmp: &tempfile::TempDir) -> String {
        let lib = tmp.path().join("lib");
        let mut m = Meeting::new(
            "Планирование",
            Source::Recorded,
            Utc.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap(),
        );
        m.speakers.insert(
            "s1".into(),
            Speaker {
                name: "Anna".into(),
                is_me: false,
            },
        );
        let dir = lib.join("2026").join("2026-12-02 10.00 Long");
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir).unwrap();
        Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "x".into(),
            model: "m".into(),
            segments: (0..1080)
                .map(|i| Segment {
                    start_ms: i * 10_000,
                    end_ms: i * 10_000 + 9_000,
                    speaker: Some("s1".into()),
                    text: match i {
                        500 => "Решили отложить marketing до весны.".into(),
                        _ => format!("Обычная реплика номер {i} про разные дела на неделю."),
                    },
                    words: vec![],
                })
                .collect(),
        }
        .save(&dir)
        .unwrap();
        let mut conn = index::open(&tmp.path().join("index.db")).unwrap();
        index::rebuild(&mut conn, &lib).unwrap();
        m.id
    }

    #[tokio::test]
    async fn a_long_transcript_comes_in_parts() {
        let (tmp, server, _) = fixture();
        let id = long_meeting(&tmp);
        let get = async |from_line: Option<u32>, end: Option<&str>| {
            server
                .get_transcript(Parameters(TranscriptParams {
                    id: id.clone(),
                    start: None,
                    end: end.map(String::from),
                    from_line,
                }))
                .await
                .unwrap()
        };
        let next = |text: &str| -> Option<u32> {
            let rest = &text[text.rfind("(More follows: from_line=")? + 25..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        };

        // Follow the server's own directions to the end.
        let mut from = None;
        let mut seen = Vec::new();
        let mut parts = 0;
        loop {
            let text = get(from, None).await;
            assert!(text.len() < parts::MAX_BYTES + 500, "{}", text.len());
            seen.extend(
                text.lines()
                    .filter(|l| l.starts_with('['))
                    .map(String::from),
            );
            parts += 1;
            match next(&text) {
                Some(n) => {
                    assert!(text.contains("This is only a part"));
                    from = Some(n);
                }
                None => {
                    assert!(text.contains("This is the last part."));
                    break;
                }
            }
        }
        assert!(parts > 2, "{parts}");
        assert_eq!(seen.len(), 1080);
        assert!(seen[0].starts_with("[00:00] Anna:"));
        assert!(seen[1079].starts_with("[02:59:50] Anna:"));

        assert!(
            get(None, Some("2:00:00"))
                .await
                .contains("and the same `end`")
        );
        assert!(get(Some(5000), None).await.contains("has 1080 lines"));
    }

    #[tokio::test]
    async fn a_wrong_position_is_an_error() {
        let (_tmp, server, id) = fixture();
        let err = server
            .get_transcript(Parameters(TranscriptParams {
                id,
                start: Some("the beginning".into()),
                end: None,
                from_line: None,
            }))
            .await
            .unwrap_err();
        assert!(err.contains("not a position"), "{err}");
    }

    #[tokio::test]
    async fn search_in_one_meeting_with_the_lines_around() {
        let (tmp, server, short) = fixture();
        let long = long_meeting(&tmp);
        let search = async |query: &str, meeting_id: Option<&str>, limit, context| {
            server
                .search_transcripts(Parameters(SearchParams {
                    query: query.into(),
                    limit,
                    meeting_id: meeting_id.map(String::from),
                    context,
                }))
                .await
                .map(|Json(r)| r)
        };

        let all = search("marketing", None, None, None).await.unwrap();
        let meetings: Vec<_> = all.hits.iter().map(|h| h.meeting_id.clone()).collect();
        assert!(meetings.contains(&short) && meetings.contains(&long));
        assert!(all.hits.iter().all(|h| h.lines.is_empty()));

        let one = search("marketing", Some(&long), None, Some(2))
            .await
            .unwrap();
        assert_eq!(one.hits.len(), 1);
        assert!(!one.more);
        assert_eq!(one.hits[0].at.as_deref(), Some("01:23:20"));
        assert_eq!(one.hits[0].lines.len(), 5);
        assert!(one.hits[0].lines[2].starts_with("[01:23:20] Anna: Решили отложить"));

        // Many hits with context: the answer still fits, and says it was cut.
        let many = search("реплика", Some(&long), Some(200), Some(10))
            .await
            .unwrap();
        assert!(many.more && many.hits.len() < 200);
        assert!(serde_json::to_string(&many).unwrap().len() < parts::MAX_BYTES + 500);
        assert!(
            search("реплика", Some(&long), Some(3), None)
                .await
                .unwrap()
                .more
        );

        let err = search("marketing", Some("missing"), None, None)
            .await
            .unwrap_err();
        assert!(err.contains("No recording"), "{err}");
    }

    /// Adds a meeting with these lines; without any, it has no transcript yet.
    fn add_meeting(tmp: &tempfile::TempDir, title: &str, lines: &[(u64, u64, &str)]) -> String {
        let lib = tmp.path().join("lib");
        let m = Meeting::new(
            title,
            Source::Recorded,
            Utc.with_ymd_and_hms(2026, 12, 3, 10, 0, 0).unwrap(),
        );
        let dir = lib.join("2026").join(format!("2026-12-03 10.00 {title}"));
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir).unwrap();
        if !lines.is_empty() {
            Transcript {
                schema_version: SCHEMA_VERSION,
                language: None,
                provider: "x".into(),
                model: "m".into(),
                segments: lines
                    .iter()
                    .map(|&(start_ms, end_ms, text)| Segment {
                        start_ms,
                        end_ms,
                        speaker: None,
                        text: text.into(),
                        words: vec![],
                    })
                    .collect(),
            }
            .save(&dir)
            .unwrap();
        }
        let mut conn = index::open(&tmp.path().join("index.db")).unwrap();
        index::rebuild(&mut conn, &lib).unwrap();
        m.id
    }

    fn search_params(query: &str, meeting_id: &str) -> SearchParams {
        SearchParams {
            query: query.into(),
            limit: None,
            meeting_id: Some(meeting_id.into()),
            context: None,
        }
    }

    #[tokio::test]
    async fn no_hits_without_a_transcript_is_an_error() {
        let (tmp, server, _) = fixture();
        let id = add_meeting(&tmp, "Just ended", &[]);
        let search = async |query: &str| {
            server
                .search_transcripts(Parameters(search_params(query, &id)))
                .await
                .map(|Json(r)| r.hits.len())
        };
        let err = search("budget").await.unwrap_err();
        assert!(err.contains("no transcript (status: pending)"), "{err}");
        // The title is there to find.
        assert_eq!(search("ended").await, Ok(1));
    }

    #[tokio::test]
    async fn context_of_very_long_lines_fits() {
        let (tmp, server, _) = fixture();
        let speech = "обычная речь без пауз ".repeat(800);
        let ten = 600_000;
        let id = add_meeting(
            &tmp,
            "Text only",
            &[
                (0, 0, &speech),
                (ten, ten, &format!("{speech} бюджет {speech}")),
                (2 * ten, 2 * ten, &speech),
            ],
        );
        for context in [1, 3, 10] {
            let Json(r) = server
                .search_transcripts(Parameters(SearchParams {
                    context: Some(context),
                    ..search_params("бюджет", &id)
                }))
                .await
                .unwrap();
            assert_eq!((r.hits.len(), r.hits[0].lines.len()), (1, 3));
            assert!(r.hits[0].snippet.contains("«бюджет»"));
            let bytes = serde_json::to_string(&r).unwrap().len();
            assert!(bytes < parts::MAX_BYTES + 1000, "{context}: {bytes}");
        }
    }

    #[tokio::test]
    async fn parameters_filled_in_with_nothing_change_nothing() {
        let (tmp, server, _) = fixture();
        let id = long_meeting(&tmp);
        let get = async |start: &str, end: &str, from_line: Option<u32>| {
            server
                .get_transcript(Parameters(TranscriptParams {
                    id: id.clone(),
                    start: Some(start.into()),
                    end: Some(end.into()),
                    from_line,
                }))
                .await
        };
        let minutes = get("1:00:00", "1:02:00", None).await.unwrap();
        assert!(minutes.contains("[01:00:00]") && !minutes.contains("[00:00]"));
        for from_line in [0, 1] {
            let same = get("1:00:00", "1:02:00", Some(from_line)).await.unwrap();
            let lines = |s: &str| s.lines().filter(|l| l.starts_with('[')).count();
            assert_eq!(lines(&same), lines(&minutes));
            assert!(same.contains("[01:00:00]") && !same.contains("[00:00]"));
        }
        assert!(get("", "0", Some(0)).await.unwrap().contains("[00:00]"));

        let err = get("1:00:00", "120", None).await.unwrap_err();
        assert!(err.contains("before"), "{err}");
        let none = get("5:00:00", "", None).await.unwrap();
        assert!(none.contains("1080 lines, 00:00-02:59:59"), "{none}");

        let Json(r) = server
            .search_transcripts(Parameters(SearchParams {
                limit: Some(0),
                context: Some(0),
                ..search_params("реплика", &id)
            }))
            .await
            .unwrap();
        assert_eq!((r.hits.len(), r.more), (20, true));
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
                    limit: None,
                    meeting_id: None,
                    context: None,
                }))
                .await
                .is_err()
        );
    }
}
