//! Video of the call window with ScreenCaptureKit (needs the Screen
//! Recording permission). Only that one window is captured, never the rest
//! of the screen. Frames are copied as NV12 into a [`FrameSlot`]; the
//! recorder repeats the latest one at a constant frame rate.

use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CGRect;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType, SCWindow,
};

use crate::recorder::FrameSlot;

pub const FPS: u32 = 15;
/// Frames fit in this box (keeping the window's aspect ratio).
const MAX_WIDTH: f64 = 1280.0;
const MAX_HEIGHT: f64 = 720.0;
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Ivars {
    frames: FrameSlot,
    width: usize,
    height: usize,
    stopped: Arc<AtomicBool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; we add no `dealloc`.
    #[unsafe(super(NSObject))]
    #[name = "OffrecordWindowFrames"]
    #[ivars = Ivars]
    struct FrameOutput;

    unsafe impl NSObjectProtocol for FrameOutput {}

    // SAFETY: signatures match the protocol's (checked by objc2).
    unsafe impl SCStreamOutput for FrameOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind == SCStreamOutputType::Screen {
                self.copy_frame(sample);
            }
        }
    }

    // SAFETY: as above.
    unsafe impl SCStreamDelegate for FrameOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, _error: &NSError) {
            // The window closed or capture was revoked.
            self.ivars().stopped.store(true, Ordering::SeqCst);
        }
    }
);

impl FrameOutput {
    fn new(ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ivars);
        // SAFETY: plain NSObject init on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }

    /// Copies an NV12 frame into a tightly packed buffer.
    fn copy_frame(&self, sample: &CMSampleBuffer) {
        let iv = self.ivars();
        // SAFETY: `sample` is a valid sample buffer handed to us by SCK.
        // Idle frames carry no image buffer.
        let Some(image) = (unsafe { sample.image_buffer() }) else {
            return;
        };
        let pb: &CVPixelBuffer = &image;
        if CVPixelBufferGetPixelFormatType(pb) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            || CVPixelBufferGetPlaneCount(pb) != 2
            || CVPixelBufferGetWidth(pb) != iv.width
            || CVPixelBufferGetHeight(pb) != iv.height
        {
            return;
        }
        // SAFETY: locking for reading; unlocked below on every path.
        if unsafe { CVPixelBufferLockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly) } != 0 {
            return;
        }
        let (w, h) = (iv.width, iv.height);
        let mut out = Vec::with_capacity(w * h * 3 / 2);
        let mut complete = true;
        for (plane, rows) in [(0usize, h), (1, h / 2)] {
            let base = CVPixelBufferGetBaseAddressOfPlane(pb, plane).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(pb, plane);
            if base.is_null() || stride < w {
                complete = false;
                break;
            }
            for r in 0..rows {
                // SAFETY: while locked, the plane holds `rows` rows of
                // `stride >= w` bytes starting at `base`.
                let row = unsafe { slice::from_raw_parts(base.add(r * stride), w) };
                out.extend_from_slice(row);
            }
        }
        // SAFETY: matches the lock above.
        unsafe { CVPixelBufferUnlockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly) };
        if complete {
            iv.frames.put(out);
        }
    }
}

/// Snapshot of capturable windows. Immutable, so it may move between threads.
struct Content(Retained<SCShareableContent>);
// SAFETY: SCShareableContent is an immutable snapshot object.
unsafe impl Send for Content {}

fn error_text(error: *mut NSError) -> String {
    // SAFETY: SCK passes either null or a valid NSError.
    unsafe { error.as_ref() }
        .map(|e| e.localizedDescription().to_string())
        .unwrap_or_else(|| "unknown error".into())
}

fn shareable_content() -> Result<Content, String> {
    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: a non-null content pointer is a valid object; we retain it.
            let r = match unsafe { Retained::retain(content) } {
                Some(c) => Ok(Content(c)),
                None => Err(error_text(error)),
            };
            let _ = tx.send(r);
        },
    );
    // SAFETY: documented API; SCK copies the block.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &block,
        );
    }
    rx.recv_timeout(TIMEOUT)
        .map_err(|_| "the window list did not arrive".to_string())?
}

/// The window with this number, also when it is minimized or on another
/// desktop; `None` when it is gone.
fn find_window(id: u32) -> Result<Option<Retained<SCWindow>>, String> {
    let content = shareable_content()?;
    // SAFETY: plain getters on SCK objects.
    let windows = unsafe { content.0.windows() };
    Ok(windows
        .iter()
        // SAFETY: getter.
        .find(|w| unsafe { w.windowID() } == id))
}

/// Even frame size fitting the window into 1280×720.
fn output_size(frame: CGRect) -> (u32, u32) {
    let (w, h) = (frame.size.width.max(1.0), frame.size.height.max(1.0));
    let scale = (MAX_WIDTH / w).min(MAX_HEIGHT / h).min(2.0);
    let even = |x: f64| (((x * scale) / 2.0).round() as u32 * 2).max(2);
    (even(w), even(h))
}

/// A running capture of one window; stopped on drop.
struct Stream {
    stream: Retained<SCStream>,
    window: u32,
    _output: Retained<FrameOutput>,
    _queue: DispatchRetained<DispatchQueue>,
    stopped: Arc<AtomicBool>,
}

impl Stream {
    fn start(
        window: &SCWindow,
        width: u32,
        height: u32,
        frames: FrameSlot,
    ) -> Result<Self, String> {
        let stopped = Arc::new(AtomicBool::new(false));
        let output = FrameOutput::new(Ivars {
            frames,
            width: width as usize,
            height: height as usize,
            stopped: stopped.clone(),
        });
        // SAFETY: documented initializers and setters with valid values;
        // the feature requires macOS 14.2, where all of them exist.
        let stream = unsafe {
            let filter =
                SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), window);
            let config = SCStreamConfiguration::new();
            config.setWidth(width as usize);
            config.setHeight(height as usize);
            config.setMinimumFrameInterval(CMTime::new(1, FPS as i32));
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            config.setShowsCursor(false);
            config.setQueueDepth(5);
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
            config.setIgnoreShadowsSingleWindow(true);
            config.setCapturesAudio(false);
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(ProtocolObject::from_ref(&*output)),
            )
        };
        let queue = DispatchQueue::new("app.offrecord.window-video", None);
        // SAFETY: `output` implements SCStreamOutput and outlives the stream
        // (kept in `Self`); frames arrive on our serial queue.
        unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
        }
        .map_err(|e| e.localizedDescription().to_string())?;
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = tx.send(if error.is_null() {
                Ok(())
            } else {
                Err(error_text(error))
            });
        });
        // SAFETY: documented API; SCK copies the block.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        rx.recv_timeout(TIMEOUT)
            .map_err(|_| "the window capture did not start".to_string())??;
        Ok(Self {
            stream,
            // SAFETY: getter.
            window: unsafe { window.windowID() },
            _output: output,
            _queue: queue,
            stopped,
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::channel::<()>();
        let done = RcBlock::new(move |_: *mut NSError| {
            let _ = tx.send(());
        });
        // SAFETY: documented API; waiting briefly so no frame arrives after
        // the output object is released.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}

/// Video of a call app's window at a fixed frame size.
pub struct WindowVideo {
    pub width: u32,
    pub height: u32,
    pub frames: FrameSlot,
    stream: Option<Stream>,
}

// SAFETY: SCStream may be stopped from any thread, the frame output object
// only touches `Sync` ivars, and the dispatch queue is thread-safe.
unsafe impl Send for WindowVideo {}

impl WindowVideo {
    /// Films the window with this number. With `None` (the call's window has
    /// not been on screen yet), or when it has just been replaced by another
    /// one, frames are black until [`Self::follow`] gets one. Fails when the
    /// window is there and can't be filmed: trying again would give a black
    /// video that nobody is told about.
    pub fn start(window: Option<u32>) -> Result<Self, String> {
        let window = window.map(find_window).transpose()?.flatten();
        let (width, height) = window.as_ref().map_or(
            (MAX_WIDTH as u32, MAX_HEIGHT as u32),
            // SAFETY: getter.
            |w| output_size(unsafe { w.frame() }),
        );
        let frames = FrameSlot::new(width, height);
        let stream = window
            .map(|w| Stream::start(&w, width, height, frames.clone()))
            .transpose()?;
        Ok(Self {
            width,
            height,
            frames,
            stream,
        })
    }

    /// Moves to this window if it is another one, and picks it up again if
    /// its capture stopped. The frame size stays the same; other aspect
    /// ratios are letterboxed. `None` changes nothing: the last picture stays.
    pub fn follow(&mut self, window: Option<u32>) {
        let Some(id) = window else {
            return;
        };
        let running = self
            .stream
            .as_ref()
            .is_some_and(|s| s.window == id && !s.stopped.load(Ordering::SeqCst));
        if running {
            return;
        }
        self.stream = None;
        let found = find_window(id).and_then(|w| w.ok_or("the window is gone".into()));
        match found.and_then(|w| Stream::start(&w, self.width, self.height, self.frames.clone())) {
            Ok(s) => {
                tracing::info!(window = id, "window video restarted");
                self.stream = Some(s);
            }
            Err(e) => tracing::debug!("window video: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;

    #[test]
    fn frame_sizes_fit_720p_and_are_even() {
        let rect = |w, h| CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h));
        assert_eq!(output_size(rect(1440.0, 900.0)), (1152, 720));
        assert_eq!(output_size(rect(1920.0, 1080.0)), (1280, 720));
        assert_eq!(output_size(rect(401.0, 301.0)), (802, 602));
        let (w, h) = output_size(rect(1001.0, 2000.0));
        assert!(w % 2 == 0 && h == 720);
    }
}
