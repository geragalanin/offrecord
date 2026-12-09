//! Menu bar presence. Offrecord keeps running in the background (to finish
//! recordings, process them and notice calls): closing the window hides it
//! and removes the Dock icon; the menu bar icon brings it back.

use std::sync::Mutex;
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Wry};
use tauri_plugin_autostart::ManagerExt;

const TRAY_ID: &str = "offrecord";
/// Command-line flag used when the app is started at login.
pub const BACKGROUND_ARG: &str = "--background";

/// Menu items whose state changes at runtime.
pub struct TrayItems {
    status: MenuItem<Wry>,
    /// Records or stops a call in a desktop app (see `calls.rs`).
    call: MenuItem<Wry>,
    /// Opens the recording controls; in the menu only while a desktop call
    /// is recorded.
    controls: MenuItem<Wry>,
    /// Installs a downloaded update; in the menu only while one waits.
    update: MenuItem<Wry>,
    menu: Menu<Wry>,
    controls_shown: Mutex<bool>,
    update_shown: Mutex<bool>,
    login: CheckMenuItem<Wry>,
    /// When the ongoing recording started (ms since the epoch).
    recording: Mutex<Option<i64>>,
}

/// The update item of the macOS app menu, right under About Offrecord. It
/// follows the update (`updates::menu_item`): Check for Updates…, Checking…,
/// Downloading…, Restart to Update, Installing….
#[cfg(target_os = "macos")]
struct AppMenuItems {
    update: MenuItem<Wry>,
    /// Whether it offers Restart to Update, which a recording disables.
    ready: Mutex<bool>,
}

/// Payload of the `tray-action` event handled by the UI.
#[derive(Clone, serde::Serialize)]
struct TrayAction {
    action: &'static str,
}

/// The icon while nothing records. macOS colors it to match the menu bar
/// (template); Windows and Linux show it as it is, on light and dark panels
/// alike, so there it is a mid gray instead of black.
fn idle_icon() -> tauri::Result<Image<'static>> {
    let icon = Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    if cfg!(target_os = "macos") {
        return Ok(icon.to_owned());
    }
    let mut rgba = icon.rgba().to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[..3].copy_from_slice(&[0x8c, 0x8c, 0x8c]);
    }
    Ok(Image::new_owned(rgba, icon.width(), icon.height()))
}

/// Shows the main window and the Dock icon.
pub fn show_main(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// The Dock icon or Open Offrecord: the window, and the call setup in front
/// of it while it is open (a step to finish first). Not for every
/// `show_main`: the setup's own Add key opens Settings, which must not end up
/// behind it.
pub fn reopen(app: &AppHandle) {
    show_main(app);
    if let Some(setup) = app.get_webview_window(crate::calls::SETUP_WINDOW)
        && setup.is_visible().unwrap_or(false)
    {
        let _ = setup.set_focus();
    }
}

/// Hides the main window and the Dock icon; the app keeps running.
pub fn hide_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

fn open_and_emit(app: &AppHandle, action: &'static str) {
    show_main(app);
    let _ = app.emit("tray-action", TrayAction { action });
}

/// The macOS menus while the window is open: Tauri's defaults (Edit keeps
/// copy and paste working), with the update item (see [`AppMenuItems`]) and
/// Settings… in the app menu, where Mac apps have them. Their clicks arrive
/// in the tray's menu handler, which hears every menu.
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(tauri::menu::MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        let (text, enabled) = crate::updates::menu_item(&Default::default());
        let update = MenuItem::with_id(app, "app-update", text, enabled, None::<&str>)?;
        // Right after About Offrecord.
        app_menu.insert_items(
            &[
                &update,
                &PredefinedMenuItem::separator(app)?,
                &MenuItem::with_id(app, "app-settings", "Settings…", true, Some("CmdOrCtrl+,"))?,
            ],
            1,
        )?;
        app.manage(AppMenuItems {
            update,
            ready: Mutex::new(false),
        });
    }
    Ok(menu)
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Not recording", false, None::<&str>)?;
    let call = MenuItem::with_id(app, "call", "Record Call", false, None::<&str>)?;
    let controls = MenuItem::with_id(
        app,
        "controls",
        "Show Recording Controls",
        true,
        None::<&str>,
    )?;
    let update = MenuItem::with_id(app, "update", "Restart to Update", true, None::<&str>)?;
    let login_enabled = app.autolaunch().is_enabled().unwrap_or(false);
    let login = CheckMenuItem::with_id(
        app,
        "login",
        "Open at Login",
        true,
        login_enabled,
        None::<&str>,
    )?;
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open", "Open Offrecord", true, None::<&str>)?,
            &status,
            &call,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "import", "Import Recordings…", true, None::<&str>)?,
            &MenuItem::with_id(app, "usage", "Usage and Costs", true, None::<&str>)?,
            &MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl+,"))?,
            &PredefinedMenuItem::separator(app)?,
            &login,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quit Offrecord", true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(idle_icon()?)
        .tooltip("Offrecord")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => reopen(app),
            "import" => open_and_emit(app, "import"),
            "usage" => open_and_emit(app, "usage"),
            "settings" | "app-settings" => open_and_emit(app, "settings"),
            "app-update" => crate::updates::app_menu_action(app),
            "login" => {
                let manager = app.autolaunch();
                let enabled = manager.is_enabled().unwrap_or(false);
                let result = if enabled {
                    manager.disable()
                } else {
                    manager.enable()
                };
                if let Err(e) = result {
                    tracing::warn!("open at login: {e}");
                }
                if let Some(items) = app.try_state::<TrayItems>() {
                    let _ = items
                        .login
                        .set_checked(manager.is_enabled().unwrap_or(false));
                }
            }
            "call" => crate::calls::menu_action(app),
            "controls" => crate::calls::show_controls(app),
            "update" => crate::updates::menu_action(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    // The recording time shows next to the icon: digits of equal width keep
    // the item from jumping as it runs.
    #[cfg(target_os = "macos")]
    let _ = tray.with_inner_tray_icon(|inner| {
        if let Some(item) = inner.ns_status_item() {
            offrecord_capture::steady_status_item(&item);
        }
    });
    #[cfg(not(target_os = "macos"))]
    let _ = tray;

    app.manage(TrayItems {
        status,
        call,
        controls,
        update,
        menu,
        controls_shown: Mutex::new(false),
        update_shown: Mutex::new(false),
        login,
        recording: Mutex::new(None),
    });
    spawn_clock(app.clone());
    Ok(())
}

/// `5:07`, `1:02:03`.
fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// While recording, the time runs next to the menu bar icon (and in the
/// menu): that is the recording indicator, nothing covers the call.
fn spawn_clock(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut shown = false;
        loop {
            tick.tick().await;
            let Some(items) = app.try_state::<TrayItems>() else {
                continue;
            };
            let since = *items.recording.lock().expect("tray lock");
            let Some(tray) = app.tray_by_id(TRAY_ID) else {
                continue;
            };
            match since {
                Some(t) => {
                    let time = clock(chrono::Utc::now().timestamp_millis() - t);
                    let _ = tray.set_title(Some(&time));
                    let _ = items.status.set_text(format!("Recording · {time}"));
                    shown = true;
                }
                None if shown => {
                    let _ = tray.set_title(None::<&str>);
                    shown = false;
                }
                None => {}
            }
        }
    });
}

/// Reflects an ongoing recording (started at `since_ms`) in the menu bar:
/// the red-dot icon and the running time next to it.
pub fn set_recording(app: &AppHandle, since_ms: Option<i64>) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let recording = since_ms.is_some();
    {
        let mut current = items.recording.lock().expect("tray lock");
        let was = current.is_some();
        *current = since_ms;
        if was == recording {
            return;
        }
    }
    let _ = items.status.set_text(if recording {
        "Recording…"
    } else {
        "Not recording"
    });
    // Restarting would end the recording.
    let _ = items.update.set_enabled(!recording);
    #[cfg(target_os = "macos")]
    if let Some(menu) = app.try_state::<AppMenuItems>()
        && *menu.ready.lock().expect("menu lock")
    {
        let _ = menu.update.set_enabled(!recording);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        // The idle icon follows the menu bar color (template); the recording
        // icon keeps its red dot.
        let result = if recording {
            Image::from_bytes(include_bytes!("../icons/tray-recording.png"))
                .and_then(|i| tray.set_icon(Some(i)))
        } else {
            idle_icon().and_then(|i| tray.set_icon_templated(Some(i)))
        };
        if let Err(e) = result {
            tracing::warn!("tray icon: {e}");
        }
    }
}

/// What the call item of the menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallItem {
    /// No call in a desktop app.
    None,
    /// A call is going on (app short name): "Record Teams Call".
    Record(&'static str),
    /// It is being recorded: "Stop Recording Teams Call".
    Stop(&'static str),
}

pub fn set_call_item(app: &AppHandle, item: CallItem) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let (text, enabled) = match item {
            CallItem::None => ("Record Call".to_string(), false),
            CallItem::Record(name) => (format!("Record {name} Call"), true),
            CallItem::Stop(name) => (format!("Stop Recording {name} Call"), true),
        };
        let _ = items.call.set_text(text);
        let _ = items.call.set_enabled(enabled);
        // "Show Recording Controls" right below, while recording.
        let recording = matches!(item, CallItem::Stop(_));
        let mut shown = items.controls_shown.lock().expect("tray lock");
        if recording != *shown {
            let result = if recording {
                items.menu.insert(&items.controls, 3)
            } else {
                items.menu.remove(&items.controls)
            };
            if let Err(e) = result {
                tracing::warn!("tray menu: {e}");
            }
            *shown = recording;
        }
    }
}

/// Whether anything records now (a desktop call or the extension).
pub fn is_recording(app: &AppHandle) -> bool {
    app.try_state::<TrayItems>()
        .is_some_and(|items| items.recording.lock().expect("tray lock").is_some())
}

/// Reflects the update in the menus: the app menu's update item, and
/// Restart to Update in the menu bar menu while a downloaded update waits.
pub fn set_update_phase(app: &AppHandle, phase: &crate::updates::Phase) {
    let ready = matches!(phase, crate::updates::Phase::Ready { .. });
    set_update_ready(app, ready);
    #[cfg(target_os = "macos")]
    if let Some(menu) = app.try_state::<AppMenuItems>() {
        let (text, enabled) = crate::updates::menu_item(phase);
        *menu.ready.lock().expect("menu lock") = ready;
        // Download progress calls this often; the item says the same.
        if menu.update.text().ok().as_deref() != Some(text) {
            let _ = menu.update.set_text(text);
        }
        let enabled = enabled && !(ready && is_recording(app));
        if menu.update.is_enabled().ok() != Some(enabled) {
            let _ = menu.update.set_enabled(enabled);
        }
    }
}

/// Shows Restart to Update right above Quit while a downloaded update waits.
fn set_update_ready(app: &AppHandle, ready: bool) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let mut shown = items.update_shown.lock().expect("tray lock");
    if ready == *shown {
        return;
    }
    let result = if ready {
        let _ = items.update.set_enabled(!is_recording(app));
        items.menu.items().and_then(|all| {
            items
                .menu
                .insert(&items.update, all.len().saturating_sub(1))
        })
    } else {
        items.menu.remove(&items.update)
    };
    match result {
        Ok(()) => *shown = ready,
        Err(e) => tracing::warn!("tray menu: {e}"),
    }
}

/// Keeps the tray checkbox in sync when the setting changes in the UI.
pub fn sync_login_item(app: &AppHandle) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items
            .login
            .set_checked(app.autolaunch().is_enabled().unwrap_or(false));
    }
}
