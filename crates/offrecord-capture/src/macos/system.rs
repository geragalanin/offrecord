//! Privacy permissions and small AppKit helpers (app icons, focus, the
//! floating prompt window).

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSBitmapImageFileType, NSBitmapImageRep, NSColor,
    NSRunningApplication, NSView, NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::{CFDictionary, CFString};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

use crate::{Permission, PermissionKind};

// ---------- permissions ----------

fn microphone() -> Permission {
    // SAFETY: AVMediaTypeAudio is a framework constant.
    let Some(media) = (unsafe { AVMediaTypeAudio }) else {
        return Permission::Unknown;
    };
    // SAFETY: valid media type (audio), as documented.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) } {
        AVAuthorizationStatus::Authorized => Permission::Granted,
        AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => Permission::Denied,
        AVAuthorizationStatus::NotDetermined => Permission::NotDetermined,
        _ => Permission::Unknown,
    }
}

fn request_microphone(done: Box<dyn FnOnce(Permission) + Send>) {
    // SAFETY: framework constant.
    let Some(media) = (unsafe { AVMediaTypeAudio }) else {
        return done(Permission::Unknown);
    };
    let done = std::sync::Mutex::new(Some(done));
    let block = RcBlock::new(move |granted: objc2::runtime::Bool| {
        if let Some(f) = done.lock().ok().and_then(|mut d| d.take()) {
            f(if granted.as_bool() {
                Permission::Granted
            } else {
                Permission::Denied
            });
        }
    });
    // SAFETY: documented API; the block is copied by AVFoundation.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &block) };
}

type PreflightFn = unsafe extern "C" fn(*const CFString, *const CFDictionary) -> i32;
type RequestFn = unsafe extern "C" fn(
    *const CFString,
    *const CFDictionary,
    &block2::DynBlock<dyn Fn(objc2::runtime::Bool)>,
);

/// Private TCC entry points. There is no public API to check or request the
/// System Audio Recording permission that Core Audio taps need; these are the
/// functions the system uses itself. If they ever disappear, the status reads
/// as unknown and macOS still asks when the first call is recorded.
struct Tcc {
    preflight: PreflightFn,
    request: RequestFn,
}

fn tcc() -> Option<&'static Tcc> {
    static TCC: OnceLock<Option<Tcc>> = OnceLock::new();
    TCC.get_or_init(|| {
        const PATH: &CStr = c"/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC";
        // SAFETY: dlopen/dlsym with valid C strings; the handle is never
        // closed, so the function pointers stay valid.
        unsafe {
            let handle = libc::dlopen(PATH.as_ptr(), libc::RTLD_NOW);
            if handle.is_null() {
                return None;
            }
            let preflight = libc::dlsym(handle, c"TCCAccessPreflight".as_ptr());
            let request = libc::dlsym(handle, c"TCCAccessRequest".as_ptr());
            if preflight.is_null() || request.is_null() {
                return None;
            }
            Some(Tcc {
                preflight: std::mem::transmute::<*mut c_void, PreflightFn>(preflight),
                request: std::mem::transmute::<*mut c_void, RequestFn>(request),
            })
        }
    })
    .as_ref()
}

const AUDIO_CAPTURE: &str = "kTCCServiceAudioCapture";

fn system_audio() -> Permission {
    let Some(tcc) = tcc() else {
        return Permission::Unknown;
    };
    let service = CFString::from_str(AUDIO_CAPTURE);
    // SAFETY: TCCAccessPreflight(CFStringRef service, CFDictionaryRef options).
    match unsafe { (tcc.preflight)(&*service, std::ptr::null()) } {
        0 => Permission::Granted,
        1 => Permission::Denied,
        _ => Permission::NotDetermined,
    }
}

fn request_system_audio(done: Box<dyn FnOnce(Permission) + Send>) {
    let Some(tcc) = tcc() else {
        return done(Permission::Unknown);
    };
    let service = CFString::from_str(AUDIO_CAPTURE);
    let done = std::sync::Mutex::new(Some(done));
    let block = RcBlock::new(move |granted: objc2::runtime::Bool| {
        if let Some(f) = done.lock().ok().and_then(|mut d| d.take()) {
            f(if granted.as_bool() {
                Permission::Granted
            } else {
                Permission::Denied
            });
        }
    });
    // SAFETY: TCCAccessRequest(service, options, ^(BOOL granted)); the block
    // is copied by TCC.
    unsafe { (tcc.request)(&*service, std::ptr::null(), &block) };
}

pub fn permission(kind: PermissionKind) -> Permission {
    match kind {
        PermissionKind::Microphone => microphone(),
        PermissionKind::SystemAudio => system_audio(),
        PermissionKind::ScreenRecording => {
            // Preflight cannot tell "denied" from "not asked yet".
            if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
                Permission::Granted
            } else {
                Permission::NotDetermined
            }
        }
    }
}

pub fn request_permission(kind: PermissionKind, done: Box<dyn FnOnce(Permission) + Send>) {
    match kind {
        PermissionKind::Microphone => request_microphone(done),
        PermissionKind::SystemAudio => request_system_audio(done),
        PermissionKind::ScreenRecording => {
            let granted = objc2_core_graphics::CGRequestScreenCaptureAccess();
            done(if granted {
                Permission::Granted
            } else {
                Permission::Denied
            });
        }
    }
}

// ---------- apps ----------

/// The app's icon as a 128×128 PNG, if it is installed.
pub fn app_icon_png(bundle_id: &str) -> Option<Vec<u8>> {
    let ws = NSWorkspace::sharedWorkspace();
    let url = ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
    let path = url.path()?;
    let image = ws.iconForFile(&path);
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(128.0, 128.0));
    // SAFETY: `rect` is a valid pointer; no context or hints.
    let cg = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
    let props = NSDictionary::new();
    // SAFETY: empty properties dictionary of the expected type.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

/// Pid of the app the user is working in.
pub fn frontmost_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|a| a.processIdentifier())
}

/// Gives the focus back to an app (after a click in our prompt).
pub fn activate(pid: i32) {
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

/// Makes a borderless window a floating panel: rounded corners, no shadow,
/// visible over full-screen apps and on every Space. Main thread only.
pub fn style_floating_window(window: &impl raw_window_handle::HasWindowHandle, corner_radius: f64) {
    let Some(_mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let raw_window_handle::RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // SAFETY: `HasWindowHandle` guarantees the NSView is alive while the
    // handle is borrowed, and we are on the main thread.
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else {
        return;
    };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setHidesOnDeactivate(false);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    if let Some(content) = window.contentView() {
        content.setWantsLayer(true);
        if let Some(layer) = content.layer() {
            layer.setCornerRadius(corner_radius);
            layer.setMasksToBounds(true);
        }
    }
}

/// See [`crate::steady_status_item`].
pub fn steady_status_item(item: &objc2_app_kit::NSStatusItem) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(button) = item.button(mtm) else {
        return;
    };
    let size = objc2_app_kit::NSFont::menuBarFontOfSize(0.0).pointSize();
    // Weight 0.0 is NSFontWeightRegular.
    let font = objc2_app_kit::NSFont::monospacedDigitSystemFontOfSize_weight(size, 0.0);
    button.setFont(Some(&font));
}
