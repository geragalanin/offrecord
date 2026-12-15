//! Native call detection and recording for desktop call apps: Zoom,
//! Microsoft Teams, Webex and Slack (listed in [`apps`]).
//!
//! - [`detect`]: when to offer recording and when a call ended (pure logic).
//! - [`window`]: which of the app's windows is the call (pure logic).
//! - [`CallRecording`]: records the call app's audio (everyone else) and the
//!   microphone into a staging session that the app finalizes like a
//!   recording from the browser extension.
//!
//! Recording works on macOS 14.2+; on other platforms every entry point
//! reports that it is unsupported, so the workspace builds everywhere.

pub mod apps;
pub mod detect;
pub mod mixer;
pub mod recorder;
pub mod window;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(target_os = "macos"))]
mod stub;
#[cfg(not(target_os = "macos"))]
use stub as platform;

use std::path::PathBuf;
use std::sync::Arc;

use offrecord_core::protocol::{RecordingMode, StartInfo};
use serde::{Deserialize, Serialize};

pub use apps::{CALL_APPS, CallApp};
use recorder::{AudioCodec, Clock, Levels, Recorder, RecorderOptions, VideoInput};
use window::CallWindow;

/// A process that talks to the audio system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioProcess {
    pub pid: i32,
    pub bundle_id: String,
    /// Recording from an input device (a microphone).
    pub input: bool,
    /// Playing to an output device.
    pub output: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Granted,
    Denied,
    NotDetermined,
    /// The status cannot be read; macOS asks when it is first needed.
    Unknown,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    Microphone,
    /// "System Audio Recording Only": needed for Core Audio process taps.
    SystemAudio,
    /// Only needed to record the call window's video.
    ScreenRecording,
}

impl PermissionKind {
    /// The System Settings pane where the user can change it.
    pub fn settings_url(self) -> &'static str {
        match self {
            Self::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            Self::SystemAudio => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
            }
            Self::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
        }
    }
}

/// `Ok` when call recording works on this system, else why not.
pub fn support() -> Result<(), String> {
    platform::support()
}

pub fn audio_processes() -> Vec<AudioProcess> {
    platform::audio_processes()
}

/// Call apps in a call right now: one of their processes both records from
/// a microphone and plays audio. Recording alone is not enough: Teams keeps
/// the microphone on its join screen after leaving a call, but stops playing.
pub fn apps_in_call() -> Vec<&'static str> {
    let mut ids: Vec<&'static str> = audio_processes()
        .iter()
        .filter(|p| p.input && p.output)
        .filter_map(|p| apps::app_for_bundle(&p.bundle_id))
        .map(|a| a.id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub fn permission(kind: PermissionKind) -> Permission {
    platform::permission(kind)
}

/// Asks macOS for a permission; `done` runs (on any thread) with the answer.
pub fn request_permission(kind: PermissionKind, done: Box<dyn FnOnce(Permission) + Send>) {
    platform::request_permission(kind, done)
}

/// The installed app's icon as a small PNG.
pub fn app_icon_png(app: &CallApp) -> Option<Vec<u8>> {
    app.bundle_ids
        .iter()
        .find_map(|b| platform::app_icon_png(b))
}

/// The app's icon as a `data:` URL for the UI.
pub fn app_icon_data_url(app: &CallApp) -> Option<String> {
    use base64::Engine as _;
    let png = app_icon_png(app)?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    ))
}

/// Pid of the frontmost app.
pub fn frontmost_pid() -> Option<i32> {
    platform::frontmost_pid()
}

impl CallWindow {
    /// Looks at the windows `app` has open now ([`CallWindow::observe`]).
    pub fn look(&mut self, app: &CallApp) {
        let before = self.id();
        self.observe(
            platform::host_now_ns() / 1_000_000,
            &platform::app_windows(app),
        );
        if self.id() != before {
            tracing::debug!(app = app.id, window = self.id(), "call window");
        }
    }
}

/// Brings an app to the front.
pub fn activate(pid: i32) {
    platform::activate(pid)
}

/// Turns a borderless window into a rounded floating panel that shows over
/// full-screen apps and on every Space. Does nothing off the main thread.
pub fn style_floating_window(window: &impl raw_window_handle::HasWindowHandle, corner_radius: f64) {
    platform::style_floating_window(window, corner_radius)
}

/// Digits of equal width in a menu bar item's title, so a running clock
/// there keeps the item (and the icons left of it) still. Main thread only.
#[cfg(target_os = "macos")]
pub fn steady_status_item(item: &objc2_app_kit::NSStatusItem) {
    platform::steady_status_item(item)
}

/// The clock capture blocks are stamped with.
#[derive(Debug, Default)]
pub struct HostClock;

impl Clock for HostClock {
    fn now_ns(&self) -> u64 {
        platform::host_now_ns()
    }
}

pub struct StartOptions {
    pub staging_root: PathBuf,
    pub ffmpeg: PathBuf,
    pub codec: AudioCodec,
    /// Record the microphone (left channel).
    pub record_mic: bool,
    /// Record the call window's video with this ffmpeg H.264 encoder
    /// (`None` = audio only).
    pub video_encoder: Option<String>,
    /// The call's window ([`CallWindow::id`]); `None` while it has not been
    /// on screen yet.
    pub window: Option<u32>,
    /// Transcription language (`None` = auto).
    pub language: Option<String>,
    /// Recorder name for diagnostics, e.g. "Offrecord 0.1.0".
    pub client: String,
}

/// A call being recorded.
pub struct CallRecording {
    app: &'static CallApp,
    session_id: String,
    capture: Option<platform::CallCapture>,
    recorder: Option<Recorder>,
    mic: Option<String>,
    video: bool,
    video_note: Option<String>,
}

impl CallRecording {
    pub fn start(app: &'static CallApp, opts: StartOptions) -> Result<Self, String> {
        support()?;
        let (sink, source) = recorder::block_channel();
        let mut capture = platform::CallCapture::start(
            app,
            opts.record_mic,
            opts.video_encoder.is_some(),
            opts.window,
            sink.clone(),
        )?;
        let mic = capture.mic_name();
        let video = match (capture.video(), opts.video_encoder) {
            (Some((width, height, fps, frames)), Some(encoder)) => Some(VideoInput {
                width,
                height,
                fps,
                encoder,
                frames,
            }),
            _ => {
                capture.drop_video();
                None
            }
        };
        let video_note = capture.video_error();
        let has_video = video.is_some();
        let session_id = recorder::new_session_id();
        let info = StartInfo {
            platform: app.id.to_string(),
            meeting_url: None,
            meeting_code: None,
            title: None,
            started_at_ms: chrono::Utc::now().timestamp_millis(),
            mode: if has_video {
                RecordingMode::Video
            } else {
                RecordingMode::Audio
            },
            mime_type: RecorderOptions::mime_type(opts.codec, has_video),
            language: opts.language,
            mic_captured: mic.is_some(),
            client: Some(format!("{} ({} app)", opts.client, app.name)),
        };
        let recorder = Recorder::start_with(
            RecorderOptions {
                staging_root: opts.staging_root,
                session_id: session_id.clone(),
                ffmpeg: opts.ffmpeg,
                codec: opts.codec,
                info,
                video,
            },
            Arc::new(HostClock),
            sink,
            source,
        )
        .map_err(|e| e.to_string())?;
        if let Some(name) = &mic {
            recorder.timeline(serde_json::json!({
                "kind": "mic_device",
                "t": chrono::Utc::now().timestamp_millis(),
                "name": name,
            }));
        }
        Ok(Self {
            app,
            session_id,
            capture: Some(capture),
            recorder: Some(recorder),
            mic,
            video: has_video,
            video_note,
        })
    }

    pub fn app(&self) -> &'static CallApp {
        self.app
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Name of the recorded microphone; `None` when it is not recorded.
    pub fn mic(&self) -> Option<&str> {
        self.mic.as_deref()
    }

    /// Whether the call window's video is recorded.
    pub fn video(&self) -> bool {
        self.video
    }

    /// Why there is no video although it was asked for.
    pub fn video_note(&self) -> Option<&str> {
        self.video_note.as_deref()
    }

    pub fn levels(&self) -> Levels {
        self.recorder
            .as_ref()
            .map(|r| r.levels())
            .unwrap_or_default()
    }

    /// Call every second or two: follows device and process changes, and the
    /// call to another window (`None` = keep the last picture).
    /// Returns an error when the recording failed and should be stopped.
    pub fn maintain(&mut self, window: Option<u32>) -> Option<String> {
        let (Some(capture), Some(recorder)) = (&mut self.capture, &self.recorder) else {
            return None;
        };
        for event in capture.maintain(window) {
            recorder.timeline(event);
        }
        self.mic = capture.mic_name().or(self.mic.take());
        recorder.error()
    }

    /// Stops capturing and deletes what was recorded.
    pub fn discard(mut self) {
        self.capture = None;
        if let Some(recorder) = self.recorder.take() {
            recorder.discard();
        }
    }

    /// Stops capturing and completes the staging session; the app's staging
    /// watcher finalizes it into the library.
    pub fn stop(mut self, reason: &str) -> Result<PathBuf, String> {
        // Stop the sources before the recorder writes its last frames.
        self.capture = None;
        let recorder = self.recorder.take().ok_or("already stopped")?;
        recorder.stop(reason).map_err(|e| e.to_string())
    }
}
