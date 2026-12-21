//! Background work: finalize recordings, transcribe, name speakers from the
//! video, write notes. Jobs run one at a time; every finished step notifies
//! the UI.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use offrecord_core::config::Config;
use offrecord_core::finalize::finalize_session;
use offrecord_core::index;
use offrecord_core::meeting::{Meeting, NotesFrom, Stage, StageStatus};
use offrecord_core::naming::{self, name_speakers};
use offrecord_core::note_files;
use offrecord_core::notes::summarize_meeting;
use offrecord_core::pipeline::{PipelineError, transcribe_meeting};
use offrecord_core::staging::{SessionState, StagedSession, list_sessions};
use offrecord_core::time::{SignedDuration, Timestamp};
use offrecord_core::usage;
use offrecord_core::{paths, providers, secrets};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;

use crate::state::{AppState, Work};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
        /// `None`: as usual (`note_files::usual`). Saved as `template` or
        /// `instructions`.
        #[serde(flatten)]
        from: Option<NotesFrom>,
    },
}

/// What naming speakers from the video does with what it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

impl NamingRun {
    /// Whether the notes are written as soon as the names are read.
    fn notes_follow(self) -> bool {
        let (Self::AfterTranscript { notes } | Self::Review { notes }) = self;
        notes
    }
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
    stage: impl FnOnce(&mut Meeting) -> &mut Stage,
) {
    if Meeting::update(dir, |m| stage(m).set(StageStatus::Running, None)).is_ok() {
        state.reindex(dir);
        notify(app, Some(id.to_string()));
    }
}

impl Job {
    /// The meeting it works on; a recording being saved is none yet.
    pub fn meeting(&self) -> Option<&str> {
        match self {
            Self::Finalize(_) => None,
            Self::Transcribe { id, .. }
            | Self::NameSpeakers { id, .. }
            | Self::Summarize { id, .. } => Some(id),
        }
    }

    /// What it does with that meeting.
    fn work(&self) -> Option<Work> {
        match self {
            Self::Finalize(_) => None,
            Self::Transcribe { .. } => Some(Work::Transcribing),
            Self::NameSpeakers { run, .. } => Some(Work::ReadingNames {
                notes_follow: run.notes_follow(),
            }),
            Self::Summarize { from, .. } => Some(Work::WritingNotes { from: from.clone() }),
        }
    }

    fn dir(&self) -> Option<&Path> {
        match self {
            Self::Finalize(_) => None,
            Self::Transcribe { dir, .. }
            | Self::NameSpeakers { dir, .. }
            | Self::Summarize { dir, .. } => Some(dir),
        }
    }

    /// The same job with the meeting's folder as it is now: it may have been
    /// renamed while the job waited.
    fn at(mut self, place: PathBuf) -> Self {
        match &mut self {
            Self::Finalize(_) => {}
            Self::Transcribe { dir, .. }
            | Self::NameSpeakers { dir, .. }
            | Self::Summarize { dir, .. } => *dir = place,
        }
        self
    }
}

/// Queues a job unless the meeting already has one.
pub fn enqueue(state: &AppState, job: Job) -> bool {
    if let (Some(id), Some(work)) = (job.meeting(), job.work()) {
        if !state.start_work(id, work) {
            return false;
        }
        state.unfinished.lock().expect("lock").add(&job);
    }
    if let Some(dir) = job.dir() {
        let _ = Meeting::update(dir, |m| start_over(&job, m));
    }
    state.jobs.send(job).is_ok()
}

/// Resets the stage of a job that is waiting from now on, also after it was
/// done or skipped before. Not for names from the video, whose stage says
/// whether they were ever read.
fn start_over(job: &Job, m: &mut Meeting) {
    let stages = &mut m.stages;
    match job {
        Job::Transcribe { .. } if stages.transcribe.status != StageStatus::Running => {
            stages.transcribe.set(StageStatus::Pending, None);
        }
        Job::Summarize { from, .. } if stages.summarize.status != StageStatus::Running => {
            stages.set_notes(StageStatus::Pending, None, from.clone());
        }
        _ => {}
    }
}

/// Whether a job of the last launch needs no more work although it is on the
/// list: the app ended between the result and the list, or the user skipped it.
/// While it waited its stage said something else ([`start_over`]). Otherwise
/// notes would be written, and paid for, twice.
fn is_over(job: &Job, m: &Meeting, config: &Config) -> bool {
    match job {
        Job::Transcribe { .. } => matches!(
            m.stages.transcribe.status,
            StageStatus::Done | StageStatus::Skipped
        ),
        // These notes, and not others that somebody wrote while it waited (the
        // command line tool, another computer). A job from before kinds left the
        // stage alone, and nothing says what that is about.
        Job::Summarize { from, dir, .. } => {
            let usual = || note_files::usual(dir, m, config);
            m.stages.summarize.status == StageStatus::Done
                && m.stages.summarize_from.as_ref().is_some_and(|written| {
                    from.as_ref().map_or_else(usual, Clone::clone) == *written
                })
        }
        Job::Finalize(_) | Job::NameSpeakers { .. } => false,
    }
}

/// The meeting's job is done, and it can get another.
fn finished(state: &AppState, id: &str) {
    state.unfinished.lock().expect("lock").remove(id);
    state.busy.lock().expect("lock").remove(id);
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

/// Where the meeting's folder is now. Jobs wait, and take minutes, and
/// somebody may have renamed it meanwhile.
fn place(id: &str, dir: PathBuf) -> PathBuf {
    Meeting::whereabouts(&dir, id).unwrap_or(dir)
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
                    let config = state.config();
                    if config.auto_transcribe && within_budget(&config) {
                        enqueue(
                            &state,
                            Job::Transcribe {
                                id: id.clone(),
                                dir: meeting_dir,
                            },
                        );
                    }
                    // With the next job queued, as below: an open page would
                    // offer to transcribe it.
                    notify(app, Some(id));
                }
                Err(e) => {
                    tracing::error!(session = %id, "finalize failed: {e}");
                    notify(app, None);
                }
            }
        }
        Job::Transcribe { id, dir } => {
            let dir = place(&id, dir);
            mark_running(app, &state, &id, &dir, |m| &mut m.stages.transcribe);
            let config = state.config();
            let result = match state.ffmpeg() {
                Ok(ff) => match transcribe_meeting(&dir, &config, ff).await {
                    // Paid for all the same.
                    Err(PipelineError::Gone(record)) => {
                        let _ = usage::append(&[*record]);
                        Err("the meeting was deleted".into())
                    }
                    result => result.map_err(|e| e.to_string()),
                },
                Err(e) => {
                    let _ = Meeting::update(&dir, |m| {
                        let error = Some(e.clone());
                        m.stages.transcribe.set(StageStatus::Failed, error);
                    });
                    Err(e)
                }
            };
            let dir = place(&id, dir);
            finished(&state, &id);
            state.reindex(&dir);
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
                                id: id.clone(),
                                dir,
                                run: NamingRun::AfterTranscript { notes },
                            },
                        );
                    } else if notes {
                        enqueue(
                            &state,
                            Job::Summarize {
                                id: id.clone(),
                                dir,
                                from: None,
                            },
                        );
                    }
                }
                Err(e) => tracing::warn!(meeting = %id, "transcription failed: {e}"),
            }
            // Only now, so that the page sees what comes next: it may wait
            // behind other meetings for a while.
            notify(app, Some(id));
        }
        Job::NameSpeakers { id, dir, run } => {
            let dir = place(&id, dir);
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
            let dir = place(&id, dir);
            finished(&state, &id);
            state.reindex(&dir);
            // First notes follow either way: without names from the video
            // they use the automatic ones.
            if run.notes_follow() {
                enqueue(
                    &state,
                    Job::Summarize {
                        id: id.clone(),
                        dir,
                        from: None,
                    },
                );
            }
            notify(app, Some(id));
        }
        Job::Summarize { id, dir, from } => {
            let dir = place(&id, dir);
            let config = state.config();
            // With what is written, so that the page says it from the start.
            let mut from = from;
            mark_running(app, &state, &id, &dir, |m| {
                let from = from.get_or_insert_with(|| note_files::usual(&dir, m, &config));
                let stages = &mut m.stages;
                stages.set_notes(StageStatus::Running, None, Some(from.clone()));
                &mut stages.summarize
            });
            // Every paid request counts, also when no notes came out.
            let (result, records) = summarize_meeting(&dir, &config, from).await;
            if let Err(e) = usage::append(&records) {
                tracing::warn!("usage log: {e}");
            }
            if let Err(e) = result {
                tracing::warn!(meeting = %id, "notes failed: {e}");
            }
            finished(&state, &id);
            state.reindex(&place(&id, dir));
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
                    .unwrap_or_else(offrecord_core::time::now_ms);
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
        // The library is on a disk that isn't connected.
        let mut is_away = false;
        loop {
            tick.tick().await;
            let Some(library) = app.state::<AppState>().library() else {
                last = None;
                is_away = app.state::<AppState>().config().library_dir.is_some();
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
            let changes = match &last {
                Some((dir, before)) if *dir == library => {
                    let changes = index::diff_snapshots(before, &now);
                    if changes.is_empty() {
                        None
                    } else {
                        Some(changes)
                    }
                }
                _ => None,
            };
            let is_new = last.as_ref().is_none_or(|(dir, _)| *dir != library);
            let is_back = std::mem::take(&mut is_away);
            if is_new || changes.is_some() {
                let app2 = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let state = app2.state::<AppState>();
                    let is_changed = is_back || changes.is_some();
                    if is_back {
                        // Whatever happened to it meanwhile.
                        state.rebuild_index();
                    } else if let Some(changes) = changes {
                        state.apply_library_changes(&changes);
                    }
                    // Jobs that could not be queued at launch: the library's
                    // disk was not there, or a meeting could not be read.
                    if !state.unfinished.lock().expect("lock").left().0.is_empty() {
                        resume_interrupted(&state);
                    }
                    if is_changed {
                        notify(&app2, None);
                    }
                })
                .await;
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
        if !waiting.contains(&id) && !busy.contains_key(&id) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A stage that says it is running for longer than any job takes.
const ABANDONED_AFTER: SignedDuration = SignedDuration::from_hours(6);

/// Where the meeting of a job from the last launch is.
#[derive(Debug)]
enum Left {
    There(PathBuf, Box<Meeting>),
    /// Its folder is there, and its meeting.json can't be read just now: a
    /// sync tool is still bringing it.
    Unreadable,
    /// Deleted, or in another library.
    Gone,
}

/// Looks in the folder that the index knows, or else in the one that the job
/// had: a meeting that couldn't be read while the library was indexed isn't in
/// the index, also when it can be read by now.
fn find_left(known: Option<PathBuf>, had: Option<&Path>, id: &str) -> Left {
    let is_indexed = known.is_some();
    let Some(dir) = known.or_else(|| had.map(Path::to_path_buf)) else {
        return Left::Gone;
    };
    match Meeting::load(&dir) {
        Ok(m) if m.id == id => Left::There(dir, Box::new(m)),
        // The index is behind: the library just changed.
        _ if is_indexed => Left::Unreadable,
        Err(_) if dir.join("meeting.json").is_file() => Left::Unreadable,
        _ => Left::Gone,
    }
}

/// Goes on with what the last launch left: the jobs it had, waiting or
/// running, and stages that are left "running" without one, by a version that
/// kept no list or long ago. A recent one that isn't on the list is being
/// worked on by somebody else: the CLI, or another computer with the same
/// synced library.
pub fn resume_interrupted(state: &AppState) {
    let Some(library) = state.library() else {
        return;
    };
    let ((left, quit), is_known) = {
        let unfinished = state.unfinished.lock().expect("lock");
        (unfinished.left(), unfinished.is_known())
    };
    let forget = |id: &str| state.unfinished.lock().expect("lock").forget_left(id);
    // A stage that was running each time the app ended without quitting may be
    // what ended it. `None`: the meeting can't be read just now.
    let may_go_on = |dir: &Path, stage: fn(&mut Meeting) -> &mut Stage| {
        let (_, go_on) = Meeting::update(dir, |m| stage(m).resume()).ok()?;
        if !go_on {
            state.reindex(dir);
        }
        Some(go_on)
    };
    // The notes are there, and only the end of their job couldn't be saved.
    let are_written = |dir: &Path| {
        let finished = Meeting::update(dir, |m| note_files::finish(dir, m));
        let is_done = finished.is_ok_and(|(_, is_done)| is_done);
        if is_done {
            state.reindex(dir);
        }
        is_done
    };
    let mut had_job = BTreeSet::new();
    for job in left {
        let Some(id) = job.meeting().map(String::from) else {
            continue;
        };
        had_job.insert(id.clone());
        // Something else works on it since the launch ("Keep audio only").
        // Trying now would count as another crash.
        if state.busy.lock().expect("lock").contains_key(&id) {
            continue;
        }
        let row = index::get_meeting(&state.index.lock().expect("index lock"), &id);
        let known = match row {
            Ok(row) => row.map(|row| PathBuf::from(row.dir)),
            Err(e) => {
                tracing::warn!(meeting = %id, "a waiting job stays: {e}");
                continue;
            }
        };
        let is_indexed = known.is_some();
        // Not in a library that the user has left since.
        let had = job.dir().filter(|dir| dir.starts_with(&library));
        let (dir, meeting) = match find_left(known, had, &id) {
            Left::There(dir, meeting) => (dir, meeting),
            // Tried again when the library changes (`spawn_library_watcher`).
            Left::Unreadable => {
                tracing::warn!(meeting = %id, "a waiting job stays: meeting.json can't be read");
                continue;
            }
            Left::Gone => {
                forget(&id);
                continue;
            }
        };
        if !is_indexed {
            state.reindex(&dir);
        }
        let job = job.at(dir.clone());
        let is_over = is_over(&job, &meeting, &state.config())
            || (matches!(job, Job::Summarize { .. }) && are_written(&dir));
        let stage: fn(&mut Meeting) -> &mut Stage = match &job {
            Job::Transcribe { .. } => |m| &mut m.stages.transcribe,
            Job::NameSpeakers { .. } => |m| &mut m.stages.speakers,
            _ => |m| &mut m.stages.summarize,
        };
        let go_on = match (is_over, quit) {
            (true, _) => Some(false),
            (false, true) => Some(true),
            (false, false) => may_go_on(&dir, stage),
        };
        match go_on {
            Some(true) => {
                enqueue(state, job);
            }
            Some(false) => forget(&id),
            None => {}
        }
    }
    for dir in index::scan_library(&library) {
        let Ok(m) = Meeting::load(&dir) else {
            continue;
        };
        // Busy: already queued since the launch.
        if had_job.contains(&m.id) || state.busy.lock().expect("lock").contains_key(&m.id) {
            continue;
        }
        let id = m.id.clone();
        let running = |s: &Stage| {
            let since = s.updated_at.map(|at| Timestamp::now() - at);
            s.status == StageStatus::Running
                && (!is_known || since.is_none_or(|age| age > ABANDONED_AFTER))
        };
        if running(&m.stages.transcribe) {
            if may_go_on(&dir, |m| &mut m.stages.transcribe) == Some(true) {
                enqueue(state, Job::Transcribe { id, dir });
            }
        } else if running(&m.stages.speakers) {
            // Whether it was a fresh transcript or the user asked is not
            // recorded: a review is the safe guess (nothing changes without
            // the user), and a fresh one still gets its first notes.
            let config = state.config();
            let run = NamingRun::Review {
                notes: m.stages.summarize.status == StageStatus::Pending
                    && config.auto_summarize
                    && within_budget(&config),
            };
            if may_go_on(&dir, |m| &mut m.stages.speakers) == Some(true) {
                enqueue(state, Job::NameSpeakers { id, dir, run });
            }
        } else if m.stages.summarize.status == StageStatus::Running
            && !are_written(&dir)
            && running(&m.stages.summarize)
            && may_go_on(&dir, |m| &mut m.stages.summarize) == Some(true)
        {
            let from = m.stages.summarize_from;
            enqueue(state, Job::Summarize { id, dir, from });
        }
    }
}

/// The app quits as it should: what is running is not to blame.
pub fn shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.unfinished.lock().expect("lock").quit();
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

/// This month's spend and the budget, once it is reached: automatic
/// processing pauses then (when the user set a budget); manual runs still work.
fn reached_budget(config: &Config) -> Option<(f64, f64)> {
    let budget = config.monthly_budget_usd.filter(|b| *b > 0.0)?;
    if !config.pause_when_over_budget {
        return None;
    }
    let now = offrecord_core::time::now_local();
    let month = usage::Period::ThisMonth.start(&now);
    let spent = usage::summarize(&usage::read(), month, &now).this_month_usd;
    (spent >= budget).then_some((spent, budget))
}

pub fn over_budget(config: &Config) -> bool {
    reached_budget(config).is_some()
}

/// Whether the next automatic job may start; the log says when it may not.
pub fn within_budget(config: &Config) -> bool {
    let Some((spent, budget)) = reached_budget(config) else {
        return true;
    };
    tracing::info!(
        spent,
        budget,
        "monthly budget reached; automatic processing paused"
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use offrecord_core::meeting::Source;

    #[test]
    fn the_page_learns_whether_notes_follow_the_names() {
        let names = |run| {
            let (id, dir) = ("m1".to_string(), PathBuf::from("call"));
            Job::NameSpeakers { id, dir, run }.work()
        };
        let work = names(NamingRun::AfterTranscript { notes: true });
        assert_eq!(work, Some(Work::ReadingNames { notes_follow: true }));
        // The user asked for the names only, or turned automatic notes off.
        for run in [
            NamingRun::Review { notes: false },
            NamingRun::AfterTranscript { notes: false },
        ] {
            let notes_follow = false;
            assert_eq!(names(run), Some(Work::ReadingNames { notes_follow }));
        }
        assert_eq!(
            serde_json::to_value(work).unwrap(),
            serde_json::json!({ "kind": "reading_names", "notes_follow": true })
        );
    }

    #[test]
    fn the_queue_says_what_notes_are_written_from() {
        let job = |from: Option<NotesFrom>| Job::Summarize {
            id: "c".into(),
            dir: "/lib/c".into(),
            from,
        };
        let template = Some(NotesFrom::Template("sales-call".into()));
        let words = Some(NotesFrom::Instructions("Write an email.".into()));
        for from in [None, template.clone(), words] {
            let saved = serde_json::to_string(&job(from.clone())).unwrap();
            assert_eq!(serde_json::from_str::<Job>(&saved).unwrap(), job(from));
        }
        // As versions before own instructions saved it, and read it.
        for (saved, from) in [(r#""sales-call""#, template), ("null", None)] {
            let json = format!(r#"{{"summarize":{{"id":"c","dir":"/lib/c","template":{saved}}}}}"#);
            assert_eq!(serde_json::from_str::<Job>(&json).unwrap(), job(from));
        }
    }

    #[test]
    fn a_job_that_is_done_does_not_run_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (id, dir) = ("c".to_string(), tmp.path().join("c"));
        let config = Config::default();
        let actions = NotesFrom::Template("action-items".into());
        let notes = |from: Option<NotesFrom>| Job::Summarize {
            id: id.clone(),
            dir: dir.clone(),
            from,
        };
        let job = notes(Some(actions.clone()));
        let mut m = Meeting::new("Call", Source::Recorded, Timestamp::now());
        // A list by a version that left the stage alone while the job waited.
        m.stages.summarize = Stage::done();
        assert!(!is_over(&job, &m, &config));

        start_over(&job, &mut m);
        assert_eq!(m.stages.summarize.status, StageStatus::Pending);
        for (status, over) in [
            (StageStatus::Pending, false),
            (StageStatus::Running, false),
            // It may work the next time.
            (StageStatus::Failed, false),
            (StageStatus::Done, true),
        ] {
            m.stages.set_notes(status, None, Some(actions.clone()));
            assert_eq!(is_over(&job, &m, &config), over, "{status:?}");
        }
        // Others were written meanwhile, by the command line tool say.
        let post = NotesFrom::Instructions("Write a post.".into());
        for other in [notes(Some(post)), notes(None)] {
            assert!(!is_over(&other, &m, &config), "{other:?}");
        }
        // The usual ones, which the job found out when it began.
        let general = NotesFrom::Template("general-notes".into());
        m.stages.set_notes(StageStatus::Done, None, Some(general));
        assert!(is_over(&notes(None), &m, &config));
        let transcribe = Job::Transcribe { id, dir };
        assert!(!is_over(&transcribe, &m, &config));
    }

    #[test]
    fn a_job_of_the_last_launch_waits_for_its_meeting() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("call");
        let meeting = Meeting::new("Call", Source::Recorded, Timestamp::now());
        let id = meeting.id.clone();
        let find = |known: Option<&Path>, had: &Path| {
            find_left(known.map(Path::to_path_buf), Some(had), &id)
        };

        // Deleted, or never in this library.
        assert!(matches!(find(None, &dir), Left::Gone));
        // A sync tool is still writing it.
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("meeting.json");
        std::fs::write(&file, "{\"id\": \"").unwrap();
        assert!(matches!(find(None, &dir), Left::Unreadable));
        assert!(matches!(find(Some(&dir), &dir), Left::Unreadable));
        // Complete since the library was indexed: it goes on, although the
        // index doesn't know the meeting.
        meeting.save(&dir).unwrap();
        assert!(matches!(find(None, &dir), Left::There(at, _) if at == dir));

        // Renamed since the job was queued, and another took the old name.
        let renamed = tmp.path().join("renamed");
        std::fs::rename(&dir, &renamed).unwrap();
        Meeting::new("Other", Source::Recorded, Timestamp::now())
            .save(&dir)
            .unwrap();
        assert!(matches!(find(Some(&renamed), &dir), Left::There(at, _) if at == renamed));
        assert!(matches!(find(None, &dir), Left::Gone));
        // The index is behind the library: asked again once it has caught up.
        assert!(matches!(find(Some(&dir), &dir), Left::Unreadable));
    }
}
