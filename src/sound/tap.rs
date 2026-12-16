//! What a Mac plays: a tap on every program's sound (Core Audio, macOS 14.2 and later), read through a
//! private device made of that tap alone. The output isn't part of it, as a headset's would bring its
//! microphone along; so it goes on by itself when the output changes. macOS asks the person the first
//! time, with the words in Info.plist; when they say no, what comes is silence, not an error.
use super::TICK;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};
use std::ffi::{CStr, c_void};
use std::ptr::{NonNull, null, null_mut};
use std::sync::Mutex;
use std::time::Duration;

/// These two came with macOS 14.2: linked like the others, xtermium wouldn't start on an older one.
type CreateTap = unsafe extern "C-unwind" fn(*mut AnyObject, *mut AudioObjectID) -> i32;
type DestroyTap = unsafe extern "C-unwind" fn(AudioObjectID) -> i32;

/// The most samples kept for `read`: a second's worth and more. Beyond it they're dropped.
const ROOM: usize = 1 << 17;

pub struct Capture {
    destroy: DestroyTap,
    tap: AudioObjectID,
    device: AudioObjectID,
    proc: AudioDeviceIOProcID,
    /// What the system's audio thread has brought since the last `read`. Boxed: it's given where it is.
    brought: Box<Mutex<Vec<f32>>>,
    rate: f32,
}

/// Called on the system's audio thread with the latest sound: it may not wait, nor ask for memory.
unsafe extern "C-unwind" fn bring(_: AudioObjectID, _: NonNull<AudioTimeStamp>, input: NonNull<AudioBufferList>, _: NonNull<AudioTimeStamp>, _: NonNull<AudioBufferList>, _: NonNull<AudioTimeStamp>, to: *mut c_void) -> i32 {
    unsafe {
        let (to, input) = (&*(to as *const Mutex<Vec<f32>>), input.as_ref());
        let buffer = &input.mBuffers[0];
        if input.mNumberBuffers > 0 && !buffer.mData.is_null() {
            let channels = buffer.mNumberChannels.max(1) as usize;
            let all = std::slice::from_raw_parts(buffer.mData as *const f32, buffer.mDataByteSize as usize / size_of::<f32>());
            if let Ok(mut to) = to.try_lock() {
                let room = to.capacity() - to.len();
                to.extend(all.chunks_exact(channels).take(room).map(|frame| frame.iter().sum::<f32>() / channels as f32));
            }
        }
    }
    0
}

/// What an audio object says of itself.
unsafe fn property<T>(of: AudioObjectID, what: AudioObjectPropertySelector, mut value: T) -> Result<T, String> {
    let mut address = AudioObjectPropertyAddress { mSelector: what, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
    let mut size = size_of::<T>() as u32;
    let code = unsafe { AudioObjectGetPropertyData(of, NonNull::from(&mut address), 0, null(), NonNull::from(&mut size), NonNull::from(&mut value).cast()) };
    ok(code, "asking about the tap").map(|()| value)
}

fn ok(code: i32, doing: &str) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("Core Audio: {doing} failed ({code}).")) }
}

/// What Core Audio is to make: its names for things, and what each is.
fn described(all: &[(&CStr, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let names: Vec<_> = all.iter().map(|(name, _)| NSString::from_str(name.to_str().unwrap_or_default())).collect();
    let values: Vec<_> = all.iter().map(|(_, value)| *value).collect();
    NSDictionary::from_slices(&names.iter().map(|n| &**n).collect::<Vec<_>>(), &values)
}

impl Capture {
    pub fn open() -> Result<Capture, String> {
        autoreleasepool(|_| unsafe { Self::start() })
    }

    unsafe fn start() -> Result<Capture, String> {
        unsafe {
            let old = "Hearing what this Mac plays needs macOS 14.2 or later.";
            let (create, destroy) = (libc::dlsym(libc::RTLD_DEFAULT, c"AudioHardwareCreateProcessTap".as_ptr()), libc::dlsym(libc::RTLD_DEFAULT, c"AudioHardwareDestroyProcessTap".as_ptr()));
            let class = AnyClass::get(c"CATapDescription").ok_or(old)?;
            if create.is_null() || destroy.is_null() {
                return Err(old.into());
            }
            let (create, destroy) = (std::mem::transmute::<*mut c_void, CreateTap>(create), std::mem::transmute::<*mut c_void, DestroyTap>(destroy));
            let mut c = Capture { destroy, tap: 0, device: 0, proc: None, brought: Box::new(Mutex::new(Vec::with_capacity(ROOM))), rate: 0.0 };

            // Every program's sound but none's, in mono. They go on being heard (`muteBehavior` is
            // unmuted unless set).
            let nobody = NSArray::<NSNumber>::new();
            let fresh: Allocated<AnyObject> = msg_send![class, alloc];
            let what: Retained<AnyObject> = msg_send![fresh, initMonoGlobalTapButExcludeProcesses: &*nobody];
            // Other programs needn't see it.
            let _: () = msg_send![&*what, setPrivate: true];
            ok(create(Retained::as_ptr(&what) as *mut AnyObject, &mut c.tap), "tapping what this Mac plays")?;
            c.rate = property::<AudioStreamBasicDescription>(c.tap, kAudioTapPropertyFormat, std::mem::zeroed())?.mSampleRate as f32;
            if c.rate < 8000.0 {
                return Err("Core Audio: the tap has no sample rate.".into());
            }

            // The device it's read through, private to xtermium. The tap is in it from the start: put in
            // afterwards, it isn't there yet when the device is started, and macOS refuses.
            let uid = NonNull::new(property::<*mut CFString>(c.tap, kAudioTapPropertyUID, null_mut())?).ok_or("Core Audio: the tap has no name.")?;
            let uid = NSString::from_str(&CFRetained::from_raw(uid).to_string());
            let yes = NSNumber::new_bool(true);
            let taps = NSArray::from_retained_slice(&[described(&[(kAudioSubTapUIDKey, &uid), (kAudioSubTapDriftCompensationKey, &yes)])]);
            let made = described(&[
                (kAudioAggregateDeviceNameKey, &NSString::from_str("xtermium background")),
                (kAudioAggregateDeviceUIDKey, &NSUUID::new().UUIDString()),
                (kAudioAggregateDeviceIsPrivateKey, &yes),
                (kAudioAggregateDeviceIsStackedKey, &NSNumber::new_bool(false)),
                (kAudioAggregateDeviceTapListKey, &taps),
            ]);
            // An NSDictionary is a CFDictionary.
            let made = &*(Retained::as_ptr(&made) as *const CFDictionary);
            ok(AudioHardwareCreateAggregateDevice(made, NonNull::from(&mut c.device)), "making a device")?;

            let to = &raw const *c.brought as *mut c_void;
            ok(AudioDeviceCreateIOProcID(c.device, Some(bring), to, NonNull::from(&mut c.proc)), "listening")?;
            ok(AudioDeviceStart(c.device, c.proc), "starting")?;
            Ok(c)
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    pub fn read(&mut self, heard: &mut Vec<f32>) -> Result<bool, String> {
        std::thread::sleep(Duration::from_secs_f32(TICK));
        if let Ok(mut brought) = self.brought.lock() {
            heard.append(&mut brought);
        }
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            if self.proc.is_some() {
                AudioDeviceStop(self.device, self.proc);
                AudioDeviceDestroyIOProcID(self.device, self.proc);
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                (self.destroy)(self.tap);
            }
        }
    }
}
