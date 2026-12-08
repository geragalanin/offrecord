//! macOS implementation: Core Audio process objects (macOS 14+) for
//! detection, Core Audio process taps (macOS 14.2+) and a HAL IOProc on the
//! microphone for recording.

mod audio;
mod hal;
mod system;
mod video;

use objc2_core_audio::{AudioObjectID, kAudioHardwarePropertyDevices};

pub use audio::host_now_ns;
pub use system::{
    activate, app_icon_png, frontmost_pid, permission, request_permission, style_floating_window,
};

use crate::AudioProcess;
use crate::apps::CallApp;
use crate::mixer::{MIC, REMOTE};
use crate::recorder::BlockSink;

pub fn support() -> Result<(), String> {
    if objc2::available!(macos = 14.2) {
        Ok(())
    } else {
        Err("Recording calls from desktop apps needs macOS 14.2 or later.".into())
    }
}

/// Call apps whose on-screen windows show their "join meeting" screen.
pub fn lobby_apps() -> Vec<&'static str> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

    // Other apps' window titles are only readable with Screen Recording.
    if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
        return Vec::new();
    }
    let owners: Vec<(i32, &'static CallApp)> = audio_processes()
        .into_iter()
        .filter_map(|p| crate::apps::app_for_bundle(&p.bundle_id).map(|a| (p.pid, a)))
        .filter(|(_, a)| !a.lobby_titles.is_empty())
        .collect();
    if owners.is_empty() {
        return Vec::new();
    }
    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return Vec::new();
    };
    // SAFETY: CGWindowListCopyWindowInfo returns a CFArray of CFDictionary,
    // toll-free bridged to NSArray<NSDictionary>; `list` outlives the borrow.
    let windows: &NSArray<NSDictionary<NSString, AnyObject>> =
        unsafe { &*CFRetained::as_ptr(&list).as_ptr().cast() };
    let pid_key = NSString::from_str("kCGWindowOwnerPID");
    let name_key = NSString::from_str("kCGWindowName");
    let mut out = Vec::new();
    for w in windows.iter() {
        let pid = w
            .objectForKey(&pid_key)
            .and_then(|v| Retained::downcast::<NSNumber>(v).ok())
            .map(|n| n.intValue());
        let name = w
            .objectForKey(&name_key)
            .and_then(|v| Retained::downcast::<NSString>(v).ok())
            .map(|s| s.to_string());
        if let (Some(pid), Some(name)) = (pid, name)
            && let Some((_, app)) = owners.iter().find(|(p, _)| *p == pid)
            && app.is_lobby_title(&name)
            && !out.contains(&app.id)
        {
            out.push(app.id);
        }
    }
    out
}

pub fn audio_processes() -> Vec<AudioProcess> {
    if !objc2::available!(macos = 14.0) {
        return Vec::new();
    }
    hal::processes().into_iter().map(|(_, p)| p).collect()
}

/// Process objects of `app`, and the microphone it is using (if one of its
/// processes records from a device other apps can open too).
fn app_audio(app: &CallApp) -> (Vec<AudioObjectID>, Option<AudioObjectID>) {
    let public: Vec<AudioObjectID> =
        hal::get_vec(hal::SYSTEM, hal::global(kAudioHardwarePropertyDevices));
    let mut ids = Vec::new();
    let mut mic = None;
    for (id, p) in hal::processes() {
        if !app.matches(&p.bundle_id) {
            continue;
        }
        ids.push(id);
        if p.input && mic.is_none() {
            // Voice-processing apps record through a private aggregate device
            // that only they can open; those are skipped.
            mic = hal::process_devices(id)
                .into_iter()
                .find(|d| public.contains(d) && !hal::input_streams(*d).is_empty());
        }
    }
    ids.sort_unstable();
    (ids, mic)
}

/// Captures one call: the app's output, the microphone it uses and,
/// optionally, its window.
pub struct CallCapture {
    app: &'static CallApp,
    sink: BlockSink,
    tap: audio::ProcessTap,
    mic: Option<audio::MicCapture>,
    want_mic: bool,
    video: Option<video::WindowVideo>,
    video_error: Option<String>,
}

impl CallCapture {
    pub fn start(
        app: &'static CallApp,
        want_mic: bool,
        want_video: bool,
        sink: BlockSink,
    ) -> Result<Self, String> {
        support()?;
        let (processes, app_mic) = app_audio(app);
        if processes.is_empty() {
            return Err(format!("{} is not running.", app.name));
        }
        let tap = audio::ProcessTap::start(&processes, sink.clone(), REMOTE)?;
        let mic = if want_mic {
            let device = app_mic.or_else(hal::default_input_device);
            match device.map(|d| audio::MicCapture::start(d, sink.clone(), MIC)) {
                Some(Ok(m)) => Some(m),
                Some(Err(e)) => return Err(e),
                None => return Err("No microphone was found.".into()),
            }
        } else {
            None
        };
        let (video, video_error) = if !want_video {
            (None, None)
        } else if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            (
                None,
                Some("Video needs the Screen Recording permission.".to_string()),
            )
        } else {
            match video::WindowVideo::start(app) {
                Ok(v) => (Some(v), None),
                Err(e) => {
                    tracing::warn!("window video: {e}");
                    (None, Some(format!("No video: {e}.")))
                }
            }
        };
        Ok(Self {
            app,
            sink,
            tap,
            mic,
            want_mic,
            video,
            video_error,
        })
    }

    /// Size, frame rate and frames of the window video, if it runs.
    pub fn video(&self) -> Option<(u32, u32, u32, crate::recorder::FrameSlot)> {
        self.video
            .as_ref()
            .map(|v| (v.width, v.height, video::FPS, v.frames.clone()))
    }

    /// Why there is no video although it was asked for.
    pub fn video_error(&self) -> Option<String> {
        self.video_error.clone()
    }

    /// Stops the window video (e.g. when no encoder is available).
    pub fn drop_video(&mut self) {
        self.video = None;
    }

    pub fn mic_name(&self) -> Option<String> {
        self.mic.as_ref().map(|m| m.name.clone())
    }

    /// Follows the call app: new helper processes, sample rate changes, and
    /// a different microphone. Returns timeline events for what changed.
    pub fn maintain(&mut self) -> Vec<serde_json::Value> {
        let mut events = Vec::new();
        let (processes, app_mic) = app_audio(self.app);
        if !processes.is_empty()
            && let Err(e) = self.tap.set_processes(&processes)
        {
            tracing::warn!("call audio: {e}");
        }
        self.tap.refresh();
        if let Some(v) = &mut self.video {
            v.maintain(self.app);
        }
        if !self.want_mic {
            return events;
        }
        let wanted = app_mic.or_else(hal::default_input_device);
        match (&self.mic, wanted) {
            (Some(m), Some(w)) if m.device == w => m.refresh(),
            (_, Some(w)) => {
                // Stop the old device first: two IOProcs would double the mic.
                self.mic = None;
                match audio::MicCapture::start(w, self.sink.clone(), MIC) {
                    Ok(m) => {
                        tracing::info!(device = %m.name, "microphone changed");
                        events.push(serde_json::json!({
                            "kind": "mic_device",
                            "t": chrono::Utc::now().timestamp_millis(),
                            "name": m.name,
                        }));
                        self.mic = Some(m);
                    }
                    Err(e) => tracing::warn!("microphone: {e}"),
                }
            }
            (_, None) => {}
        }
        events
    }
}
