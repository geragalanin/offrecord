//! Importing files from the window or the menu bar: one after another, and
//! what the window shows of it meanwhile.

use std::path::PathBuf;
use std::sync::Mutex;

use offrecord_core::convert;
use offrecord_core::import::{ImportMode, import_file};
use offrecord_core::meeting::Meeting;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::changed;
use crate::jobs::{self, Job};
use crate::state::AppState;

/// Files that were handed over and are not imported yet. More can be added
/// while a long one is being converted: they wait, and count along, so that
/// the window shows that they were noticed.
#[derive(Debug)]
struct Queue {
    done: usize,
    total: usize,
    /// The file in work and whether it is being converted.
    now: Option<(String, bool)>,
}

const EMPTY: Queue = Queue {
    done: 0,
    total: 0,
    now: None,
};

static QUEUE: Mutex<Queue> = Mutex::new(EMPTY);

/// Held by the import whose turn it is. Converting a video takes the whole
/// processor, so two at once would only make both late.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Payload of the `import-progress` event; `null` when everything is done.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportProgress {
    file: String,
    /// Counted from 1.
    number: usize,
    total: usize,
    /// The file is made playable first, which can take minutes.
    converting: bool,
}

impl Queue {
    fn finish_one(&mut self) {
        self.done += 1;
        if self.done == self.total {
            *self = EMPTY;
        }
    }

    fn progress(&self) -> Option<ImportProgress> {
        let (file, converting) = self.now.clone()?;
        Some(ImportProgress {
            file,
            number: self.done + 1,
            total: self.total,
            converting,
        })
    }
}

fn change(change: impl FnOnce(&mut Queue)) -> Option<ImportProgress> {
    let mut queue = QUEUE.lock().expect("import queue lock");
    change(&mut queue);
    queue.progress()
}

fn show(app: &AppHandle, progress: Option<ImportProgress>) {
    let _ = app.emit("import-progress", progress);
}

/// Whether files are being imported, which a restart would cut off.
pub fn importing() -> bool {
    QUEUE.lock().expect("import queue lock").total > 0
}

#[tauri::command]
pub async fn import_files(
    app: AppHandle,
    paths: Vec<String>,
    move_files: bool,
) -> Result<usize, String> {
    let state = app.state::<AppState>();
    let _using = state.library_use.read().await;
    let library = state.library().ok_or("Choose a library folder first.")?;
    let ff = state.ffmpeg()?.clone();
    let mode = if move_files {
        ImportMode::Move
    } else {
        ImportMode::Copy
    };
    show(&app, change(|queue| queue.total += paths.len()));
    let _turn = TURN.lock().await;
    let mut imported = 0;
    let mut errors = Vec::new();
    for path in paths.iter().map(PathBuf::from) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let now = (name.clone(), convert::is_needed(&path));
        show(&app, change(|queue| queue.now = Some(now)));
        let (library, ff) = (library.clone(), ff.clone());
        let result = tauri::async_runtime::spawn_blocking(move || {
            import_file(&ff, &library, &path, mode, None)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result.map_err(|e| e.to_string()));
        match result {
            Ok(dir) => {
                imported += 1;
                add_to_library(&app, &state, dir);
            }
            Err(e) => errors.push(format!("Couldn't import {name}: {e}")),
        }
        change(Queue::finish_one);
    }
    show(&app, change(|_| ()));
    if errors.is_empty() {
        Ok(imported)
    } else {
        Err(errors.join("\n"))
    }
}

/// Shows a meeting that was just imported and starts its automatic processing.
fn add_to_library(app: &AppHandle, state: &AppState, dir: PathBuf) {
    state.reindex(&dir);
    changed(app, None);
    let config = state.config();
    if config.auto_transcribe
        && jobs::within_budget(&config)
        && let Ok(m) = Meeting::load(&dir)
    {
        jobs::enqueue(state, Job::Transcribe { id: m.id, dir });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_added_meanwhile_count_along() {
        let mut queue = EMPTY;
        let shown = |queue: &Queue| queue.progress().map(|p| (p.file, p.number, p.total));
        queue.total += 1;
        assert_eq!(shown(&queue), None, "nothing has begun");
        queue.now = Some(("long.avi".into(), true));
        assert_eq!(shown(&queue), Some(("long.avi".into(), 1, 1)));
        queue.total += 1;
        assert_eq!(shown(&queue), Some(("long.avi".into(), 1, 2)));
        queue.finish_one();
        queue.now = Some(("call.mp4".into(), false));
        assert_eq!(shown(&queue), Some(("call.mp4".into(), 2, 2)));
        queue.finish_one();
        assert_eq!(shown(&queue), None);
        assert_eq!(
            (queue.done, queue.total),
            (0, 0),
            "the next one counts anew"
        );
    }
}
