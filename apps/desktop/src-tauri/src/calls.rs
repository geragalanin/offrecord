//! Calls in desktop apps (Zoom, Microsoft Teams...): notices a call starting
//! while Offrecord runs (also hidden in the menu bar), offers to record it in
//! a small floating window, records it, and stops when the call ends.
//!
//! Detection rules live in `offrecord_capture::detect`; recording writes a
//! normal staging session, which the staging watcher in `jobs.rs` finalizes
//! like a recording from the browser extension.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use offrecord_capture::apps::{self, CallApp};
use offrecord_capture::detect::{Action, Detector, Observation, Timing};
use offrecord_capture::recorder::{AudioCodec, Levels};
use offrecord_capture::window::CallWindow;
use offrecord_capture::{CallRecording, Permission, PermissionKind, StartOptions};
use offrecord_core::config::Config;
use offrecord_core::protocol::RecordingMode;
use offrecord_core::staging::{SessionState, list_sessions};
use offrecord_core::{paths, providers, secrets};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::state::AppState;

pub const WINDOW: &str = "call-prompt";
const POLL: Duration = Duration::from_secs(1);
/// How long "Saved" stays on screen after a recording ends (long enough to
/// click Open).
const SAVED_FOR: Duration = Duration::from_secs(8);
/// How long an error stays on screen without an answer.
const ERROR_FOR: Duration = Duration::from_secs(30);
/// How long a problem with a recording that started stays on screen.
const NOTICE_FOR: Duration = Duration::from_secs(8);

// ---------- what the prompt window shows ----------

#[derive(Debug, Clone, Serialize)]
pub struct AppView {
    id: &'static str,
    name: &'static str,
    short_name: &'static str,
    call_noun: &'static str,
    icon: Option<String>,
}

/// State of the floating window, sent to it as the `call-ui` event.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CallUi {
    Hidden,
    /// "Record this Teams call?"
    Prompt {
        app: AppView,
        shown_at_ms: i64,
        /// When it shrinks to a pill; `None` = stays until answered.
        expires_at_ms: Option<i64>,
        record_mic: bool,
        /// The app records video (Settings → Calls); the prompt can change
        /// it for this call.
        video: bool,
    },
    /// The prompt nobody answered, shrunk to a small "Record" pill that
    /// stays for the rest of the call.
    Offer {
        app: AppView,
    },
    /// Asking for permissions and starting the capture.
    Starting {
        app: AppView,
    },
    /// Recording. The menu bar shows the time and has Stop, so nothing
    /// covers the call; the controls (time, mic, video, Stop) show only when
    /// the user opens them from the menu bar, until they close them.
    Recording {
        app: AppView,
        started_at_ms: i64,
        /// Name of the recorded microphone; `None` = not recorded.
        mic: Option<String>,
        /// Why the microphone is not recorded, if it is not.
        mic_note: Option<String>,
        /// The call window's video is recorded.
        video: bool,
        /// Why there is no video although Settings asks for it.
        video_note: Option<String>,
        /// The controls are open.
        panel: bool,
    },
    /// A recording started without something Settings asks for (the
    /// microphone, video), for a few seconds.
    Notice {
        app: AppView,
        /// "Recording Teams without video".
        title: String,
        /// What fixes it.
        message: String,
        permission: Option<PermissionKind>,
    },
    Saved {
        app: AppView,
        /// The recording, which Open shows. The meeting keeps its id.
        id: String,
        /// No API key can transcribe it: say so instead of "processing".
        needs_key: bool,
    },
    Error {
        app: Option<AppView>,
        message: String,
        /// Permission whose System Settings pane would fix it.
        permission: Option<PermissionKind>,
    },
}

impl CallUi {
    /// Window size in points.
    fn size(&self) -> Option<(f64, f64)> {
        match self {
            Self::Hidden | Self::Recording { panel: false, .. } => None,
            Self::Recording { .. } => Some((380.0, 48.0)),
            Self::Prompt { .. } | Self::Error { .. } => Some((360.0, 128.0)),
            Self::Saved { .. } => Some((380.0, 48.0)),
            Self::Notice { .. } => Some((380.0, 64.0)),
            Self::Offer { .. } | Self::Starting { .. } => Some((340.0, 48.0)),
        }
    }

    /// The small indicator (as opposed to the prompt card).
    fn compact(&self) -> bool {
        matches!(
            self,
            Self::Offer { .. }
                | Self::Starting { .. }
                | Self::Recording { .. }
                | Self::Notice { .. }
                | Self::Saved { .. }
        )
    }
}

// ---------- state ----------

struct Inner {
    detector: Detector,
    /// The window of each call going on, followed from its start so that
    /// Record films it whatever the user looks at by then, and to its end.
    windows: HashMap<&'static str, CallWindow>,
    recording: Option<CallRecording>,
    /// What the recording controls show (`CallUi::Recording`, closed).
    recording_view: Option<CallUi>,
    recording_app: Option<&'static str>,
    recording_started_ms: i64,
    mic_note: Option<String>,
    ui: CallUi,
    /// App that was in front when the prompt appeared, to give focus back.
    return_focus_to: Option<i32>,
    icons: HashMap<&'static str, Option<String>>,
    hide_at: Option<Instant>,
    /// What the window showed last (to keep a dragged indicator in place).
    shown: Option<bool>,
    /// What the menu bar item shows.
    menu: Option<crate::tray::CallItem>,
    /// Transcription provider name (None = no key), checked at most every
    /// few seconds: keys live in the keychain and the checklist polls.
    stt: Option<(Instant, Option<&'static str>)>,
    styled: bool,
}

pub struct Calls {
    inner: Mutex<Inner>,
}

impl Calls {
    fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                detector: Detector::new(Timing::default()),
                windows: HashMap::new(),
                recording: None,
                recording_view: None,
                recording_app: None,
                recording_started_ms: 0,
                mic_note: None,
                ui: CallUi::Hidden,
                return_focus_to: None,
                icons: HashMap::new(),
                hide_at: None,
                shown: None,
                menu: None,
                stt: None,
                styled: false,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn now_ms() -> i64 {
    offrecord_core::time::now_ms()
}

fn app_view(inner: &mut Inner, app: &'static CallApp) -> AppView {
    let icon = inner
        .icons
        .entry(app.id)
        .or_insert_with(|| offrecord_capture::app_icon_data_url(app))
        .clone();
    AppView {
        id: app.id,
        name: app.name,
        short_name: app.short_name,
        call_noun: app.call_noun,
        icon,
    }
}

// ---------- the floating window ----------

fn prompt_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window(WINDOW) {
        return Some(w);
    }
    let built = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("prompt.html".into()))
        .title("Offrecord")
        .inner_size(360.0, 128.0)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .shadow(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .visible(false)
        .build();
    match built {
        Ok(w) => Some(w),
        Err(e) => {
            tracing::error!("call prompt window: {e}");
            None
        }
    }
}

/// Top-left corner for a window of `size` points in the top-right corner of
/// the screen the pointer is on.
fn top_right(app: &AppHandle, size: (f64, f64)) -> Option<PhysicalPosition<i32>> {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let margin = (12.0 * scale) as i32;
    // Below the top strip where call apps keep their controls (Teams puts
    // Leave in the top-right corner of a maximized meeting window) and
    // Zoom's own offer to take notes, which comes up at the same moment.
    let top = (76.0 * scale) as i32;
    let width = (size.0 * scale) as i32;
    Some(PhysicalPosition::new(
        area.position.x + area.size.width as i32 - width - margin,
        area.position.y + top,
    ))
}

/// Shows, resizes or hides the window for `ui` and tells it what to show.
///
/// Called from the monitor thread and from commands, never from the main
/// thread while holding the lock (commands are async for that reason).
fn present(app: &AppHandle, inner: &mut Inner) {
    let ui = inner.ui.clone();
    let _ = app.emit("call-ui", &ui);
    let was_compact = inner.shown;
    let Some(size) = ui.size() else {
        inner.shown = None;
        if let Some(w) = app.get_webview_window(WINDOW) {
            let _ = w.hide();
        }
        return;
    };
    inner.shown = Some(ui.compact());
    if matches!(ui, CallUi::Error { .. }) {
        inner.hide_at = Some(Instant::now() + ERROR_FOR);
    }
    let Some(w) = prompt_window(app) else {
        return;
    };
    if !inner.styled {
        inner.styled = true;
        let w2 = w.clone();
        let _ = app.run_on_main_thread(move || {
            offrecord_capture::style_floating_window(&w2, 12.0);
        });
    }
    // The indicator stays where the user dragged it until it hides.
    let keep_place = was_compact == Some(true) && ui.compact();
    let _ = w.set_size(LogicalSize::new(size.0, size.1));
    if !keep_place && let Some(p) = top_right(app, size) {
        let _ = w.set_position(p);
    }
    let _ = w.show();
}

/// Gives the keyboard back to the app the user was in (clicking the prompt
/// activates Offrecord).
/// Always, even with Offrecord's main window open: clicking the prompt
/// activates Offrecord, which can raise that window over the call.
fn return_focus(_app: &AppHandle, inner: &Inner) {
    if let Some(pid) = inner.return_focus_to {
        offrecord_capture::activate(pid);
    }
}

// ---------- recording ----------

/// A recording from the extension (or any session we did not start).
fn other_recording(inner: &Inner) -> bool {
    let ours = inner.recording.as_ref().map(|r| r.session_id().to_string());
    list_sessions(&paths::staging_dir())
        .unwrap_or_default()
        .iter()
        .any(|s| s.state == SessionState::Recording && Some(&s.id) != ours.as_ref())
}

/// The provider that will transcribe recordings, if a key allows one.
fn transcription(inner: &mut Inner, config: &Config) -> Option<&'static str> {
    if let Some((at, name)) = inner.stt
        && at.elapsed() < Duration::from_secs(3)
    {
        return name;
    }
    let name = providers::stt_candidates(config, &secrets::has_api_key)
        .ok()
        .and_then(|v| v.first().map(|r| r.provider.name));
    inner.stt = Some((Instant::now(), name));
    name
}

/// Service ids the extension records in Chrome (see the extension's
/// `lib/platforms`); Settings → Calls lists them next to the call apps.
const BROWSER_SERVICES: &[&str] = &["google-meet", "microsoft-teams", "browser-tab"];

/// Whether recordings of this desktop app keep the call window's video.
fn wants_video(config: &Config, call_app: &CallApp) -> bool {
    config.calls.mode(call_app.id) == RecordingMode::Video
}

/// Some desktop app records video, so Screen Recording is needed.
fn records_video(config: &Config) -> bool {
    offrecord_capture::CALL_APPS
        .iter()
        .any(|a| wants_video(config, a))
}

/// Whether the first-launch setup still has something to allow: System
/// Audio Recording, the microphone (if recorded) and Screen Recording (if
/// an app records video). Statuses macOS does not let us read count as fine.
fn setup_needed(config: &Config) -> bool {
    let ok = |kind| {
        matches!(
            offrecord_capture::permission(kind),
            Permission::Granted | Permission::Unknown | Permission::Unsupported
        )
    };
    !ok(PermissionKind::SystemAudio)
        || (config.calls.record_mic && !ok(PermissionKind::Microphone))
        || (records_video(config) && !ok(PermissionKind::ScreenRecording))
}

pub const SETUP_WINDOW: &str = "call-setup";

/// The first-launch window that walks through the permissions, so they are
/// sorted out before the first call instead of during it.
fn open_setup(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(SETUP_WINDOW) {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let builder =
        WebviewWindowBuilder::new(app, SETUP_WINDOW, WebviewUrl::App("setup.html".into()))
            .title("Set up call recording")
            .inner_size(520.0, 660.0)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .center()
            .visible(false);
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    match builder.build() {
        Ok(w) => {
            // Closing it counts as "Set up later". (A restart for Screen
            // Recording destroys it without a close request: it comes back.)
            let handle = app.clone();
            w.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { .. } = event {
                    mark_setup_done(&handle.state::<AppState>());
                }
            });
            let _ = w.show();
            let _ = w.set_focus();
        }
        Err(e) => tracing::error!("setup window: {e}"),
    }
}

/// Opens the setup once for installs that finished onboarding before it
/// existed (new users get the same steps in onboarding).
fn maybe_open_setup(app: &AppHandle) {
    let state = app.state::<AppState>();
    let config = state.config();
    if config.calls.setup_done
        || !config.calls.detect
        || state.library().is_none()
        || offrecord_capture::support().is_err()
    {
        return;
    }
    // Restarted from the setup (for Screen Recording): show it once more,
    // so the user sees everything ticked and finishes it.
    let resume = setup_resume_marker();
    let resumed = resume.exists();
    if resumed {
        let _ = std::fs::remove_file(&resume);
    }
    if resumed || setup_needed(&config) {
        // Build it on the main thread: a visible window built from this
        // background thread came up without its webview.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || open_setup(&handle));
    } else {
        mark_setup_done(&state);
    }
}

fn setup_resume_marker() -> std::path::PathBuf {
    paths::app_data_dir().join(".setup-resume")
}

fn mark_setup_done(state: &AppState) {
    let mut config = state.config.write().expect("config lock");
    if !config.calls.setup_done {
        config.calls.setup_done = true;
        if let Err(e) = config.save() {
            tracing::warn!("saving config: {e}");
        }
    }
}

/// Asks for a permission if macOS has not asked yet; waits for the answer.
fn ensure(kind: PermissionKind) -> Permission {
    let status = offrecord_capture::permission(kind);
    if status != Permission::NotDetermined {
        return status;
    }
    let (tx, rx) = mpsc::channel();
    offrecord_capture::request_permission(
        kind,
        Box::new(move |p| {
            let _ = tx.send(p);
        }),
    );
    rx.recv_timeout(Duration::from_secs(120))
        .unwrap_or(Permission::NotDetermined)
}

/// Records `call_app`'s call; `video` is the choice for this call (the
/// app's setting or what the prompt changed it to).
///
/// `take` is the detector's number for this recording. The call may end, and
/// another one begin, before the capture runs: then this is dropped.
fn start_recording(app: &AppHandle, call_app: &'static CallApp, video: bool, take: Option<u64>) {
    let state = app.state::<AppState>();
    let calls = app.state::<Calls>();
    let config = state.config();
    let fail = |message: String, permission: Option<PermissionKind>| {
        let mut inner = calls.lock();
        if inner.detector.take() != take {
            tracing::info!(app = call_app.id, "the call ended before: {message}");
            return;
        }
        inner.detector.recording_stopped(call_app.id);
        let view = app_view(&mut inner, call_app);
        inner.ui = CallUi::Error {
            app: Some(view),
            message,
            permission,
        };
        inner.hide_at = None;
        present(app, &mut inner);
    };

    let ffmpeg = match state.ffmpeg() {
        Ok(f) => f.clone(),
        Err(e) => return fail(e, None),
    };
    if state.library().is_none() {
        return fail("Choose a library folder in Offrecord first.".into(), None);
    }
    if ensure(PermissionKind::SystemAudio) == Permission::Denied {
        return fail(
            format!(
                "Offrecord can't hear {}. Allow it under System Audio Recording.",
                call_app.short_name
            ),
            Some(PermissionKind::SystemAudio),
        );
    }
    let mut mic_note = None;
    let record_mic = if config.calls.record_mic {
        match ensure(PermissionKind::Microphone) {
            Permission::Granted | Permission::Unknown => true,
            _ => {
                mic_note = Some("Your mic isn't recorded: no permission.".to_string());
                false
            }
        }
    } else {
        mic_note = Some("Your mic isn't recorded (Settings → Calls).".to_string());
        false
    };
    // Video needs Screen Recording. It is never asked for mid-call (macOS
    // sends the user to System Settings and wants a restart): the call is
    // recorded as audio and the indicator says how to turn video on.
    let mut video_note = None;
    let mut video_permission = false;
    let video_encoder = if !video {
        None
    } else if offrecord_capture::permission(PermissionKind::ScreenRecording) != Permission::Granted
    {
        video_permission = true;
        video_note = Some(
            "No video: allow Screen Recording for Offrecord, then restart it (Settings → Calls)."
                .to_string(),
        );
        None
    } else if let Some(enc) = ffmpeg.h264_encoder() {
        Some(enc.to_string())
    } else {
        video_note = Some("No video: ffmpeg has no H.264 encoder.".to_string());
        None
    };

    let window = {
        let inner = calls.lock();
        // The dialogs above can take minutes. Nothing is opened for a call
        // that is over: that would count as a recording for a moment, and keep
        // the next call from being offered.
        if inner.detector.take() != take {
            tracing::info!(
                app = call_app.id,
                "the call ended before its recording began"
            );
            return;
        }
        inner.windows.get(call_app.id).and_then(CallWindow::id)
    };
    let result = CallRecording::start(
        call_app,
        StartOptions {
            staging_root: paths::staging_dir(),
            ffmpeg: ffmpeg.ffmpeg.clone(),
            codec: AudioCodec::pick(&ffmpeg),
            record_mic,
            video_encoder,
            window,
            language: config.transcription.language.clone(),
            client: format!("Offrecord {}", env!("CARGO_PKG_VERSION")),
        },
    );
    let mut inner = calls.lock();
    match result {
        Ok(rec) if inner.detector.take() != take => {
            drop(inner);
            tracing::info!(
                app = call_app.id,
                "the call ended while its recording began"
            );
            rec.discard();
        }
        Ok(rec) => {
            tracing::info!(
                app = call_app.id,
                session = rec.session_id(),
                mic = rec.mic().unwrap_or("-"),
                video = rec.video(),
                video_note = video_note.as_deref().or(rec.video_note()).unwrap_or("-"),
                "call recording started"
            );
            if record_mic && rec.mic().is_none() {
                mic_note = Some("Your mic isn't recorded: none works right now.".into());
            }
            // Missing something Settings asks for: say so for a moment.
            let no_mic = config.calls.record_mic && rec.mic().is_none();
            let no_video = video && !rec.video();
            let fix = if no_mic && !record_mic {
                Some((
                    "Allow Offrecord under Privacy & Security → Microphone.".to_string(),
                    Some(PermissionKind::Microphone),
                ))
            } else if no_mic {
                Some((
                    "No microphone works right now. Offrecord keeps trying.".to_string(),
                    None,
                ))
            } else if no_video && video_permission {
                Some((
                    "Allow Screen Recording, then restart Offrecord after the call.".to_string(),
                    Some(PermissionKind::ScreenRecording),
                ))
            } else if no_video {
                let note = video_note.as_deref().or(rec.video_note()).unwrap_or("");
                Some((note.trim_start_matches("No video: ").to_string(), None))
            } else {
                None
            };
            let view = app_view(&mut inner, call_app);
            let started_at_ms = now_ms();
            inner.ui = match fix {
                Some((message, permission)) => {
                    let what = match (no_mic, no_video) {
                        (true, true) => "your mic and video",
                        (true, false) => "your mic",
                        _ => "video",
                    };
                    inner.hide_at = Some(Instant::now() + NOTICE_FOR);
                    CallUi::Notice {
                        title: format!("Recording {} without {what}", call_app.short_name),
                        app: view,
                        message,
                        permission,
                    }
                }
                None => CallUi::Hidden,
            };
            let recording_view = CallUi::Recording {
                app: app_view(&mut inner, call_app),
                started_at_ms,
                mic: rec.mic().map(str::to_string),
                mic_note: mic_note.clone(),
                video: rec.video(),
                video_note: video_note.or_else(|| rec.video_note().map(str::to_string)),
                panel: false,
            };
            if matches!(inner.ui, CallUi::Hidden) {
                inner.ui = recording_view.clone();
            }
            inner.recording_view = Some(recording_view);
            crate::tray::set_recording(app, Some(started_at_ms));
            inner.recording_started_ms = started_at_ms;
            inner.mic_note = mic_note;
            inner.recording_app = Some(call_app.id);
            inner.recording = Some(rec);
            present(app, &mut inner);
            drop(inner);
            let _ = app.emit("library-changed", serde_json::json!({ "id": null }));
        }
        Err(e) => {
            drop(inner);
            tracing::warn!(app = call_app.id, "call recording failed to start: {e}");
            let permission = e.contains("tap").then_some(PermissionKind::SystemAudio);
            fail(e, permission);
        }
    }
}

/// Marks the call as recorded, shows "Starting" and starts the capture on
/// another thread (permission dialogs may wait for the user). `video`
/// overrides the app's setting for this call.
fn begin_recording(
    app: &AppHandle,
    mut inner: std::sync::MutexGuard<'_, Inner>,
    call_app: &'static CallApp,
    video: Option<bool>,
) {
    if inner.detector.record(call_app.id).is_none() {
        if matches!(inner.ui, CallUi::Prompt { .. } | CallUi::Offer { .. }) {
            inner.ui = CallUi::Hidden;
            present(app, &mut inner);
        }
        return;
    }
    let view = app_view(&mut inner, call_app);
    inner.ui = CallUi::Starting { app: view };
    present(app, &mut inner);
    return_focus(app, &inner);
    sync_menu(app, &mut inner);
    let take = inner.detector.take();
    drop(inner);
    let video = video.unwrap_or_else(|| wants_video(&app.state::<AppState>().config(), call_app));
    let handle = app.clone();
    std::thread::spawn(move || start_recording(&handle, call_app, video, take));
}

/// Stops the current recording (call ended, Stop pressed, or an error).
fn stop_recording(app: &AppHandle, reason: &str, show_saved: bool) {
    let calls = app.state::<Calls>();
    let (rec, call_app, others) = {
        let mut inner = calls.lock();
        let others = other_recording(&inner);
        let Some(rec) = inner.recording.take() else {
            return;
        };
        inner.recording_app = None;
        inner.recording_view = None;
        let call_app = rec.app();
        if reason != "call_ended" {
            inner.detector.recording_stopped(call_app.id);
        }
        let view = app_view(&mut inner, call_app);
        let config = app.state::<AppState>().config();
        let needs_key = config.auto_transcribe && transcription(&mut inner, &config).is_none();
        // The next call may have begun already, and asks whether to record it:
        // it asks only once.
        if !matches!(inner.ui, CallUi::Prompt { .. } | CallUi::Offer { .. }) {
            inner.ui = if show_saved {
                CallUi::Saved {
                    app: view,
                    id: rec.session_id().to_string(),
                    needs_key,
                }
            } else {
                CallUi::Hidden
            };
            inner.hide_at = show_saved.then(|| Instant::now() + SAVED_FOR);
            present(app, &mut inner);
        }
        (rec, call_app, others)
    };
    // Chrome may be recording a tab at the same time.
    if !others {
        crate::tray::set_recording(app, None);
    }
    match rec.stop(reason) {
        Ok(dir) => {
            tracing::info!(app = call_app.id, dir = %dir.display(), reason, "call recording stopped")
        }
        Err(e) => tracing::error!(app = call_app.id, "stopping the call recording failed: {e}"),
    }
    let _ = app.emit("library-changed", serde_json::json!({ "id": null }));
}

/// Names the microphone in the recording controls: it can change during the
/// call, or turn up only then.
fn show_mic(app: &AppHandle, inner: &mut Inner, now: Option<String>) {
    let Inner {
        ui, recording_view, ..
    } = inner;
    let mut changed = false;
    for view in recording_view.iter_mut().chain([ui]) {
        if let CallUi::Recording { mic, mic_note, .. } = view
            && *mic != now
        {
            mic.clone_from(&now);
            if now.is_some() {
                *mic_note = None;
            }
            changed = true;
        }
    }
    if changed && matches!(inner.ui, CallUi::Recording { .. }) {
        present(app, inner);
    }
}

// ---------- the monitor loop ----------

fn tick(app: &AppHandle, tick_no: u64) {
    let state = app.state::<AppState>();
    let calls = app.state::<Calls>();
    let config = state.config();
    if tick_no == 2 {
        maybe_open_setup(app);
    }

    let using_mic = offrecord_capture::apps_in_call();
    let mut inner = calls.lock();
    let busy = other_recording(&inner);
    let actions = inner.detector.observe(Observation {
        now_ms: now_ms().max(0) as u64,
        using_mic: &using_mic,
        enabled: config.calls.detect
            && state.library().is_some()
            && offrecord_capture::support().is_ok(),
        ignored: &config.calls.ignored_apps,
        busy,
        shrink: config.calls.shrink_prompt,
    });
    let Inner {
        detector, windows, ..
    } = &mut *inner;
    windows.retain(|id, _| detector.phase(id).is_some());
    for &id in &using_mic {
        if let Some(call_app) = apps::app_by_id(id) {
            windows.entry(id).or_default().look(call_app);
        }
    }
    let mut stop = false;
    for action in actions {
        match action {
            Action::Prompt(id) => {
                let Some(call_app) = apps::app_by_id(id) else {
                    continue;
                };
                let me = std::process::id() as i32;
                inner.return_focus_to = offrecord_capture::frontmost_pid().filter(|p| *p != me);
                let view = app_view(&mut inner, call_app);
                let shown = now_ms();
                inner.ui = CallUi::Prompt {
                    app: view,
                    shown_at_ms: shown,
                    expires_at_ms: config
                        .calls
                        .shrink_prompt
                        .then(|| shown + Timing::default().prompt_for_ms as i64),
                    record_mic: config.calls.record_mic,
                    video: wants_video(&config, call_app),
                };
                inner.hide_at = None;
                tracing::info!(app = id, "call detected");
                present(app, &mut inner);
            }
            Action::HidePrompt(id) => {
                if matches!(&inner.ui, CallUi::Prompt { app, .. } | CallUi::Offer { app } if app.id == id)
                {
                    inner.ui = CallUi::Hidden;
                    present(app, &mut inner);
                }
            }
            Action::Collapse(id) => {
                if matches!(&inner.ui, CallUi::Prompt { app, .. } if app.id == id)
                    && let Some(call_app) = apps::app_by_id(id)
                {
                    let view = app_view(&mut inner, call_app);
                    inner.ui = CallUi::Offer { app: view };
                    present(app, &mut inner);
                }
            }
            Action::Stop(id) => {
                if inner.recording_app == Some(id) {
                    stop = true;
                } else if matches!(&inner.ui, CallUi::Starting { app } if app.id == id) {
                    // It ended first: `start_recording` drops the recording.
                    inner.ui = CallUi::Hidden;
                    present(app, &mut inner);
                }
            }
            Action::Record(_) => {}
        }
    }

    // Keep the capture following the call app; stop on errors.
    let mut failed = None;
    if tick_no.is_multiple_of(2) {
        // Once the app has hung up, the video keeps its last picture: what
        // the app shows then (its home window, a pop-up) is not the call.
        let window = inner
            .recording_app
            .filter(|id| using_mic.contains(id))
            .and_then(|id| inner.windows.get(id)?.id());
        if let Some(rec) = inner.recording.as_mut() {
            failed = rec.maintain(window);
            let mic = rec.mic().map(str::to_string);
            show_mic(app, &mut inner, mic);
        }
    }
    if inner.hide_at.is_some_and(|t| Instant::now() >= t) {
        inner.hide_at = None;
        inner.ui = inner.recording_view.clone().unwrap_or(CallUi::Hidden);
        present(app, &mut inner);
    }
    // The open controls show whether the microphone hears anything.
    if matches!(inner.ui, CallUi::Recording { panel: true, .. })
        && let Some(rec) = &inner.recording
    {
        let Levels {
            mic,
            remote,
            seconds,
        } = rec.levels();
        let _ = app.emit_to(
            WINDOW,
            "call-levels",
            serde_json::json!({ "mic": mic, "remote": remote, "seconds": seconds }),
        );
    }
    sync_menu(app, &mut inner);
    drop(inner);

    if stop {
        stop_recording(app, "call_ended", true);
    } else if let Some(e) = failed {
        tracing::error!("call recording failed: {e}");
        stop_recording(app, "error", false);
        let mut inner = calls.lock();
        inner.ui = CallUi::Error {
            app: None,
            message: format!("Recording stopped: {e}"),
            permission: None,
        };
        present(app, &mut inner);
    }
}

pub fn setup(app: &AppHandle) {
    app.manage(Calls::new());
    migrate_video_switch(app);
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("offrecord-calls".into())
        .spawn(move || {
            let mut n = 0u64;
            loop {
                std::thread::sleep(POLL);
                n += 1;
                tick(&handle, n);
            }
        });
    if let Err(e) = spawned {
        tracing::error!("call detection could not start: {e}");
    }
}

/// Before per-service modes, one switch turned video off for every desktop
/// app; keep that choice.
fn migrate_video_switch(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut config = state.config.write().expect("config lock");
    let ids: Vec<&str> = offrecord_capture::CALL_APPS.iter().map(|a| a.id).collect();
    if config.calls.migrate_legacy_video(&ids)
        && let Err(e) = config.save()
    {
        tracing::warn!("saving config: {e}");
    }
}

/// Stops a running call recording before the app quits, so it is saved.
pub fn shutdown(app: &AppHandle) {
    if app.try_state::<Calls>().is_some() {
        stop_recording(app, "app_quit", false);
    }
}

/// Whether a desktop call is being recorded.
pub fn is_recording(app: &AppHandle) -> bool {
    app.try_state::<Calls>()
        .is_some_and(|calls| calls.lock().recording.is_some())
}

/// Whether a desktop call is going on, recorded or not, or its window is up
/// (a restart now would ask about the call again).
pub fn in_call(app: &AppHandle) -> bool {
    app.try_state::<Calls>().is_some_and(|calls| {
        let inner = calls.lock();
        inner.recording.is_some()
            || inner.detector.call_in_progress().is_some()
            || !matches!(inner.ui, CallUi::Hidden)
    })
}

// ---------- commands ----------

// Commands run off the main thread (`async`): window getters used while
// holding the lock wait for the main thread.

#[tauri::command(async)]
pub fn call_ui_state(app: AppHandle) -> CallUi {
    app.state::<Calls>().lock().ui.clone()
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Record,
    NotNow,
    DontAsk,
}

/// The user's answer in the prompt; `video` is the choice for this call
/// when the prompt changed it.
#[tauri::command(async)]
pub fn call_respond(app: AppHandle, answer: Answer, video: Option<bool>) {
    let calls = app.state::<Calls>();
    let mut inner = calls.lock();
    let (CallUi::Prompt { app: view, .. } | CallUi::Offer { app: view }) = &inner.ui else {
        return;
    };
    let id = view.id;
    let Some(call_app) = apps::app_by_id(id) else {
        return;
    };
    match answer {
        Answer::Record => {
            begin_recording(&app, inner, call_app, video);
        }
        Answer::NotNow | Answer::DontAsk => {
            inner.detector.dismiss(id);
            inner.ui = CallUi::Hidden;
            present(&app, &mut inner);
            return_focus(&app, &inner);
            drop(inner);
            if matches!(answer, Answer::DontAsk) {
                let state = app.state::<AppState>();
                let mut config = state.config.write().expect("config lock");
                if !config.calls.ignored_apps.iter().any(|a| a == id) {
                    config.calls.ignored_apps.push(id.to_string());
                }
                if let Err(e) = config.save() {
                    tracing::warn!("saving config: {e}");
                }
            }
        }
    }
}

/// Record in Settings → Calls (for a call in progress).
#[tauri::command(async)]
pub fn call_record(app: AppHandle, id: String) -> Result<(), String> {
    let call_app = apps::app_by_id(&id).ok_or_else(|| format!("Unknown app {id}"))?;
    let calls = app.state::<Calls>();
    let inner = calls.lock();
    if inner.detector.call_in_progress() != Some(call_app.id) {
        return Err(format!(
            "There is no {} call to record.",
            call_app.short_name
        ));
    }
    begin_recording(&app, inner, call_app, None);
    Ok(())
}

/// Stop in the recording indicator.
#[tauri::command(async)]
pub fn call_stop(app: AppHandle) {
    std::thread::spawn(move || stop_recording(&app, "user", true));
}

/// Closes the recording controls, an error, a notice or the "Saved" message.
#[tauri::command(async)]
pub fn call_close(app: AppHandle) {
    let calls = app.state::<Calls>();
    let mut inner = calls.lock();
    if let CallUi::Recording { panel, .. } = &mut inner.ui {
        *panel = false;
        present(&app, &mut inner);
        return_focus(&app, &inner);
        return;
    }
    if matches!(
        inner.ui,
        CallUi::Error { .. } | CallUi::Notice { .. } | CallUi::Saved { .. }
    ) {
        inner.hide_at = None;
        inner.ui = CallUi::Hidden;
        present(&app, &mut inner);
        return_focus(&app, &inner);
    }
}

#[derive(Serialize)]
pub struct AppStatus {
    id: &'static str,
    name: &'static str,
    short_name: &'static str,
    ask: bool,
    installed: bool,
    icon: Option<String>,
}

#[derive(Serialize)]
pub struct Permissions {
    microphone: Permission,
    system_audio: Permission,
    screen_recording: Permission,
}

#[derive(Serialize)]
pub struct CallsStatus {
    /// `None` when supported, else why not.
    unsupported: Option<String>,
    detect: bool,
    record_mic: bool,
    shrink_prompt: bool,
    /// Video or audio only per service; services not listed record video.
    modes: std::collections::BTreeMap<String, RecordingMode>,
    /// Some desktop app records video, which needs Screen Recording.
    records_video: bool,
    apps: Vec<AppStatus>,
    permissions: Permissions,
    /// App id being recorded right now.
    recording: Option<&'static str>,
    /// App id whose call is going on and can be recorded by hand.
    recordable: Option<&'static str>,
    /// Provider that will transcribe recordings; `None` = no API key yet.
    transcription: Option<&'static str>,
    /// Call apps using the microphone right now.
    active: Vec<&'static str>,
}

#[tauri::command(async)]
pub fn calls_status(app: AppHandle) -> CallsStatus {
    let state = app.state::<AppState>();
    let calls = app.state::<Calls>();
    let config = state.config();
    let mut inner = calls.lock();
    let apps = offrecord_capture::CALL_APPS
        .iter()
        .map(|a| {
            let view = app_view(&mut inner, a);
            AppStatus {
                id: a.id,
                name: a.name,
                short_name: a.short_name,
                ask: !config.calls.ignored_apps.iter().any(|i| i == a.id),
                installed: view.icon.is_some(),
                icon: view.icon,
            }
        })
        .collect();
    CallsStatus {
        unsupported: offrecord_capture::support().err(),
        detect: config.calls.detect,
        record_mic: config.calls.record_mic,
        shrink_prompt: config.calls.shrink_prompt,
        modes: config.calls.modes.clone(),
        records_video: records_video(&config),
        apps,
        permissions: Permissions {
            microphone: offrecord_capture::permission(PermissionKind::Microphone),
            system_audio: offrecord_capture::permission(PermissionKind::SystemAudio),
            screen_recording: offrecord_capture::permission(PermissionKind::ScreenRecording),
        },
        recording: inner.recording_app,
        recordable: inner.detector.call_in_progress(),
        transcription: transcription(&mut inner, &config),
        active: offrecord_capture::apps_in_call(),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct CallsPatch {
    detect: Option<bool>,
    record_mic: Option<bool>,
    shrink_prompt: Option<bool>,
    /// `(app id, ask)`: whether to offer recording calls in that app.
    app: Option<(String, bool)>,
    /// `(service id, mode)`: video or audio only for a call app or a
    /// service in Chrome.
    mode: Option<(String, RecordingMode)>,
}

#[tauri::command(async)]
pub fn calls_update(app: AppHandle, patch: CallsPatch) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut config = state.config.write().expect("config lock");
    if let Some(v) = patch.detect {
        config.calls.detect = v;
    }
    if let Some(v) = patch.record_mic {
        config.calls.record_mic = v;
    }
    if let Some(v) = patch.shrink_prompt {
        config.calls.shrink_prompt = v;
    }
    if let Some((id, ask)) = patch.app {
        if apps::app_by_id(&id).is_none() {
            return Err(format!("Unknown app {id}"));
        }
        config.calls.ignored_apps.retain(|a| *a != id);
        if !ask {
            config.calls.ignored_apps.push(id);
        }
    }
    if let Some((id, mode)) = patch.mode {
        if apps::app_by_id(&id).is_none() && !BROWSER_SERVICES.contains(&id.as_str()) {
            return Err(format!("Unknown service {id}"));
        }
        config.calls.modes.insert(id, mode);
    }
    config.save().map_err(|e| e.to_string())
}

/// Shows the macOS permission dialog (or reports the current status when
/// macOS already asked once; then only System Settings can change it).
#[tauri::command]
pub async fn calls_request_permission(kind: PermissionKind) -> Permission {
    tauri::async_runtime::spawn_blocking(move || ensure(kind))
        .await
        .unwrap_or(Permission::Unknown)
}

/// The first-launch setup was finished or put off: don't show it again.
#[tauri::command(async)]
pub fn calls_setup_done(app: AppHandle) {
    mark_setup_done(&app.state::<AppState>());
    if let Some(w) = app.get_webview_window(SETUP_WINDOW) {
        let _ = w.close();
    }
}

/// A page of the main window that another window opens (`Route` in
/// `lib/route.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum Page {
    /// A recording's page, also while it is still being saved.
    Meeting { id: String },
    /// E.g. `keys` from the call window, which can't take keyboard input.
    Settings { section: String },
}

/// Shows the main window at `page`.
#[tauri::command(async)]
pub fn calls_open_app(app: AppHandle, window: WebviewWindow, page: Page) {
    if window.label() == WINDOW {
        // The message is answered. Unlike `call_close`, this doesn't give the
        // focus back: the call app would come up over the page just opened.
        let calls = app.state::<Calls>();
        let mut inner = calls.lock();
        if matches!(inner.ui, CallUi::Saved { .. }) {
            inner.hide_at = None;
            inner.ui = CallUi::Hidden;
            present(&app, &mut inner);
        }
    }
    crate::tray::show_main(&app);
    let _ = app.emit_to("main", "navigate", page);
}

/// Restarts Offrecord (macOS applies Screen Recording after a restart).
#[tauri::command(async)]
pub fn calls_restart(app: AppHandle) -> Result<(), String> {
    if app.state::<Calls>().lock().recording.is_some() {
        return Err("Stop the recording before restarting Offrecord.".into());
    }
    if app.get_webview_window(SETUP_WINDOW).is_some() {
        let _ = std::fs::write(setup_resume_marker(), b"");
    }
    app.restart()
}

#[tauri::command(async)]
pub fn calls_open_settings(kind: PermissionKind) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(kind.settings_url())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The call item in the menu bar menu: records the call in progress, or
/// stops the recording.
pub fn menu_action(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        let calls = handle.state::<Calls>();
        let inner = calls.lock();
        if inner.recording.is_some() {
            drop(inner);
            stop_recording(&handle, "user", true);
        } else if let Some(call_app) = inner.detector.call_in_progress().and_then(apps::app_by_id) {
            begin_recording(&handle, inner, call_app, None);
        }
    });
}

/// Opens the recording controls (menu bar → Show Recording Controls).
pub fn show_controls(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        let calls = handle.state::<Calls>();
        let mut inner = calls.lock();
        let Some(mut view) = inner.recording_view.clone() else {
            return;
        };
        if let CallUi::Recording { panel, .. } = &mut view {
            *panel = true;
        }
        inner.ui = view;
        inner.hide_at = None;
        present(&handle, &mut inner);
    });
}

/// Keeps the menu bar item in step with what can be done.
fn sync_menu(app: &AppHandle, inner: &mut Inner) {
    let item = if let Some(id) = inner.recording_app {
        crate::tray::CallItem::Stop(apps::app_by_id(id).map_or("Call", |a| a.short_name))
    } else if let Some(a) = inner.detector.call_in_progress().and_then(apps::app_by_id) {
        crate::tray::CallItem::Record(a.short_name)
    } else {
        crate::tray::CallItem::None
    };
    if inner.menu != Some(item) {
        inner.menu = Some(item);
        crate::tray::set_call_item(app, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The main window's router gets the page as it is (`lib/route.ts`).
    #[test]
    fn a_page_is_sent_as_the_router_names_it() {
        for (page, json) in [
            (
                Page::Meeting { id: "a".into() },
                serde_json::json!({ "view": "meeting", "id": "a" }),
            ),
            (
                Page::Settings {
                    section: "keys".into(),
                },
                serde_json::json!({ "view": "settings", "section": "keys" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&page).unwrap(), json);
            assert_eq!(serde_json::from_value::<Page>(json).unwrap(), page);
        }
    }
}
