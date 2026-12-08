//! Updates for the builds published on GitHub Releases.
//!
//! Only builds made by the release workflow update themselves (it compiles
//! with `OFFRECORD_UPDATES=1`): a build from source keeps the code its owner
//! built and signed instead of replacing itself with the published one.
//!
//! The updater reads `latest.json` from the latest GitHub release, at launch
//! and once a day while "Check for updates automatically" is on (Settings →
//! About); "Check for updates" there, and Offrecord → Check for Updates… in
//! the app menu, work either way. A newer version is downloaded in the
//! background and verified against the public key in tauri.conf.json (and the
//! version it was signed for).
//!
//! It is installed by a restart: when the user picks Restart to Update (in
//! Settings or the menu bar menu), or, with "Install updates automatically"
//! on, at the first quiet moment: nothing recorded, no call going on, nothing
//! being saved or processed, no window open. Never during a recording, which
//! a restart would end.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use offrecord_core::paths;
use offrecord_core::staging::{SessionState, list_sessions};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

use crate::state::AppState;

/// Whether this build updates itself; see the module docs.
pub const ENABLED: bool = option_env!("OFFRECORD_UPDATES").is_some();

/// Replaces the address of `latest.json`, to try an update from a
/// pre-release (GitHub serves only full releases as the latest). The update
/// must still be signed with the project's key.
const URL_VAR: &str = "OFFRECORD_UPDATE_URL";

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// Where an update is in its life.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Phase {
    /// Up to date, or not checked yet.
    #[default]
    Idle,
    Checking,
    Downloading {
        version: String,
    },
    /// Downloaded and verified: installed by a restart.
    Ready {
        version: String,
    },
    Installing {
        version: String,
    },
    Failed {
        error: String,
    },
}

/// What Settings → About shows (also the `update-changed` event).
#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    /// False for builds from source, which do not update themselves.
    enabled: bool,
    #[serde(flatten)]
    phase: Phase,
    /// When GitHub last answered a check (ms since the epoch).
    checked_at_ms: Option<i64>,
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    checked_at_ms: Option<i64>,
    /// When the next automatic check is due (ms since the epoch).
    next_check_ms: i64,
    /// The verified download, waiting for a restart.
    ready: Option<(Update, Vec<u8>)>,
}

#[derive(Default)]
pub struct Updates {
    inner: Mutex<Inner>,
}

impl Updates {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn setup(app: &AppHandle) {
    app.manage(Updates::default());
    if !ENABLED {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Leave the launch to the library and the call detection.
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            // Wall-clock time: a sleeping Mac checks soon after it wakes.
            let due = app.state::<Updates>().lock().next_check_ms <= now_ms();
            if due && app.state::<AppState>().config().check_for_updates {
                check(&app).await;
            }
            install_when_quiet(&app);
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        }
    });
}

pub fn status(app: &AppHandle) -> UpdateStatus {
    let updates = app.state::<Updates>();
    let inner = updates.lock();
    UpdateStatus {
        enabled: ENABLED,
        phase: inner.phase.clone(),
        checked_at_ms: inner.checked_at_ms,
    }
}

fn changed(app: &AppHandle) {
    let _ = app.emit("update-changed", status(app));
}

/// Asks GitHub for a newer version and starts downloading it. Returns once
/// GitHub answered; the download goes on in the background.
pub async fn check(app: &AppHandle) -> UpdateStatus {
    {
        let updates = app.state::<Updates>();
        let mut inner = updates.lock();
        if !matches!(inner.phase, Phase::Idle | Phase::Failed { .. }) {
            // Already checking, or an update is on its way or waiting.
            drop(inner);
            return status(app);
        }
        inner.phase = Phase::Checking;
    }
    changed(app);

    let result = find(app).await;
    let now = now_ms();
    let found = {
        let updates = app.state::<Updates>();
        let mut inner = updates.lock();
        match result {
            Ok(found) => {
                inner.checked_at_ms = Some(now);
                inner.next_check_ms = now + DAY_MS;
                inner.phase = match &found {
                    Some(update) => Phase::Downloading {
                        version: update.version.clone(),
                    },
                    None => Phase::Idle,
                };
                found
            }
            Err(e) => {
                tracing::warn!("update check failed: {e}");
                inner.next_check_ms = now + HOUR_MS;
                inner.phase = Phase::Failed {
                    error: check_error(&e),
                };
                None
            }
        }
    };
    changed(app);
    if let Some(update) = found {
        tracing::info!(version = %update.version, "downloading an update");
        let app = app.clone();
        tauri::async_runtime::spawn(async move { download(&app, update).await });
    }
    status(app)
}

async fn find(app: &AppHandle) -> Result<Option<Update>, Error> {
    let mut builder = app.updater_builder().timeout(Duration::from_secs(60));
    if let Some(url) = std::env::var(URL_VAR).ok().filter(|u| !u.is_empty()) {
        builder = builder.endpoints(vec![url.parse()?])?;
    }
    builder.build()?.check().await
}

async fn download(app: &AppHandle, mut update: Update) {
    // A whole-request limit, so a stalled connection does not hang forever.
    update.timeout = Some(Duration::from_secs(30 * 60));
    // Verifies the signature before returning the bytes.
    let result = update.download(|_, _| {}, || {}).await;
    let ready = {
        let updates = app.state::<Updates>();
        let mut inner = updates.lock();
        match result {
            Ok(bytes) => {
                tracing::info!(version = %update.version, "update ready");
                inner.phase = Phase::Ready {
                    version: update.version.clone(),
                };
                inner.ready = Some((update, bytes));
                true
            }
            Err(e) => {
                tracing::warn!(version = %update.version, "update download failed: {e}");
                inner.next_check_ms = now_ms() + HOUR_MS;
                inner.phase = Phase::Failed {
                    error: download_error(&e),
                };
                false
            }
        }
    };
    crate::tray::set_update_ready(app, ready);
    changed(app);
    if ready {
        install_when_quiet(app);
    }
}

fn check_error(e: &Error) -> String {
    match e {
        Error::Reqwest(_) | Error::Network(_) => {
            "Couldn't reach GitHub. Check your internet connection.".into()
        }
        _ => "Couldn't read the latest release on GitHub.".into(),
    }
}

fn download_error(e: &Error) -> String {
    match e {
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => {
            "The update failed its signature check, so it was not installed.".into()
        }
        _ => "Couldn't download the update. Offrecord tries again later.".into(),
    }
}

/// Installs the downloaded update and restarts Offrecord. Call it off the
/// main thread: installing may ask for an administrator password there.
pub fn install(app: &AppHandle) -> Result<(), String> {
    if crate::tray::is_recording(app) || crate::calls::is_recording(app) {
        return Err("Offrecord can restart after the recording ends.".into());
    }
    let (update, bytes) = {
        let updates = app.state::<Updates>();
        let mut inner = updates.lock();
        let Some((update, bytes)) = inner.ready.take() else {
            return Err("No update is ready yet.".into());
        };
        inner.phase = Phase::Installing {
            version: update.version.clone(),
        };
        (update, bytes)
    };
    crate::tray::set_update_ready(app, false);
    changed(app);

    if let Err(e) = update.install(&bytes) {
        tracing::error!(version = %update.version, "installing the update failed: {e}");
        app.state::<Updates>().lock().phase = Phase::Failed {
            error: format!("Couldn't install the update: {e}"),
        };
        changed(app);
        return Err("Couldn't install the update.".into());
    }
    tracing::info!(version = %update.version, "update installed, restarting");
    // A restart keeps the launch arguments (`--background` or none), not the
    // state of the window: say whether it was open.
    let open = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    let _ = std::fs::write(restart_marker(), if open { "show" } else { "hide" });
    app.restart()
}

/// With "Install updates automatically" on, installs a waiting update once
/// a restart would interrupt nothing.
fn install_when_quiet(app: &AppHandle) {
    let config = app.state::<AppState>().config();
    let waiting = matches!(app.state::<Updates>().lock().phase, Phase::Ready { .. });
    if !(waiting && config.check_for_updates && config.install_updates) {
        return;
    }
    if !quiet(app) || !can_replace_app() {
        return;
    }
    tracing::info!("Offrecord is idle: installing the update");
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = install(&app) {
            tracing::warn!("automatic update: {e}");
        }
    });
}

/// Nothing a restart would interrupt: no recording, no call going on (its
/// prompt would come back), no recording waiting to be saved or meeting
/// being processed, and no window open (the user is not looking at it).
fn quiet(app: &AppHandle) -> bool {
    if crate::tray::is_recording(app) || crate::calls::in_call(app) {
        return false;
    }
    if !app
        .state::<AppState>()
        .busy
        .lock()
        .expect("busy lock")
        .is_empty()
    {
        return false;
    }
    let staged = list_sessions(&paths::staging_dir()).unwrap_or_default();
    if staged.iter().any(|s| s.state != SessionState::Failed) {
        return false;
    }
    !app.webview_windows()
        .values()
        .any(|w| w.is_visible().unwrap_or(true))
}

/// Whether the update can replace the app without asking for an
/// administrator password, which an automatic update must never do.
fn can_replace_app() -> bool {
    // .../Offrecord.app/Contents/MacOS/offrecord-desktop
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().nth(4).map(Path::to_path_buf))
    else {
        return false;
    };
    let probe = folder.join(format!(".offrecord-update-{}", std::process::id()));
    let writable = std::fs::create_dir(&probe).is_ok();
    if writable {
        let _ = std::fs::remove_dir(&probe);
    }
    writable
}

/// Restart to Update in the menu bar menu.
pub fn menu_action(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = install(&app) {
            tracing::warn!("restart to update: {e}");
            // Settings → About says what went wrong.
            show_about(&app);
        }
    });
}

/// Offrecord → Check for Updates… in the app menu: Settings → About, which
/// shows the check and, once an update is ready, Restart to update.
pub fn check_from_menu(app: &AppHandle) {
    show_about(app);
    if ENABLED {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            check(&app).await;
        });
    }
}

fn show_about(app: &AppHandle) {
    crate::tray::show_main(app);
    let route = serde_json::json!({ "view": "settings", "section": "about" });
    let _ = app.emit_to("main", "navigate", route);
}

fn restart_marker() -> PathBuf {
    paths::app_data_dir().join(".restart-after-update")
}

/// After a restart for an update: whether the window should open (it was
/// open before). `None` on an ordinary launch.
pub fn take_restart_marker() -> Option<bool> {
    let marker = restart_marker();
    let window = std::fs::read_to_string(&marker).ok()?;
    let _ = std::fs::remove_file(&marker);
    Some(window.trim() == "show")
}

// ---------- commands ----------

#[tauri::command(async)]
pub fn update_status(app: AppHandle) -> UpdateStatus {
    status(&app)
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateStatus, String> {
    if !ENABLED {
        return Err(
            "This copy of Offrecord was built from source and does not update itself.".into(),
        );
    }
    Ok(check(&app).await)
}

/// Installs the downloaded update and restarts (never returns on success).
#[tauri::command(async)]
pub fn update_install(app: AppHandle) -> Result<(), String> {
    install(&app)
}
