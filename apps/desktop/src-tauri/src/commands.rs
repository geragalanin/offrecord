//! Commands called from the UI (`invoke`). Errors are user-facing strings.

use std::path::{Path, PathBuf};

use offrecord_core::config::{Config, Theme};
use offrecord_core::export::{self, Format};
use offrecord_core::index::{self, ListFilter};
use offrecord_core::meeting::{ChosenBy, Meeting, NotesFrom, StageStatus};
use offrecord_core::native_host::EXTENSION_ID;
use offrecord_core::note_files;
use offrecord_core::pipeline;
use offrecord_core::providers::{self, PROVIDERS};
use offrecord_core::staging::{SessionState, list_sessions};
use offrecord_core::storage::{self, LeftVideo, MeetingSize, left_video, meeting_size};
use offrecord_core::templates::{self, DEFAULT_TEMPLATE, Template};
use offrecord_core::time::{self, Timestamp};
use offrecord_core::transcript::Transcript;
use offrecord_core::{fsutil, naming, paths, relocate, secrets, speakers, stt, tags};
use offrecord_trash::{TrashError, move_to_trash};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::agents;
use crate::claude_extension;
use crate::jobs::{self, Changed, Job, NamingRun};
use crate::state::{AppState, Work};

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
    /// Its transcription model tells voices apart.
    labels_speakers: bool,
}

#[derive(Serialize)]
pub struct ChainItem {
    provider: &'static str,
    name: &'static str,
    model: String,
    /// The model tells voices apart (transcription only).
    labels_speakers: bool,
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
    /// Nothing is transcribed or written by itself until next month.
    over_budget: bool,
    failed_recordings: Vec<String>,
    /// Recordings that are not in the library yet (shown as cards meanwhile).
    pending_recordings: Vec<crate::pending::PendingRecording>,
}

/// Whether a transcription model tells voices apart.
fn labels_speakers(provider: &str, model: &str) -> bool {
    stt::capabilities(provider, model).is_some_and(|c| c.diarization)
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
                    labels_speakers: labels_speakers(r.provider.id, &r.model),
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

/// Other AI apps that loaded the MCP server lately.
#[tauri::command(async)]
pub fn other_agents() -> Vec<agents::OtherAgent> {
    agents::others(&mcp_binary().display().to_string())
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
                labels_speakers: p.stt_default().is_some_and(|m| labels_speakers(p.id, m)),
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
        over_budget: jobs::over_budget(&config),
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

/// A field that may be `null`. Without this, serde reads `null` the same as a
/// field that was left out.
fn given<'de, D, T>(value: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(value).map(Some)
}

/// Partial config update from the settings screen.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ConfigPatch {
    theme: Option<Theme>,
    auto_transcribe: Option<bool>,
    auto_summarize: Option<bool>,
    name_speakers_from_video: Option<bool>,
    // `null` = Auto, the default or none; a field left out stays as it is.
    #[serde(deserialize_with = "given")]
    transcription_provider: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    transcription_model: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    transcription_language: Option<Option<String>>,
    transcription_fallback: Option<bool>,
    #[serde(deserialize_with = "given")]
    summary_provider: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    summary_model: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    summary_base_url: Option<Option<String>>,
    summary_template: Option<String>,
    #[serde(deserialize_with = "given")]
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
    if let Some(v) = patch.name_speakers_from_video {
        config.name_speakers_from_video = v;
    }
    if let Some(v) = patch.transcription_provider {
        config.transcription.provider = empty_none(v);
        config.transcription.model = None;
    }
    if let Some(v) = patch.transcription_model {
        config.transcription.model = empty_none(v);
    }
    providers::forget_retired_models(&mut config);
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

/// Changes the library folder. Returns how many recordings could not be moved
/// along and stayed in the old one.
#[tauri::command]
pub async fn set_library(app: AppHandle, path: String, change: LibraryChange) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let new_dir = PathBuf::from(&path);
    std::fs::create_dir_all(&new_dir).map_err(err)?;
    let new_dir = new_dir.canonicalize().map_err(err)?;
    let old = state.config().library_dir.filter(|d| d.is_dir());

    // Whoever works in the library keeps its path until done: a recording
    // being saved or a file being imported would end up in the old folder.
    let wait = "Wait until recording and processing finish, then try again.";
    let _changing = state.library_use.try_write().map_err(|_| wait)?;
    // Queued jobs hold paths of the old folder too.
    if !state.busy.lock().expect("lock").is_empty() {
        return Err(wait.into());
    }
    let use_new_dir = {
        let (app, new_dir) = (app.clone(), new_dir.clone());
        move || {
            let state = app.state::<AppState>();
            let mut config = state.config.write().expect("config lock");
            let old = config.library_dir.replace(new_dir);
            config.save().inspect_err(|_| config.library_dir = old)
        }
    };

    let left = if change == LibraryChange::Move {
        let old = old.ok_or("There is no current library to move.")?;
        let old = old.canonicalize().map_err(err)?;
        if old == new_dir {
            return Err("That is already the library folder.".into());
        }
        if new_dir.starts_with(&old) || old.starts_with(&new_dir) {
            return Err("Choose a folder outside the current library.".into());
        }
        if list_sessions(&paths::staging_dir())
            .unwrap_or_default()
            .iter()
            .any(|s| s.state == SessionState::Recording)
        {
            return Err(wait.into());
        }
        let to = new_dir.clone();
        tauri::async_runtime::spawn_blocking(move || relocate::move_library(&old, &to, use_new_dir))
            .await
            .map_err(err)?
            .map_err(|e| {
                format!("Moving recordings failed: {e}. They are still in the current folder.")
            })?
    } else {
        use_new_dir().map_err(err)?;
        0
    };
    let _ = app.asset_protocol_scope().allow_directory(&new_dir, true);
    state.rebuild_index();
    changed(&app, None);
    Ok(left)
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
    speakers: String,
    summarize: String,
    tags: Vec<String>,
}

fn rfc3339_ms(ms: i64) -> String {
    Timestamp::from_millisecond(ms)
        .map(time::to_rfc3339)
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
                speakers: r.speakers,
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
    size: MeetingSize,
    /// The video that keeping audio only could not move to the Trash.
    left_video: Option<LeftVideo>,
    media_path: Option<String>,
    transcript: Option<Transcript>,
    /// Every version of every kind, the oldest first.
    notes: Vec<note_files::Version>,
    /// What notes come from by themselves, as after a new transcript.
    usual_notes: NotesFrom,
    /// What the main notes are written from again.
    notes_again: NotesFrom,
    /// What the app does with it, waiting or running.
    work: Option<Work>,
    estimated_cost_usd: Option<f64>,
    stt_provider: Option<String>,
    /// The model that made the transcript tells voices apart; `None` without
    /// a transcript or for a provider Offrecord no longer knows.
    labels_speakers: Option<bool>,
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
    let transcript = Transcript::load(&dir).ok();
    let notes = note_files::versions(&dir, &meeting);
    let work = state.busy.lock().expect("lock").get(&id).cloned();
    Ok(MeetingDetail {
        labels_speakers: transcript
            .as_ref()
            .and_then(|t| stt::capabilities(&t.provider, &t.model))
            .map(|c| c.diarization),
        transcript,
        usual_notes: note_files::usual_of(&notes, &meeting, &config),
        notes_again: note_files::again_of(&notes, &meeting, &config),
        notes,
        // Until that is done, the video may only be on its way to the Trash.
        left_video: left_video(&dir, &meeting)
            .ok()
            .filter(|_| work != Some(Work::KeepingAudio)),
        work,
        estimated_cost_usd: match (&stt, meeting.duration_ms) {
            (Some(s), Some(d)) => {
                pipeline::estimate_stt_cost(s.provider.id, &s.model, d, meeting.tracks.is_some())
            }
            _ => None,
        },
        stt_provider: stt.map(|s| s.provider.name.to_string()),
        media_path,
        size: meeting_size(&dir, &meeting),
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
    Meeting::update(&dir, |m| {
        m.title = title.to_string();
        m.title_is_custom = true;
    })
    .map_err(err)?;
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Dates an imported meeting by when it was recorded (RFC 3339). The library
/// sorts it there from then on; the date it was added stays.
#[tauri::command]
pub fn set_meeting_date(app: AppHandle, id: String, started_at: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let at: Timestamp = started_at
        .parse()
        .map_err(|_| "That is not a date.".to_string())?;
    let dir = meeting_dir(&state, &id)?;
    Meeting::update(&dir, |m| m.set_started_at(at))
        .map_err(err)?
        .1
        .map_err(err)?;
    // The heading of transcript.md has the date.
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
    Meeting::update(&dir, |m| {
        let entry = m
            .speakers
            .entry(speaker)
            .or_insert_with(|| offrecord_core::meeting::Speaker::new("", false));
        entry.name = name.to_string();
        // Never replaced by a name read from the video.
        entry.named_by = Some(ChosenBy::User);
    })
    .map_err(err)?;
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Changes a meeting's speakers in `meeting.json` and `transcript.json`
/// together, in the meeting's turn (`Meeting::update`), so no other writer
/// comes between the two files. The transcript is saved first, and the
/// meeting only if that worked: a failed save leaves both as they were.
fn with_transcript<T>(
    dir: &Path,
    change: impl FnOnce(&mut Meeting, &mut Transcript) -> T,
) -> CmdResult<T> {
    let (_, out) = Meeting::update(dir, |m| -> std::io::Result<T> {
        let mut t = Transcript::load(dir)?;
        let before = t.clone();
        let mut changed = m.clone();
        let out = change(&mut changed, &mut t);
        if t != before {
            t.save(dir)?;
        }
        *m = changed;
        Ok(out)
    })
    .map_err(err)?;
    out.map_err(err)
}

/// Makes `from` the same person as `into` in a meeting (`from` = "unknown":
/// lines without a speaker). `into` keeps its name.
#[tauri::command]
pub fn merge_speakers(app: AppHandle, id: String, from: String, into: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let from_id = (from != "unknown").then_some(from.as_str());
    let moved = with_transcript(&dir, |m, t| {
        speakers::merge(m, t, from_id, &into, ChosenBy::User)
    })?;
    if moved == 0 {
        return Ok(());
    }
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Undoes the merge of `speaker` into another one, by the user or from the
/// video: its lines go back to it, with its own name.
#[tauri::command]
pub fn separate_speakers(app: AppHandle, id: String, speaker: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    if !with_transcript(&dir, |m, t| speakers::separate(m, t, &speaker))? {
        return Err("These speakers are no longer merged.".into());
    }
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Reads the speakers' names from the meeting's video, in the background;
/// the changes wait for the user's review.
#[tauri::command]
pub fn name_speakers(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let m = Meeting::load(&dir).map_err(err)?;
    if naming::video_path(&dir, &m).is_none() {
        return Err("This meeting has no video.".into());
    }
    if !dir.join("transcript.json").is_file() {
        return Err("Transcribe the meeting first.".into());
    }
    if !jobs::enqueue(
        &state,
        Job::NameSpeakers {
            id: id.clone(),
            dir,
            run: NamingRun::Review { notes: false },
        },
    ) {
        return Err("This meeting is already being processed.".into());
    }
    changed(&app, Some(id));
    Ok(())
}

/// Applies the changes the user kept in a meeting's review of names read
/// from the video; with `rewrite_notes`, the main notes are written again
/// with the new names.
#[tauri::command]
pub fn apply_names(
    app: AppHandle,
    id: String,
    choice: naming::Choice,
    rewrite_notes: bool,
) -> CmdResult<()> {
    let state = app.state::<AppState>();
    if state.busy.lock().expect("lock").contains_key(&id) {
        return Err("Wait until processing finishes.".into());
    }
    let dir = meeting_dir(&state, &id)?;
    let Some((named, merged)) = with_transcript(&dir, |m, t| naming::apply_review(m, t, &choice))?
    else {
        return Err("These names were already applied or dismissed.".into());
    };
    let _ = std::fs::remove_dir_all(naming::review_frames_dir(&id));
    let _ = pipeline::rerender_transcript(&dir);
    state.reindex(&dir);
    let m = Meeting::load(&dir).map_err(err)?;
    let notes = note_files::versions(&dir, &m);
    if rewrite_notes && named + merged > 0 && !notes.is_empty() {
        let from = Some(note_files::again_of(&notes, &m, &state.config()));
        let id = id.clone();
        jobs::enqueue(&state, Job::Summarize { id, dir, from });
    }
    changed(&app, Some(id));
    Ok(())
}

/// A frame of a review, as a data URL: the frames live in the app data
/// cache, outside the folders the webview may read.
#[derive(Serialize)]
pub struct ReviewFrameImage {
    file: String,
    url: String,
}

/// The frames a meeting's review shows. A frame no longer in the cache is
/// left out (the review shows the moment without its picture).
#[tauri::command(async)]
pub fn names_review_frames(app: AppHandle, id: String) -> CmdResult<Vec<ReviewFrameImage>> {
    use base64::Engine as _;
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let m = Meeting::load(&dir).map_err(err)?;
    let Some(review) = m.names_review else {
        return Ok(Vec::new());
    };
    let frames_dir = naming::review_frames_dir(&id);
    let mut out: Vec<ReviewFrameImage> = Vec::new();
    for f in review.frames() {
        // Only plain file names: the review comes from a file on disk.
        if f.file.contains(['/', '\\']) || out.iter().any(|o| o.file == f.file) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(frames_dir.join(&f.file)) {
            out.push(ReviewFrameImage {
                file: f.file.clone(),
                url: format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(bytes)
                ),
            });
        }
    }
    Ok(out)
}

/// Older video meetings whose speakers were never named from the video.
#[derive(Serialize)]
pub struct NamingBacklog {
    meetings: usize,
}

/// Transcribed video meetings to name, from the index alone (asked on every
/// library change while Settings is open).
fn meetings_to_name(state: &AppState) -> CmdResult<Vec<index::MeetingRow>> {
    let rows = {
        let conn = state.index.lock().expect("index lock");
        index::list_meetings(&conn, &ListFilter::default()).map_err(err)?
    };
    let busy = state.busy.lock().expect("lock").clone();
    Ok(rows
        .into_iter()
        .filter(|r| {
            r.media_kind.as_deref() == Some("video")
                && r.has_transcript
                && matches!(r.speakers.as_str(), "pending" | "failed")
                && !busy.contains_key(&r.id)
        })
        .collect())
}

#[tauri::command]
pub fn naming_backlog(state: State<'_, AppState>) -> CmdResult<NamingBacklog> {
    let list = meetings_to_name(&state)?;
    Ok(NamingBacklog {
        meetings: list.len(),
    })
}

/// Reads the speakers' names of every older video meeting from its video,
/// one at a time; each meeting's changes wait for the user's review.
/// Returns how many were queued.
#[tauri::command(async)]
pub fn name_speakers_in_library(app: AppHandle) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let mut queued = 0;
    for r in meetings_to_name(&state)? {
        // The files decide: the video may be gone (Keep audio only).
        let dir = PathBuf::from(&r.dir);
        if !Meeting::load(&dir).is_ok_and(|m| naming::wants_names(&dir, &m)) {
            continue;
        }
        let run = NamingRun::Review { notes: false };
        if jobs::enqueue(&state, Job::NameSpeakers { id: r.id, dir, run }) {
            queued += 1;
        }
    }
    changed(&app, None);
    Ok(queued)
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
    let (_, added) = tags::edit(&dir, std::slice::from_ref(&tag), &[]).map_err(err)?;
    if added {
        state.reindex(&dir);
        changed(&app, Some(id));
    }
    Ok(tag)
}

#[tauri::command]
pub fn remove_meeting_tag(app: AppHandle, id: String, tag: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let (_, removed) = tags::edit(&dir, &[], &[tag]).map_err(err)?;
    if removed {
        state.reindex(&dir);
        changed(&app, Some(id));
    }
    Ok(())
}

/// Rewrites a tag in every meeting that has it (`to` = `None` removes it)
/// and re-indexes them.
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

/// What came of moving a meeting or its video to the Trash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Deleted {
    InTrash,
    /// It is still there: the disk has no Trash. The UI offers to delete it
    /// permanently, as for `DoesNotFit`.
    NoTrash,
    DoesNotFit,
}

impl Deleted {
    /// The error is one that may pass, so it is only shown.
    pub(crate) fn from_trash(moved: Result<(), TrashError>) -> Result<Self, String> {
        match moved {
            Ok(()) => Ok(Self::InTrash),
            Err(TrashError::NoTrash) => Ok(Self::NoTrash),
            Err(TrashError::DoesNotFit) => Ok(Self::DoesNotFit),
            Err(TrashError::Failed(e)) => Err(e),
        }
    }
}

#[tauri::command(async)]
pub fn delete_meeting(app: AppHandle, id: String) -> CmdResult<Deleted> {
    Deleted::from_trash(remove_meeting(&app, &id, move_to_trash)?)
        .map_err(|e| format!("Could not move to the Trash: {e}"))
}

/// Deletes a meeting the Trash can't take. Only for a user who was told that
/// nothing brings it back and said yes.
#[tauri::command(async)]
pub fn delete_meeting_permanently(app: AppHandle, id: String) -> CmdResult<()> {
    remove_meeting(&app, &id, storage::delete_permanently)?
        .map_err(|e| format!("Could not delete the meeting: {e}"))
}

/// Runs `delete` on the meeting's folder and takes the meeting out of the
/// library when it worked.
fn remove_meeting<E>(
    app: &AppHandle,
    id: &str,
    delete: impl FnOnce(&Path) -> Result<(), E>,
) -> CmdResult<Result<(), E>> {
    let done = with_meeting_reserved(app, id, Work::Deleting, |dir| {
        let deleted = delete(dir);
        if deleted.is_err() {
            // What is left of it.
            app.state::<AppState>().reindex(dir);
        }
        deleted
    });
    if matches!(done, Ok(Ok(()))) {
        forget_meeting(app, id)?;
    } else {
        // A page opened meanwhile would go on showing the meeting as busy.
        changed(app, Some(id.to_string()));
    }
    done
}

/// Runs `work` on the meeting's folder. Until it is done nothing else starts on
/// the meeting and the library doesn't move, nor does an update restart the app
/// by itself. The caller tells the UI afterwards.
pub(crate) fn with_meeting_reserved<T>(
    app: &AppHandle,
    id: &str,
    kind: Work,
    work: impl FnOnce(&Path) -> T,
) -> CmdResult<T> {
    let state = app.state::<AppState>();
    let _using = state
        .library_use
        .try_read()
        .map_err(|_| "Wait until the library has moved.")?;
    if !state.start_work(id, kind) {
        return Err("Wait until processing finishes.".into());
    }
    let done = meeting_dir(&state, id)
        .and_then(|dir| own_folder(&dir, id))
        .map(|dir| work(&dir));
    state.busy.lock().expect("busy lock").remove(id);
    done
}

/// The meeting's folder: `dir`, or where the meeting is now if folders were
/// renamed outside the app and the index is a few seconds behind. Only one
/// whose `meeting.json` has this id.
fn own_folder(dir: &Path, id: &str) -> CmdResult<PathBuf> {
    let dir = Meeting::whereabouts(dir, id).map_err(err)?;
    match Meeting::load(&dir) {
        Ok(m) if m.id == id => Ok(dir),
        Ok(_) => Err("This meeting no longer exists.".into()),
        Err(e) => Err(format!("Could not read the meeting: {e}")),
    }
}

/// Removes what the app keeps about a meeting outside its folder.
fn forget_meeting(app: &AppHandle, id: &str) -> CmdResult<()> {
    let _ = std::fs::remove_dir_all(naming::review_frames_dir(id));
    let state = app.state::<AppState>();
    index::remove_meeting(&state.index.lock().expect("index lock"), id).map_err(err)?;
    changed(app, None);
    Ok(())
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
    let job = Job::Transcribe {
        id: id.clone(),
        dir: dir.clone(),
    };
    if !jobs::enqueue(&state, job) {
        return Err("This meeting is already being processed.".into());
    }
    state.reindex(&dir);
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
        if busy.contains_key(&id) {
            return Err("Wait until processing finishes.".into());
        }
        let (_, skipped) = Meeting::update(&dir, |m| {
            let stage = &mut m.stages.transcribe;
            let open = stage.status != StageStatus::Done;
            if open {
                stage.set(StageStatus::Skipped, None);
            }
            open
        })
        .map_err(err)?;
        if !skipped {
            return Err("This meeting is already transcribed.".into());
        }
        state.unfinished.lock().expect("lock").remove(&id);
    }
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Writes notes from a template or the user's own instructions; earlier ones
/// of the same kind stay as versions.
#[tauri::command]
pub fn summarize(app: AppHandle, id: String, from: NotesFrom) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    if !dir.join("transcript.json").is_file() {
        return Err("Transcribe the meeting first.".into());
    }
    if matches!(&from, NotesFrom::Instructions(text) if text.trim().is_empty()) {
        return Err("Say what the notes should contain.".into());
    }
    if !jobs::enqueue(
        &state,
        Job::Summarize {
            id: id.clone(),
            dir,
            from: Some(from),
        },
    ) {
        return Err("This meeting is already being processed.".into());
    }
    changed(&app, Some(id));
    Ok(())
}

/// Deletes one version of a meeting's notes for good: the one written `at`
/// that time (RFC 3339).
#[tauri::command]
pub fn delete_notes(app: AppHandle, id: String, at: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let at = time::parse(&at).map_err(err)?;
    let dir = meeting_dir(&state, &id)?;
    let deleted = note_files::delete(&dir, at);
    // After an error too: a part of it may be done.
    state.reindex(&dir);
    changed(&app, Some(id));
    // Gone already (in Finder, on another computer) is as good.
    deleted.map(drop).map_err(err)
}

/// The notes of a meeting by these instructions become the first ones of a
/// template that was made of them.
#[tauri::command]
pub fn notes_to_template(
    app: AppHandle,
    id: String,
    instructions: String,
    template: String,
) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    let template = templates::get(&template).ok_or("The template is gone.")?;
    let moved = note_files::move_to_template(&dir, &instructions, &template);
    state.reindex(&dir);
    changed(&app, Some(id));
    moved.map(drop).map_err(err)
}

/// Forgets instructions of the user's own that gave no notes.
#[tauri::command]
pub fn discard_instructions(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let dir = meeting_dir(&state, &id)?;
    note_files::discard_unwritten(&dir).map_err(err)?;
    state.reindex(&dir);
    changed(&app, Some(id));
    Ok(())
}

/// Searches the library, or only the meetings with `tag` or from `source`.
#[tauri::command]
pub fn search(
    state: State<'_, AppState>,
    query: String,
    tag: Option<String>,
    source: Option<String>,
) -> CmdResult<Vec<index::SearchHit>> {
    let conn = state.index.lock().expect("index lock");
    let scope = index::Scope {
        tag: tag.as_deref(),
        source: source.as_deref(),
        ..Default::default()
    };
    index::search_in(&conn, &query, scope, 50).map_err(err)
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
    let text = export::render(format, &meeting, &transcript);
    // Not `fs::write`: on a network disk it doesn't tell when saving failed.
    fsutil::write_atomic(Path::new(&path), text.as_bytes()).map_err(err)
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

fn write_template(id: &str, name: &str, description: &str, prompt: &str) -> CmdResult<Template> {
    if name.trim().is_empty() || prompt.trim().is_empty() {
        return Err("Name and instructions are required.".into());
    }
    templates::save(id, name, description, prompt).map_err(err)
}

/// Saves a template, a new one with an empty `id`. Returns its id.
#[tauri::command]
pub fn save_template(
    id: String,
    name: String,
    description: String,
    prompt: String,
) -> CmdResult<String> {
    write_template(&id, &name, &description, &prompt).map(|t| t.id)
}

#[tauri::command]
pub fn delete_template(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    templates::delete(&id).map_err(err)?;
    // Unless a built-in is back in its place.
    if templates::get(&id).is_none() {
        let mut config = state.config.write().expect("config lock");
        if config.summary.template == id {
            config.summary.template = DEFAULT_TEMPLATE.into();
            config.save().map_err(err)?;
        }
    }
    Ok(())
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
    let now = time::now_local();
    let config = state.config();
    UsageView {
        summary: usage::summarize(&usage::read(), period.start(&now), &now),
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

#[cfg(test)]
mod tests {
    use super::*;
    use offrecord_core::meeting::Source;

    #[test]
    fn null_in_a_settings_patch_is_a_choice() {
        let patch: ConfigPatch = serde_json::from_value(serde_json::json!({
            "transcription_provider": null,
            "transcription_language": "ru",
            "summary_fallback": false,
        }))
        .unwrap();
        assert_eq!(patch.transcription_provider, Some(None), "back to Auto");
        assert_eq!(patch.transcription_language, Some(Some("ru".into())));
        assert_eq!(patch.summary_provider, None, "left as it is");
        assert_eq!(patch.summary_fallback, Some(false));
    }

    #[test]
    fn deletes_only_a_folder_that_names_the_meeting() {
        let library = tempfile::tempdir().unwrap();
        let year = library.path().join("2026");
        let add = |name: &str| {
            let dir = year.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let meeting = Meeting::new(name, Source::Imported, Timestamp::now());
            meeting.save(&dir).unwrap();
            (dir, meeting.id)
        };
        let (first, first_id) = add("first");
        let (second, second_id) = add("second");
        assert_eq!(own_folder(&first, &first_id).unwrap(), first);

        // Swapped outside the app: the index still has the old places.
        let aside = year.join("aside");
        std::fs::rename(&first, &aside).unwrap();
        std::fs::rename(&second, &first).unwrap();
        std::fs::rename(&aside, &second).unwrap();
        assert_eq!(own_folder(&first, &first_id).unwrap(), second);
        assert_eq!(own_folder(&second, &second_id).unwrap(), first);

        assert!(own_folder(&first, "another").is_err());
        std::fs::write(second.join("meeting.json"), "{").unwrap();
        assert!(own_folder(&second, &first_id).is_err());
    }
}
