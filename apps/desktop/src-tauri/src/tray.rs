//! Menu bar presence. Offrecord keeps running in the background (to finish
//! recordings, process them and notice calls): closing the window hides it
//! and removes the Dock icon; the menu bar icon brings it back.

use std::sync::Mutex;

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
    login: CheckMenuItem<Wry>,
    recording: Mutex<bool>,
}

/// Payload of the `tray-action` event handled by the UI.
#[derive(Clone, serde::Serialize)]
struct TrayAction {
    action: &'static str,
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

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Not recording", false, None::<&str>)?;
    let call = MenuItem::with_id(app, "call", "Record Call", false, None::<&str>)?;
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

    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Offrecord")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "import" => open_and_emit(app, "import"),
            "usage" => open_and_emit(app, "usage"),
            "settings" => open_and_emit(app, "settings"),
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
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;

    app.manage(TrayItems {
        status,
        call,
        login,
        recording: Mutex::new(false),
    });
    Ok(())
}

/// Reflects an ongoing recording in the menu bar icon and menu.
pub fn set_recording(app: &AppHandle, recording: bool) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    {
        let mut current = items.recording.lock().expect("tray lock");
        if *current == recording {
            return;
        }
        *current = recording;
    }
    let _ = items.status.set_text(if recording {
        "Recording…"
    } else {
        "Not recording"
    });
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        // The idle icon follows the menu bar color (template); the recording
        // icon keeps its red dot.
        let result = if recording {
            Image::from_bytes(include_bytes!("../icons/tray-recording.png"))
                .and_then(|i| tray.set_icon(Some(i)))
        } else {
            Image::from_bytes(include_bytes!("../icons/tray.png"))
                .and_then(|i| tray.set_icon_templated(Some(i)))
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
