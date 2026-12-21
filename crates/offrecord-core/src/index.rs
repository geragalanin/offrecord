//! SQLite index of the library: meeting metadata plus full-text search over
//! transcript segments, titles and notes. It is a cache: everything can be
//! rebuilt from the meeting folders.
//!
//! Only the desktop app (or CLI) creates and migrates the index. The MCP
//! server reads it, and re-indexes the meetings whose tags it changed through
//! [`open_for_update`], which never migrates.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub use rusqlite::Connection;
use rusqlite::{ErrorCode, OpenFlags, OptionalExtension, params};
use serde::Serialize;

use crate::fsutil::composed;
use crate::meeting::{MEETING_FILE, Meeting, StageStatus};
use crate::note_files::{self, NOTES_DIR};
use crate::tags;
use crate::transcript::{TRANSCRIPT_JSON, Transcript, speaker_name};

pub const SCHEMA_VERSION: i64 = 3;
pub const SUMMARY_MD: &str = "summary.md";

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(
        "the search index has schema {found}, this build expects {expected}; open the Offrecord app to update it"
    )]
    Schema { found: i64, expected: i64 },
}

impl IndexError {
    /// The file is not a usable database (a crash of the computer, a bad disk).
    pub fn is_damaged(&self) -> bool {
        matches!(
            self,
            Self::Sql(e) if matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            )
        )
    }
}

pub type Result<T> = std::result::Result<T, IndexError>;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meetings (
    id            TEXT PRIMARY KEY,
    dir           TEXT NOT NULL,
    title         TEXT NOT NULL,
    source        TEXT NOT NULL,
    platform      TEXT,
    started_at    INTEGER NOT NULL,
    duration_ms   INTEGER,
    media_kind    TEXT,
    transcribe    TEXT NOT NULL,
    speakers      TEXT NOT NULL,
    summarize     TEXT NOT NULL,
    has_transcript INTEGER NOT NULL DEFAULT 0,
    has_summary   INTEGER NOT NULL DEFAULT 0,
    summary       TEXT,
    meeting_json  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS meetings_started ON meetings(started_at DESC);

CREATE TABLE IF NOT EXISTS segments (
    id         INTEGER PRIMARY KEY,
    meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    idx        INTEGER NOT NULL,
    start_ms   INTEGER NOT NULL,
    end_ms     INTEGER NOT NULL,
    speaker    TEXT,
    text       TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS segments_meeting ON segments(meeting_id, idx);

CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
    text, speaker, content='segments', content_rowid='id',
    tokenize='unicode61 remove_diacritics 2'
);
CREATE VIRTUAL TABLE IF NOT EXISTS segments_tri USING fts5(
    text, content='segments', content_rowid='id', tokenize='trigram'
);
CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
    INSERT INTO segments_fts(rowid, text, speaker) VALUES (new.id, new.text, new.speaker);
    INSERT INTO segments_tri(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
    INSERT INTO segments_fts(segments_fts, rowid, text, speaker) VALUES ('delete', old.id, old.text, old.speaker);
    INSERT INTO segments_tri(segments_tri, rowid, text) VALUES ('delete', old.id, old.text);
END;

-- `key` is the tag's lowercase form (`tags::key`): Unicode-aware, unlike NOCASE.
CREATE TABLE IF NOT EXISTS meeting_tags (
    meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    tag        TEXT NOT NULL,
    key        TEXT NOT NULL,
    PRIMARY KEY (meeting_id, key)
);
CREATE INDEX IF NOT EXISTS meeting_tags_key ON meeting_tags(key);

CREATE VIRTUAL TABLE IF NOT EXISTS meetings_fts USING fts5(
    meeting_id UNINDEXED, title, summary, tokenize='unicode61 remove_diacritics 2'
);
"#;

fn configure(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

/// Opens (creating and migrating if needed) the index for writing. A damaged
/// one starts over empty: it is a cache.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match open_or_create(path) {
        Err(e) if e.is_damaged() => {
            tracing::warn!("the search index is damaged and starts over: {e}");
            delete(path)?;
            open_or_create(path)
        }
        opened => opened,
    }
}

/// Deletes the index with the files SQLite keeps next to it.
fn delete(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Whether SQLite finds the whole file in order. Damage can be in a part that
/// only a search reads.
fn check(conn: &Connection) -> Result<()> {
    let answer: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if answer == "ok" {
        return Ok(());
    }
    let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
    Err(rusqlite::Error::SqliteFailure(code, Some(answer)).into())
}

/// [`rebuild`] for the index at `path`, which is replaced when it turns out to
/// be damaged.
pub fn rebuild_at(path: &Path, conn: &mut Connection, library: &Path) -> Result<usize> {
    match rebuild(conn, library).and_then(|n| check(conn).map(|()| n)) {
        Err(e) if e.is_damaged() => {
            tracing::warn!("the search index is damaged and starts over: {e}");
            // Closes the file: Windows doesn't delete an open one.
            *conn = Connection::open_in_memory()?;
            delete(path)?;
            *conn = open(path)?;
            rebuild(conn, library)
        }
        done => done,
    }
}

fn open_or_create(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    configure(&conn)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        // The index is a cache: on any schema change, rebuild it from scratch.
        conn.execute_batch(
            "DROP TABLE IF EXISTS segments_fts; DROP TABLE IF EXISTS segments_tri;
             DROP TABLE IF EXISTS meetings_fts; DROP TABLE IF EXISTS segments;
             DROP TABLE IF EXISTS meeting_tags; DROP TABLE IF EXISTS meetings;",
        )?;
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    Ok(conn)
}

/// Opens the index read-only (MCP server). Fails with a clear error if it
/// was created by a different version.
pub fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    configure(&conn)?;
    conn.pragma_update(None, "query_only", "ON")?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        return Err(IndexError::Schema {
            found: version,
            expected: SCHEMA_VERSION,
        });
    }
    Ok(conn)
}

/// Opens an existing index of this schema for writing, without creating or
/// migrating it (the MCP server, after it changed a meeting's tags). Fails
/// when there is no index or it has another schema: the app builds it at its
/// next launch.
pub fn open_for_update(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    configure(&conn)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        return Err(IndexError::Schema {
            found: version,
            expected: SCHEMA_VERSION,
        });
    }
    Ok(conn)
}

fn stage_str(s: StageStatus) -> &'static str {
    match s {
        StageStatus::Pending => "pending",
        StageStatus::Running => "running",
        StageStatus::Done => "done",
        StageStatus::Failed => "failed",
        StageStatus::Skipped => "skipped",
    }
}

/// Indexes (or re-indexes) one meeting folder.
pub fn index_meeting(conn: &mut Connection, dir: &Path) -> Result<Meeting> {
    let meeting = Meeting::load(dir)?;
    let transcript = Transcript::load(dir).ok();
    // The newest notes of every kind: a word in an earlier version only would
    // lead to notes that no longer have it.
    let notes = note_files::current(dir, &meeting);
    let texts: Vec<&str> = notes.iter().map(|v| v.markdown.as_str()).collect();
    let summary = (!texts.is_empty()).then(|| texts.join("\n"));
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM meetings WHERE id = ?1", params![meeting.id])?;
    tx.execute(
        "DELETE FROM meetings_fts WHERE meeting_id = ?1",
        params![meeting.id],
    )?;
    tx.execute(
        "INSERT INTO meetings (id, dir, title, source, platform, started_at, duration_ms,
            media_kind, transcribe, speakers, summarize, has_transcript, has_summary, summary,
            meeting_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            meeting.id,
            dir.display().to_string(),
            meeting.title,
            serde_json::to_value(meeting.source)
                .ok()
                .and_then(|v| v.as_str().map(String::from)),
            meeting.platform,
            meeting.started_at.as_millisecond(),
            meeting.duration_ms.map(|d| d as i64),
            meeting.media.as_ref().map(|m| {
                serde_json::to_value(m.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
            }),
            stage_str(meeting.stages.transcribe.status),
            // A review waiting for the user shows on the card.
            if meeting.names_review.is_some() {
                "review"
            } else {
                stage_str(meeting.stages.speakers.status)
            },
            stage_str(note_files::status(&meeting, &notes)),
            transcript.is_some(),
            summary.is_some(),
            summary,
            serde_json::to_string(&meeting).unwrap_or_default(),
        ],
    )?;
    tx.execute(
        "INSERT INTO meetings_fts (meeting_id, title, summary) VALUES (?1, ?2, ?3)",
        params![
            meeting.id,
            composed(&meeting.title),
            composed(&summary.unwrap_or_default())
        ],
    )?;
    {
        // `OR IGNORE`: a meeting.json edited by hand may list one tag twice.
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO meeting_tags (meeting_id, tag, key) VALUES (?1, ?2, ?3)",
        )?;
        for tag in meeting.tags.iter().filter_map(|t| tags::normalize(t)) {
            stmt.execute(params![meeting.id, tag, tags::key(&tag)])?;
        }
    }
    if let Some(t) = &transcript {
        let mut stmt = tx.prepare(
            "INSERT INTO segments (meeting_id, idx, start_ms, end_ms, speaker, text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (i, s) in t.segments.iter().enumerate() {
            stmt.execute(params![
                meeting.id,
                i as i64,
                s.start_ms as i64,
                s.end_ms as i64,
                s.speaker
                    .as_deref()
                    .map(|id| speaker_name(&meeting.speakers, Some(id))),
                s.text,
            ])?;
        }
    }
    tx.commit()?;
    Ok(meeting)
}

/// Meeting folders in a library: `<library>/<year>/<meeting>/meeting.json`.
pub fn scan_library(library: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(years) = std::fs::read_dir(library) else {
        return out;
    };
    for year in years.flatten() {
        let name = year.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !year.path().is_dir() {
            continue;
        }
        let Ok(meetings) = std::fs::read_dir(year.path()) else {
            continue;
        };
        for m in meetings.flatten() {
            let p = m.path();
            if p.join(MEETING_FILE).is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Rebuilds the whole index from the library folder.
pub fn rebuild(conn: &mut Connection, library: &Path) -> Result<usize> {
    conn.execute_batch(
        "DELETE FROM segments; DELETE FROM meeting_tags; DELETE FROM meetings;
         DELETE FROM meetings_fts;",
    )?;
    let mut n = 0;
    for dir in scan_library(library) {
        match index_meeting(conn, &dir) {
            Ok(_) => n += 1,
            // The next meeting would fail as well.
            Err(e) if e.is_damaged() => return Err(e),
            Err(e) => tracing::warn!(dir = %dir.display(), "skipping: {e}"),
        }
    }
    Ok(n)
}

/// Removes a meeting from the index (its folder was deleted).
pub fn remove_meeting(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM meetings WHERE id = ?1", params![id])?;
    conn.execute(
        "DELETE FROM meetings_fts WHERE meeting_id = ?1",
        params![id],
    )?;
    Ok(())
}

/// What the index reads in a meeting folder.
const INDEXED_FILES: &[&str] = &[MEETING_FILE, TRANSCRIPT_JSON, SUMMARY_MD, NOTES_DIR];

/// The library folder at one moment: every meeting folder with the
/// modification times of the files the index reads. Comparing two snapshots
/// finds changes made outside the app (the CLI, Finder, a synced folder). Each
/// file's own time, not the newest: a sync tool may bring an older transcript
/// after `meeting.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibrarySnapshot(BTreeMap<PathBuf, [Times; INDEXED_FILES.len()]>);

/// When a file changed last, or a folder and every file in it by name. All of
/// them, as one from a computer whose clock is ahead would hide the others.
type Times = BTreeMap<OsString, SystemTime>;

impl LibrarySnapshot {
    pub fn take(library: &Path) -> Self {
        Self(
            scan_library(library)
                .into_iter()
                .map(|dir| {
                    let times = std::array::from_fn(|i| times(&dir.join(INDEXED_FILES[i])));
                    (dir, times)
                })
                .collect(),
        )
    }
}

fn times(path: &Path) -> Times {
    let mut out = Times::new();
    let Ok(meta) = std::fs::metadata(path) else {
        return out;
    };
    out.extend(meta.modified().map(|at| (OsString::new(), at)));
    if meta.is_dir() {
        // Its own time doesn't change when a file in it is edited in place.
        let files = std::fs::read_dir(path).into_iter().flatten().flatten();
        let time = |file: &std::fs::DirEntry| file.metadata()?.modified();
        out.extend(files.filter_map(|file| Some((file.file_name(), time(&file).ok()?))));
    }
    out
}

/// Meeting folders that appeared or changed, and folders that are gone.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LibraryChanges {
    pub changed: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

impl LibraryChanges {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.removed.is_empty()
    }
}

/// What changed between two snapshots of the same library. A renamed
/// folder shows up as one removed and one changed folder.
pub fn diff_snapshots(old: &LibrarySnapshot, new: &LibrarySnapshot) -> LibraryChanges {
    LibraryChanges {
        changed: new
            .0
            .iter()
            .filter(|(dir, times)| old.0.get(*dir) != Some(*times))
            .map(|(dir, _)| dir.clone())
            .collect(),
        removed: old
            .0
            .keys()
            .filter(|dir| !new.0.contains_key(*dir))
            .cloned()
            .collect(),
    }
}

/// Brings the index in line with folder changes. Removals go first, so a
/// renamed folder ends up indexed under its new path.
pub fn apply_changes(conn: &mut Connection, changes: &LibraryChanges) -> Result<()> {
    for dir in &changes.removed {
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM meetings WHERE dir = ?1",
                params![dir.display().to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            remove_meeting(conn, &id)?;
        }
    }
    for dir in &changes.changed {
        if let Err(e) = index_meeting(conn, dir) {
            tracing::warn!(dir = %dir.display(), "index failed: {e}");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingRow {
    pub id: String,
    pub dir: String,
    pub title: String,
    pub source: String,
    pub platform: Option<String>,
    pub started_at_ms: i64,
    pub duration_ms: Option<i64>,
    pub media_kind: Option<String>,
    pub transcribe: String,
    /// Naming speakers from the video.
    pub speakers: String,
    pub summarize: String,
    pub has_transcript: bool,
    pub has_summary: bool,
    /// Sorted without regard to case.
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub source: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// Only meetings with this tag, in any case.
    pub tag: Option<String>,
    pub limit: Option<usize>,
}

/// Tags are joined with the unit separator, which `tags::normalize` never
/// lets into a tag.
const TAG_SEPARATOR: char = '\u{1f}';

fn split_tags(joined: Option<String>) -> Vec<String> {
    let mut out: Vec<String> = joined
        .unwrap_or_default()
        .split(TAG_SEPARATOR)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect();
    out.sort_by_key(|t| tags::key(t));
    out
}

fn row_to_meeting(r: &rusqlite::Row<'_>) -> rusqlite::Result<MeetingRow> {
    Ok(MeetingRow {
        id: r.get(0)?,
        dir: r.get(1)?,
        title: r.get(2)?,
        source: r.get(3)?,
        platform: r.get(4)?,
        started_at_ms: r.get(5)?,
        duration_ms: r.get(6)?,
        media_kind: r.get(7)?,
        transcribe: r.get(8)?,
        speakers: r.get(9)?,
        summarize: r.get(10)?,
        has_transcript: r.get(11)?,
        has_summary: r.get(12)?,
        tags: split_tags(r.get(13)?),
    })
}

const MEETING_COLUMNS: &str =
    "id, dir, title, source, platform, started_at, duration_ms, media_kind,
    transcribe, speakers, summarize, has_transcript, has_summary,
    (SELECT group_concat(tag, char(31)) FROM meeting_tags t WHERE t.meeting_id = meetings.id)";

/// Meetings, newest first.
pub fn list_meetings(conn: &Connection, filter: &ListFilter) -> Result<Vec<MeetingRow>> {
    let sql = format!(
        "SELECT {MEETING_COLUMNS} FROM meetings
         WHERE (?1 IS NULL OR source = ?1)
           AND (?2 IS NULL OR started_at >= ?2)
           AND (?3 IS NULL OR started_at < ?3)
           AND (?5 IS NULL OR id IN (SELECT meeting_id FROM meeting_tags WHERE key = ?5))
         ORDER BY started_at DESC LIMIT ?4"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(
            params![
                filter.source,
                filter.from_ms,
                filter.to_ms,
                filter.limit.unwrap_or(10_000) as i64,
                filter.tag.as_deref().map(tags::key),
            ],
            row_to_meeting,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get_meeting(conn: &Connection, id: &str) -> Result<Option<MeetingRow>> {
    let sql = format!("SELECT {MEETING_COLUMNS} FROM meetings WHERE id = ?1");
    Ok(conn
        .query_row(&sql, params![id], row_to_meeting)
        .optional()?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCount {
    pub name: String,
    pub meetings: usize,
}

/// Every tag in the library with its number of meetings, by name. A tag
/// spelled in several ways (edited by hand) is listed once.
pub fn list_tags(conn: &Connection) -> Result<Vec<TagCount>> {
    let mut stmt =
        conn.prepare("SELECT min(tag), count(*) FROM meeting_tags GROUP BY key ORDER BY key")?;
    let rows = stmt
        .query_map([], |r| {
            Ok(TagCount {
                name: r.get(0)?,
                meetings: r.get::<_, i64>(1)? as usize,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Folders of the meetings with a tag, in any case.
pub fn tagged_dirs(conn: &Connection, tag: &str) -> Result<Vec<PathBuf>> {
    let mut stmt = conn.prepare(
        "SELECT m.dir FROM meeting_tags t JOIN meetings m ON m.id = t.meeting_id
         WHERE t.key = ?1 ORDER BY m.started_at DESC",
    )?;
    let rows = stmt
        .query_map(params![tags::key(tag)], |r| r.get::<_, String>(0))?
        .map(|r| r.map(PathBuf::from))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Mark the match in [`SearchHit::snippet`]: characters that no text has,
/// unlike «», which are the quotation marks of many languages.
pub const MATCH_START: char = '\u{e000}';
pub const MATCH_END: char = '\u{e001}';

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub meeting_id: String,
    pub title: String,
    pub started_at_ms: i64,
    /// `None` when the hit is in the title or notes.
    pub start_ms: Option<i64>,
    pub speaker: Option<String>,
    /// The match is between [`MATCH_START`] and [`MATCH_END`].
    pub snippet: String,
    /// The line's number in the transcript, for [`lines_around`].
    #[serde(skip)]
    pub line: Option<i64>,
}

impl SearchHit {
    /// The snippet with the match in «», for reading as plain text.
    pub fn plain_snippet(&self) -> String {
        self.snippet
            .replace(MATCH_START, "«")
            .replace(MATCH_END, "»")
    }
}

/// Quotes user input for FTS5 MATCH: every term becomes a prefix match.
fn fts_query(query: &str) -> Option<String> {
    let query = composed(query);
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// The text as it stands, for the trigram index, which needs three characters.
fn substring_query(query: &str) -> Option<String> {
    let query = composed(query.trim());
    (query.chars().count() >= 3).then(|| format!("\"{}\"", query.replace('"', "\"\"")))
}

/// Which meetings a search looks in: every one unless narrowed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scope<'a> {
    /// Only this meeting.
    pub meeting_id: Option<&'a str>,
    /// Only the meetings with this tag, in any case.
    pub tag: Option<&'a str>,
    /// Only `recorded` or `imported` meetings.
    pub source: Option<&'a str>,
}

/// Which meetings have the words anywhere, in the title, the notes or the
/// transcript. All of them, unlike [`search_in`], whose hits are the best few
/// and may come from a handful of meetings.
pub fn matching_meetings(conn: &Connection, query: &str) -> Result<BTreeSet<String>> {
    let Some(q) = fts_query(query) else {
        return Ok(BTreeSet::new());
    };
    let mut stmt = conn.prepare(
        "SELECT meeting_id FROM meetings_fts WHERE meetings_fts MATCH ?1
         UNION
         SELECT s.meeting_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid
         WHERE segments_fts MATCH ?1",
    )?;
    let mut ids: BTreeSet<String> = stmt
        .query_map(params![q], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(tri) = substring_query(query) {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT s.meeting_id
             FROM segments_tri JOIN segments s ON s.id = segments_tri.rowid
             WHERE segments_tri MATCH ?1",
        )?;
        for id in stmt.query_map(params![tri], |r| r.get(0))? {
            ids.insert(id?);
        }
    }
    Ok(ids)
}

/// Full-text search over titles, notes and transcripts.
pub fn search(conn: &Connection, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    search_in(conn, query, Scope::default(), limit)
}

/// [`search`] in one meeting, in the meetings with a tag, or in all of them.
pub fn search_in(
    conn: &Connection,
    query: &str,
    scope: Scope<'_>,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    let mut hits = Vec::new();
    let Some(q) = fts_query(query) else {
        return Ok(hits);
    };
    let meeting_id = scope.meeting_id;
    let tag_key = scope.tag.map(tags::key);
    let source = scope.source;

    let mut stmt = conn.prepare(
        "SELECT m.id, m.title, m.started_at, snippet(meetings_fts, 2, char(57344), char(57345), '…', 16)
         FROM meetings_fts JOIN meetings m ON m.id = meetings_fts.meeting_id
         WHERE meetings_fts MATCH ?1 AND (?3 IS NULL OR m.id = ?3)
           AND (?4 IS NULL OR m.id IN (SELECT meeting_id FROM meeting_tags WHERE key = ?4))
           AND (?5 IS NULL OR m.source = ?5)
         ORDER BY rank LIMIT ?2",
    )?;
    for row in stmt.query_map(params![q, limit as i64, meeting_id, tag_key, source], |r| {
        Ok(SearchHit {
            meeting_id: r.get(0)?,
            title: r.get(1)?,
            started_at_ms: r.get(2)?,
            start_ms: None,
            speaker: None,
            snippet: r.get(3)?,
            line: None,
        })
    })? {
        hits.push(row?);
    }

    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut push_segments = |sql: &str, q: &str, hits: &mut Vec<SearchHit>| -> Result<()> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![q, limit as i64, meeting_id, tag_key, source], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                SearchHit {
                    meeting_id: r.get(1)?,
                    title: r.get(2)?,
                    started_at_ms: r.get(3)?,
                    start_ms: Some(r.get(4)?),
                    speaker: r.get(5)?,
                    snippet: r.get(6)?,
                    line: Some(r.get(7)?),
                },
            ))
        })?;
        for row in rows {
            let (id, hit) = row?;
            if seen.insert(id) {
                hits.push(hit);
            }
        }
        Ok(())
    };
    push_segments(
        "SELECT s.id, m.id, m.title, m.started_at, s.start_ms, s.speaker,
                snippet(segments_fts, 0, char(57344), char(57345), '…', 16), s.idx
         FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid
         JOIN meetings m ON m.id = s.meeting_id
         WHERE segments_fts MATCH ?1 AND (?3 IS NULL OR m.id = ?3)
           AND (?4 IS NULL OR m.id IN (SELECT meeting_id FROM meeting_tags WHERE key = ?4))
           AND (?5 IS NULL OR m.source = ?5)
         ORDER BY rank LIMIT ?2",
        &q,
        &mut hits,
    )?;
    // Substring matches (inflected words, CJK) via the trigram index.
    if let Some(tri) = substring_query(query).filter(|_| hits.len() < limit) {
        push_segments(
            "SELECT s.id, m.id, m.title, m.started_at, s.start_ms, s.speaker,
                    snippet(segments_tri, 0, char(57344), char(57345), '…', 16), s.idx
             FROM segments_tri JOIN segments s ON s.id = segments_tri.rowid
             JOIN meetings m ON m.id = s.meeting_id
             WHERE segments_tri MATCH ?1 AND (?3 IS NULL OR m.id = ?3)
               AND (?4 IS NULL OR m.id IN (SELECT meeting_id FROM meeting_tags WHERE key = ?4))
           AND (?5 IS NULL OR m.source = ?5)
             ORDER BY rank LIMIT ?2",
            &tri,
            &mut hits,
        )?;
    }
    hits.truncate(limit);
    Ok(hits)
}

/// A transcript line around a search hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub start_ms: i64,
    pub speaker: Option<String>,
    pub text: String,
}

/// The line at [`SearchHit::line`] with `around` lines before and after it.
pub fn lines_around(
    conn: &Connection,
    meeting_id: &str,
    line: i64,
    around: u32,
) -> Result<Vec<Line>> {
    let around = i64::from(around);
    let mut stmt = conn.prepare(
        "SELECT start_ms, speaker, text FROM segments
         WHERE meeting_id = ?1 AND idx BETWEEN ?2 AND ?3 ORDER BY idx",
    )?;
    let rows = stmt.query_map(params![meeting_id, line - around, line + around], |r| {
        Ok(Line {
            start_ms: r.get(0)?,
            speaker: r.get(1)?,
            text: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::meeting::{NotesFrom, ProviderInfo, Source, Speaker};
    use crate::notes::Notes;
    use crate::time::Timestamp;
    use crate::transcript::{SCHEMA_VERSION as T_SCHEMA, Segment};

    fn make_meeting(library: &Path, title: &str, texts: &[&str]) -> PathBuf {
        let mut m = Meeting::new(title, Source::Recorded, Timestamp::now());
        m.speakers.insert("s1".into(), Speaker::new("Anna", false));
        let dir = library.join("2026").join(&m.id);
        std::fs::create_dir_all(&dir).unwrap();
        m.save(&dir).unwrap();
        let t = Transcript {
            schema_version: T_SCHEMA,
            language: None,
            provider: "x".into(),
            model: "m".into(),
            segments: texts
                .iter()
                .enumerate()
                .map(|(i, t)| Segment {
                    start_ms: i as u64 * 1000,
                    end_ms: i as u64 * 1000 + 900,
                    speaker: Some("s1".into()),
                    original_speaker: None,
                    text: t.to_string(),
                    words: vec![],
                })
                .collect(),
        };
        t.save(&dir).unwrap();
        dir
    }

    #[test]
    fn builds_and_searches_in_several_scripts() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        make_meeting(
            &lib,
            "Budget review",
            &["We approved the marketing budget.", "Next steps"],
        );
        make_meeting(
            &lib,
            "Планёрка",
            &["Обсудили бюджеты на маркетинг", "会議の議事録を共有します"],
        );
        std::fs::write(lib.join("2026").join("stray.txt"), "x").unwrap();

        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        assert_eq!(rebuild(&mut conn, &lib).unwrap(), 2);
        assert_eq!(
            list_meetings(&conn, &ListFilter::default()).unwrap().len(),
            2
        );

        let hits = search(&conn, "budget", 10).unwrap();
        assert!(
            hits.iter()
                .any(|h| h.title == "Budget review" && h.start_ms.is_none())
        );
        assert!(
            hits.iter()
                .any(|h| h.start_ms == Some(0) && h.speaker.as_deref() == Some("Anna"))
        );

        // Prefix match on Cyrillic, substring match on Japanese.
        assert!(!search(&conn, "бюджет", 10).unwrap().is_empty());
        assert!(!search(&conn, "議事録", 10).unwrap().is_empty());
        assert!(search(&conn, "\"*()", 10).unwrap().is_empty());

        // The read-only connection sees the same data.
        let ro = open_read_only(&tmp.path().join("index.db")).unwrap();
        assert_eq!(list_meetings(&ro, &ListFilter::default()).unwrap().len(), 2);
        assert!(ro.execute("DELETE FROM meetings", []).is_err());
    }

    #[test]
    fn filters_and_counts_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let tag = |dir: &Path, tags: &[&str]| {
            let mut m = Meeting::load(dir).unwrap();
            m.tags = tags.iter().map(|t| t.to_string()).collect();
            m.save(dir).unwrap();
        };
        let a = make_meeting(&lib, "Acme kickoff", &["pricing for the pilot"]);
        tag(&a, &["Продажи", "Acme"]);
        let b = make_meeting(&lib, "Hiring sync", &["pricing of the job board"]);
        // Edited by hand: another spelling, a duplicate and stray spaces.
        tag(&b, &["продажи ", "Продажи", "Hiring"]);
        make_meeting(&lib, "Untagged", &["pricing"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        rebuild(&mut conn, &lib).unwrap();

        let rows = list_meetings(&conn, &ListFilter::default()).unwrap();
        let acme = rows.iter().find(|r| r.title == "Acme kickoff").unwrap();
        assert_eq!(acme.tags, ["Acme", "Продажи"]);
        assert!(
            rows.iter()
                .find(|r| r.title == "Untagged")
                .unwrap()
                .tags
                .is_empty()
        );

        let sales = ListFilter {
            tag: Some("ПРОДАЖИ".into()),
            ..Default::default()
        };
        let mut titles: Vec<_> = list_meetings(&conn, &sales)
            .unwrap()
            .into_iter()
            .map(|r| r.title)
            .collect();
        titles.sort();
        assert_eq!(titles, ["Acme kickoff", "Hiring sync"]);

        assert_eq!(
            list_tags(&conn).unwrap(),
            [
                TagCount {
                    name: "Acme".into(),
                    meetings: 1
                },
                TagCount {
                    name: "Hiring".into(),
                    meetings: 1
                },
                TagCount {
                    name: "Продажи".into(),
                    meetings: 2
                },
            ]
        );
        assert_eq!(
            tagged_dirs(&conn, "acme").unwrap(),
            std::slice::from_ref(&a)
        );

        assert_eq!(search(&conn, "pricing", 10).unwrap().len(), 3);
        let hiring = Scope {
            tag: Some("hiring"),
            ..Default::default()
        };
        let hits = search_in(&conn, "pricing", hiring, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Hiring sync");
        let nobody = Scope {
            tag: Some("nobody"),
            ..Default::default()
        };
        assert!(search_in(&conn, "pricing", nobody, 10).unwrap().is_empty());

        // Re-indexing and removing a meeting drop its old tags.
        tag(&a, &["Acme"]);
        index_meeting(&mut conn, &a).unwrap();
        assert_eq!(list_tags(&conn).unwrap()[2].meetings, 1);
        remove_meeting(&conn, &Meeting::load(&a).unwrap().id).unwrap();
        assert!(tagged_dirs(&conn, "Acme").unwrap().is_empty());
    }

    #[test]
    fn updates_only_an_index_of_this_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        assert!(open_for_update(&path).is_err(), "never creates an index");
        assert!(!path.exists());

        let lib = tmp.path().join("lib");
        let dir = make_meeting(&lib, "A", &["one"]);
        drop(open(&path).unwrap());
        let mut conn = open_for_update(&path).unwrap();
        index_meeting(&mut conn, &dir).unwrap();
        assert_eq!(
            list_meetings(&conn, &ListFilter::default()).unwrap().len(),
            1
        );

        conn.pragma_update(None, "user_version", SCHEMA_VERSION - 1)
            .unwrap();
        drop(conn);
        assert!(matches!(
            open_for_update(&path),
            Err(IndexError::Schema { .. })
        ));
    }

    fn write_notes(dir: &Path, text: &str, from: &str) {
        let written = note_files::Written {
            by: ProviderInfo {
                provider: "x".into(),
                model: "m".into(),
                at: Timestamp::now(),
                template: Some(from.into()),
                failed: vec![],
            },
            template_name: None,
            instructions: None,
        };
        let notes = Notes {
            notes_markdown: text.into(),
            ..Notes::default()
        };
        let (_, saved) = Meeting::update(dir, |m| {
            m.stages.summarize.set(StageStatus::Done, None);
            note_files::add(dir, m, &notes, written, &Config::default())
        })
        .unwrap();
        saved.unwrap();
    }

    #[test]
    fn searches_the_newest_notes_of_every_kind() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let dir = make_meeting(&lib, "Call", &["hello"]);
        write_notes(&dir, "The apples are red.", "test-a");
        write_notes(&dir, "The pears are green.", "test-b");
        write_notes(&dir, "The apples are yellow.", "test-a");
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        index_meeting(&mut conn, &dir).unwrap();
        let found = |word: &str| {
            let hits = search(&conn, word, 10).unwrap();
            hits.first().map(|h| h.plain_snippet())
        };
        assert!(found("yellow").unwrap().contains("apples are «yellow»"));
        assert!(found("green").unwrap().contains("pears are «green»"));
        assert_eq!(found("red"), None, "an earlier version");
    }

    #[test]
    fn notes_that_come_or_go_outside_the_app_are_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let dir = make_meeting(&lib, "Call", &["hello"]);
        let without = LibrarySnapshot::take(&lib);
        let folder = dir.join(NOTES_DIR);
        std::fs::create_dir(&folder).unwrap();
        let changed = |before: &LibrarySnapshot| {
            let now = LibrarySnapshot::take(&lib);
            (diff_snapshots(before, &now).changed, now)
        };
        let (dirs, empty) = changed(&without);
        assert_eq!(dirs, std::slice::from_ref(&dir));
        let file = folder.join("Key takeaways.md");
        std::fs::write(&file, "One").unwrap();
        // Coarse file clocks could leave the time unchanged.
        let edited = |seconds: u64| {
            let at = SystemTime::now() + Duration::from_secs(seconds);
            let file = std::fs::File::options().write(true).open(&file).unwrap();
            file.set_modified(at).unwrap();
        };
        edited(5);
        let (dirs, with) = changed(&empty);
        assert_eq!(dirs, std::slice::from_ref(&dir));
        assert!(changed(&with).0.is_empty());
        // In place, as many editors save: the folder doesn't notice.
        edited(10);
        let (dirs, with) = changed(&with);
        assert_eq!(dirs, std::slice::from_ref(&dir));
        // Replaced by one from another computer, which changed it earlier.
        edited(7);
        let (dirs, _) = changed(&with);
        assert_eq!(dirs, std::slice::from_ref(&dir));
    }

    #[test]
    fn notes_that_failed_next_to_the_main_ones_are_no_trouble() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = make_meeting(&tmp.path().join("lib"), "Call", &["hello"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        let mut after_failing = |from: Option<&str>| {
            Meeting::update(&dir, |m| {
                let error = Some("HTTP 402".into());
                m.stages.summarize.set(StageStatus::Failed, error);
                m.stages.summarize_from = from.map(|id| NotesFrom::Template(id.into()));
            })
            .unwrap();
            let id = index_meeting(&mut conn, &dir).unwrap().id;
            get_meeting(&conn, &id).unwrap().unwrap().summarize
        };
        assert_eq!(after_failing(Some("test-b")), "failed", "there are none");
        write_notes(&dir, "Text.", "test-a");
        assert_eq!(after_failing(Some("test-b")), "done");
        assert_eq!(after_failing(Some("test-a")), "failed");
        assert_eq!(after_failing(None), "failed", "which is not known");
    }

    #[test]
    fn reindexing_replaces_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let dir = make_meeting(&lib, "A", &["first"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        index_meeting(&mut conn, &dir).unwrap();
        index_meeting(&mut conn, &dir).unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM segments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(search(&conn, "first", 10).unwrap().len(), 1);
    }

    #[test]
    fn follows_folder_changes_made_outside_the_app() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let kept = make_meeting(&lib, "Kept", &["one"]);
        let renamed = make_meeting(&lib, "Renamed", &["two"]);
        let deleted = make_meeting(&lib, "Deleted", &["three"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        rebuild(&mut conn, &lib).unwrap();
        let before = LibrarySnapshot::take(&lib);
        assert!(diff_snapshots(&before, &LibrarySnapshot::take(&lib)).is_empty());
        // Taking the lock of a meeting is not a change.
        Meeting::update(&kept, |_| ()).unwrap();
        assert!(kept.join(crate::meeting::LOCK_FILE).is_file());
        assert!(diff_snapshots(&before, &LibrarySnapshot::take(&lib)).is_empty());

        let added = make_meeting(&lib, "Added", &["four"]);
        let moved = lib.join("2026").join("Renamed by hand");
        std::fs::rename(&renamed, &moved).unwrap();
        std::fs::remove_dir_all(&deleted).unwrap();
        let mut m = Meeting::load(&kept).unwrap();
        m.title = "Kept, retitled".into();
        m.save(&kept).unwrap();
        // Coarse file clocks could leave the time unchanged.
        std::fs::File::options()
            .write(true)
            .open(kept.join(MEETING_FILE))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();

        let changes = diff_snapshots(&before, &LibrarySnapshot::take(&lib));
        let mut changed = changes.changed.clone();
        changed.sort();
        let mut expected = vec![added, kept, moved.clone()];
        expected.sort();
        assert_eq!(changed, expected);
        let mut removed = changes.removed.clone();
        removed.sort();
        let mut expected = vec![deleted, renamed];
        expected.sort();
        assert_eq!(removed, expected);

        apply_changes(&mut conn, &changes).unwrap();
        let rows = list_meetings(&conn, &ListFilter::default()).unwrap();
        let mut titles: Vec<_> = rows.iter().map(|r| r.title.as_str()).collect();
        titles.sort();
        assert_eq!(titles, ["Added", "Kept, retitled", "Renamed"]);
        let row = rows.iter().find(|r| r.title == "Renamed").unwrap();
        assert_eq!(row.dir, moved.display().to_string());
        assert!(search(&conn, "three", 10).unwrap().is_empty());
        assert_eq!(search(&conn, "two", 10).unwrap().len(), 1);
    }

    #[test]
    fn every_meeting_with_the_words_is_found_not_only_the_best_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let many = vec!["budget"; 600];
        make_meeting(&lib, "Short lines", &many);
        make_meeting(
            &lib,
            "Long line",
            &["and then we talked for a while about the budget for the spring"],
        );
        make_meeting(&lib, "Budget in the title", &["hello"]);
        make_meeting(&lib, "Other", &["nothing here"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        rebuild(&mut conn, &lib).unwrap();
        assert_eq!(matching_meetings(&conn, "budget").unwrap().len(), 3);
        assert_eq!(matching_meetings(&conn, "udge").unwrap().len(), 2);
        assert!(matching_meetings(&conn, "?!").unwrap().is_empty());
    }

    #[test]
    fn letters_that_a_mac_writes_in_two_parts_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        // "й" and "ё" as file names have them: a letter and an accent.
        make_meeting(&lib, "План\u{435}\u{308}рка с командои\u{306}", &["hello"]);
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        rebuild(&mut conn, &lib).unwrap();
        for query in ["планёрка", "командой", "план\u{435}\u{308}рка"] {
            assert_eq!(search(&conn, query, 10).unwrap().len(), 1, "{query}");
        }
    }

    #[test]
    fn search_looks_only_in_one_source() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        make_meeting(&lib, "Recorded", &["the budget"]);
        let dir = make_meeting(&lib, "Imported", &["the budget"]);
        Meeting::update(&dir, |m| m.source = Source::Imported).unwrap();
        let mut conn = open(&tmp.path().join("index.db")).unwrap();
        rebuild(&mut conn, &lib).unwrap();
        for (source, title) in [("recorded", "Recorded"), ("imported", "Imported")] {
            let scope = Scope {
                source: Some(source),
                ..Default::default()
            };
            let hits = search_in(&conn, "budget", scope, 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].title, title);
            assert_eq!(hits[0].plain_snippet(), "the «budget»");
        }
    }

    #[test]
    fn a_damaged_index_starts_over() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        make_meeting(&lib, "Call", &["hello"]);
        let path = tmp.path().join("index.db");
        std::fs::write(&path, "this is not a database, whatever its name says").unwrap();
        let mut conn = open(&path).unwrap();
        assert_eq!(rebuild_at(&path, &mut conn, &lib).unwrap(), 1);

        // Damage anywhere else, one page at a time: some of it shows when the
        // tables are read, some only in a search.
        conn.pragma_update(None, "wal_checkpoint", "TRUNCATE").ok();
        drop(conn);
        let whole = std::fs::read(&path).unwrap();
        for page in 1..whole.len() / 4096 {
            for suffix in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(tmp.path().join(format!("index.db{suffix}")));
            }
            let mut bytes = whole.clone();
            bytes[page * 4096..(page + 1) * 4096].fill(0xff);
            std::fs::write(&path, bytes).unwrap();
            let mut conn = open(&path).unwrap();
            assert_eq!(
                rebuild_at(&path, &mut conn, &lib).unwrap(),
                1,
                "page {page}"
            );
            assert_eq!(search(&conn, "hello", 10).unwrap().len(), 1, "page {page}");
        }
    }

    #[test]
    fn a_transcript_older_than_the_meeting_file_is_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        let dir = make_meeting(&lib, "Synced", &["hello"]);
        let transcript = dir.join(TRANSCRIPT_JSON);
        let text = std::fs::read(&transcript).unwrap();
        std::fs::remove_file(&transcript).unwrap();
        let before = LibrarySnapshot::take(&lib);
        std::fs::write(&transcript, text).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let changes = diff_snapshots(&before, &LibrarySnapshot::take(&lib));
        assert_eq!(changes.changed, [dir]);
    }
}
