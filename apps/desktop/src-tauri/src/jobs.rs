//! Background work: finalize recordings, transcribe, name speakers from the
//! video, write notes. Jobs run one at a time; every finished step notifies
//! the UI.

use std::path::{Path, PathBuf};
use std::time::Duration;

use offrecord_core::config::Config;
use offrecord_core::finalize::finalize_session;
use offrecord_core::index;
use offrecord_core::meeting::{Meeting, Stage, StageStatus};
use offrecord_core::naming::{self, name_speakers};
use offrecord_core::notes::summarize_meeting;
use offrecord_core::pipeline::transcribe_meeting;
use offrecord_core::staging::{SessionState, StagedSession, list_sessions};
use offrecord_core::usage;
use offrecord_core::{paths, providers, secrets};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;

use crate::state::AppState;

#[derive(Debug, Clone)]
pub enum Job {
    Finalize(PathBuf),
    Transcribe {
        id: String,
        dir: PathBuf,
    },
    /// Names speakers from the video, at once or for the user's review.
    NameSpeakers {
        id: String,
        dir: PathBuf,
        run: NamingRun,
    },
    Summarize {
        id: String,
        dir: PathBuf,
        template: Option<String>,
    },
}

/// What naming speakers from the video does with what it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamingRun {
    /// Right after transcription: the names go in at once (every name is
    /// automatic then), and the first notes follow when `notes`.
    AfterTranscript { notes: bool },
    /// A meeting that already had speakers: the changes wait for the user's
    /// review (`Meeting::names_review`), which writes the notes again if
    /// they ask. `notes`: first notes follow anyway (a run resumed after a
    /// crash, see `resume_interrupted`).
    Review { notes: bool },
}

/// Payload of the `library-changed` event.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Changed {
    pub id: Option<String>,
}

fn notify(app: &AppHandle, id: Option<String>) {
    let _ = app.emit("library-changed", Changed { id });
}

/// Shows a stage as running in the library as soon as its job starts. The
/// pipeline marks it too, but the index only learns that when the job ends,
/// and a long call takes minutes to transcribe.
fn mark_running(
    app: &AppHandle,
    state: &AppState,
    id: &str,
    dir: &Path,
    stage: fn(&mut Meeting) -> &mut Stage,
) {
    if Meeting::update(dir, |m| stage(m).set(StageStatus::Running, None)).is_ok() {
        state.reindex(dir);
        notify(app, Some(id.to_string()));
    }
}

/// Queues a job unless the meeting already has one. The meeting notes that it
/// waits: many can be in the queue when the app quits (a pile of imports, calls
/// back to back), and the next launch goes on with them.
pub fn enqueue(state: &AppState, job: Job) -> bool {
    if let Job::Transcribe { id, dir }
    | Job::NameSpeakers { id, dir, .. }
    | Job::Summarize { id, dir, .. } = &job
    {
        if !state.busy.lock().expect("busy lock").insert(id.clone()) {
            return false;
        }
        if matches!(job, Job::NameSpeakers { .. }) {
            state.naming_queued.lock().expect("lock").insert(id.clone());
        }
        let noted = Meeting::update(dir, |m| {
            let stage = match &job {
                Job::Transcribe { .. } => &mut m.stages.transcribe,
                Job::NameSpeakers { .. } => &mut m.stages.speakers,
                _ => &mut m.stages.summarize,
            };
            // Transcribing starts over, also after it was skipped.
            if matches!(job, Job::Transcribe { .. }) && stage.status != StageStatus::Running {
                stage.set(StageStatus::Pending, None);
            }
            stage.queued = true;
        });
        if let Err(e) = noted {
            tracing::warn!(meeting = %id, "the next launch won't know about this job: {e}");
        }
    }
    state.jobs.send(job).is_ok()
}

pub fn spawn_worker(app: AppHandle, mut rx: mpsc::UnboundedReceiver<Job>) {
    tauri::async_runtime::spawn(async move {
        while let Some(job) = rx.recv().await {
            let state = app.state::<AppState>();
            let _using = state.library_use.read().await;
            run(&app, job).await;
        }
    });
}

async fn run(app: &AppHandle, job: Job) {
    let state = app.state::<AppState>();
    match job {
        Job::Finalize(dir) => {
            let id = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let result = (|| -> Result<PathBuf, String> {
                let ff = state.ffmpeg()?;
                let library = state
                    .library()
                    .ok_or("Choose a library folder to save recordings.")?;
                let session = StagedSession::read(&dir).map_err(|e| e.to_string())?;
                finalize_session(ff, &session, &library).map_err(|e| e.to_string())
            })();
            state.queued_sessions.lock().expect("lock").remove(&id);
            match result {
                Ok(meeting_dir) => {
                    tracing::info!(dir = %meeting_dir.display(), "recording finalized");
                    state.reindex(&meeting_dir);
                    notify(app, Some(id.clone()));
                    let config = state.config();
                    if config.auto_transcribe && within_budget(&config) {
                        enqueue(
                            &state,
                            Job::Transcribe {
                                id,
                                dir: meeting_dir,
                            },
                        );
                    }
                }
                Err(e) => {
                    tracing::error!(session = %id, "finalize failed: {e}");
                    notify(app, None);
                }
            }
        }
        Job::Transcribe { id, dir } => {
            mark_running(app, &state, &id, &dir, |m| &mut m.stages.transcribe);
            let config = state.config();
            let result = match state.ffmpeg() {
                Ok(ff) => transcribe_meeting(&dir, &config, ff)
                    .await
                    .map_err(|e| e.to_string()),
                Err(e) => {
                    let _ = Meeting::update(&dir, |m| {
                        let error = Some(e.clone());
                        m.stages.transcribe.set(StageStatus::Failed, error);
                    });
                    Err(e)
                }
            };
            state.busy.lock().expect("lock").remove(&id);
            state.reindex(&dir);
            notify(app, Some(id.clone()));
            let result = result.map(|record| {
                if let Err(e) = usage::append(&[record]) {
                    tracing::warn!("usage log: {e}");
                }
            });
            match result {
                Ok(()) => {
                    let notes = config.auto_summarize && within_budget(&config);
                    if names_from_video(&config, &dir) {
                        enqueue(
                            &state,
                            Job::NameSpeakers {
                                id,
                                dir,
                                run: NamingRun::AfterTranscript { notes },
                            },
                        );
                    } else if notes {
                        enqueue(
                            &state,
                            Job::Summarize {
                                id,
                                dir,
                                template: None,
                            },
                        );
                    }
                }
                Err(e) => tracing::warn!(meeting = %id, "transcription failed: {e}"),
            }
        }
        Job::NameSpeakers { id, dir, run } => {
            mark_running(app, &state, &id, &dir, |m| &mut m.stages.speakers);
            let config = state.config();
            let mode = match run {
                NamingRun::AfterTranscript { .. } => naming::Mode::Apply,
                NamingRun::Review { .. } => naming::Mode::Review {
                    frames_dir: naming::review_frames_dir(&id),
                },
            };
            let (result, records) = match state.ffmpeg() {
                Ok(ff) => {
                    let (r, records) = name_speakers(&dir, &config, ff, &mode).await;
                    (r.map_err(|e| e.to_string()), records)
                }
                Err(e) => {
                    let _ = Meeting::update(&dir, |m| {
                        m.stages.speakers.set(StageStatus::Failed, Some(e.clone()));
                    });
                    (Err(e), Vec::new())
                }
            };
            if let Err(e) = usage::append(&records) {
                tracing::warn!("usage log: {e}");
            }
            if let Err(e) = result {
                tracing::warn!(meeting = %id, "naming speakers from the video failed: {e}");
            }
            state.naming_queued.lock().expect("lock").remove(&id);
            state.busy.lock().expect("lock").remove(&id);
            state.reindex(&dir);
            notify(app, Some(id.clone()));
            // First notes follow either way: without names from the video
            // they use the automatic ones.
            if matches!(
                run,
                NamingRun::AfterTranscript { notes: true } | NamingRun::Review { notes: true }
            ) {
                enqueue(
                    &state,
                    Job::Summarize {
                        id,
                        dir,
                        template: None,
                    },
                );
            }
        }
        Job::Summarize { id, dir, template } => {
            mark_running(app, &state, &id, &dir, |m| &mut m.stages.summarize);
            let config = state.config();
            // Every paid request counts, also when no notes came out.
            let (result, records) = summarize_meeting(&dir, &config, template.as_deref()).await;
            if let Err(e) = usage::append(&records) {
                tracing::warn!("usage log: {e}");
            }
            if let Err(e) = result {
                tracing::warn!(meeting = %id, "notes failed: {e}");
            }
            state.busy.lock().expect("lock").remove(&id);
            state.reindex(&dir);
            notify(app, Some(id));
        }
    }
}

/// Watches the staging folder and queues finished or interrupted recordings.
pub fn spawn_staging_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        let mut last_recording = false;
        let mut last_seen: Vec<(String, SessionState)> = Vec::new();
        loop {
            tick.tick().await;
            let state = app.state::<AppState>();
            let Ok(sessions) = list_sessions(&paths::staging_dir()) else {
                continue;
            };
            let live: Vec<_> = sessions
                .iter()
                .filter(|s| s.state == SessionState::Recording)
                .collect();
            let recording = !live.is_empty();
            if recording != last_recording {
                last_recording = recording;
                let since = live
                    .iter()
                    .filter_map(|s| s.session.as_ref().map(|f| f.info.started_at_ms))
                    .min()
                    .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                crate::tray::set_recording(&app, recording.then_some(since));
            }
            // The library shows staged sessions as cards until they are
            // saved, so it hears about every change.
            let seen: Vec<_> = sessions.iter().map(|s| (s.id.clone(), s.state)).collect();
            if seen != last_seen {
                last_seen = seen;
                notify(&app, None);
            }
            // Saving a recording needs both, and neither turns up by trying
            // again every few seconds (ffmpeg is looked for at launch).
            if state.library().is_none() || state.ffmpeg.is_none() {
                continue;
            }
            for s in sessions {
                if !matches!(s.state, SessionState::Completed | SessionState::Interrupted) {
                    continue;
                }
                let fresh = state
                    .queued_sessions
                    .lock()
                    .expect("lock")
                    .insert(s.id.clone());
                if fresh {
                    let _ = state.jobs.send(Job::Finalize(s.dir));
                }
            }
        }
    });
}

/// Watches the library folder for meetings added, changed, renamed or
/// deleted outside the app (the CLI, Finder, a synced folder), updates the
/// index and tells the UI. The app's own writes show up here too; indexing
/// them again is harmless.
pub fn spawn_library_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        let mut last: Option<(PathBuf, index::LibrarySnapshot)> = None;
        loop {
            tick.tick().await;
            let Some(library) = app.state::<AppState>().library() else {
                last = None;
                continue;
            };
            let scan = library.clone();
            let Ok(now) =
                tauri::async_runtime::spawn_blocking(move || index::LibrarySnapshot::take(&scan))
                    .await
            else {
                continue;
            };
            // A new library folder was just indexed from scratch; only
            // later changes count.
            if let Some((dir, before)) = &last
                && *dir == library
            {
                let changes = index::diff_snapshots(before, &now);
                if !changes.is_empty() {
                    let app2 = app.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        app2.state::<AppState>().apply_library_changes(&changes)
                    })
                    .await;
                    notify(&app, None);
                }
            }
            last = Some((library, now));
        }
    });
}

/// Removes the frames of reviews that are gone: applied in another copy of
/// the library, or a meeting deleted or a library left outside the app. They
/// show faces and screens, and stay only while their review waits.
pub fn prune_review_frames(state: &AppState) {
    let root = naming::review_frames_dir("");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    // The index was just rebuilt from the library: it knows which meetings
    // have a review waiting, without reading every meeting.json again.
    let rows = {
        let conn = state.index.lock().expect("index lock");
        index::list_meetings(&conn, &index::ListFilter::default())
    };
    let Ok(rows) = rows else {
        return;
    };
    let waiting: Vec<String> = rows
        .into_iter()
        .filter(|r| r.speakers == "review")
        .map(|r| r.id)
        .collect();
    // A queued run writes its frames before its review is saved.
    let busy = state.busy.lock().expect("lock").clone();
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().to_string();
        if !waiting.contains(&id) && !busy.contains(&id) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Queues what the last launch left: the stages it was working on when it
/// ended, unless they seem to be what ends it, and those that were waiting.
pub fn resume_interrupted(state: &AppState) {
    let Some(library) = state.library() else {
        return;
    };
    for dir in index::scan_library(&library) {
        let Ok(m) = Meeting::load(&dir) else {
            continue;
        };
        let left = |s: &Stage| s.status == StageStatus::Running || s.queued;
        let resume = |now: &Stage, stage: fn(&mut Meeting) -> &mut Stage| {
            left(now) && {
                let resumed = Meeting::update(&dir, |m| stage(m).resume());
                let go_on = resumed.is_ok_and(|(_, go_on)| go_on);
                if !go_on {
                    state.reindex(&dir);
                }
                go_on
            }
        };
        if resume(&m.stages.transcribe, |m| &mut m.stages.transcribe) {
            enqueue(
                state,
                Job::Transcribe {
                    id: m.id.clone(),
                    dir,
                },
            );
        } else if resume(&m.stages.speakers, |m| &mut m.stages.speakers) {
            // Whether it was a fresh transcript or the user asked is not
            // recorded: a review is the safe guess (nothing changes without
            // the user), and a fresh one still gets its first notes.
            let config = state.config();
            let run = NamingRun::Review {
                notes: m.stages.summarize.status == StageStatus::Pending
                    && config.auto_summarize
                    && within_budget(&config),
            };
            enqueue(
                state,
                Job::NameSpeakers {
                    id: m.id.clone(),
                    dir,
                    run,
                },
            );
        } else if resume(&m.stages.summarize, |m| &mut m.stages.summarize) {
            enqueue(
                state,
                Job::Summarize {
                    id: m.id.clone(),
                    dir,
                    template: None,
                },
            );
        }
    }
}

/// Whether a newly transcribed meeting gets its speakers named from the
/// video: it has one, the user wants it, a notes provider is set up, and
/// the budget allows.
fn names_from_video(config: &Config, dir: &Path) -> bool {
    config.name_speakers_from_video
        && Meeting::load(dir).is_ok_and(|m| naming::video_path(dir, &m).is_some())
        && providers::llm_candidates(config, &secrets::has_api_key).is_ok()
        && within_budget(config)
}

/// Automatic processing pauses once this month's spend reaches the budget
/// (when the user set one); manual runs still work.
pub fn within_budget(config: &Config) -> bool {
    let Some(budget) = config.monthly_budget_usd.filter(|b| *b > 0.0) else {
        return true;
    };
    if !config.pause_when_over_budget {
        return true;
    }
    let now = chrono::Local::now();
    let spent =
        usage::summarize(&usage::read(), usage::Period::ThisMonth.start(now), now).this_month_usd;
    let ok = spent < budget;
    if !ok {
        tracing::info!(
            spent,
            budget,
            "monthly budget reached; automatic processing paused"
        );
    }
    ok
}
