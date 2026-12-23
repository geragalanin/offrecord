//! Shared application state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::index::{self, Connection};
use offrecord_core::meeting::NotesFrom;
use offrecord_core::{paths, providers};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::jobs::Job;
use crate::unfinished::Unfinished;

/// What the app does with a meeting, waiting or running, so that its page
/// says that and doesn't have to guess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Work {
    Transcribing,
    /// From the video. `notes_follow`: the notes are written right after.
    ReadingNames {
        notes_follow: bool,
    },
    /// `from`: `None` for the usual kind, which is decided when it starts.
    WritingNotes {
        from: Option<NotesFrom>,
    },
    /// The video is replaced by its audio, or one left from that is removed.
    KeepingAudio,
    /// It goes to the Trash or is deleted permanently.
    Deleting,
}

pub struct AppState {
    pub config: RwLock<Config>,
    pub ffmpeg: Option<Ffmpeg>,
    pub index: Mutex<Connection>,
    pub jobs: mpsc::UnboundedSender<Job>,
    /// Staging sessions already handed to the job queue.
    pub queued_sessions: Mutex<BTreeSet<String>>,
    /// Meeting ids with a queued or running job (prevents double work), and
    /// what is done with each.
    pub busy: Mutex<BTreeMap<String, Work>>,
    /// The jobs behind `busy`, for the next launch.
    pub unfinished: Mutex<Unfinished>,
    /// Held for reading by everything that works in the library folder for
    /// longer than one edit (jobs, imports, keeping audio only), and for
    /// writing while the folder is changed. Work that comes during a move
    /// waits, and then finds the new folder.
    pub library_use: Arc<tokio::sync::RwLock<()>>,
    /// Folder of the bundled browser extension, if found.
    pub extension_dir: Option<PathBuf>,
}

impl AppState {
    pub fn new(
        jobs: mpsc::UnboundedSender<Job>,
        extension_dir: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let mut config = Config::load()?;
        if providers::forget_retired_models(&mut config)
            && let Err(e) = config.save()
        {
            tracing::warn!("could not save the config without a retired model: {e}");
        }
        let ffmpeg = match Ffmpeg::locate() {
            Ok(f) => {
                tracing::info!("ffmpeg: {}", f.ffmpeg.display());
                Some(f)
            }
            Err(e) => {
                tracing::error!("ffmpeg unavailable: {e}");
                None
            }
        };
        let index = index::open(&paths::index_db())?;
        Ok(Self {
            config: RwLock::new(config),
            ffmpeg,
            index: Mutex::new(index),
            jobs,
            queued_sessions: Mutex::new(BTreeSet::new()),
            busy: Mutex::new(BTreeMap::new()),
            unfinished: Mutex::new(Unfinished::open(paths::app_data_dir().join("queue.json"))),
            library_use: Arc::default(),
            extension_dir,
        })
    }

    pub fn config(&self) -> Config {
        self.config.read().expect("config lock").clone()
    }

    pub fn library(&self) -> Option<PathBuf> {
        self.config().library_dir.filter(|d| d.is_dir())
    }

    /// Whether the library is being moved, which a restart would cut off.
    pub fn changing_library(&self) -> bool {
        // Nothing waits for writing (see `set_library`), so reading is refused
        // only while the folder is being changed.
        self.library_use.try_read().is_err()
    }

    pub fn ffmpeg(&self) -> Result<&Ffmpeg, String> {
        self.ffmpeg.as_ref().ok_or_else(|| {
            // Releases for macOS and Windows bring it along.
            if cfg!(target_os = "linux") {
                "ffmpeg was not found. Install ffmpeg and restart Offrecord.".to_string()
            } else {
                "ffmpeg was not found. Install Offrecord again.".to_string()
            }
        })
    }

    /// Marks a meeting as being worked on, unless it already is. Whoever
    /// calls this takes it out of `busy` again.
    pub fn start_work(&self, id: &str, work: Work) -> bool {
        let mut busy = self.busy.lock().expect("busy lock");
        if busy.contains_key(id) {
            return false;
        }
        busy.insert(id.to_string(), work);
        true
    }

    /// A meeting is being deleted. Other work starts again after a restart;
    /// this would leave half a meeting.
    pub fn deleting(&self) -> bool {
        let busy = self.busy.lock().expect("busy lock");
        busy.values().any(|work| *work == Work::Deleting)
    }

    /// Re-indexes one meeting folder.
    pub fn reindex(&self, dir: &std::path::Path) {
        let mut conn = self.index.lock().expect("index lock");
        if let Err(e) = index::index_meeting(&mut conn, dir) {
            tracing::warn!(dir = %dir.display(), "index failed: {e}");
        }
    }

    /// Re-indexes folders that changed outside the app.
    pub fn apply_library_changes(&self, changes: &index::LibraryChanges) {
        let mut conn = self.index.lock().expect("index lock");
        if let Err(e) = index::apply_changes(&mut conn, changes) {
            tracing::warn!("index update failed: {e}");
        }
    }

    /// Rebuilds the whole index from the library folder.
    pub fn rebuild_index(&self) {
        let Some(lib) = self.library() else {
            return;
        };
        let mut conn = self.index.lock().expect("index lock");
        match index::rebuild_at(&paths::index_db(), &mut conn, &lib) {
            Ok(n) => tracing::info!(meetings = n, "index rebuilt"),
            Err(e) => tracing::error!("index rebuild failed: {e}"),
        }
    }
}
