//! macOS implementation: Core Audio process objects (macOS 14+) for
//! detection, Core Audio process taps (macOS 14.2+) and a HAL IOProc on the
//! microphone for recording.

mod audio;
mod hal;
mod system;
mod video;
mod windows;

use std::time::{Duration, Instant};

use objc2_core_audio::{AudioObjectID, kAudioHardwarePropertyDevices};

pub use audio::host_now_ns;
pub use system::{
    activate, app_icon_png, frontmost_pid, permission, request_permission, steady_status_item,
    style_floating_window,
};
pub use windows::app_windows;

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

pub fn audio_processes() -> Vec<AudioProcess> {
    if !objc2::available!(macos = 14.0) {
        return Vec::new();
    }
    hal::processes().into_iter().map(|(_, p)| p).collect()
}

/// How long to leave the call's microphone alone after it could not be opened.
const RETRY_MIC: Duration = Duration::from_secs(60);

/// What a call app does with audio right now.
struct AppAudio {
    /// Process objects of the app and its helpers.
    processes: Vec<AudioObjectID>,
    /// The microphone it uses, if it is one we can record (see [`pick_mic`]).
    mic: Option<AudioObjectID>,
    /// It records from some device, also one we can't.
    records: bool,
}

/// The microphone of a call among the input devices the app has open, given
/// with whether each is virtual. A virtual one counts only when it is the
/// system's default too: it may be a call app's own loopback ("Microsoft Teams
/// Audio"), which has the computer's sound and not the user's voice. `None` =
/// record the default, as for an app that doesn't show its devices.
fn pick_mic(
    open: &[(AudioObjectID, bool)],
    default: Option<AudioObjectID>,
) -> Option<AudioObjectID> {
    open.iter()
        .find(|(d, _)| Some(*d) == default)
        .or_else(|| open.iter().find(|(_, is_virtual)| !is_virtual))
        .map(|(d, _)| *d)
}

fn app_audio(app: &CallApp) -> AppAudio {
    let public: Vec<AudioObjectID> =
        hal::get_vec(hal::SYSTEM, hal::global(kAudioHardwarePropertyDevices));
    let mut processes = Vec::new();
    let mut open = Vec::new();
    let mut records = false;
    for (id, p) in hal::processes() {
        if !app.matches(&p.bundle_id) {
            continue;
        }
        processes.push(id);
        if p.input {
            records = true;
            // Voice-processing apps record through a private aggregate device
            // that only they can open; those are skipped.
            open.extend(
                hal::process_input_devices(id)
                    .into_iter()
                    .filter(|d| public.contains(d) && !hal::input_streams(*d).is_empty())
                    .map(|d| (d, hal::is_virtual(d))),
            );
        }
    }
    processes.sort_unstable();
    AppAudio {
        processes,
        mic: pick_mic(&open, hal::default_input_device()),
        records,
    }
}

/// Captures one call: the app's output, the microphone it uses and,
/// optionally, its window.
pub struct CallCapture {
    app: &'static CallApp,
    sink: BlockSink,
    tap: audio::ProcessTap,
    mic: Option<audio::MicCapture>,
    /// The microphone the call app used last: kept while the app records
    /// nothing, e.g. between two devices.
    app_mic: Option<AudioObjectID>,
    /// The call app's microphone, if we could not open it, and when: the
    /// default one is recorded instead.
    bad_mic: Option<(AudioObjectID, Instant)>,
    want_mic: bool,
    video: Option<video::WindowVideo>,
    video_error: Option<String>,
}

impl CallCapture {
    pub fn start(
        app: &'static CallApp,
        want_mic: bool,
        want_video: bool,
        window: Option<u32>,
        sink: BlockSink,
    ) -> Result<Self, String> {
        support()?;
        let audio = app_audio(app);
        if audio.processes.is_empty() {
            return Err(format!("{} is not running.", app.name));
        }
        let tap = audio::ProcessTap::start(&audio.processes, sink.clone(), REMOTE)?;
        let mut bad_mic = None;
        let mic = if want_mic {
            let open = |d| audio::MicCapture::start(d, sink.clone(), MIC);
            let from_app = audio.mic.and_then(|d| match open(d) {
                Ok(m) => Some(Ok(m)),
                Err(e) => {
                    tracing::warn!("the call's microphone: {e}");
                    bad_mic = Some((d, Instant::now()));
                    None
                }
            });
            // Without one the call is recorded all the same (the app says so).
            // `maintain` keeps trying: a headset that is connecting refuses to
            // open for a moment.
            match from_app.or_else(|| hal::default_input_device().map(open)) {
                Some(Ok(m)) => Some(m),
                Some(Err(e)) => {
                    tracing::warn!("no microphone for now: {e}");
                    None
                }
                None => {
                    tracing::warn!("no microphone for now: none is connected");
                    None
                }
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
            match video::WindowVideo::start(window) {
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
            app_mic: audio.mic,
            bad_mic,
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

    /// Follows the call app: new helper processes, sample rate changes, a
    /// different microphone, and the call's `window` (`None` = keep the last
    /// picture). Returns timeline events for what changed.
    pub fn maintain(&mut self, window: Option<u32>) -> Vec<serde_json::Value> {
        let mut events = Vec::new();
        let audio = app_audio(self.app);
        if !audio.processes.is_empty()
            && let Err(e) = self.tap.set_processes(&audio.processes)
        {
            tracing::warn!("call audio: {e}");
        }
        self.tap.refresh();
        if let Some(v) = &mut self.video {
            v.follow(window);
        }
        if !self.want_mic {
            return events;
        }
        if audio.records {
            self.app_mic = audio.mic;
        } else if self
            .app_mic
            .is_some_and(|d| hal::input_streams(d).is_empty())
        {
            self.app_mic = None; // unplugged
        }
        let default = hal::default_input_device();
        let from_app = self.app_mic.filter(|d| {
            self.bad_mic
                .is_none_or(|(bad, at)| bad != *d || at.elapsed() >= RETRY_MIC)
        });
        let Some(wanted) = from_app.or(default) else {
            return events;
        };
        let before = self.mic.as_ref().map(|m| m.device);
        if let Some(m) = &self.mic
            && m.device == wanted
        {
            m.refresh();
            return events;
        }
        // Stop the old device first: two IOProcs would double the mic.
        self.mic = None;
        let open = |d| audio::MicCapture::start(d, self.sink.clone(), MIC);
        let opened = open(wanted).or_else(|e| match default {
            Some(d) if from_app.is_some() => {
                tracing::warn!("the call's microphone: {e}");
                self.bad_mic = Some((wanted, Instant::now()));
                open(d)
            }
            _ => Err(e),
        });
        match opened {
            Ok(m) => {
                if before != Some(m.device) {
                    tracing::info!(device = %m.name, "microphone changed");
                    events.push(serde_json::json!({
                        "kind": "mic_device",
                        "t": chrono::Utc::now().timestamp_millis(),
                        "name": m.name,
                    }));
                }
                self.mic = Some(m);
            }
            Err(e) => tracing::warn!("microphone: {e}"),
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::pick_mic;

    #[test]
    fn the_microphone_of_the_call_is_recorded() {
        let (built_in, headset, loopback) = (89, 94, 49);
        let default = Some(built_in);
        // Nothing known: the caller takes the system's default.
        assert_eq!(pick_mic(&[], default), None);
        // Chosen in the call app, not the system's default.
        assert_eq!(pick_mic(&[(headset, false)], default), Some(headset));
        // The computer's sound is shared into the call.
        assert_eq!(
            pick_mic(&[(loopback, true), (headset, false)], default),
            Some(headset)
        );
        assert_eq!(pick_mic(&[(loopback, true)], default), None);
        // A noise remover the user made the system's microphone.
        assert_eq!(
            pick_mic(&[(headset, false), (60, true)], Some(60)),
            Some(60)
        );
    }
}
