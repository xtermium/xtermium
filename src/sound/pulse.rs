//! What Linux plays: the default output's monitor, by PulseAudio's interface, which PipeWire speaks
//! too. Its library is opened when it's first wanted, not linked, so xtermium builds and starts
//! without it. Everything here happens on one thread, which turns PulseAudio's loop itself.
use super::TICK;
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

/// Samples a second. The server makes whatever it plays this, and one channel.
const RATE: u32 = 48000;

/// From pulse/sample.h and pulse/def.h.
#[repr(C)]
pub struct Spec {
    pub format: c_int,
    pub rate: u32,
    pub channels: u8,
}
const FLOAT32: c_int = if cfg!(target_endian = "little") { 5 } else { 6 };
#[repr(C)]
pub struct Buffer {
    pub maxlength: u32,
    pub tlength: u32,
    pub prebuf: u32,
    pub minreq: u32,
    pub fragsize: u32,
}
/// The beginning of pulse/introspect.h's, as far as it's read.
#[repr(C)]
pub struct Server {
    pub names: [*const c_char; 4],
    pub spec: Spec,
    pub default_sink: *const c_char,
}
/// Don't start a server that isn't running.
const NO_AUTOSPAWN: c_int = 1;
/// `fragsize` is how late the sound may come, not only how much of it at a time.
const ADJUST_LATENCY: c_int = 1 << 13;
const CONTEXT_READY: c_int = 4;
const STREAM_READY: c_int = 2;

/// Objects of PulseAudio's, only ever handed back to it.
type Object = *mut c_void;
pub type Told = extern "C" fn(Object, *const Server, *mut c_void);

/// The functions used, by their names without `pa_`.
macro_rules! functions {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Pulse {
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library: Library,
        }
        impl Pulse {
            fn load() -> Result<Pulse, libloading::Error> {
                unsafe {
                    let library = Library::new("libpulse.so.0")?;
                    Ok(Pulse { $($name: *library.get(concat!("pa_", stringify!($name)).as_bytes())?,)* _library: library })
                }
            }
        }
    };
}
functions! {
    strerror: fn(c_int) -> *const c_char;
    mainloop_new: fn() -> Object;
    mainloop_free: fn(Object);
    mainloop_get_api: fn(Object) -> Object;
    mainloop_iterate: fn(Object, c_int, *mut c_int) -> c_int;
    context_new: fn(Object, *const c_char) -> Object;
    context_connect: fn(Object, *const c_char, c_int, *const c_void) -> c_int;
    context_get_state: fn(Object) -> c_int;
    context_errno: fn(Object) -> c_int;
    context_get_server_info: fn(Object, Option<Told>, *mut c_void) -> Object;
    context_disconnect: fn(Object);
    context_unref: fn(Object);
    operation_unref: fn(Object);
    stream_new: fn(Object, *const c_char, *const Spec, *const c_void) -> Object;
    stream_connect_record: fn(Object, *const c_char, *const Buffer, c_int) -> c_int;
    stream_get_state: fn(Object) -> c_int;
    stream_peek: fn(Object, *mut *const c_void, *mut usize) -> c_int;
    stream_drop: fn(Object) -> c_int;
    stream_disconnect: fn(Object) -> c_int;
    stream_unref: fn(Object);
}

pub struct Capture {
    pulse: Pulse,
    turning: Object,
    context: Object,
    stream: Object,
    /// The default output by its name, as last told (boxed: PulseAudio is given where it is), and the
    /// one it listens to.
    output: Box<Option<String>>,
    ours: Option<String>,
    ticks: u32,
}

/// PulseAudio's answer to which output is the default.
extern "C" fn told(_: Object, server: *const Server, output: *mut c_void) {
    unsafe {
        if let Some(name) = server.as_ref().map(|s| s.default_sink).filter(|name| !name.is_null()) {
            *(output as *mut Option<String>) = Some(CStr::from_ptr(name).to_string_lossy().into_owned());
        }
    }
}

impl Capture {
    pub fn open() -> Result<Capture, String> {
        let pulse = Pulse::load().map_err(|_| "PulseAudio's library (libpulse.so.0) isn't installed.")?;
        let mut c = Capture { pulse, turning: null_mut(), context: null_mut(), stream: null_mut(), output: Box::default(), ours: None, ticks: 0 };
        unsafe {
            c.turning = (c.pulse.mainloop_new)();
            c.context = (c.pulse.context_new)((c.pulse.mainloop_get_api)(c.turning), c"xtermium".as_ptr());
            if c.context.is_null() || (c.pulse.context_connect)(c.context, null(), NO_AUTOSPAWN, null()) < 0 {
                return Err(c.error());
            }
            c.until(|c| (c.pulse.context_get_state)(c.context) == CONTEXT_READY)?;
            c.ask();
            c.until(|c| c.output.is_some())?;
            c.ours = (*c.output).clone();

            let spec = Spec { format: FLOAT32, rate: RATE, channels: 1 };
            c.stream = (c.pulse.stream_new)(c.context, c"Background".as_ptr(), &spec, null());
            let piece = (RATE as f32 * TICK) as u32 * size_of::<f32>() as u32;
            let buffer = Buffer { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: piece };
            if c.stream.is_null() || (c.pulse.stream_connect_record)(c.stream, c"@DEFAULT_MONITOR@".as_ptr(), &buffer, ADJUST_LATENCY) < 0 {
                return Err(c.error());
            }
            c.until(|c| (c.pulse.stream_get_state)(c.stream) == STREAM_READY)?;
        }
        Ok(c)
    }

    pub fn rate(&self) -> f32 {
        RATE as f32
    }

    pub fn read(&mut self, heard: &mut Vec<f32>) -> Result<bool, String> {
        std::thread::sleep(Duration::from_secs_f32(TICK));
        self.turn()?;
        unsafe {
            loop {
                let (mut data, mut bytes) = (null(), 0);
                if (self.pulse.stream_peek)(self.stream, &mut data, &mut bytes) < 0 {
                    return Err(self.error());
                }
                if bytes == 0 {
                    break;
                }
                let samples = bytes / size_of::<f32>();
                if data.is_null() {
                    // A hole: the server fell behind.
                    heard.resize(heard.len() + samples, 0.0);
                } else {
                    heard.extend_from_slice(std::slice::from_raw_parts(data as *const f32, samples));
                }
                (self.pulse.stream_drop)(self.stream);
            }
        }
        // A monitor stays with its output: another one became the default, so it's time for that one's.
        self.ticks += 1;
        if self.ticks.is_multiple_of(120) {
            self.ask();
        }
        Ok(*self.output == self.ours)
    }

    /// Asks which output is the default; `told` hears the answer.
    fn ask(&mut self) {
        unsafe {
            let asked = (self.pulse.context_get_server_info)(self.context, Some(told), &raw mut *self.output as *mut c_void);
            if !asked.is_null() {
                (self.pulse.operation_unref)(asked);
            }
        }
    }

    /// Does what there is to do now, without waiting.
    fn turn(&mut self) -> Result<(), String> {
        unsafe {
            while (self.pulse.mainloop_iterate)(self.turning, 0, null_mut()) > 0 {}
            let gone = (self.pulse.context_get_state)(self.context) > CONTEXT_READY || !self.stream.is_null() && (self.pulse.stream_get_state)(self.stream) > STREAM_READY;
            if gone { Err(self.error()) } else { Ok(()) }
        }
    }

    fn until(&mut self, done: impl Fn(&Capture) -> bool) -> Result<(), String> {
        let start = Instant::now();
        loop {
            self.turn()?;
            if done(self) {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(5) {
                return Err("PulseAudio doesn't answer.".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn error(&self) -> String {
        unsafe {
            let code = if self.context.is_null() { 0 } else { (self.pulse.context_errno)(self.context) };
            format!("PulseAudio: {}", CStr::from_ptr((self.pulse.strerror)(code)).to_string_lossy())
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            if !self.stream.is_null() {
                (self.pulse.stream_disconnect)(self.stream);
                (self.pulse.stream_unref)(self.stream);
            }
            if !self.context.is_null() {
                (self.pulse.context_disconnect)(self.context);
                (self.pulse.context_unref)(self.context);
            }
            if !self.turning.is_null() {
                (self.pulse.mainloop_free)(self.turning);
            }
        }
    }
}
