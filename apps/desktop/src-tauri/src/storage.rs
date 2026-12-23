//! Disk space: keeping only the audio of video meetings, for one meeting, for
//! all recordings older than some days, or automatically.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use offrecord_core::import;
use offrecord_core::naming;
use offrecord_core::storage::{self, Estimate, LibraryUsage, VideoMeeting};
use offrecord_core::time::{self, Timestamp};
use offrecord_trash::move_to_trash;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{changed, meeting_dir};
use crate::state::{AppState, Work};

type CmdResult<T> = Result<T, String>;

/// How often the automatic rule looks for old videos.
const AUTO_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Delay after launch before the first automatic check.
const AUTO_FIRST_AFTER: Duration = Duration::from_secs(2 * 60);

/// A bulk run (by hand or automatic) is in progress.
static BULK_RUNNING: AtomicBool = AtomicBool::new(false);

/// Result of keeping audio only for one meeting.
#[derive(Debug, Clone, Serialize)]
pub struct KeptAudio {
    pub video_bytes: u64,
    pub audio_bytes: u64,
    /// The video went to the Trash; otherwise it is still in the meeting folder.
    pub in_trash: bool,
    pub note: Option<String>,
}

/// Keeps audio only for one meeting and moves its video to the Trash. Holds
/// the meeting's busy marker, so no transcription starts meanwhile, and tells
/// the UI when it starts and when it ends, also when it failed: a page opened
/// meanwhile would go on showing the meeting as busy.
fn convert(app: &AppHandle, id: &str, dir: &Path) -> Result<KeptAudio, String> {
    let state = app.state::<AppState>();
    if !state.start_work(id, Work::KeepingAudio) {
        return Err("Wait until processing of this meeting finishes.".into());
    }
    changed(app, Some(id.to_string()));
    let kept = keep_audio(&state, id, dir);
    changed(app, Some(id.to_string()));
    kept
}

fn keep_audio(state: &AppState, id: &str, dir: &Path) -> Result<KeptAudio, String> {
    let result = state
        .ffmpeg()
        .and_then(|ff| storage::keep_audio_only(ff, dir).map_err(|e| e.to_string()));
    state.busy.lock().expect("busy lock").remove(id);
    let done = result?;
    // Pictures of the call go with its video. A review that waits still shows
    // when each name was read.
    let _ = std::fs::remove_dir_all(naming::review_frames_dir(id));
    state.reindex(dir);
    let (in_trash, note) = match move_to_trash(&done.video_path) {
        Ok(()) => (true, None),
        Err(e) => {
            tracing::warn!(video = %done.video_path.display(), "could not trash the video: {e}");
            (
                false,
                Some(format!(
                    "The audio is kept, but the video could not be moved to the Trash ({e}). \
                     It is still in the meeting folder."
                )),
            )
        }
    };
    Ok(KeptAudio {
        video_bytes: done.video_bytes,
        audio_bytes: done.audio_bytes,
        in_trash,
        note,
    })
}

#[tauri::command]
pub fn audio_only_estimate(state: State<'_, AppState>, id: String) -> CmdResult<Estimate> {
    let dir = meeting_dir(&state, &id)?;
    let ff = state.ffmpeg()?;
    storage::estimate(ff, &dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn keep_audio_only(app: AppHandle, id: String) -> CmdResult<KeptAudio> {
    let state = app.state::<AppState>();
    let _using = state.library_use.read().await;
    let dir = meeting_dir(&state, &id)?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || convert(&handle, &id, &dir))
        .await
        .map_err(|e| e.to_string())?
}

fn older_than(library: &Path, days: u32) -> Vec<VideoMeeting> {
    // Saturates: `days` can come from config.json, and the years before
    // -9999 are out of jiff's reach.
    let cutoff = time::minus_ms(Timestamp::now(), u64::from(days) * 86_400_000);
    storage::video_meetings(library)
        .into_iter()
        .filter(|v| v.since < cutoff)
        .collect()
}

#[derive(Serialize)]
pub struct StorageView {
    library: Option<String>,
    usage: Option<LibraryUsage>,
    /// Recordings with video older than the asked number of days.
    older_count: usize,
    older_bytes: u64,
    /// Automatic rule: keep audio only after this many days.
    auto_days: Option<u32>,
    /// A bulk run is in progress.
    running: bool,
}

#[tauri::command]
pub async fn storage_summary(app: AppHandle, older_than_days: u32) -> CmdResult<StorageView> {
    let state = app.state::<AppState>();
    let auto_days = state.config().auto_audio_only_days;
    let library = state.library();
    let view = tauri::async_runtime::spawn_blocking(move || {
        let (usage, older) = match &library {
            Some(lib) => (
                Some(storage::library_usage(lib)),
                older_than(lib, older_than_days),
            ),
            None => (None, Vec::new()),
        };
        StorageView {
            library: library.map(|l| l.display().to_string()),
            usage,
            older_count: older.len(),
            older_bytes: older.iter().map(|v| v.video_bytes).sum(),
            auto_days,
            running: BULK_RUNNING.load(Ordering::SeqCst),
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(view)
}

/// Payload of `audio-only-progress`.
#[derive(Clone, Serialize)]
struct Progress {
    done: usize,
    total: usize,
}

/// Payload of `audio-only-done`.
#[derive(Clone, Serialize)]
pub struct BulkResult {
    converted: usize,
    failed: usize,
    /// Size of the videos moved to the Trash.
    trashed_bytes: u64,
    /// Videos that could not be moved to the Trash (still in their folders).
    not_trashed: usize,
    automatic: bool,
}

fn run_bulk(app: &AppHandle, targets: Vec<VideoMeeting>, automatic: bool) -> BulkResult {
    let total = targets.len();
    let mut result = BulkResult {
        converted: 0,
        failed: 0,
        trashed_bytes: 0,
        not_trashed: 0,
        automatic,
    };
    for (i, video) in targets.into_iter().enumerate() {
        match convert(app, &video.id, &video.dir) {
            Ok(kept) => {
                result.converted += 1;
                if kept.in_trash {
                    result.trashed_bytes += kept.video_bytes;
                } else {
                    result.not_trashed += 1;
                }
            }
            Err(e) => {
                tracing::warn!(meeting = %video.id, "keep audio only failed: {e}");
                result.failed += 1;
            }
        }
        let _ = app.emit("audio-only-progress", Progress { done: i + 1, total });
    }
    result
}

/// Starts keeping audio only for every recording older than `days`, in the
/// background. Returns how many recordings it will go through.
fn start_bulk(app: &AppHandle, days: u32, automatic: bool) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let using = state
        .library_use
        .clone()
        .try_read_owned()
        .map_err(|_| "Wait until the library has moved.")?;
    let library = state.library().ok_or("No library folder is set.")?;
    let targets = older_than(&library, days);
    if targets.is_empty() {
        return Ok(0);
    }
    if BULK_RUNNING.swap(true, Ordering::SeqCst) {
        return Err("Videos are already being converted.".into());
    }
    let count = targets.len();
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = run_bulk(&handle, targets, automatic);
        drop(using);
        BULK_RUNNING.store(false, Ordering::SeqCst);
        tracing::info!(
            converted = result.converted,
            failed = result.failed,
            "kept audio only for old recordings"
        );
        let _ = handle.emit("audio-only-done", result);
    });
    Ok(count)
}

#[tauri::command]
pub fn keep_audio_only_older_than(app: AppHandle, days: u32) -> CmdResult<usize> {
    start_bulk(&app, days, false)
}

/// Turns the automatic rule on (`Some(days)`) or off. With `run_now`, old
/// recordings are converted right away instead of at the next check.
#[tauri::command]
pub fn set_auto_audio_only(app: AppHandle, days: Option<u32>, run_now: bool) -> CmdResult<usize> {
    let state = app.state::<AppState>();
    let days = days.filter(|d| *d > 0);
    {
        let mut config = state.config.write().expect("config lock");
        config.auto_audio_only_days = days;
        config.save().map_err(|e| e.to_string())?;
    }
    match days {
        Some(days) if run_now => start_bulk(&app, days, true),
        _ => Ok(0),
    }
}

/// Applies the automatic rule and deletes unfinished imports a little after
/// launch and then a few times a day.
pub fn spawn_auto(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(AUTO_FIRST_AFTER).await;
        let mut tick = tokio::time::interval(AUTO_EVERY);
        loop {
            tick.tick().await;
            if let Some(library) = app.state::<AppState>().library() {
                let _ =
                    tauri::async_runtime::spawn_blocking(move || import::clean_up(&library)).await;
            }
            let Some(days) = app.state::<AppState>().config().auto_audio_only_days else {
                continue;
            };
            match start_bulk(&app, days, true) {
                Ok(0) => {}
                Ok(n) => tracing::info!(recordings = n, "automatic keep audio only started"),
                Err(e) => tracing::info!("automatic keep audio only skipped: {e}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_number_of_days_from_the_config_is_safe() {
        let library = tempfile::tempdir().unwrap();
        assert!(older_than(library.path(), u32::MAX).is_empty());
        assert!(older_than(library.path(), 0).is_empty());
    }
}
