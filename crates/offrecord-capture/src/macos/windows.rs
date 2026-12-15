//! The windows a call app has open, for [`crate::window::CallWindow`].

use std::collections::HashMap;

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowNumber,
    kCGWindowOwnerPID,
};

use crate::apps::CallApp;
use crate::window::AppWindow;

type Info = CFDictionary<CFString, CFType>;

/// The level of floating panels. Ordinary windows are at 0; Zoom raises its
/// meeting to 1 with **Meeting → Keep on top**.
const FLOATING: i64 = 3;

fn list(option: CGWindowListOption) -> Vec<CFRetained<Info>> {
    let Some(array) = CGWindowListCopyWindowInfo(option, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: documented to be an array of dictionaries with string keys.
    let array = unsafe { array.cast_unchecked::<Info>() };
    array.iter().collect()
}

fn number(info: &Info, key: &CFString) -> Option<i64> {
    info.get(key)?.downcast_ref::<CFNumber>()?.as_i64()
}

fn size(info: &Info) -> Option<(f64, f64)> {
    // SAFETY: framework constant.
    let bounds = info.get(unsafe { kCGWindowBounds })?;
    let bounds = bounds.downcast_ref::<CFDictionary>()?;
    let mut rect = CGRect::default();
    // SAFETY: a rectangle's dictionary as Core Graphics writes it, and a
    // valid pointer.
    unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) }
        .then_some((rect.size.width, rect.size.height))
}

/// `app`'s windows: the ones on screen from front to back, then the rest
/// (minimized, hidden, on other desktops). Needs no permission, except that
/// without Screen Recording no window has a title.
pub fn app_windows(app: &CallApp) -> Vec<AppWindow> {
    // Called every second from a thread that never ends and has no pool of
    // its own for what AppKit autoreleases.
    autoreleasepool(|_| list_windows(app))
}

fn list_windows(app: &CallApp) -> Vec<AppWindow> {
    let mut ours: HashMap<i32, bool> = HashMap::new();
    let mut out: Vec<AppWindow> = Vec::new();
    // Only the on-screen list is documented to be in front-to-back order.
    for (option, on_screen) in [
        (CGWindowListOption::OptionOnScreenOnly, true),
        (CGWindowListOption::OptionAll, false),
    ] {
        for info in list(option) {
            // SAFETY: framework constants.
            let (pid, id, layer, name) = unsafe {
                (
                    kCGWindowOwnerPID,
                    kCGWindowNumber,
                    kCGWindowLayer,
                    kCGWindowName,
                )
            };
            let Some(pid) = number(&info, pid).map(|p| p as i32) else {
                continue;
            };
            let ours = *ours.entry(pid).or_insert_with(|| {
                NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                    .and_then(|a| a.bundleIdentifier())
                    .is_some_and(|b| app.matches(&b.to_string()))
            });
            let Some(id) = number(&info, id).map(|n| n as u32).filter(|_| ours) else {
                continue;
            };
            if out.iter().any(|w| w.id == id) {
                continue;
            }
            let (width, height) = size(&info).unwrap_or_default();
            out.push(AppWindow {
                id,
                normal: number(&info, layer).is_some_and(|l| (0..FLOATING).contains(&l)),
                on_screen,
                titled: info
                    .get(name)
                    .and_then(|n| n.downcast_ref::<CFString>().map(|s| s.length() > 0))
                    .unwrap_or(false),
                width,
                height,
            });
        }
    }
    out
}
