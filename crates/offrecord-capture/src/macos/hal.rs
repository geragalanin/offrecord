//! Small safe wrappers over the Core Audio HAL property API.
//!
//! Every function here reads or writes plain-old-data properties whose type
//! is fixed by Apple's documentation for that selector; the unsafe blocks
//! pass correctly sized buffers and check the returned status.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{NonNull, null};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreams,
    kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeVirtual,
    kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyProcessObjectList,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeInput, kAudioObjectSystemObject, kAudioProcessPropertyBundleID,
    kAudioProcessPropertyDevices, kAudioProcessPropertyIsRunningInput,
    kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID,
    kAudioStreamPropertyVirtualFormat,
};
use objc2_core_audio_types::AudioStreamBasicDescription;
use objc2_core_foundation::{CFRetained, CFString};

use crate::AudioProcess;

pub type OsStatus = i32;

pub const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

pub fn address(
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

pub fn global(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    address(selector, kAudioObjectPropertyScopeGlobal)
}

pub fn check(status: OsStatus, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        // Many Core Audio errors are four-character codes.
        let bytes = status.to_be_bytes();
        let code = if bytes.iter().all(|b| b.is_ascii_graphic()) {
            format!("'{}'", String::from_utf8_lossy(&bytes))
        } else {
            status.to_string()
        };
        Err(format!("{what} failed ({code})"))
    }
}

/// Reads a fixed-size property.
///
/// `T` must be the plain-old-data type Core Audio documents for the selector
/// (an integer, a float, an `AudioStreamBasicDescription`...).
pub fn get<T: Copy + Default>(obj: AudioObjectID, addr: AudioObjectPropertyAddress) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` is a valid, writable buffer of `size` bytes and Core
    // Audio writes at most `size` bytes into it.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    (status == 0 && size as usize == size_of::<T>()).then_some(value)
}

/// Reads a property that is an array of `T`.
pub fn get_vec<T: Copy + Default>(obj: AudioObjectID, addr: AudioObjectPropertyAddress) -> Vec<T> {
    let mut size = 0u32;
    // SAFETY: only writes the property's byte size into `size`.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let mut out = vec![T::default(); size as usize / size_of::<T>()];
    let mut size = (out.len() * size_of::<T>()) as u32;
    if out.is_empty() {
        return out;
    }
    // SAFETY: `out` has room for `size` bytes; Core Audio reports how many it
    // wrote, and we truncate to that.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(out.as_mut_ptr()).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    out.truncate(size as usize / size_of::<T>());
    out
}

/// Reads a `CFStringRef` property (returned retained, released here).
pub fn get_string(obj: AudioObjectID, addr: AudioObjectPropertyAddress) -> Option<String> {
    let mut value: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: the property is a CFStringRef; `value` is a pointer-sized buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    if status != 0 {
        return None;
    }
    let ptr = NonNull::new(value.cast_mut())?;
    // SAFETY: Core Audio returns CF objects with +1 retain count ("the caller
    // is responsible for releasing"); `CFRetained` takes over that reference.
    let s = unsafe { CFRetained::from_raw(ptr) };
    Some(s.to_string())
}

/// Every process that has talked to Core Audio (macOS 14+).
pub fn processes() -> Vec<(AudioObjectID, AudioProcess)> {
    get_vec::<AudioObjectID>(SYSTEM, global(kAudioHardwarePropertyProcessObjectList))
        .into_iter()
        .map(|id| {
            let flag = |sel| get::<u32>(id, global(sel)).unwrap_or(0) != 0;
            (
                id,
                AudioProcess {
                    pid: get::<i32>(id, global(kAudioProcessPropertyPID)).unwrap_or(-1),
                    bundle_id: get_string(id, global(kAudioProcessPropertyBundleID))
                        .unwrap_or_default(),
                    input: flag(kAudioProcessPropertyIsRunningInput),
                    output: flag(kAudioProcessPropertyIsRunningOutput),
                },
            )
        })
        .collect()
}

/// Devices a process is recording from. The scope picks the input or the
/// output devices; with the global one the list is always empty.
pub fn process_input_devices(process: AudioObjectID) -> Vec<AudioObjectID> {
    get_vec(
        process,
        address(kAudioProcessPropertyDevices, kAudioObjectPropertyScopeInput),
    )
}

/// A device made by software (a noise remover, a call app's loopback), not a
/// real microphone.
pub fn is_virtual(device: AudioObjectID) -> bool {
    get::<u32>(device, global(kAudioDevicePropertyTransportType))
        == Some(kAudioDeviceTransportTypeVirtual)
}

pub fn default_input_device() -> Option<AudioObjectID> {
    get::<AudioObjectID>(SYSTEM, global(kAudioHardwarePropertyDefaultInputDevice))
        .filter(|&d| d != 0)
}

pub fn input_streams(device: AudioObjectID) -> Vec<AudioObjectID> {
    get_vec(
        device,
        address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput),
    )
}

pub fn device_name(device: AudioObjectID) -> Option<String> {
    get_string(device, global(kAudioObjectPropertyName))
}

pub fn nominal_sample_rate(device: AudioObjectID) -> Option<f64> {
    get::<f64>(device, global(kAudioDevicePropertyNominalSampleRate)).filter(|r| *r > 0.0)
}

/// Format the HAL delivers to IOProcs for a stream.
pub fn stream_format(stream: AudioObjectID) -> Option<AudioStreamBasicDescription> {
    get::<Asbd>(stream, global(kAudioStreamPropertyVirtualFormat)).map(|a| a.0)
}

/// `AudioStreamBasicDescription` with a `Default` impl for [`get`].
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Asbd(pub AudioStreamBasicDescription);

impl Default for Asbd {
    fn default() -> Self {
        Self(AudioStreamBasicDescription {
            mSampleRate: 0.0,
            mFormatID: 0,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 0,
            mBitsPerChannel: 0,
            mReserved: 0,
        })
    }
}

/// Whether IOProcs get 32-bit float samples in this format.
pub fn is_float32(f: &AudioStreamBasicDescription) -> bool {
    f.mFormatID == objc2_core_audio_types::kAudioFormatLinearPCM
        && f.mFormatFlags & objc2_core_audio_types::kAudioFormatFlagIsFloat != 0
        && f.mBitsPerChannel == 32
}
