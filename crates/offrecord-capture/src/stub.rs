//! Other platforms: nothing is detected and recording reports why.

use crate::apps::CallApp;
use crate::recorder::BlockSink;
use crate::window::AppWindow;
use crate::{AudioProcess, Permission, PermissionKind};

const UNSUPPORTED: &str = "Recording calls from desktop apps is only available on macOS for now.";

pub fn support() -> Result<(), String> {
    Err(UNSUPPORTED.into())
}

pub fn audio_processes() -> Vec<AudioProcess> {
    Vec::new()
}

pub fn app_windows(_app: &CallApp) -> Vec<AppWindow> {
    Vec::new()
}

pub fn host_now_ns() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

pub fn permission(_kind: PermissionKind) -> Permission {
    Permission::Unsupported
}

pub fn request_permission(_kind: PermissionKind, done: Box<dyn FnOnce(Permission) + Send>) {
    done(Permission::Unsupported)
}

pub fn app_icon_png(_bundle_id: &str) -> Option<Vec<u8>> {
    None
}

pub fn frontmost_pid() -> Option<i32> {
    None
}

pub fn activate(_pid: i32) {}

pub fn style_floating_window(
    _window: &impl raw_window_handle::HasWindowHandle,
    _corner_radius: f64,
) {
}

pub struct CallCapture;

impl CallCapture {
    pub fn start(
        _app: &'static CallApp,
        _want_mic: bool,
        _want_video: bool,
        _window: Option<u32>,
        _sink: BlockSink,
    ) -> Result<Self, String> {
        Err(UNSUPPORTED.into())
    }

    pub fn video(&self) -> Option<(u32, u32, u32, crate::recorder::FrameSlot)> {
        None
    }

    pub fn video_error(&self) -> Option<String> {
        None
    }

    pub fn drop_video(&mut self) {}

    pub fn mic_name(&self) -> Option<String> {
        None
    }

    pub fn maintain(&mut self, _window: Option<u32>) -> Vec<serde_json::Value> {
        Vec::new()
    }
}
