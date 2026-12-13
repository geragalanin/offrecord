//! Commands called from the UI (`invoke`). Errors are user-facing strings.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use offrecord_core::config::{Config, Theme};
use offrecord_core::export::{self, Format};
use offrecord_core::import::{ImportMode, import_file};
use offrecord_core::index::{self, ListFilter, SUMMARY_MD};
use offrecord_core::meeting::{Meeting, StageStatus};
use offrecord_core::native_host::EXTENSION_ID;
use offrecord_core::notes::{NOTES_JSON, Notes};
use offrecord_core::pipeline::{self, Strategy};
use offrecord_core::providers::{self, PROVIDERS};
use offrecord_core::staging::{SessionState, list_sessions};
use offrecord_core::templates::{self, Template};
use offrecord_core::transcript::Transcript;
use offrecord_core::{fsutil, paths, secrets, tags};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::agents;
use crate::claude_extension;
use crate::jobs::{self, Changed, Job};
use crate::state::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Never reads the key itself, so the app can show which providers have
/// keys without macOS asking for the keychain password.
fn has_key(provider: &str) -> bool {
    secrets::has_api_key(provider)
}

pub(crate) fn changed(app: &AppHandle, id: Option<String>) {
    let _ = app.emit("library-changed", Changed { id });
}

pub(crate) fn meeting_dir(state: &AppState, id: &str) -> CmdResult<PathBuf> {
    {
        let conn = state.index.lock().expect("index lock");
        if let Ok(Some(row)) = index::get_meeting(&conn, id) {
            let dir = PathBuf::from(row.dir);
            if dir.is_dir() {
                return Ok(dir);
            }
        }
    }
    let library = state.library().ok_or("No library folder is set.")?;
    index::scan_library(&library)
        .into_iter()
        .find(|d| Meeting::load(d).is_ok_and(|m| m.id == id))
        .ok_or_else(|| "This meeting no longer exists.".to_string())
}

// ---------- app & settings ----------

#[derive(Serialize)]
pub struct ProviderView {
    id: &'static str,
    name: &'static str,
    has_key: bool,
    needs_key: bool,
    key_url: &'static str,
    stt_models: &'static [&'static str],
    llm_models: &'static [&'static str],
    stt_usd_per_hour: Option<f64>,
}

#[derive(Serialize)]
pub struct ChainItem {
    provider: &'static str,
    name: &'static str,
    model: String,
}

#[derive(Serialize)]
pub struct AppInfo {
    version: &'static str,
    config: Config,
    library_ok: bool,
    suggested_library: String,
    ffmpeg_ok: bool,
    providers: Vec<ProviderView>,
    stt_chain: Vec<ChainItem>,
    stt_error: Option<String>,
    llm_chain: Vec<ChainItem>,
    llm_error: Option<String>,
    templates: Vec<Template>,
    extension_id: &'static str,
    extension_dir: Option<String>,
    host_installed: bool,
    mcp_path: Option<String>,
    recording: bool,
    failed_recordings: Vec<String>,
    /// Recordings that are not in the library yet (shown as cards meanwhile).
    pending_recordings: Vec<crate::pending::PendingRecording>,
}

fn chain(
    r: Result<Vec<providers::Resolved>, providers::ResolveError>,
) -> (Vec<ChainItem>, Option<String>) {
    match r {
        Ok(v) => (
            v.into_iter()
                .map(|r| ChainItem {
                    provider: r.provider.id,
                    name: r.provider.name,
                    model: r.model,
                })
                .collect(),
            None,
        ),
        Err(e) => (Vec::new(), Some(e.to_string())),
    }
}

/// Where the app installs the MCP server, named as
/// `native_host::install_binary` names it (".exe" on Windows).
fn mcp_binary() -> PathBuf {
    paths::bin_dir().join(if cfg!(windows) {
        "offrecord-mcp.exe"
    } else {
        "offrecord-mcp"
    })
}

/// AI apps that can use the MCP server and whether each lists it. Async:
/// `~/.claude.json` can be megabytes, too much to parse on the main thread.
#[tauri::command(async)]
pub fn agent_clients() -> Vec<agents::AgentClient> {
    agents::clients(&mcp_binary().display().to_string())
}

/// The path agents start the server with, once it is installed.
fn installed_mcp() -> CmdResult<String> {
    let mcp = mcp_binary();
    if mcp.is_file() {
        Ok(mcp.display().to_string())
    } else {
        Err("The MCP server isn't installed yet. Open a full build of Offrecord once.".into())
    }
}

/// Adds Offrecord to the app's config file.
#[tauri::command(async)]
pub fn connect_agent(id: agents::ClientId) -> CmdResult<Vec<agents::AgentClient>> {
    let command = installed_mcp()?;
    agents::connect(id, &command)?;
    Ok(agents::clients(&command))
}

/// Opens the app's own window for adding the server, where the user confirms
/// it: Claude's extension or Cursor's install link.
#[tauri::command(async)]
pub fn open_agent_installer(id: agents::ClientId) -> CmdResult<()> {
    let command = installed_mcp()?;
    match id {
        agents::ClientId::ClaudeDesktop => {
            claude_extension::open(&claude_extension::write(&command)?)
        }
        agents::ClientId::Cursor => {
            let link = agents::cursor_install_link(&command);
            tauri_plugin_opener::open_url(link, None::<&str>).map_err(err)
        }
        _ => Err("This app has no installer.".into()),
    }
}

/// Writes Claude's extension file, for dragging it into Claude by hand.
#[tauri::command(async)]
pub fn agent_extension_file() -> CmdResult<String> {
    let file = claude_extension::write(&installed_mcp()?)?;
    Ok(file.display().to_string())
}

#[tauri::command(async)]
pub fn disconnect_agent(id: agents::ClientId) -> CmdResult<Vec<agents::AgentClient>> {
    agents::disconnect(id)?;
    Ok(agents::clients(&mcp_binary().display().to_string()))
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    let config = state.config();
    let (stt_chain, stt_error) = chain(providers::stt_candidates(&config, &has_key));
    let (llm_chain, llm_error) = chain(providers::llm_candidates(&config, &has_key));
    let sessions = list_sessions(&paths::staging_dir()).unwrap_or_default();
    let mcp = mcp_binary();
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        library_ok: config.library_dir.as_ref().is_some_and(|d| d.is_dir()),
        suggested_library: paths::suggested_library_dir().display().to_string(),
        ffmpeg_ok: state.ffmpeg.is_some(),
        providers: PROVIDERS
            .iter()
            .map(|p| ProviderView {
                id: p.id,
                name: p.name,
                has_key: !p.needs_key || has_key(p.id),
                needs_key: p.needs_key,
                key_url: p.key_url,
                stt_models: p.stt_models,
                llm_models: p.llm_models,
                stt_usd_per_hour: p.stt_usd_per_hour,
            })
            .collect(),
        stt_chain,
        stt_error,
        llm_chain,
        llm_error,
        templates: templates::list(),
        extension_id: EXTENSION_ID,
        extension_dir: state
            .extension_dir
            .as_ref()
            .map(|d| d.display().to_string()),
        host_installed: paths::bin_dir()
            .join(offrecord_core::native_host::host_binary_name(false))
            .is_file(),
        mcp_path: mcp.is_file().then(|| mcp.display().to_string()),
        recording: sessions.iter().any(|s| s.state == SessionState::Recording),
        failed_recordings: sessions
            .iter()
            .filter(|s| s.state == SessionState::Failed)
            .map(|s| s.id.clone())
            .collect(),
        pending_recordings: crate::pending::pending_recordings(
            &sessions,
            &state.queued_sessions.lock().expect("lock"),
        ),
        config,
    }
}

/// Partial config update from the settings screen.
#[derive(Deserialize, Default)]
pub struct ConfigPatch {
    theme: Option<Theme>,
    auto_transcribe: Option<bool>,
    auto_summarize: Option<bool>,
    /// `null` = Auto.
    transcription_provider: Option<Option<String>>,
    transcription_model: Option<Option<String>>,
    transcription_language: Option<Option<String>>,
    transcription_fallback: Option<bool>,
    summary_provider: Option<Option<String>>,
    summary_model: Option<Option<String>>,
    summary_base_url: Option<Option<String>>,
    summary_template: Option<String>,
    summary_language: Option<Option<String>>,
    summary_fallback: Option<bool>,
    check_for_updates: Option<bool>,
    install_updates: Option<bool>,
}

#[tauri::command]
pub fn update_config(state: State<'_, AppState>, patch: ConfigPatch) -> CmdResult<Config> {
    let mut config = state.config.write().expect("config lock");
    let empty_none = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
    if let Some(v) = patch.theme {
        config.theme = v;
    }
    if let Some(v) = patch.auto_transcribe {
        config.auto_transcribe = v;
    }
    if let Some(v) = patch.auto_summarize {
        config.auto_summarize = v;
    }
    if let Some(v) = patch.transcription_provider {
        config.transcription.provider = empty_none(v);
        config.transcription.model = None;
    }
    if let Some(v) = patch.transcription_model {
        config.transcription.model = empty_none(v);
    }
    if let Some(v) = patch.transcription_language {
        config.transcription.language = empty_none(v);
    }
    if let Some(v) = patch.transcription_fallback {
        config.transcription.fallback = v;
    }
    if let Some(v) = patch.summary_provider {
        config.summary.provider = empty_none(v);
        config.summary.model = None;
        config.summary.base_url = None;
    }
    if let Some(v) = patch.summary_model {
        config.summary.model = empty_none(v);
    }
    if let Some(v) = patch.summary_base_url {
        config.summary.base_url = empty_none(v);
    }
    if let Some(v) = patch.summary_template {
        config.summary.template = v;
    }
    if let Some(v) = patch.summary_language {
        config.summary.language = empty_none(v);
    }
    if let Some(v) = patch.summary_fallback {
        config.summary.fallback = v;
    }
    if let Some(v) = patch.check_for_updates {
        config.check_for_updates = v;
    }
    if let Some(v) = patch.install_updates {
        config.install_updates = v;
    }
    config.save().map_err(err)?;
    Ok(config.clone())
}

#[tauri::command]
pub fn set_api_key(provider: String, key: String) -> CmdResult<()> {
    if providers::spec(&provider).is_none() {
        return Err(format!("Unknown provider {provider}"));
    }
    if key.trim().is_empty() {
        return Err("The key is empty.".into());
    }
    secrets::set_api_key(&provider, &key).map_err(err)
}

#[tauri::command]
pub fn delete_api_key(provider: String) -> CmdResult<()> {
    secrets::delete_api_key(&provider).map_err(err)
}

// ---------- library folder ----------

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LibraryChange {
    /// First setup, or point to a folder (existing meetings there are adopted).
    Use,
    /// Move every meeting from the current library into the new folder.
    Move,
}

fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Different volume: copy, then delete the original.
    copy_dir(from, to)?;
    std::fs::remove_dir_all(from)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn set_library(app: AppHandle, path: String, change: LibraryChange) -> CmdResult<Config> {
    let state = app.state::<AppState>();
    let new_dir = PathBuf::from(&path);
    std::fs::create_dir_all(&new_dir).map_err(err)?;
    let new_dir = new_dir.canonicalize().map_err(err)?;
    let old = state.config().library_dir.filter(|d| d.is_dir());

    if change == LibraryChange::Move {
        let old = old.clone().ok_or("There is no current library to move.")?;
        let old = old.canonicalize().map_err(err)?;
        if old == new_dir {
            return Err("That is already the library folder.".into());
        }
        if new_dir.starts_with(&old) || old.starts_with(&new_dir) {
            return Err("Choose a folder outside the current library.".into());
        }
        if !state.busy.lock().expect("lock").is_empty()
            || list_sessions(&paths::staging_dir())
                .unwrap_or_default()
                .iter()
                .any(|s| s.state == SessionState::Recording)
        {
            return Err("Wait until recording and processing finish, then try again.".into());
        }
        let (from, to) = (old.clone(), new_dir.clone());
        tauri::async_runtime::spawn_blocking(move || -> std::io::Result<()> {
            for entry in std::fs::read_dir(&from)? {
                let entry = entry?;
                let name = entry.file_name();
                let n = name.to_string_lossy();
                // Year folders hold meetings; skip our temp dir and stray files.
                if !entry.file_type()?.is_dir() || n.starts_with('.') {
                    continue;
                }
                let target = to.join(&name);
                if target.exists() {
                    // Merge year folders meeting by meeting.
                    for m in std::fs::read_dir(entry.path())? {
                        let m = m?;
                        let dest = target.join(m.file_name());
                        if !dest.exists() {
                            move_dir(&m.path(), &dest)?;
                        }
                    }
                } else {
                    move_dir(&entry.path(), &target)?;
                }
            }
            Ok(())
        })
        .await
        .map_err(err)?
        .map_err(|e| format!("Moving recordings failed: {e}"))?;
    }

    let config = {
        let mut config = state.config.write().expect("config lock");
        config.library_dir = Some(new_dir.clone());
        config.save().map_err(err)?;
        config.clone()
    };
    let _ = app.asset_protocol_scope().allow_directory(&new_dir, true);
    state.rebuild_index();
    changed(&app, None);
    Ok(config)
}

// ---------- meetings ----------

#[derive(Serialize)]
pub struct MeetingCard {
    id: String,
    title: String,
    started_at: String,
    duration_ms: Option<i64>,
    source: String,
    platform: Option<String>,
    media_kind: Option<String>,
    thumbnail: Option<String>,
    transcribe: String,
    summarize: String,
    tags: Vec<String>,
}

fn rfc3339_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339())
        .unwrap_or_default()
}

#[tauri::command]
pub fn list_meetings(
    state: State<'_, AppState>,
    source: Option<String>,
) -> CmdResult<Vec<MeetingCard>> {
    let conn = state.index.lock().expect("index lock");
    let rows = index::list_meetings(
        &conn,
        &ListFilter {
            source,
            ..Default::default()
        },
    )
    .map_err(err)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let dir = PathBuf::from(&r.dir);
            let thumb = dir.join("thumbnail.jpg");
            MeetingCard {
                id: r.id,
                title: r.title,
                started_at: rfc3339_ms(r.started_at_ms),
                duration_ms: r.duration_ms,
                source: r.source,
                platform: r.platform,
                media_kind: r.media_kind,
                thumbnail: thumb.is_file().then(|| thumb.display().to_string()),
                transcribe: r.transcribe,
                summarize: r.summarize,
                tags: r.tags,
            }
        })
        .collect())
}

#[derive(Serialize)]
pub struct MeetingDetail {
    meeting: Meeting,
    dir: String,
    media_path: Option<String>,
    transcript: Option<Transcript>,
    notes: Option<Notes>,
    summary_markdown: Option<String>,
    busy: bool,
    estimated_cost_usd: Option<f64>,
    stt_provider: Option<String>,
}

#[tauri::command]
pub fn get_meeting(state: State<'_, AppState>, id: String) -> CmdResult<MeetingDetail> {
    let dir = meeting_dir(&state, &id)?;
    let meeting = Meeting::load(&dir).map_err(err)?;
    let media_path = meeting
        .media
        .as_ref()
        .map(|m| dir.join(&m.file))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string());
    let config = state.config();
    let stt = providers::resolve_stt(&config, &has_key).ok();
    let strategy = if meeting.tracks.is_some()
        && stt
            .as_ref()
            .is_some_and(|s| s.provider.id == "openai" && !s.model.contains("diarize"))
    {
        Strategy::Split
    } else {
        Strategy::Mixed
    };
    Ok(MeetingDetail {
        transcript: Transcript::load(&dir).ok(),
        notes: fsutil::read_json(&dir.join(NOTES_JSON)).ok(),
        summary_markdown: std::fs::read_to_string(dir.join(SUMMARY_MD)).ok(),
        busy: state.busy.lock().expect("lock").contains(&id),
        estimated_cost_usd: match (&stt, meeting.duration_ms) {
            (Some(s), Some(d)) => pipeline::estimate_stt_cost(s.provider.id, d, strategy),
            _ => None,
        },
        stt_provider: stt.map(|s| s.provider.name.to_string()),
        media_path,
        dir: dir.display().to_string(),
        meeting,
    })
}

#[tauri::command]
pub fn rename_meeting(app: AppHandle, id: String, title: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let title = title.trim();
    if title.is_empty() {
        return Err("The title is empty.".into());
    }
    let dir = meeting_dir(&state, &id)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    m.title = title.to_string();
    m.title_is_custom = true;
    m.save(&dir).map_err(err)?;
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

#[tauri::command]
pub fn rename_speaker(app: AppHandle, id: String, speaker: String, name: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let name = name.trim();
    if name.is_empty() {
        return Err("The name is empty.".into());
    }
    let dir = meeting_dir(&state, &id)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    let entry = m
        .speakers
        .entry(speaker)
        .or_insert(offrecord_core::meeting::Speaker {
            name: String::new(),
            is_me: false,
        });
    entry.name = name.to_string();
    m.save(&dir).map_err(err)?;
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Makes `from` the same person as `into` in a meeting (`from` = "unknown":
/// lines without a speaker). `into` keeps its name.
#[tauri::command]
pub fn merge_speakers(app: AppHandle, id: String, from: String, into: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let mut t = Transcript::load(&dir).map_err(err)?;
    let from_id = (from != "unknown").then_some(from.as_str());
    if t.merge_speaker(from_id, &into) == 0 {
        return Ok(());
    }
    t.save(&dir).map_err(err)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    if let Some(gone) = m.speakers.remove(&from) {
        let kept = m.speakers.entry(into).or_insert_with(|| gone.clone());
        kept.is_me |= gone.is_me;
    }
    m.save(&dir).map_err(err)?;
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

// ---------- tags ----------

/// Adds a tag to a meeting and returns it as saved: in the spelling the
/// library already uses for it, if any ("sales" joins "Sales").
#[tauri::command]
pub fn add_meeting_tag(app: AppHandle, id: String, tag: String) -> CmdResult<String> {
    let state = app.state::<AppState>();
    let tag = tags::normalize(&tag).ok_or("The tag is empty.")?;
    let tag = {
        let conn = state.index.lock().expect("index lock");
        let existing = index::list_tags(&conn).map_err(err)?;
        tags::canonical(existing.iter().map(|t| t.name.as_str()), &tag)
    };
    let dir = meeting_dir(&state, &id)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    if tags::add(&mut m.tags, &tag) {
        m.save(&dir).map_err(err)?;
        state.reindex(&dir);
        changed(&app, Some(id));
    }
    Ok(tag)
}

#[tauri::command]
pub fn remove_meeting_tag(app: AppHandle, id: String, tag: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    if tags::remove(&mut m.tags, &tag) {
        m.save(&dir).map_err(err)?;
        state.reindex(&dir);
        changed(&app, Some(id));
    }
    Ok(())
}

/// Rewrites a tag in every meeting that has it (`to` = `None` removes it)
/// and re-indexes them. Jobs re-read `meeting.json` before they save, so a
/// meeting being processed keeps the change.
fn retag_library(app: &AppHandle, from: &str, to: Option<&str>) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let dirs = {
        let conn = state.index.lock().expect("index lock");
        let mut dirs = index::tagged_dirs(&conn, from).map_err(err)?;
        // Meetings with the new name in another spelling take this one.
        if let Some(to) = to {
            for d in index::tagged_dirs(&conn, to).map_err(err)? {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
        }
        dirs
    };
    let result = tags::retag(&dirs, from, to);
    // After a failure some folders changed and some didn't: re-read them all.
    let reread = result.as_ref().map_or(&dirs, |changed| changed);
    for dir in reread {
        state.reindex(dir);
    }
    changed(app, None);
    result
        .map(|changed| changed.len())
        .map_err(|e| format!("Some recordings could not be updated: {e}"))
}

/// Renames a tag everywhere; onto an existing tag, the two become one.
/// Returns the new name as saved.
#[tauri::command(async)]
pub fn rename_tag(app: AppHandle, from: String, to: String) -> CmdResult<String> {
    let to = tags::normalize(&to).ok_or("The name is empty.")?;
    retag_library(&app, &from, Some(&to))?;
    Ok(to)
}

/// Removes a tag from every meeting. Returns how many meetings had it.
#[tauri::command(async)]
pub fn delete_tag(app: AppHandle, tag: String) -> CmdResult<usize> {
    retag_library(&app, &tag, None)
}

#[tauri::command]
pub fn delete_meeting(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    if state.busy.lock().expect("lock").contains(&id) {
        return Err("Wait until processing finishes.".into());
    }
    let dir = meeting_dir(&state, &id)?;
    move_to_trash(&dir).map_err(|e| format!("Could not move to the Trash: {e}"))?;
    let conn = state.index.lock().expect("index lock");
    index::remove_meeting(&conn, &id).map_err(err)?;
    drop(conn);
    changed(&app, None);
    Ok(())
}

/// Moves a file or folder to the Trash with NSFileManager. The trash crate's
/// default asks Finder through Apple Events, which a notarized app (hardened
/// runtime) may not send without another entitlement and an "Offrecord wants
/// to control Finder" prompt. The price: Finder offers no Put Back for it.
pub(crate) fn move_to_trash(path: &Path) -> Result<(), trash::Error> {
    #[cfg(target_os = "macos")]
    let trash = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut trash = trash::TrashContext::new();
        trash.set_delete_method(DeleteMethod::NsFileManager);
        trash
    };
    #[cfg(not(target_os = "macos"))]
    let trash = trash::TrashContext::new();
    trash.delete(path)
}

#[tauri::command]
pub fn reveal_meeting(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    tauri_plugin_opener::reveal_item_in_dir(&dir).map_err(err)
}

#[tauri::command]
pub fn reveal_path(path: String) -> CmdResult<()> {
    tauri_plugin_opener::reveal_item_in_dir(PathBuf::from(path)).map_err(err)
}

#[tauri::command]
pub fn transcribe(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let mut m = Meeting::load(&dir).map_err(err)?;
    m.stages.transcribe.set(StageStatus::Pending, None);
    m.save(&dir).map_err(err)?;
    if !jobs::enqueue(
        &state,
        Job::Transcribe {
            id: id.clone(),
            dir,
        },
    ) {
        return Err("This meeting is already being processed.".into());
    }
    changed(&app, Some(id));
    Ok(())
}

/// Marks a meeting the user does not want transcribed, so a failed or missing
/// transcript stops showing as a problem in the library. Transcribing it later
/// still works.
#[tauri::command]
pub fn skip_transcription(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    {
        // Held while saving, so a transcription can't be queued in between.
        let busy = state.busy.lock().expect("lock");
        if busy.contains(&id) {
            return Err("Wait until processing finishes.".into());
        }
        let mut m = Meeting::load(&dir).map_err(err)?;
        if m.stages.transcribe.status == StageStatus::Done {
            return Err("This meeting is already transcribed.".into());
        }
        m.stages.transcribe.set(StageStatus::Skipped, None);
        m.save(&dir).map_err(err)?;
    }
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

#[tauri::command]
pub fn summarize(app: AppHandle, id: String, template: Option<String>) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    if !dir.join("transcript.json").is_file() {
        return Err("Transcribe the meeting first.".into());
    }
    if !jobs::enqueue(
        &state,
        Job::Summarize {
            id: id.clone(),
            dir,
            template,
        },
    ) {
        return Err("This meeting is already being processed.".into());
    }
    changed(&app, Some(id));
    Ok(())
}

#[tauri::command]
pub async fn import_files(
    app: AppHandle,
    paths: Vec<String>,
    move_files: bool,
) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let library = state.library().ok_or("Choose a library folder first.")?;
    let ff = state.ffmpeg()?.clone();
    let mode = if move_files {
        ImportMode::Move
    } else {
        ImportMode::Copy
    };
    let mut imported = Vec::new();
    let mut errors = Vec::new();
    for p in paths {
        let (lib, ff, src) = (library.clone(), ff.clone(), PathBuf::from(&p));
        let result =
            tauri::async_runtime::spawn_blocking(move || import_file(&ff, &lib, &src, mode, None))
                .await
                .map_err(err)?;
        match result {
            Ok(dir) => imported.push(dir),
            Err(e) => errors.push(format!("{p}: {e}")),
        }
    }
    let auto = {
        let c = state.config();
        c.auto_transcribe && jobs::within_budget(&c)
    };
    for dir in &imported {
        state.reindex(dir);
        if auto && let Ok(m) = Meeting::load(dir) {
            jobs::enqueue(
                &state,
                Job::Transcribe {
                    id: m.id,
                    dir: dir.clone(),
                },
            );
        }
    }
    changed(&app, None);
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(imported.len())
}

/// Searches the library, or only the meetings with `tag`.
#[tauri::command]
pub fn search(
    state: State<'_, AppState>,
    query: String,
    tag: Option<String>,
) -> CmdResult<Vec<index::SearchHit>> {
    let conn = state.index.lock().expect("index lock");
    index::search(&conn, &query, tag.as_deref(), 50).map_err(err)
}

#[tauri::command]
pub fn export_transcript(
    state: State<'_, AppState>,
    id: String,
    format: String,
    path: String,
) -> CmdResult<()> {
    let format = Format::parse(&format).ok_or("Unknown format")?;
    let dir = meeting_dir(&state, &id)?;
    let meeting = Meeting::load(&dir).map_err(err)?;
    let transcript = Transcript::load(&dir).map_err(|_| "This meeting has no transcript yet.")?;
    std::fs::write(&path, export::render(format, &meeting, &transcript)).map_err(err)
}

#[tauri::command]
pub fn retry_failed_recordings(app: AppHandle) -> CmdResult<()> {
    for s in list_sessions(&paths::staging_dir()).map_err(err)? {
        if s.state == SessionState::Failed {
            let _ = std::fs::remove_file(s.dir.join(offrecord_core::staging::FINALIZE_ERROR_FILE));
        }
    }
    changed(&app, None);
    Ok(())
}

// ---------- templates ----------

#[tauri::command]
pub fn save_template(
    id: String,
    name: String,
    description: String,
    prompt: String,
) -> CmdResult<()> {
    let id: String = id
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if id.is_empty() || name.trim().is_empty() || prompt.trim().is_empty() {
        return Err("Name and instructions are required.".into());
    }
    let body = format!(
        "---\nid: {id}\nname: {}\ndescription: {}\n---\n{}\n",
        name.trim().replace('\n', " "),
        description.trim().replace('\n', " "),
        prompt.trim()
    );
    let dir = paths::app_data_dir().join("templates");
    fsutil::write_atomic(&dir.join(format!("{id}.md")), body.as_bytes()).map_err(err)
}

#[tauri::command]
pub fn delete_template(id: String) -> CmdResult<()> {
    let path = paths::app_data_dir()
        .join("templates")
        .join(format!("{id}.md"));
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(e)),
    }
}

// ---------- background ----------

#[tauri::command]
pub fn get_launch_at_login(app: AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub fn set_launch_at_login(app: AppHandle, enabled: bool) -> CmdResult<()> {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    if enabled {
        manager.enable().map_err(err)?;
    } else {
        manager.disable().map_err(err)?;
    }
    crate::tray::sync_login_item(&app);
    Ok(())
}

// ---------- player ----------

/// Loudness overview of the meeting's audio for the player (cached).
#[tauri::command]
pub async fn waveform(app: AppHandle, id: String) -> CmdResult<offrecord_core::waveform::Waveform> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let meeting = Meeting::load(&dir).map_err(err)?;
    let media = meeting
        .media
        .as_ref()
        .map(|m| dir.join(&m.file))
        .filter(|p| p.is_file())
        .ok_or("The media file is missing.")?;
    let cache = paths::app_data_dir()
        .join("cache")
        .join("waveforms")
        .join(format!("{id}.json"));
    let ff = state.ffmpeg()?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        offrecord_core::waveform::load_or_compute(&ff, &media, &cache)
    })
    .await
    .map_err(err)?
    .map_err(err)
}

// ---------- usage ----------

#[derive(Serialize)]
pub struct UsageView {
    summary: offrecord_core::usage::Summary,
    budget_usd: Option<f64>,
    pause_when_over_budget: bool,
    prices_as_of: &'static str,
}

#[tauri::command]
pub fn usage_summary(
    state: State<'_, AppState>,
    period: offrecord_core::usage::Period,
) -> UsageView {
    use offrecord_core::usage;
    let now = chrono::Local::now();
    let config = state.config();
    UsageView {
        summary: usage::summarize(&usage::read(), period.start(now), now),
        budget_usd: config.monthly_budget_usd,
        pause_when_over_budget: config.pause_when_over_budget,
        prices_as_of: offrecord_core::pricing::PRICES_AS_OF,
    }
}

#[tauri::command]
pub fn set_budget(
    state: State<'_, AppState>,
    budget_usd: Option<f64>,
    pause: bool,
) -> CmdResult<()> {
    let mut config = state.config.write().expect("config lock");
    config.monthly_budget_usd = budget_usd.filter(|b| b.is_finite() && *b > 0.0);
    config.pause_when_over_budget = pause;
    config.save().map_err(err)
}
