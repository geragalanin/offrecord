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
//! While it downloads and once it is ready, the sidebar of the window shows
//! it, as do Settings → About and the update item of the macOS app menu
//! (Check for Updates…, Checking…, Downloading…, Restart to Update): all of
//! them follow [`Phase`] through [`changed`].
//!
//! It is installed by a restart: when the user picks Restart to Update (in
//! the sidebar, Settings, the app menu or the menu bar menu), or, with "Install updates automatically"
//! on, at the first quiet moment: nothing recorded, no call going on, nothing
//! being imported, saved or processed, no window open. Never during a
//! recording, which a restart would end.
//!
//! How the new version replaces the running one depends on how Offrecord was
//! installed (see [`Installer`]): on macOS the update archive replaces
//! Offrecord.app and Offrecord starts again; on Windows the NSIS installer
//! runs, quits Offrecord and starts the new version itself; on Linux the new
//! AppImage replaces the file in place and Offrecord starts again, and the
//! .deb package is installed by dpkg after the user enters their password.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use offrecord_core::paths;
use offrecord_core::staging::{SessionState, list_sessions};
use serde::Serialize;
use tauri::utils::config::BundleType;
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

/// How this copy of Offrecord was installed, which decides how an update
/// replaces it. The bundler writes the package type into the executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installer {
    /// macOS: the archive replaces Offrecord.app; Offrecord restarts.
    App,
    /// Windows: the NSIS installer replaces the files in the install folder,
    /// quitting Offrecord first and starting the new version after.
    Nsis,
    /// Linux: the new AppImage replaces the file in place; Offrecord restarts.
    AppImage,
    /// Linux: dpkg installs the new .deb as root, after the user enters their
    /// password; Offrecord restarts.
    Deb,
}

impl Installer {
    fn current() -> Option<Self> {
        Self::from_bundle(tauri::utils::platform::bundle_type())
    }

    fn from_bundle(bundle: Option<BundleType>) -> Option<Self> {
        match bundle? {
            BundleType::App | BundleType::Dmg => Some(Self::App),
            BundleType::Nsis => Some(Self::Nsis),
            BundleType::AppImage => Some(Self::AppImage),
            BundleType::Deb => Some(Self::Deb),
            _ => None,
        }
    }
}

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
        /// How much has arrived, once GitHub said the size.
        percent: Option<u8>,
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
    /// Whether an update installs without asking for a password, so it can
    /// install by itself: not for the .deb package or an app folder the user
    /// can't write to.
    unattended: bool,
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
    offrecord_core::time::now_ms()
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
    let unattended = ENABLED && installs_without_password(app);
    let updates = app.state::<Updates>();
    let inner = updates.lock();
    UpdateStatus {
        enabled: ENABLED,
        phase: inner.phase.clone(),
        checked_at_ms: inner.checked_at_ms,
        unattended,
    }
}

/// Tells every place that shows the update: the window (Settings → About
/// and the sidebar) and the menus.
fn changed(app: &AppHandle) {
    let status = status(app);
    crate::tray::set_update_phase(app, &status.phase);
    let _ = app.emit("update-changed", status);
}

/// The update item of the macOS app menu, right under About Offrecord:
/// what it says and whether it can be chosen (a ready update can't while
/// something records; the menu checks that).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn menu_item(phase: &Phase) -> (&'static str, bool) {
    match phase {
        Phase::Idle | Phase::Failed { .. } => ("Check for Updates…", true),
        Phase::Checking => ("Checking for Updates…", false),
        Phase::Downloading { .. } => ("Downloading Update…", false),
        Phase::Ready { .. } => ("Restart to Update", true),
        Phase::Installing { .. } => ("Installing Update…", false),
    }
}

/// Whole percent of `total` in `done` bytes.
fn percent(done: u64, total: u64) -> Option<u8> {
    (total > 0).then(|| (done.min(total) * 100 / total) as u8)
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
                        percent: None,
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
    // On Windows the updater ends the process as soon as the installer
    // starts, past Tauri's own exit: clean up first (the tray icon, the
    // single-instance lock).
    let handle = app.clone();
    let mut builder = app
        .updater_builder()
        .timeout(Duration::from_secs(60))
        .on_before_exit(move || handle.cleanup_before_exit());
    if let Some(url) = std::env::var(URL_VAR).ok().filter(|u| !u.is_empty()) {
        builder = builder.endpoints(vec![url.parse()?])?;
    }
    builder.build()?.check().await
}

async fn download(app: &AppHandle, mut update: Update) {
    // A whole-request limit, so a stalled connection does not hang forever.
    update.timeout = Some(Duration::from_secs(30 * 60));
    // Progress goes out a whole percent at a time.
    let mut done = 0u64;
    let mut shown = None;
    let on_chunk = |chunk: usize, total: Option<u64>| {
        done += chunk as u64;
        let now = total.and_then(|t| percent(done, t));
        if now == shown {
            return;
        }
        shown = now;
        let updated = {
            let updates = app.state::<Updates>();
            let mut inner = updates.lock();
            match &mut inner.phase {
                Phase::Downloading { percent, .. } => {
                    *percent = now;
                    true
                }
                _ => false,
            }
        };
        if updated {
            changed(app);
        }
    };
    // Verifies the signature before returning the bytes.
    let result = update.download(on_chunk, || {}).await;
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
/// On Windows the installer quits Offrecord, so this never returns there
/// when it works.
pub fn install(app: &AppHandle) -> Result<(), String> {
    if crate::tray::is_recording(app) || crate::calls::is_recording(app) {
        return Err("Offrecord can restart after the recording ends.".into());
    }
    if crate::imports::importing() {
        return Err("Offrecord can restart after the import ends.".into());
    }
    if app.state::<AppState>().changing_library() {
        return Err("Offrecord can restart after the library has moved.".into());
    }
    if app.state::<AppState>().deleting() {
        return Err("Offrecord can restart after the meeting is deleted.".into());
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
    changed(app);

    // The new version starts with the launch arguments (`--background` or
    // none), not the state of the window: say whether it was open. Written
    // first, because on Windows the installer quits Offrecord and starts the
    // new version itself.
    let open = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    let _ = std::fs::write(restart_marker(), if open { "show" } else { "hide" });
    tracing::info!(version = %update.version, "installing the update");
    if let Err(e) = update.install(&bytes) {
        let _ = std::fs::remove_file(restart_marker());
        tracing::error!(version = %update.version, "installing the update failed: {e}");
        app.state::<Updates>().lock().phase = Phase::Failed {
            error: format!("Couldn't install the update: {e}"),
        };
        changed(app);
        return Err("Couldn't install the update.".into());
    }
    tracing::info!(version = %update.version, "update installed, restarting");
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
    if !quiet(app) || !installs_without_password(app) {
        return;
    }
    tracing::info!("Offrecord is idle: installing the update");
    let app = app.clone();
    std::thread::spawn(move || {
        // Again, right before: a call or a job may have started meanwhile.
        if !quiet(&app) {
            return;
        }
        if let Err(e) = install(&app) {
            tracing::warn!("automatic update: {e}");
        }
    });
}

/// Nothing a restart would interrupt: no recording, no call going on (its
/// prompt would come back), no import, no library on its way to another
/// folder, no recording waiting to be saved or meeting being processed, and no
/// window open (the user is not looking at it).
fn quiet(app: &AppHandle) -> bool {
    if crate::tray::is_recording(app) || crate::calls::in_call(app) || crate::imports::importing() {
        return false;
    }
    let state = app.state::<AppState>();
    if state.changing_library() || !state.busy.lock().expect("busy lock").is_empty() {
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

/// Whether the update can replace Offrecord without asking for a password,
/// which an automatic update must never do: the user can write to every
/// folder the update renames files in, and the package isn't one that only
/// root can install. Worked out once: it doesn't change while Offrecord runs.
fn installs_without_password(app: &AppHandle) -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        #[cfg(target_os = "linux")]
        let appimage = app.env().appimage.map(PathBuf::from);
        #[cfg(not(target_os = "linux"))]
        let appimage: Option<PathBuf> = {
            let _ = app;
            None
        };
        replaced_folders(Installer::current(), exe.as_deref(), appimage.as_deref())
            .is_some_and(|folders| folders.iter().all(|f| writable(f)))
    })
}

/// The folders an update renames files in, or `None` when it needs root
/// (the .deb) or this copy can't be updated.
fn replaced_folders(
    installer: Option<Installer>,
    exe: Option<&Path>,
    appimage: Option<&Path>,
) -> Option<Vec<PathBuf>> {
    match installer? {
        // .../Offrecord.app/Contents/MacOS/offrecord-desktop. The updater
        // swaps Offrecord.app for the new bundle: a folder moved to another
        // folder must be writable itself (its `..` changes), as must the
        // folder holding it. Where the swap is refused (Offrecord.app belongs
        // to another user, say), the updater asks for an administrator
        // password.
        Installer::App => {
            let bundle = exe?.ancestors().nth(3)?;
            Some(vec![bundle.parent()?.to_path_buf(), bundle.to_path_buf()])
        }
        // The install folder, where the installer replaces the executables.
        Installer::Nsis => Some(vec![exe?.parent()?.to_path_buf()]),
        // The new AppImage is written next to the old one, which is moved
        // aside first.
        Installer::AppImage => Some(vec![appimage?.parent()?.to_path_buf()]),
        Installer::Deb => None,
    }
}

/// Whether this user may create, rename and delete entries in `folder`.
/// Asked of the system on Unix, without writing anything into
/// /Applications or the AppImage's folder.
#[cfg(unix)]
fn writable(folder: &Path) -> bool {
    rustix::fs::access(folder, rustix::fs::Access::WRITE_OK).is_ok()
}

/// Windows has no such question for folders: try it.
#[cfg(not(unix))]
fn writable(folder: &Path) -> bool {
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

/// The update item of the app menu (see [`menu_item`]): Restart to Update
/// once an update is ready, else Check for Updates….
pub fn app_menu_action(app: &AppHandle) {
    let ready = matches!(app.state::<Updates>().lock().phase, Phase::Ready { .. });
    if ready {
        menu_action(app);
    } else {
        check_from_menu(app);
    }
}

/// Offrecord → Check for Updates… in the app menu: Settings → About, which
/// shows the check and, once an update is ready, Restart to update.
fn check_from_menu(app: &AppHandle) {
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
/// open before). `None` on an ordinary launch. A marker older than a few
/// minutes is from an install that didn't get as far as starting the new
/// version (the Windows installer was cancelled, say): this launch is the
/// user's own.
pub fn take_restart_marker() -> Option<bool> {
    let marker = restart_marker();
    let written = std::fs::metadata(&marker).and_then(|m| m.modified()).ok();
    let window = std::fs::read_to_string(&marker).ok();
    let _ = std::fs::remove_file(&marker);
    let age = SystemTime::now()
        .duration_since(written?)
        .unwrap_or_default();
    if age > RESTART_MARKER_MAX_AGE {
        return None;
    }
    Some(window?.trim() == "show")
}

/// Longer than any installer takes to start the new version.
const RESTART_MARKER_MAX_AGE: Duration = Duration::from_secs(10 * 60);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_item_follows_the_update() {
        let version = || "0.2.0".to_string();
        assert_eq!(menu_item(&Phase::Idle), ("Check for Updates…", true));
        assert_eq!(
            menu_item(&Phase::Checking),
            ("Checking for Updates…", false)
        );
        assert_eq!(
            menu_item(&Phase::Downloading {
                version: version(),
                percent: Some(40)
            }),
            ("Downloading Update…", false)
        );
        assert_eq!(
            menu_item(&Phase::Ready { version: version() }),
            ("Restart to Update", true)
        );
        assert_eq!(
            menu_item(&Phase::Installing { version: version() }),
            ("Installing Update…", false)
        );
        // A failed check or download can be tried again.
        let failed = Phase::Failed {
            error: String::new(),
        };
        assert_eq!(menu_item(&failed), ("Check for Updates…", true));
    }

    #[test]
    fn download_percent() {
        assert_eq!(percent(0, 200), Some(0));
        assert_eq!(percent(99, 200), Some(49));
        assert_eq!(percent(200, 200), Some(100));
        // More than announced stays at 100.
        assert_eq!(percent(250, 200), Some(100));
        // No size: no percent.
        assert_eq!(percent(10, 0), None);
    }

    #[test]
    fn installers_by_package() {
        assert_eq!(
            Installer::from_bundle(Some(BundleType::App)),
            Some(Installer::App)
        );
        assert_eq!(
            Installer::from_bundle(Some(BundleType::Nsis)),
            Some(Installer::Nsis)
        );
        assert_eq!(
            Installer::from_bundle(Some(BundleType::AppImage)),
            Some(Installer::AppImage)
        );
        assert_eq!(
            Installer::from_bundle(Some(BundleType::Deb)),
            Some(Installer::Deb)
        );
        // Not built by the release workflow: nothing to update with.
        assert_eq!(Installer::from_bundle(Some(BundleType::Msi)), None);
        assert_eq!(Installer::from_bundle(None), None);
    }

    #[test]
    fn folders_each_update_writes_into() {
        let mac = Path::new("/Applications/Offrecord.app/Contents/MacOS/offrecord-desktop");
        assert_eq!(
            replaced_folders(Some(Installer::App), Some(mac), None),
            Some(vec![
                PathBuf::from("/Applications"),
                PathBuf::from("/Applications/Offrecord.app")
            ])
        );
        let win = Path::new("/Users/me/AppData/Local/Offrecord/offrecord-desktop.exe");
        assert_eq!(
            replaced_folders(Some(Installer::Nsis), Some(win), None),
            Some(vec![PathBuf::from("/Users/me/AppData/Local/Offrecord")])
        );
        // Inside an AppImage the executable lives in a temporary mount; the
        // file to replace is the AppImage itself.
        let mounted = Path::new("/tmp/.mount_OffrecXYZ/usr/bin/offrecord-desktop");
        let appimage = Path::new("/home/me/Applications/Offrecord.AppImage");
        assert_eq!(
            replaced_folders(Some(Installer::AppImage), Some(mounted), Some(appimage)),
            Some(vec![PathBuf::from("/home/me/Applications")])
        );
        assert_eq!(
            replaced_folders(Some(Installer::AppImage), Some(mounted), None),
            None
        );
        // dpkg runs as root: never without the user's password.
        let deb = Path::new("/usr/bin/offrecord-desktop");
        assert_eq!(
            replaced_folders(Some(Installer::Deb), Some(deb), None),
            None
        );
        assert_eq!(replaced_folders(None, Some(deb), None), None);
    }

    /// A folder of another user's (here: one without write permission) is
    /// not writable, so the update would need a password.
    #[cfg(unix)]
    #[test]
    fn writable_follows_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert!(writable(dir.path()));
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let running_as_root = rustix::process::geteuid().is_root();
        assert_eq!(writable(&locked), running_as_root);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!writable(&dir.path().join("missing")));
        // Nothing was written to find out.
        assert_eq!(std::fs::read_dir(&locked).unwrap().count(), 0);
    }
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
