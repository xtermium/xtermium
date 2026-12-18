//! How loud what the computer plays is right now, for backgrounds that move with it
//! (ui/lib/sound.svelte.ts). It listens to what goes to the speakers, never to a microphone, and tells the windows
//! four numbers sixty times a second: bass, middle, treble and hit (something sudden, as it falls),
//! each 0 to 1. The sound itself
//! is dropped as soon as it's measured.
//!
//! Each system has a `Capture` of its own: `open` starts listening to the output there is, `rate` is
//! how many samples a second it gives, and `read` waits about a `TICK` and adds what was played since,
//! in mono: nothing when nothing was, and false when it's time to open again, on another output.
mod ear;
#[cfg(windows)]
#[path = "sound/wasapi.rs"]
mod capture;
#[cfg(target_os = "macos")]
#[path = "sound/tap.rs"]
mod capture;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "sound/pulse.rs"]
mod capture;

use capture::Capture;
use ear::Ear;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// The windows drawing a background that moves with the sound, and when each last said so. It listens
/// for these alone, and no longer than they keep saying it (`LEASE`): one minimized, covered, closed
/// or stuck falls silent, and then so does this.
static NEED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
/// A window says it again every 2 seconds (ui/lib/sound.svelte.ts).
const LEASE: Duration = Duration::from_secs(5);
/// How small a hit still counts (`BackgroundSound::sense`, an f32's bits): the windows say it with
/// their need.
static SENSE: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// Whether a thread is at it.
static RUNNING: AtomicBool = AtomicBool::new(false);

fn needed() -> bool {
    NEED.lock().unwrap().values().any(|at| at.elapsed() < LEASE)
}

/// Why nothing is heard, while it can't listen.
static TROUBLE: Mutex<Option<String>> = Mutex::new(None);

/// Notes why it can't listen (None: it can), and tells every window when that changed.
fn trouble(handle: &AppHandle, why: Option<String>) {
    let mut now = TROUBLE.lock().unwrap();
    if *now != why {
        let _ = handle.emit("sound-trouble", why.as_deref().unwrap_or_default());
        *now = why;
    }
}

/// Why nothing is heard, for a window that starts; "" when all is well.
#[tauri::command]
pub fn sound_trouble() -> String {
    TROUBLE.lock().unwrap().clone().unwrap_or_default()
}
const TICK: f32 = 0.016;

/// A window needs the sound now (it says so again and again while it does), or no longer. What keeps it
/// from being heard comes as `sound-trouble`; it goes on trying, as an output may come (headphones
/// plugged in).
#[tauri::command]
pub fn sound_listen(handle: AppHandle, window: tauri::Window, on: bool, sense: f32) {
    SENSE.store(if sense.is_finite() { sense.clamp(0.25, 4.0) } else { 1.0 }.to_bits(), SeqCst);
    let mut need = NEED.lock().unwrap();
    if on {
        need.insert(window.label().into(), Instant::now());
    } else {
        need.remove(window.label());
    }
    drop(need);
    if !on || RUNNING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            while needed() {
                let result = listen(needed, |levels| drop(handle.emit("sound", levels)), || trouble(&handle, None));
                if let Err(e) = result {
                    let _ = handle.emit("sound", [0f32; 4]);
                    trouble(&handle, Some(e));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            let _ = handle.emit("sound", [0f32; 4]);
            RUNNING.store(false, SeqCst);
            // Needed again just now, when this thread still counted as at it: it goes on.
            if !needed() || RUNNING.swap(true, SeqCst) {
                break;
            }
        }
    });
}

/// Listens while `on` says so, or until the output changes or goes.
fn listen(on: impl Fn() -> bool, mut tell: impl FnMut([f32; 4]), opened: impl FnOnce()) -> Result<(), String> {
    let mut capture = Capture::open()?;
    opened();
    let rate = capture.rate();
    let (mut ear, mut heard, mut missed) = (Ear::new(rate), Vec::new(), 0);
    while on() {
        heard.clear();
        if !capture.read(&mut heard)? {
            break;
        }
        // With nothing playing there may be nothing to read: that's silence, and time goes on.
        missed = if heard.is_empty() { missed + 1 } else { 0 };
        if missed > 3 {
            heard.resize((rate * TICK) as usize, 0.0);
        }
        ear.sense = f32::from_bits(SENSE.load(SeqCst));
        heard.iter().for_each(|x| ear.hear(*x));
        tell(ear.levels());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the computer plays is heard, its hits too: play something with drums first, then
    /// cargo test it_hears_this_computer -- --ignored --nocapture
    #[test]
    #[ignore]
    fn it_hears_this_computer() {
        let (mut most, mut beats, mut was, mut ticks) = ([0f32; 4], 0, 0.0, 0);
        let start = std::time::Instant::now();
        let result = listen(
            || start.elapsed().as_secs() < 15,
            |levels| {
                (0..4).for_each(|i| most[i] = most[i].max(levels[i]));
                beats += (levels[3] > was) as i32;
                (was, ticks) = (levels[3], ticks + 1);
            },
            || println!("open after {:?}", start.elapsed()),
        );
        println!("{result:?}: {ticks} ticks, {beats} beats in {:?}, loudest {most:?}", start.elapsed());
        assert!(result.is_ok() && most[..3].iter().all(|x| *x > 0.5) && beats > 5);
    }
}
