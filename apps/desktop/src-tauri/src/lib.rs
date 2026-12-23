mod agents;
#[cfg(target_os = "macos")]
mod applications;
mod calls;
mod claude_extension;
mod commands;
mod imports;
mod jobs;
mod media;
mod pending;
mod state;
mod storage;
mod tray;
mod unfinished;
mod updates;

use std::path::PathBuf;

use offrecord_core::native_host::{self, EXTENSION_ID};
use offrecord_core::paths;
use tauri::Manager;
use tokio::sync::mpsc;

use crate::state::AppState;

fn init_logging() {
    let dir = paths::logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("app.log"));
    let filter = tracing_subscriber::EnvFilter::try_from_env("OFFRECORD_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false);
    let _ = match file {
        Ok(f) => builder.with_writer(std::sync::Mutex::new(f)).try_init(),
        Err(_) => builder.try_init(),
    };
}

/// Copies the native messaging host and MCP server shipped next to the app
/// into a stable folder and registers the host with Chromium browsers. Runs
/// on every launch so moving or updating the app never breaks them.
fn install_helpers() {
    // For trying the app against a throwaway OFFRECORD_HOME without touching
    // the browsers' native messaging registrations.
    if std::env::var_os("OFFRECORD_SKIP_HELPER_INSTALL").is_some() {
        return;
    }
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    else {
        return;
    };
    let exe = |name: &str| {
        dir.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        })
    };
    let host = exe("offrecord-host");
    if host.is_file() {
        match native_host::install(&host, &[EXTENSION_ID], false) {
            Ok(i) => tracing::info!(manifests = i.manifests.len(), "native host installed"),
            Err(e) => tracing::error!("native host install failed: {e}"),
        }
        if cfg!(debug_assertions) {
            let _ = native_host::install(&host, &[EXTENSION_ID], true);
        }
    } else {
        tracing::warn!(path = %host.display(), "offrecord-host not found next to the app");
    }
    let mcp = exe("offrecord-mcp");
    if mcp.is_file()
        && let Err(e) = native_host::install_binary(&mcp, "offrecord-mcp")
    {
        tracing::error!("MCP server install failed: {e}");
    }
}

/// The unpacked browser extension: bundled as a resource, or the build
/// output in a source checkout.
fn extension_dir(app: &tauri::App) -> Option<PathBuf> {
    let bundled = app.path().resource_dir().ok().map(|d| d.join("extension"));
    if let Some(d) = bundled.filter(|d| d.join("manifest.json").is_file()) {
        // An AppImage is mounted at a new temporary path at every launch,
        // where Chrome would lose an extension loaded unpacked: show Chrome
        // a copy in the app data folder, refreshed at every launch.
        #[cfg(target_os = "linux")]
        if app.env().appimage.is_some() {
            match copy_extension(&d) {
                Ok(copy) => return Some(copy),
                Err(e) => tracing::error!("copying the extension out of the AppImage failed: {e}"),
            }
        }
        return Some(d);
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extension/.output/chrome-mv3");
    dev.join("manifest.json")
        .is_file()
        .then(|| dev.canonicalize().unwrap_or(dev))
}

/// Replaces `<app data>/extension` with a copy of `source`.
#[cfg(target_os = "linux")]
fn copy_extension(source: &std::path::Path) -> std::io::Result<PathBuf> {
    fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_tree(&entry.path(), &target)?;
            } else {
                std::fs::copy(entry.path(), &target)?;
            }
        }
        Ok(())
    }
    let dest = paths::app_data_dir().join("extension");
    let tmp = paths::app_data_dir().join(".extension.tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    copy_tree(source, &tmp)?;
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_logging();
    let builder = tauri::Builder::default();
    // Opening Offrecord again starts a second copy on Windows and Linux
    // (macOS reopens the running one): it would watch the same staging
    // folder. The second copy quits and the first shows its window, as the
    // Dock icon does on macOS (`tray::reopen`). First plugin, so the second
    // copy quits before setting anything up. Release builds only: a
    // development build shares the identifier and would hand over to an
    // installed release instead of starting.
    #[cfg(all(not(target_os = "macos"), not(debug_assertions)))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        tray::reopen(app);
    }));
    let mut builder = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![tray::BACKGROUND_ARG]),
        ));
    // Only builds from GitHub Releases update themselves (see updates.rs).
    if updates::ENABLED {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    #[cfg(target_os = "macos")]
    let builder = builder.menu(tray::app_menu);
    let app = builder
        // In place of Tauri's own handler (see media.rs).
        .register_asynchronous_uri_scheme_protocol("asset", media::serve)
        .setup(|app| {
            let (tx, rx) = mpsc::unbounded_channel();
            let state = AppState::new(tx, extension_dir(app))?;
            if let Some(lib) = state.library() {
                app.asset_protocol_scope().allow_directory(&lib, true)?;
            }
            install_helpers();
            state.rebuild_index();
            app.manage(state);
            tray::setup(app.handle())?;
            storage::spawn_auto(app.handle().clone());
            jobs::spawn_worker(app.handle().clone(), rx);
            jobs::resume_interrupted(&app.state::<AppState>());
            jobs::prune_review_frames(&app.state::<AppState>());
            jobs::spawn_staging_watcher(app.handle().clone());
            jobs::spawn_library_watcher(app.handle().clone());
            calls::setup(app.handle());
            updates::setup(app.handle());
            // Started at login: stay in the menu bar until the user opens the
            // window. After a restart for an update: as the window was.
            let background = std::env::args().any(|a| a == tray::BACKGROUND_ARG);
            if updates::take_restart_marker().unwrap_or(!background) {
                tray::show_main(app.handle());
            } else {
                tray::hide_main(app.handle());
            }
            // Opened straight from the disk image: offer to move to Applications.
            #[cfg(target_os = "macos")]
            applications::offer_move(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps Offrecord running in the menu bar.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                api.prevent_close();
                tray::hide_main(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::update_config,
            commands::set_api_key,
            commands::delete_api_key,
            commands::set_library,
            commands::list_meetings,
            commands::get_meeting,
            commands::rename_meeting,
            commands::set_meeting_date,
            commands::rename_speaker,
            commands::merge_speakers,
            commands::separate_speakers,
            commands::name_speakers,
            commands::naming_backlog,
            commands::name_speakers_in_library,
            commands::apply_names,
            commands::names_review_frames,
            commands::delete_meeting,
            commands::delete_meeting_permanently,
            commands::add_meeting_tag,
            commands::remove_meeting_tag,
            commands::rename_tag,
            commands::delete_tag,
            commands::reveal_meeting,
            commands::reveal_path,
            commands::transcribe,
            commands::skip_transcription,
            commands::summarize,
            commands::delete_notes,
            commands::notes_to_template,
            commands::discard_instructions,
            imports::import_files,
            commands::search,
            commands::export_transcript,
            commands::retry_failed_recordings,
            commands::save_template,
            commands::delete_template,
            commands::get_launch_at_login,
            commands::set_launch_at_login,
            commands::usage_summary,
            commands::set_budget,
            commands::waveform,
            commands::agent_clients,
            commands::other_agents,
            commands::connect_agent,
            commands::disconnect_agent,
            commands::open_agent_installer,
            commands::agent_extension_file,
            storage::audio_only_estimate,
            storage::keep_audio_only,
            storage::trash_left_videos,
            storage::delete_left_videos_permanently,
            storage::storage_summary,
            storage::keep_audio_only_older_than,
            storage::set_auto_audio_only,
            calls::call_ui_state,
            calls::call_respond,
            calls::call_record,
            calls::call_stop,
            calls::call_close,
            calls::calls_status,
            calls::calls_update,
            calls::calls_request_permission,
            calls::calls_open_settings,
            calls::calls_restart,
            calls::calls_open_app,
            calls::calls_setup_done,
            updates::update_status,
            updates::update_check,
            updates::update_install,
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Offrecord");

    app.run(|handle, event| {
        // Clicking the Dock icon (or opening the app again) shows the window.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            tray::reopen(handle);
        }
        // Quitting mid-call saves what was recorded.
        if let tauri::RunEvent::Exit = event {
            calls::shutdown(handle);
            jobs::shutdown(handle);
        }
    });
}
