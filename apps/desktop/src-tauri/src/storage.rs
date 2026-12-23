//! Disk space: keeping only the audio of video meetings, for one meeting, for
//! all recordings older than some days, or automatically.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use offrecord_core::fsutil::composed;
use offrecord_core::import;
use offrecord_core::meeting::Meeting;
use offrecord_core::naming;
use offrecord_core::storage::{self, Estimate, LeftVideo, LibraryUsage, NotLeft, VideoMeeting};
use offrecord_core::time::{self, Timestamp};
use offrecord_trash::{TrashError, move_to_trash};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{Deleted, changed, meeting_dir, with_meeting_reserved};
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
    /// What came of the video. Unless it is in the Trash, it is still in the
    /// meeting's folder. `None`: for the reason in `error`, which may pass.
    pub video: Option<Deleted>,
    pub error: Option<String>,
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
    // Not before the video is in the Trash: until then it looks like one that
    // the Trash didn't take.
    state.busy.lock().expect("busy lock").remove(id);
    changed(app, Some(id.to_string()));
    kept
}

fn keep_audio(state: &AppState, id: &str, dir: &Path) -> Result<KeptAudio, String> {
    let done = storage::keep_audio_only(state.ffmpeg()?, dir).map_err(|e| e.to_string())?;
    // Pictures of the call go with its video. A review that waits still shows
    // when each name was read.
    let _ = std::fs::remove_dir_all(naming::review_frames_dir(id));
    state.reindex(dir);
    let moved = move_to_trash(&done.video_path).inspect_err(|e| {
        tracing::warn!(video = %done.video_path.display(), "could not trash the video: {e}");
    });
    let (video, error) = match Deleted::from_trash(moved) {
        Ok(video) => (Some(video), None),
        Err(e) => (None, Some(e)),
    };
    Ok(KeptAudio {
        video_bytes: done.video_bytes,
        audio_bytes: done.audio_bytes,
        video,
        error,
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

/// What came of removing videos that keeping audio only had left in their
/// meetings' folders.
#[derive(Debug, Default, Serialize)]
pub struct RemovedVideos {
    removed: usize,
    removed_bytes: u64,
    /// Were not there any more: deleted since the UI listed them.
    gone: usize,
    /// Still there, and trying again can't help. The UI offers to delete them
    /// permanently.
    refused: Vec<RefusedVideo>,
    /// Still there for another reason; `error` is the first one.
    failed: usize,
    error: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RefusedVideo {
    id: String,
    why: Deleted,
}

impl RemovedVideos {
    fn add(&mut self, id: String, removed: Result<Option<u64>, TrashError>) {
        let refused = |why| RefusedVideo { id, why };
        match removed {
            Ok(Some(bytes)) => {
                self.removed += 1;
                self.removed_bytes += bytes;
            }
            Ok(None) => self.gone += 1,
            Err(TrashError::NoTrash) => self.refused.push(refused(Deleted::NoTrash)),
            Err(TrashError::DoesNotFit) => self.refused.push(refused(Deleted::DoesNotFit)),
            Err(TrashError::Failed(e)) => {
                self.failed += 1;
                self.error.get_or_insert(e);
            }
        }
    }
}

/// Runs `remove` on the video that keeping audio only left in `dir`. Returns
/// its size, `None` when it is gone already.
fn remove_left_video(
    dir: &Path,
    remove: impl FnOnce(&Path) -> Result<(), TrashError>,
) -> Result<Option<u64>, TrashError> {
    let meeting = Meeting::load(dir)
        .map_err(|e| TrashError::Failed(format!("Could not read the meeting: {e}")))?;
    let video = match storage::left_video(dir, &meeting) {
        Ok(video) => video,
        Err(NotLeft::Gone) => return Ok(None),
        Err(e) => return Err(TrashError::Failed(e.to_string())),
    };
    remove(&video.path)?;
    Ok(Some(video.bytes))
}

/// Goes through the meetings the user was asked about, and no others: more
/// videos may have been left meanwhile.
async fn remove_left_videos(
    app: AppHandle,
    ids: Vec<String>,
    remove: fn(&Path) -> Result<(), TrashError>,
) -> CmdResult<RemovedVideos> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = RemovedVideos::default();
        for id in ids {
            let removed = with_meeting_reserved(&app, &id, Work::KeepingAudio, |dir| {
                remove_left_video(dir, remove)
            })
            .unwrap_or_else(|e| Err(TrashError::Failed(e)));
            if let Err(e) = &removed {
                tracing::warn!(meeting = %id, "a video stays in its folder: {e}");
            }
            result.add(id, removed);
        }
        changed(&app, None);
        result
    })
    .await
    .map_err(|e| e.to_string())
}

/// Moves videos to the Trash that keeping audio only could not move there. It
/// may work now: the file was in use, or the library has another disk.
#[tauri::command]
pub async fn trash_left_videos(app: AppHandle, ids: Vec<String>) -> CmdResult<RemovedVideos> {
    remove_left_videos(app, ids, move_to_trash).await
}

/// Deletes such videos when the Trash can't take them. Only for a user who was
/// told that nothing brings them back and said yes; never by the automatic rule.
#[tauri::command]
pub async fn delete_left_videos_permanently(
    app: AppHandle,
    ids: Vec<String>,
) -> CmdResult<RemovedVideos> {
    remove_left_videos(app, ids, |video| {
        std::fs::remove_file(video).map_err(|e| TrashError::Failed(e.to_string()))
    })
    .await
}

/// The videos the app can remove: of a meeting folder copied outside the app,
/// the library has only one, and a video is found by its meeting's id.
fn in_library(left: Vec<LeftVideo>, dir_of: impl Fn(&str) -> Option<PathBuf>) -> Vec<LeftVideo> {
    // Some disks list "й" as two characters, whatever the index has.
    let name = |dir: &Path| composed(&dir.to_string_lossy());
    left.into_iter()
        .filter(|video| {
            let dir = dir_of(&video.id);
            dir.is_some() && dir.as_deref().map(name) == video.path.parent().map(name)
        })
        .collect()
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
    let handle = app.clone();
    let view = tauri::async_runtime::spawn_blocking(move || {
        let (usage, older) = match &library {
            Some(lib) => {
                let mut usage = storage::library_usage(lib);
                let state = handle.state::<AppState>();
                usage.left_videos = in_library(usage.left_videos, |id| {
                    let work = state.busy.lock().expect("busy lock").get(id).cloned();
                    // It may only be on its way to the Trash.
                    if work == Some(Work::KeepingAudio) {
                        return None;
                    }
                    meeting_dir(&state, id).ok()
                });
                (Some(usage), older_than(lib, older_than_days))
            }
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
                if kept.video == Some(Deleted::InTrash) {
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
    use offrecord_core::meeting::{Media, MediaKind, Source, VideoRemoved};

    use super::*;

    #[test]
    fn removes_only_the_left_video() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        std::fs::write(dir.join("video.mp4"), [0u8; 10]).unwrap();
        std::fs::write(dir.join("audio.m4a"), [0u8; 3]).unwrap();
        let mut meeting = Meeting::new("Call", Source::Recorded, Timestamp::now());
        meeting.media = Some(Media {
            kind: MediaKind::Audio,
            file: "audio.m4a".into(),
            width: None,
            height: None,
        });
        meeting.save(dir).unwrap();
        let delete =
            |file: &Path| std::fs::remove_file(file).map_err(|e| TrashError::Failed(e.to_string()));
        // `meeting.json` doesn't say that this video was left.
        assert!(remove_left_video(dir, delete).is_err());
        assert!(dir.join("video.mp4").exists());

        meeting.video_removed = Some(VideoRemoved {
            at: Timestamp::now(),
            file: "video.mp4".into(),
            bytes: 10,
        });
        meeting.save(dir).unwrap();
        let refused = remove_left_video(dir, |_| Err(TrashError::NoTrash));
        assert_eq!(refused, Err(TrashError::NoTrash));
        assert_eq!(remove_left_video(dir, delete), Ok(Some(10)));
        assert!(!dir.join("video.mp4").exists());
        assert!(dir.join("audio.m4a").exists());
        assert_eq!(remove_left_video(dir, delete), Ok(None), "gone already");

        // It is there, and the only recording left.
        std::fs::write(dir.join("video.mp4"), [0u8; 10]).unwrap();
        std::fs::remove_file(dir.join("audio.m4a")).unwrap();
        let kept = remove_left_video(dir, delete).unwrap_err();
        assert_eq!(kept.to_string(), "the meeting's audio is missing");
        assert!(dir.join("video.mp4").exists());
    }

    #[test]
    fn lists_only_the_videos_of_meetings_in_the_library() {
        let left = |dir: &str| LeftVideo {
            path: Path::new(dir).join("video.mp4"),
            id: "a".into(),
            bytes: 1,
        };
        let both = vec![left("call"), left("call copy")];
        let listed = in_library(both.clone(), |_| Some("call copy".into()));
        assert_eq!(listed, [left("call copy")]);
        assert!(in_library(both, |_| None).is_empty());
        // "й" as one character in the index and as two on the disk.
        let short = in_library(vec![left("Созвон Андреи\u{306}")], |_| {
            Some("Созвон Андре\u{439}".into())
        });
        assert_eq!(short.len(), 1);
    }

    #[test]
    fn tells_apart_what_the_trash_can_not_take_and_what_may_work_later() {
        let mut result = RemovedVideos::default();
        result.add("a".into(), Ok(Some(7)));
        result.add("b".into(), Ok(Some(5)));
        result.add("g".into(), Ok(None));
        result.add("c".into(), Err(TrashError::DoesNotFit));
        result.add("d".into(), Err(TrashError::Failed("in use".into())));
        result.add("e".into(), Err(TrashError::NoTrash));
        result.add("f".into(), Err(TrashError::Failed("other".into())));
        assert_eq!((result.removed, result.removed_bytes), (2, 12));
        assert_eq!(result.gone, 1);
        let refused = |id: &str, why| RefusedVideo { id: id.into(), why };
        assert_eq!(
            result.refused,
            [
                refused("c", Deleted::DoesNotFit),
                refused("e", Deleted::NoTrash)
            ]
        );
        assert_eq!(result.failed, 2);
        assert_eq!(result.error.as_deref(), Some("in use"));
    }

    #[test]
    fn any_number_of_days_from_the_config_is_safe() {
        let library = tempfile::tempdir().unwrap();
        assert!(older_than(library.path(), u32::MAX).is_empty());
        assert!(older_than(library.path(), 0).is_empty());
    }
}
