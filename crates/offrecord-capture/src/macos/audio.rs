//! Audio capture with the Core Audio HAL: a process tap for the call app's
//! output (everyone else in the call) and an IOProc on the microphone.
//!
//! Both deliver timestamped mono [`Block`]s to the recorder's mixer, which
//! lines them up as left = microphone, right = call app.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectID,
    AudioObjectSetPropertyData, CATapDescription, CATapMuteBehavior,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
    kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyDescription, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp, AudioTimeStampFlags};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

use super::hal::{self, Asbd, check, global};
use crate::mixer::Block;
use crate::recorder::BlockSink;

/// Host time in nanoseconds (the clock of every IOProc timestamp).
pub fn host_now_ns() -> u64 {
    // SAFETY: plain C functions without preconditions.
    unsafe {
        objc2_core_audio::AudioConvertHostTimeToNanos(objc2_core_audio::AudioGetCurrentHostTime())
    }
}

/// What an IOProc needs. Boxed so its address stays fixed while Core Audio
/// holds it as client data.
struct IoContext {
    sink: BlockSink,
    channel: usize,
    /// Sample rate (f64 bits); updated when the device changes rate.
    rate: AtomicU64,
    /// Channels averaged into the mono signal.
    max_channels: usize,
}

impl IoContext {
    fn set_rate(&self, rate: f64) {
        self.rate.store(rate.to_bits(), Ordering::Relaxed);
    }
}

/// Averages up to `max_channels` float32 channels of `list` into mono.
///
/// # Safety
/// `list` must be an `AudioBufferList` delivered by Core Audio whose buffers
/// hold 32-bit float samples.
unsafe fn mono_from(list: &AudioBufferList, max_channels: usize) -> Vec<f32> {
    // SAFETY: an AudioBufferList is followed by `mNumberBuffers` buffers.
    let buffers: &[AudioBuffer] =
        unsafe { std::slice::from_raw_parts(list.mBuffers.as_ptr(), list.mNumberBuffers as usize) };
    let Some(first) = buffers.first() else {
        return Vec::new();
    };
    if first.mNumberChannels == 0 || first.mData.is_null() {
        return Vec::new();
    }
    let frames = first.mDataByteSize as usize / (4 * first.mNumberChannels as usize);
    let mut out = vec![0f32; frames];
    let mut used = 0usize;
    for b in buffers {
        if used >= max_channels || b.mData.is_null() || b.mNumberChannels == 0 {
            break;
        }
        let ch = b.mNumberChannels as usize;
        // SAFETY: Core Audio guarantees `mData` holds `mDataByteSize` bytes
        // of (here) 32-bit floats, suitably aligned.
        let data: &[f32] = unsafe {
            std::slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4)
        };
        let n = frames.min(data.len() / ch);
        for c in 0..ch {
            if used >= max_channels {
                break;
            }
            for (f, o) in out.iter_mut().enumerate().take(n) {
                *o += data[f * ch + c];
            }
            used += 1;
        }
    }
    if used > 1 {
        let scale = 1.0 / used as f32;
        out.iter_mut().for_each(|s| *s *= scale);
    }
    out
}

/// The IOProc for both the tap and the microphone.
unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    client: *mut c_void,
) -> i32 {
    // Never unwind into Core Audio.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `client` is the `IoContext` registered with this IOProc; it
        // outlives the IOProc (destroyed only after `AudioDeviceStop`).
        let ctx = unsafe { &*client.cast::<IoContext>() };
        // SAFETY: Core Audio passes valid buffer lists and time stamps for
        // the duration of the call.
        let (input, time) = unsafe { (input.as_ref(), input_time.as_ref()) };
        // Our IOProcs never play anything: make sure any output is silent.
        // SAFETY: same buffer list layout as above; we only write within
        // each buffer's `mDataByteSize`.
        unsafe {
            let out = output.as_ref();
            let bufs =
                std::slice::from_raw_parts(out.mBuffers.as_ptr(), out.mNumberBuffers as usize);
            for b in bufs {
                if !b.mData.is_null() {
                    std::ptr::write_bytes(b.mData.cast::<u8>(), 0, b.mDataByteSize as usize);
                }
            }
        }
        let host_ns = if time.mFlags.contains(AudioTimeStampFlags::HostTimeValid) {
            // SAFETY: plain C conversion function.
            unsafe { objc2_core_audio::AudioConvertHostTimeToNanos(time.mHostTime) }
        } else {
            host_now_ns()
        };
        // SAFETY: both IOProcs are only registered for float32 formats.
        let samples = unsafe { mono_from(input, ctx.max_channels) };
        if !samples.is_empty() {
            ctx.sink.send(
                ctx.channel,
                Block {
                    host_ns,
                    rate: f64::from_bits(ctx.rate.load(Ordering::Relaxed)),
                    samples,
                },
            );
        }
    }));
    0
}

/// An IOProc registered on a device; stopped and removed on drop.
struct IoProc {
    device: AudioObjectID,
    id: AudioDeviceIOProcID,
    ctx: Box<IoContext>,
}

impl IoProc {
    fn start(device: AudioObjectID, ctx: IoContext, what: &str) -> Result<Self, String> {
        let ctx = Box::new(ctx);
        let mut id: AudioDeviceIOProcID = None;
        let client = (&*ctx as *const IoContext).cast_mut().cast::<c_void>();
        // SAFETY: `io_proc` matches `AudioDeviceIOProc`; `client` points to a
        // boxed context that lives as long as the IOProc (see `Drop`).
        let status = unsafe {
            AudioDeviceCreateIOProcID(device, Some(io_proc), client, NonNull::from(&mut id))
        };
        check(status, &format!("{what}: registering"))?;
        // SAFETY: `id` was just created for `device`.
        let status = unsafe { AudioDeviceStart(device, id) };
        if let Err(e) = check(status, &format!("{what}: starting")) {
            // SAFETY: undo the registration above.
            unsafe { AudioDeviceDestroyIOProcID(device, id) };
            return Err(e);
        }
        Ok(Self { device, id, ctx })
    }
}

impl Drop for IoProc {
    fn drop(&mut self) {
        // SAFETY: `AudioDeviceStop` returns once the IOProc is no longer
        // running, so the context can be freed after it is destroyed.
        unsafe {
            AudioDeviceStop(self.device, self.id);
            AudioDeviceDestroyIOProcID(self.device, self.id);
        }
    }
}

fn ns_string(s: &std::ffi::CStr) -> Retained<NSString> {
    NSString::from_str(s.to_str().unwrap_or_default())
}

fn tap_description(processes: &[AudioObjectID], uuid: &NSUUID) -> Retained<CATapDescription> {
    let numbers: Vec<Retained<NSNumber>> = processes
        .iter()
        .map(|&p| NSNumber::numberWithUnsignedInt(p))
        .collect();
    let list = NSArray::from_retained_slice(&numbers);
    // SAFETY: documented initializer taking an NSArray<NSNumber> of process
    // object ids; the setters take plain values.
    unsafe {
        let desc = CATapDescription::initStereoMixdownOfProcesses(CATapDescription::alloc(), &list);
        desc.setName(&NSString::from_str("Offrecord call audio"));
        desc.setUUID(uuid);
        // Private: invisible to other apps. Unmuted: the user still hears the call.
        desc.setPrivate(true);
        desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
        desc
    }
}

/// Records what a set of processes plays (the call app's output), through a
/// private aggregate device built around a Core Audio process tap
/// (macOS 14.2+). Needs the System Audio Recording permission.
pub struct ProcessTap {
    tap: AudioObjectID,
    aggregate: AudioObjectID,
    uuid: String,
    io: Option<IoProc>,
    processes: Vec<AudioObjectID>,
}

impl ProcessTap {
    pub fn start(
        processes: &[AudioObjectID],
        sink: BlockSink,
        channel: usize,
    ) -> Result<Self, String> {
        let uuid = NSUUID::new();
        let desc = tap_description(processes, &uuid);
        let mut tap: AudioObjectID = 0;
        // SAFETY: `desc` is a valid tap description; `tap` receives the id.
        let status = unsafe { AudioHardwareCreateProcessTap(Some(&desc), &mut tap) };
        check(status, "creating the call audio tap")?;
        let mut this = Self {
            tap,
            aggregate: 0,
            uuid: uuid.UUIDString().to_string(),
            io: None,
            processes: processes.to_vec(),
        };

        let format = hal::get::<Asbd>(tap, global(kAudioTapPropertyFormat))
            .map(|a| a.0)
            .ok_or("reading the call audio format failed")?;
        if !hal::is_float32(&format) {
            return Err("the call audio has an unsupported format".into());
        }

        // A private aggregate device with only the tap in it: no hardware
        // device is opened, so Bluetooth headsets are not switched into
        // call mode by us.
        let tap_entry = NSDictionary::<NSString, AnyObject>::from_slices(
            &[
                &*ns_string(kAudioSubTapUIDKey),
                &*ns_string(kAudioSubTapDriftCompensationKey),
            ],
            &[
                &*NSString::from_str(&this.uuid),
                &*NSNumber::numberWithBool(true),
            ],
        );
        let taps = NSArray::from_retained_slice(&[tap_entry]);
        let aggregate_uid = NSUUID::new().UUIDString();
        let keys = [
            ns_string(kAudioAggregateDeviceNameKey),
            ns_string(kAudioAggregateDeviceUIDKey),
            ns_string(kAudioAggregateDeviceIsPrivateKey),
            ns_string(kAudioAggregateDeviceIsStackedKey),
            ns_string(kAudioAggregateDeviceTapAutoStartKey),
            ns_string(kAudioAggregateDeviceTapListKey),
        ];
        let name = NSString::from_str("Offrecord call audio");
        let yes = NSNumber::numberWithBool(true);
        let no = NSNumber::numberWithBool(false);
        let values: [&AnyObject; 6] = [&name, &aggregate_uid, &yes, &no, &yes, &taps];
        let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        let dict = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &values);
        // SAFETY: NSDictionary is toll-free bridged to CFDictionary.
        let cf: &CFDictionary = unsafe { &*Retained::as_ptr(&dict).cast::<CFDictionary>() };
        let mut aggregate: AudioObjectID = 0;
        // SAFETY: valid description dictionary; `aggregate` receives the id.
        let status =
            unsafe { AudioHardwareCreateAggregateDevice(cf, NonNull::from(&mut aggregate)) };
        check(status, "creating the call audio device")?;
        this.aggregate = aggregate;

        let ctx = IoContext {
            sink,
            channel,
            rate: AtomicU64::new(format.mSampleRate.to_bits()),
            max_channels: 2,
        };
        this.io = Some(IoProc::start(aggregate, ctx, "call audio")?);
        Ok(this)
    }

    /// Updates the tapped processes (call apps start helper processes).
    pub fn set_processes(&mut self, processes: &[AudioObjectID]) -> Result<(), String> {
        if processes == self.processes {
            return Ok(());
        }
        let uuid = NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(&self.uuid))
            .ok_or("bad tap id")?;
        let desc = tap_description(processes, &uuid);
        let ptr: *const CATapDescription = Retained::as_ptr(&desc);
        // SAFETY: the property value is a `CATapDescription *`.
        let status = unsafe {
            AudioObjectSetPropertyData(
                self.tap,
                NonNull::from(&global(kAudioTapPropertyDescription)),
                0,
                std::ptr::null(),
                size_of::<*const CATapDescription>() as u32,
                NonNull::from(&ptr).cast::<c_void>(),
            )
        };
        check(status, "updating the call audio tap")?;
        self.processes = processes.to_vec();
        Ok(())
    }

    /// Picks up sample rate changes of the tapped output.
    pub fn refresh(&self) {
        if let (Some(io), Some(f)) = (
            &self.io,
            hal::get::<Asbd>(self.tap, global(kAudioTapPropertyFormat)),
        ) {
            io.ctx.set_rate(f.0.mSampleRate);
        }
    }
}

impl Drop for ProcessTap {
    fn drop(&mut self) {
        self.io = None;
        // SAFETY: ids created in `start`; destroying unknown ids is harmless.
        unsafe {
            if self.aggregate != 0 {
                AudioHardwareDestroyAggregateDevice(self.aggregate);
            }
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// Records a microphone (an input device) directly.
pub struct MicCapture {
    pub device: AudioObjectID,
    pub name: String,
    io: IoProc,
}

impl MicCapture {
    pub fn start(device: AudioObjectID, sink: BlockSink, channel: usize) -> Result<Self, String> {
        let stream = *hal::input_streams(device)
            .first()
            .ok_or("the microphone has no input")?;
        let format = hal::stream_format(stream).ok_or("reading the microphone format failed")?;
        if !hal::is_float32(&format) {
            return Err("the microphone has an unsupported format".into());
        }
        let rate = hal::nominal_sample_rate(device).unwrap_or(format.mSampleRate);
        let ctx = IoContext {
            sink,
            channel,
            rate: AtomicU64::new(rate.to_bits()),
            // Mono mics and stereo pairs are averaged; extra channels of
            // multichannel interfaces are ignored.
            max_channels: 2,
        };
        let io = IoProc::start(device, ctx, "microphone")?;
        Ok(Self {
            device,
            name: hal::device_name(device).unwrap_or_else(|| "Microphone".into()),
            io,
        })
    }

    pub fn refresh(&self) {
        if let Some(rate) = hal::nominal_sample_rate(self.device) {
            self.io.ctx.set_rate(rate);
        }
    }
}
