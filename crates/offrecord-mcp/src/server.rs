//! MCP tools over the user's Offrecord library. They read it, except
//! `add_tags` and `remove_tags`, which change meetings' tags.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::fmt::temporal::DateTimePrinter;
use offrecord_core::config::Config;
use offrecord_core::index::{self, ListFilter, SUMMARY_MD};
use offrecord_core::meeting::{Meeting, StageStatus};
use offrecord_core::note_files;
use offrecord_core::transcript::{TRANSCRIPT_MD, Transcript, format_timestamp};
use offrecord_core::{mcp_clients, paths, tags};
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
what it was about or what was decided, read its AI notes with `get_recording` first; `other_notes` \
there names more kinds of notes that the meeting has, such as action items. For a detail, use \
`search_transcripts` with `meeting_id` and `context`. Read `get_transcript` when the exact words \
or the whole conversation matter; a long one comes in parts, so read them all before you speak \
about the whole meeting. The user groups meetings with tags (a client, a project, a kind of \
call): `list_tags` lists them, and `tag` narrows `list_recordings` and `search_transcripts` to \
one. `add_tags` and `remove_tags` change a meeting's tags, the only thing this server changes: \
use them when the user asks you to tag meetings. Speaker names come from the meeting; 'Me' or \
the user's own name is the user. Timestamps are positions in the recording.";

/// Most meetings and tags one `add_tags` or `remove_tags` call takes.
const MAX_TAG_EDIT_IDS: usize = 500;
const MAX_TAG_EDIT_TAGS: usize = 20;

#[derive(Debug, Clone)]
pub struct OffrecordServer {
    /// Overrides for tests; `None` uses the app's real locations.
    index_path: Option<PathBuf>,
    library: Option<PathBuf>,
    /// Tool calls run concurrently (agents send several at once): tag edits
    /// take turns, so a new tag sent in two spellings gets one, from the call
    /// that comes first. (`Meeting::update` keeps edits of one `meeting.json`
    /// from undoing each other, the app's included.)
    edit_lock: Arc<Mutex<()>>,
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
    /// Only meetings with this tag (any case); see `list_tags`.
    #[serde(default)]
    pub tag: Option<String>,
    /// Maximum number of meetings (default 50).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingSummary {
    pub id: String,
    pub title: String,
    /// When the meeting started (RFC 3339). See `imported_at`.
    pub started_at: String,
    /// When an imported file was added to Offrecord (RFC 3339). Its
    /// `started_at` is the date the user gave it, or else when the file was
    /// last changed minus its length, which can be the day it was downloaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported_at: Option<String>,
    pub duration_minutes: Option<u32>,
    /// `recorded` or `imported`.
    pub source: String,
    pub platform: Option<String>,
    pub tags: Vec<String>,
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

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecordingParams {
    /// Meeting id from `list_recordings` or `search_transcripts`.
    pub id: String,
    /// Which notes to read, by a name from `other_notes`. The meeting's main
    /// notes by default.
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct OtherNotes {
    /// What this kind of notes is called, such as `Action items`.
    pub name: String,
    /// What the user asked for, in notes by their own instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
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
    /// When the meeting started (RFC 3339). See `imported_at`.
    pub started_at: String,
    /// When an imported file was added to Offrecord (RFC 3339). Its
    /// `started_at` is the date the user gave it, or else when the file was
    /// last changed minus its length, which can be the day it was downloaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported_at: Option<String>,
    pub duration_minutes: Option<u32>,
    pub source: String,
    pub platform: Option<String>,
    pub language: Option<String>,
    pub tags: Vec<String>,
    pub participants: Vec<String>,
    pub speakers: Vec<SpeakerInfo>,
    /// `pending`, `running`, `done`, `failed` or `skipped`.
    pub transcript_status: String,
    pub notes_status: String,
    /// AI notes in Markdown, if written: the main ones (`summary.md`), or
    /// those asked for with `notes`.
    pub notes_markdown: Option<String>,
    /// What kind of notes these are, such as `General notes`.
    pub notes_name: Option<String>,
    /// Other kinds of notes the meeting has. To read one, give its `name` as
    /// `notes`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_notes: Vec<OtherNotes>,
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
    /// Only meetings with this tag (any case); see `list_tags`.
    #[serde(default)]
    pub tag: Option<String>,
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
pub struct TagInfo {
    pub name: String,
    /// How many meetings have it.
    pub recordings: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TagList {
    pub tags: Vec<TagInfo>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TagEditParams {
    /// Meeting ids from `list_recordings` or `search_transcripts`.
    pub ids: Vec<String>,
    /// Tag names (any case; a tag the library has keeps its spelling).
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingTags {
    pub id: String,
    pub title: String,
    /// The meeting's tags after the change.
    pub tags: Vec<String>,
    /// False when the meeting already had (or lacked) those tags.
    pub changed: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TagEditFailure {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TagEditResult {
    pub recordings: Vec<RecordingTags>,
    /// Ids that match no meeting.
    pub not_found: Vec<String>,
    /// Meetings that could not be updated (an unreadable `meeting.json`);
    /// the others in `recordings` were.
    pub failed: Vec<TagEditFailure>,
    /// Set when the search index could not be updated yet.
    pub note: Option<String>,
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
    /// The main notes.
    pub notes_markdown: Option<String>,
    /// Other kinds of notes, the newest version of each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_notes_markdown: Vec<String>,
    pub metadata_json: String,
}

/// `2026-12-08T09:04:52Z`: agents get whole seconds.
fn rfc3339(t: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(0))
        .timestamp_to_string(&t)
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

/// Notes of every kind, each with a name to ask for it by. Two templates can be
/// called the same: they all have their ids added then, so that a name means the
/// same notes whichever were written last.
fn named(notes: Vec<note_files::Version>) -> Vec<(String, note_files::Version)> {
    let names: Vec<String> = notes.iter().map(|v| v.written.kind_name()).collect();
    let is_alone = |name: &str| {
        let is_same = |other: &&String| other.to_lowercase() == name.to_lowercase();
        names.iter().filter(is_same).count() == 1
    };
    let full_name = |name: &String, v: &note_files::Version| {
        let id = v.written.by.template.as_deref();
        format!("{name} ({})", id.unwrap_or("own instructions"))
    };
    let of = |(name, v): (&String, note_files::Version)| match is_alone(name) {
        true => (name.clone(), v),
        false => (full_name(name, &v), v),
    };
    names.iter().zip(notes).map(of).collect()
}

fn source(m: &Meeting) -> String {
    serde_json::to_value(m.source)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

fn imported_at(m: &Meeting) -> Option<String> {
    m.import.as_ref().map(|i| rfc3339(i.imported_at))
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

/// Midnight UTC of a `YYYY-MM-DD` date, or of the day after it for the end
/// of a range. Counted in days, not as a [`Timestamp`], which ends on
/// 9999-12-30: an agent may well ask up to 9999-12-31.
fn date_ms(s: &str, end_of_day: bool) -> Result<i64, String> {
    const DAY_MS: i64 = 86_400_000;
    let d = Date::strptime("%Y-%m-%d", s.trim())
        .map_err(|_| format!("`{s}` is not a YYYY-MM-DD date"))?;
    let days = d.duration_since(Date::constant(1970, 1, 1)).as_secs() / 86_400;
    Ok((days + i64::from(end_of_day)) * DAY_MS)
}

impl OffrecordServer {
    pub fn new() -> Self {
        Self::with_locations(None, None)
    }

    pub fn with_locations(index_path: Option<PathBuf>, library: Option<PathBuf>) -> Self {
        Self {
            index_path,
            library,
            edit_lock: Arc::new(Mutex::new(())),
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
            last_seen_ms: offrecord_core::time::now_ms(),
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

    /// Every tag with its number of meetings: from the index, or from the
    /// folders when there is no index yet.
    fn tag_counts(&self) -> Result<Vec<index::TagCount>, String> {
        if let Ok(conn) = self.open_index() {
            return index::list_tags(&conn).map_err(|e| e.to_string());
        }
        let library = self
            .library()
            .ok_or("No library folder is configured in Offrecord.")?;
        let mut by_key: std::collections::BTreeMap<String, index::TagCount> =
            std::collections::BTreeMap::new();
        for dir in index::scan_library(&library) {
            let Ok(m) = Meeting::load(&dir) else { continue };
            let mut seen = Vec::new();
            for t in m.tags.iter().filter_map(|t| tags::normalize(t)) {
                let key = tags::key(&t);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key.clone());
                by_key
                    .entry(key)
                    .or_insert(index::TagCount {
                        name: t,
                        meetings: 0,
                    })
                    .meetings += 1;
            }
        }
        Ok(by_key.into_values().collect())
    }

    /// Adds or removes tags in each meeting, then re-indexes the changed
    /// ones so `list_recordings` and `search_transcripts` see them at once.
    /// The app notices the changed `meeting.json` files within seconds.
    fn edit_tags(&self, p: TagEditParams, adding: bool) -> Result<TagEditResult, String> {
        if p.ids.is_empty() {
            return Err("Give at least one meeting id.".into());
        }
        if p.ids.len() > MAX_TAG_EDIT_IDS || p.tags.len() > MAX_TAG_EDIT_TAGS {
            return Err(format!(
                "At most {MAX_TAG_EDIT_IDS} meetings and {MAX_TAG_EDIT_TAGS} tags per call."
            ));
        }
        let mut names = Vec::new();
        for t in &p.tags {
            let name = tags::normalize(t).ok_or_else(|| format!("`{t}` is not a tag name."))?;
            if !names
                .iter()
                .any(|n: &String| tags::key(n) == tags::key(&name))
            {
                names.push(name);
            }
        }
        if names.is_empty() {
            return Err("Give at least one tag.".into());
        }
        let _turn = self.edit_lock.lock().unwrap_or_else(|e| e.into_inner());
        if adding {
            let existing = self.tag_counts().unwrap_or_default();
            for name in &mut names {
                *name = tags::canonical(existing.iter().map(|t| t.name.as_str()), name);
            }
        }

        let mut result = TagEditResult {
            recordings: Vec::new(),
            not_found: Vec::new(),
            failed: Vec::new(),
            note: None,
        };
        let mut changed_dirs = Vec::new();
        for id in &p.ids {
            if result.recordings.iter().any(|r| &r.id == id) {
                continue;
            }
            let Ok(dir) = self.meeting_dir(id) else {
                result.not_found.push(id.clone());
                continue;
            };
            let (add, remove) = if adding {
                (names.as_slice(), &[][..])
            } else {
                (&[][..], names.as_slice())
            };
            // One broken meeting must not hide what happened to the others.
            let (m, changed) = match tags::edit(&dir, add, remove) {
                Ok(edited) => edited,
                Err(e) => {
                    result.failed.push(TagEditFailure {
                        id: id.clone(),
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            if changed {
                changed_dirs.push(dir);
            }
            result.recordings.push(RecordingTags {
                id: m.id,
                title: m.title,
                tags: m.tags,
                changed,
            });
        }

        if !changed_dirs.is_empty() {
            let path = self.index_path.clone().unwrap_or_else(paths::index_db);
            let reindexed = index::open_for_update(&path)
                .map_err(|e| e.to_string())
                .and_then(|mut conn| {
                    changed_dirs
                        .iter()
                        .try_for_each(|d| index::index_meeting(&mut conn, d).map(|_| ()))
                        .map_err(|e| e.to_string())
                });
            if reindexed.is_err() {
                result.note = Some(
                    "Saved. The search index catches up within seconds while the Offrecord app \
                     runs, or at its next launch; until then filtering by these tags may miss \
                     them."
                        .into(),
                );
            }
        }
        Ok(result)
    }

    fn summary_of(m: &Meeting, dir: &Path) -> RecordingSummary {
        RecordingSummary {
            id: m.id.clone(),
            title: m.title.clone(),
            started_at: rfc3339(m.started_at),
            imported_at: imported_at(m),
            duration_minutes: minutes(m.duration_ms),
            source: source(m),
            platform: m.platform.clone(),
            tags: m.tags.clone(),
            has_transcript: dir.join("transcript.json").is_file(),
            has_notes: note_files::exist(dir),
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
    /// List meetings, newest first, optionally filtered by words, dates, source or tag.
    #[tool(
        name = "list_recordings",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub async fn list_recordings(
        &self,
        Parameters(p): Parameters<ListParams>,
    ) -> Result<Json<RecordingList>, String> {
        let limit = limit(p.limit, 50, 500);
        let from_ms = p.from.as_deref().map(|d| date_ms(d, false)).transpose()?;
        let to_ms = p.to.as_deref().map(|d| date_ms(d, true)).transpose()?;
        let source = p.source.filter(|s| !s.is_empty());
        let tag = p.tag.filter(|t| !t.trim().is_empty());

        // Matching meeting ids when a query is given.
        let matching = match p.query.as_deref().filter(|q| !q.trim().is_empty()) {
            Some(q) => {
                let conn = self.open_index()?;
                Some(index::matching_meetings(&conn, q).map_err(|e| e.to_string())?)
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
                    tag: tag.clone(),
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
                    let t = m.started_at.as_millisecond();
                    from_ms.is_none_or(|f| t >= f)
                        && to_ms.is_none_or(|e| t < e)
                        && source.as_deref().is_none_or(|s| s == self::source(m))
                        && tag
                            .as_deref()
                            .is_none_or(|t| m.tags.iter().any(|x| tags::key(x) == tags::key(t)))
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

    /// Details of one meeting: participants, speakers, processing status and
    /// AI notes. The notes are the main ones; `other_notes` names other kinds
    /// the meeting has, which `notes` reads.
    #[tool(
        name = "get_recording",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub async fn get_recording(
        &self,
        Parameters(p): Parameters<RecordingParams>,
    ) -> Result<Json<RecordingDetails>, String> {
        let dir = self.meeting_dir(&p.id)?;
        let m = Meeting::load(&dir).map_err(|e| e.to_string())?;
        let current = note_files::current(&dir, &m);
        let notes_status = stage(note_files::status(&m, &current));
        // The main ones come first.
        let mut others = named(current);
        let asked = p.notes.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let is_asked = |name: &str| asked.is_none_or(|n| n.to_lowercase() == name.to_lowercase());
        let i = others.iter().position(|(name, _)| is_asked(name));
        let notes = i.map(|i| others.remove(i));
        if let (Some(asked), None) = (asked, &notes) {
            let names: Vec<String> = others.iter().map(|(n, _)| format!("`{n}`")).collect();
            return Err(match names.is_empty() {
                true => format!("`{}` has no notes yet.", m.title),
                false => format!(
                    "`{}` has no notes called `{asked}`, only {}.",
                    m.title,
                    names.join(", ")
                ),
            });
        }
        let (notes_name, notes_markdown) = notes.map(|(n, v)| (n, v.markdown)).unzip();
        Ok(Json(RecordingDetails {
            id: m.id.clone(),
            title: m.title.clone(),
            started_at: rfc3339(m.started_at),
            imported_at: imported_at(&m),
            duration_minutes: minutes(m.duration_ms),
            source: source(&m),
            platform: m.platform.clone(),
            language: m.language.clone(),
            tags: m.tags.clone(),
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
            notes_status,
            notes_markdown,
            notes_name,
            other_notes: others
                .into_iter()
                .map(|(name, v)| OtherNotes {
                    name,
                    instructions: v.written.instructions,
                })
                .collect(),
            folder: dir.display().to_string(),
        }))
    }

    /// What was said in a meeting, as `[time] Speaker: text` lines. Use
    /// `start`/`end` to read around a moment. A long transcript comes in
    /// parts: the answer says which lines it has and how to get the next ones.
    #[tool(
        name = "get_transcript",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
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

    /// Full-text search in transcripts, titles and notes of all meetings, of
    /// one with `meeting_id`, or of those with `tag`. `context` adds the lines
    /// around each hit.
    #[tool(
        name = "search_transcripts",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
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
        let scope = index::Scope {
            meeting_id,
            tag: p.tag.as_deref().filter(|t| !t.trim().is_empty()),
            source: None,
        };
        let mut found =
            index::search_in(&conn, &p.query, scope, limit + 1).map_err(|e| e.to_string())?;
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
                            parts::line_text(
                                l.start_ms.max(0) as u64,
                                l.speaker.as_deref(),
                                &parts::shorten(&l.text, max_line),
                            )
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            let snippet = h.plain_snippet();
            let hit = SearchHit {
                meeting_id: h.meeting_id,
                meeting_title: h.title,
                meeting_started_at: Timestamp::from_millisecond(h.started_at_ms)
                    .map(rfc3339)
                    .unwrap_or_default(),
                at: h.start_ms.map(|ms| format_timestamp(ms.max(0) as u64)),
                speaker: h.speaker,
                snippet,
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

    /// The user's tags with how many meetings have each, by name.
    #[tool(
        name = "list_tags",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub async fn list_tags(&self) -> Result<Json<TagList>, String> {
        let counts = self.tag_counts()?;
        Ok(Json(TagList {
            tags: counts
                .into_iter()
                .map(|t| TagInfo {
                    name: t.name,
                    recordings: t.meetings,
                })
                .collect(),
        }))
    }

    /// Adds tags to meetings. A tag the library already has keeps its
    /// spelling; meetings that have the tag stay as they are.
    #[tool(
        name = "add_tags",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn add_tags(
        &self,
        Parameters(p): Parameters<TagEditParams>,
    ) -> Result<Json<TagEditResult>, String> {
        self.edit_tags(p, true).map(Json)
    }

    /// Removes tags from meetings (any case). The meetings themselves stay.
    #[tool(
        name = "remove_tags",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn remove_tags(
        &self,
        Parameters(p): Parameters<TagEditParams>,
    ) -> Result<Json<TagEditResult>, String> {
        self.edit_tags(p, false).map(Json)
    }

    /// Absolute paths of a meeting's files (video/audio, separate tracks,
    /// transcript, notes), for tools that read files directly.
    #[tool(
        name = "get_recording_files",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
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
            other_notes_markdown: note_files::current(&dir, &m)
                .iter()
                .filter(|v| !v.main)
                .map(|v| v.path(&dir))
                .filter(|path| path.is_file())
                .map(|path| path.display().to_string())
                .collect(),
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

    fn utc(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn dates_are_utc_days() {
        let ms = |s: &str| utc(s).as_millisecond();
        assert_eq!(date_ms("2026-12-08", false), Ok(ms("2026-12-08T00:00Z")));
        assert_eq!(date_ms("2026-12-31", true), Ok(ms("2027-01-01T00:00Z")));
        assert_eq!(date_ms("1969-12-31", false), Ok(-86_400_000));
        // The last day there is, as chrono counted it: up to 10000-01-01.
        assert_eq!(date_ms("9999-12-31", true), Ok(253_402_300_800_000));
        assert_eq!(date_ms("9999-12-31", false), Ok(253_402_214_400_000));
        // What chrono took before: spaces around, one-digit month and day.
        assert_eq!(date_ms(" 2026-1-5 ", false), Ok(ms("2026-01-05T00:00Z")));
        for wrong in ["2026-13-01", "2026-02-30", "2026/12/08", "20261208", ""] {
            assert!(date_ms(wrong, false).is_err(), "{wrong}");
        }
    }

    fn fixture() -> (tempfile::TempDir, OffrecordServer, String) {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let mut m = Meeting::new(
            "Budget review",
            Source::Recorded,
            utc("2026-12-01T10:00:00Z"),
        );
        m.duration_ms = Some(125_000);
        m.tags = vec!["Acme".into()];
        m.speakers.insert("s1".into(), Speaker::new("Anna", false));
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
                    original_speaker: None,
                    text: "Let's review the marketing budget.".into(),
                    words: vec![],
                },
                Segment {
                    start_ms: 65_000,
                    end_ms: 70_000,
                    speaker: Some("s1".into()),
                    original_speaker: None,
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
    async fn an_import_tells_when_it_was_recorded_and_when_added() {
        let (tmp, server, recorded) = fixture();
        let lib = tmp.path().join("lib");
        let added = utc("2026-12-10T09:00:00Z");
        let mut m = Meeting::new("Old call", Source::Imported, added);
        m.import = Some(offrecord_core::meeting::ImportInfo {
            original_path: "/tmp/old call.mp4".into(),
            imported_at: added,
            mode: "copy".into(),
        });
        let recorded_at = utc("2025-03-04T15:30:00Z");
        m.set_started_at(recorded_at).unwrap();
        // The folder keeps the date it was imported with.
        let dir = lib.join("2026").join("2026-12-10 09.00 Old call");
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir).unwrap();
        let mut conn = index::open(&tmp.path().join("index.db")).unwrap();
        index::rebuild(&mut conn, &lib).unwrap();

        let Json(list) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: Some("2025-03-04".into()),
                to: Some("2025-03-04".into()),
                source: None,
                tag: None,
                limit: None,
            }))
            .await
            .unwrap();
        let found: Vec<_> = list
            .recordings
            .iter()
            .map(|r| (r.id.as_str(), r.started_at.as_str()))
            .collect();
        assert_eq!(found, [(m.id.as_str(), "2025-03-04T15:30:00Z")]);
        assert_eq!(
            list.recordings[0].imported_at.as_deref(),
            Some("2026-12-10T09:00:00Z")
        );

        let Json(details) = server
            .get_recording(Parameters(RecordingParams {
                id: m.id.clone(),
                notes: None,
            }))
            .await
            .unwrap();
        assert_eq!(details.started_at, "2025-03-04T15:30:00Z");
        assert_eq!(details.imported_at.as_deref(), Some("2026-12-10T09:00:00Z"));

        // A recording has one date.
        let Json(details) = server
            .get_recording(Parameters(RecordingParams {
                id: recorded,
                notes: None,
            }))
            .await
            .unwrap();
        let json = serde_json::to_value(&details).unwrap();
        assert!(json.get("imported_at").is_none(), "{json}");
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
                tag: Some("acme".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(list.recordings.len(), 1);
        assert_eq!(list.recordings[0].duration_minutes, Some(2));
        assert_eq!(list.recordings[0].tags, ["Acme"]);
        assert!(list.recordings[0].has_transcript && list.recordings[0].has_notes);

        let Json(none) = server
            .list_recordings(Parameters(ListParams {
                query: Some("nonexistentword".into()),
                from: None,
                to: None,
                source: None,
                tag: None,
                limit: None,
            }))
            .await
            .unwrap();
        assert!(none.recordings.is_empty());

        let Json(other_tag) = server
            .list_recordings(Parameters(ListParams {
                query: Some("marketing".into()),
                from: None,
                to: None,
                source: None,
                tag: Some("Hiring".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert!(other_tag.recordings.is_empty());

        let Json(tags) = server.list_tags().await.unwrap();
        assert_eq!(tags.tags.len(), 1);
        assert_eq!(
            (tags.tags[0].name.as_str(), tags.tags[0].recordings),
            ("Acme", 1)
        );

        let Json(found) = server
            .search_transcripts(Parameters(SearchParams {
                query: "marketing".into(),
                tag: None,
                limit: None,
                meeting_id: None,
                context: None,
            }))
            .await
            .unwrap();
        // `tag` narrows the search to the meetings with it, in any case.
        for (tag, any) in [("ACME", true), ("Hiring", false)] {
            let Json(scoped) = server
                .search_transcripts(Parameters(SearchParams {
                    query: "marketing".into(),
                    tag: Some(tag.into()),
                    limit: None,
                    meeting_id: None,
                    context: None,
                }))
                .await
                .unwrap();
            assert_eq!(!scoped.hits.is_empty(), any, "{tag}");
        }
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
            .get_recording(Parameters(RecordingParams {
                id: id.clone(),
                notes: Some(" ".into()),
            }))
            .await
            .unwrap();
        assert_eq!(details.transcript_status, "pending");
        assert_eq!(details.tags, ["Acme"]);
        assert!(details.notes_markdown.unwrap().contains("Approved"));

        let Json(files) = server
            .get_recording_files(Parameters(IdParams { id }))
            .await
            .unwrap();
        assert!(files.transcript_json.is_some());
        assert!(files.media.is_none());

        let Err(err) = server
            .get_recording(Parameters(RecordingParams {
                id: "missing".into(),
                notes: None,
            }))
            .await
        else {
            panic!("expected an error");
        };
        assert!(err.contains("No recording"));
    }

    #[tokio::test]
    async fn every_kind_of_notes_can_be_read() {
        let (tmp, server, id) = fixture();
        let year = tmp.path().join("lib/2026");
        let dir = year.join("2026-12-01 10.00 Budget review");
        let cfg = offrecord_core::config::Config::default();
        /// A template's id and name.
        type Of<'a> = Option<(&'a str, &'a str)>;
        let write = |text: &str, template: Of<'_>, instructions: Option<&str>| {
            let written = note_files::Written {
                by: offrecord_core::meeting::ProviderInfo {
                    provider: "x".into(),
                    model: "m".into(),
                    at: Timestamp::now(),
                    template: template.map(|(id, _)| id.into()),
                    failed: vec![],
                },
                template_name: template.map(|(_, name)| name.into()),
                instructions: instructions.map(String::from),
            };
            let notes = offrecord_core::notes::Notes {
                notes_markdown: text.into(),
                ..Default::default()
            };
            let (_, saved) =
                Meeting::update(&dir, |m| note_files::add(&dir, m, &notes, written, &cfg)).unwrap();
            saved.unwrap();
        };
        let read = async |notes: Option<&str>| {
            let params = RecordingParams {
                id: id.clone(),
                notes: notes.map(String::from),
            };
            server.get_recording(Parameters(params)).await.map(|d| d.0)
        };
        let details = read(None).await.unwrap_or_else(|e| panic!("{e}"));
        assert!(details.notes_name.is_some());
        let json = serde_json::to_value(&details).unwrap();
        assert!(json.get("other_notes").is_none(), "{json}");

        let todo = Some(("test-1", "To do"));
        write("Anna sends the numbers.", todo, None);
        write("Anna sends all numbers.", todo, None);
        write("Dear Anna…", None, Some("Write a letter."));
        let details = read(Some("")).await.unwrap_or_else(|e| panic!("{e}"));
        assert!(details.notes_markdown.unwrap().contains("Approved"));
        let others: Vec<_> = details
            .other_notes
            .iter()
            .map(|n| (n.name.as_str(), n.instructions.as_deref()))
            .collect();
        assert_eq!(
            others,
            [
                (note_files::CUSTOM_NOTES, Some("Write a letter.")),
                ("To do", None)
            ]
        );

        let details = read(Some("to do")).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            details.notes_markdown.as_deref(),
            Some("Anna sends all numbers.\n")
        );
        assert_eq!(details.other_notes.len(), 2, "the main ones are other now");
        // Another template with the same name can be read too.
        write("Nothing to do.", Some(("test-2", "To Do")), None);
        let details = read(None).await.unwrap_or_else(|e| panic!("{e}"));
        let names: Vec<_> = details.other_notes.iter().map(|n| &n.name).collect();
        assert_eq!(
            names,
            ["To Do (test-2)", note_files::CUSTOM_NOTES, "To do (test-1)"]
        );
        for (name, text) in [
            ("to do (test-2)", "Nothing to do.\n"),
            ("To do (test-1)", "Anna sends all numbers.\n"),
        ] {
            let details = read(Some(name)).await.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(details.notes_markdown.as_deref(), Some(text));
        }

        let Err(error) = read(Some("Risks")).await else {
            panic!("expected an error");
        };
        assert!(error.contains("has no notes called `Risks`"), "{error}");
        assert!(error.contains("`To do (test-1)`"), "{error}");

        let Json(files) = server
            .get_recording_files(Parameters(IdParams { id: id.clone() }))
            .await
            .unwrap();
        assert!(files.notes_markdown.unwrap().ends_with(SUMMARY_MD));
        let newest: Vec<String> = files
            .other_notes_markdown
            .iter()
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect();
        assert_eq!(
            newest,
            [
                "Nothing to do.\n",
                "Dear Anna…\n",
                "Anna sends all numbers.\n"
            ]
        );

        // `summary.md` may be missing (deleted in Finder): there are still notes.
        std::fs::remove_file(dir.join(SUMMARY_MD)).unwrap();
        let details = read(None).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(details.notes_markdown.as_deref(), Some("Nothing to do.\n"));
        let m = Meeting::load(&dir).unwrap();
        assert!(OffrecordServer::summary_of(&m, &dir).has_notes);
    }

    /// Adds a three-hour meeting with a line every ten seconds.
    fn long_meeting(tmp: &tempfile::TempDir) -> String {
        let lib = tmp.path().join("lib");
        let mut m = Meeting::new(
            "Планирование",
            Source::Recorded,
            utc("2026-12-02T10:00:00Z"),
        );
        m.speakers.insert("s1".into(), Speaker::new("Anna", false));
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
                    original_speaker: None,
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
                    tag: None,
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
        let m = Meeting::new(title, Source::Recorded, utc("2026-12-03T10:00:00Z"));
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
                        original_speaker: None,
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
            tag: None,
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
            // Nobody knows who spoke: no "Unknown" in front.
            assert!(r.hits[0].lines[0].starts_with("[00:00] обычная"));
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
    async fn adds_and_removes_tags() {
        let (_tmp, server, id) = fixture();
        let edit = |ids: &[&str], tags: &[&str]| TagEditParams {
            ids: ids.iter().map(|s| s.to_string()).collect(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
        };

        // "acme" joins the library's "Acme"; "#Q4  planning" is cleaned up.
        let Json(added) = server
            .add_tags(Parameters(edit(
                &[&id, "missing"],
                &["acme", "#Q4  planning"],
            )))
            .await
            .unwrap();
        assert_eq!(added.not_found, ["missing"]);
        assert_eq!(added.recordings.len(), 1);
        assert!(added.recordings[0].changed);
        assert_eq!(added.recordings[0].tags, ["Acme", "Q4 planning"]);
        assert!(added.note.is_none(), "the index was updated");
        let dir = server.meeting_dir(&id).unwrap();
        assert_eq!(Meeting::load(&dir).unwrap().tags, ["Acme", "Q4 planning"]);

        // The index sees it at once.
        let Json(tagged) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: None,
                to: None,
                source: None,
                tag: Some("q4 planning".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(tagged.recordings.len(), 1);
        let Json(tags) = server.list_tags().await.unwrap();
        assert_eq!(tags.tags.len(), 2);

        // Again: nothing changes.
        let Json(again) = server
            .add_tags(Parameters(edit(&[&id], &["Q4 PLANNING"])))
            .await
            .unwrap();
        assert!(!again.recordings[0].changed);

        let Json(removed) = server
            .remove_tags(Parameters(edit(&[&id], &["q4 planning", "never had"])))
            .await
            .unwrap();
        assert!(removed.recordings[0].changed);
        assert_eq!(removed.recordings[0].tags, ["Acme"]);
        let Json(tags) = server.list_tags().await.unwrap();
        assert_eq!(tags.tags.len(), 1);

        // A meeting whose meeting.json broke after it was indexed is reported,
        // and the others are still changed and re-indexed.
        let tmp_index = server.index_path.clone().unwrap();
        let mut broken = Meeting::new("Broken", Source::Imported, Timestamp::now());
        broken.tags = vec!["Acme".into()];
        let broken_dir = dir.parent().unwrap().join("broken");
        std::fs::create_dir_all(&broken_dir).unwrap();
        broken.save(&broken_dir).unwrap();
        index::index_meeting(&mut index::open(&tmp_index).unwrap(), &broken_dir).unwrap();
        std::fs::write(broken_dir.join("meeting.json"), "{ not json").unwrap();
        let Json(partial) = server
            .add_tags(Parameters(edit(&[&broken.id, &id], &["Later"])))
            .await
            .unwrap();
        assert_eq!(partial.failed.len(), 1);
        assert_eq!(partial.failed[0].id, broken.id);
        assert_eq!(partial.recordings.len(), 1);
        assert!(partial.recordings[0].changed);
        let Json(later) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: None,
                to: None,
                source: None,
                tag: Some("later".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(later.recordings.len(), 1);

        for bad in [
            edit(&[&id], &["  # "]),
            edit(&[&id], &[]),
            edit(&[], &["x"]),
        ] {
            assert!(server.add_tags(Parameters(bad)).await.is_err());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_edits_of_one_meeting_all_land() {
        let (_tmp, server, id) = fixture();
        let calls = (0..32).map(|i| {
            let (server, id) = (server.clone(), id.clone());
            tokio::spawn(async move {
                server
                    .add_tags(Parameters(TagEditParams {
                        ids: vec![id],
                        tags: vec![format!("T{i}")],
                    }))
                    .await
                    .unwrap();
            })
        });
        for call in calls.collect::<Vec<_>>() {
            call.await.unwrap();
        }
        let dir = server.meeting_dir(&id).unwrap();
        assert_eq!(
            Meeting::load(&dir).unwrap().tags.len(),
            33,
            "Acme and T0..T31"
        );
    }

    #[tokio::test]
    async fn tags_without_an_index() {
        let (tmp, _server, id) = fixture();
        let server = OffrecordServer::with_locations(
            Some(tmp.path().join("missing.db")),
            Some(tmp.path().join("lib")),
        );
        let Json(added) = server
            .add_tags(Parameters(TagEditParams {
                ids: vec![id.clone()],
                tags: vec!["ACME".into(), "Hiring".into()],
            }))
            .await
            .unwrap();
        // The spelling still comes from the folders.
        assert_eq!(added.recordings[0].tags, ["Acme", "Hiring"]);
        assert!(added.note.is_some());
        assert!(
            !tmp.path().join("missing.db").exists(),
            "no index is created"
        );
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
                tag: None,
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(list.recordings[0].id, id);
        let Json(tagged) = server
            .list_recordings(Parameters(ListParams {
                query: None,
                from: None,
                to: None,
                source: None,
                tag: Some("ACME".into()),
                limit: None,
            }))
            .await
            .unwrap();
        assert_eq!(tagged.recordings.len(), 1);
        let Json(tags) = server.list_tags().await.unwrap();
        assert_eq!(tags.tags[0].name, "Acme");
        assert!(
            server
                .search_transcripts(Parameters(SearchParams {
                    query: "budget".into(),
                    tag: None,
                    limit: None,
                    meeting_id: None,
                    context: None,
                }))
                .await
                .is_err()
        );
    }
}
