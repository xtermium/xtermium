//! How loud what the computer plays is right now, for backgrounds that move with it (a test still:
//! ui/lib/sound.svelte.ts). It listens to what goes to the speakers, never to a microphone, and tells the windows
//! four numbers sixty times a second: bass, middle, treble and beat, each 0 to 1. The sound itself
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
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// Wanted by the UI, and whether a thread is at it.
static ON: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Why nothing is heard, while it can't listen.
static TROUBLE: Mutex<Option<String>> = Mutex::new(None);
const TICK: f32 = 0.016;

/// Starts or stops listening. An error says why it can't; it goes on trying all the same, as an output
/// may come (headphones plugged in).
#[tauri::command(async)]
pub fn sound_listen(handle: AppHandle, on: bool) -> Result<(), String> {
    ON.store(on, SeqCst);
    if !on {
        return Ok(());
    }
    if !RUNNING.swap(true, SeqCst) {
        let (tried, first) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                while ON.load(SeqCst) {
                    let result = listen(|levels| drop(handle.emit("sound", levels)), || {
                        *TROUBLE.lock().unwrap() = None;
                        let _ = tried.send(());
                    });
                    if let Err(e) = result {
                        let _ = handle.emit("sound", [0f32; 4]);
                        *TROUBLE.lock().unwrap() = Some(e);
                        let _ = tried.send(());
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
                let _ = handle.emit("sound", [0f32; 4]);
                RUNNING.store(false, SeqCst);
                // Wanted again just now, when this thread still counted as at it: it goes on.
                if !ON.load(SeqCst) || RUNNING.swap(true, SeqCst) {
                    break;
                }
            }
        });
        // A Mac asks the person first, which may take them a while: not waited for.
        let _ = first.recv_timeout(Duration::from_secs(3));
    }
    TROUBLE.lock().unwrap().clone().map_or(Ok(()), Err)
}

/// Listens until it's turned off, or the output changes or goes.
fn listen(mut tell: impl FnMut([f32; 4]), opened: impl FnOnce()) -> Result<(), String> {
    let mut capture = Capture::open()?;
    opened();
    let rate = capture.rate();
    let (mut ear, mut heard, mut missed) = (Ear::new(rate), Vec::new(), 0);
    while ON.load(SeqCst) {
        heard.clear();
        if !capture.read(&mut heard)? {
            break;
        }
        // With nothing playing there may be nothing to read: that's silence, and time goes on.
        missed = if heard.is_empty() { missed + 1 } else { 0 };
        if missed > 3 {
            heard.resize((rate * TICK) as usize, 0.0);
        }
        heard.iter().for_each(|x| ear.hear(*x));
        tell(ear.levels());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the computer plays is heard, the beat too: play something with one first, then
    /// cargo test it_hears_this_computer -- --ignored --nocapture
    #[test]
    #[ignore]
    fn it_hears_this_computer() {
        ON.store(true, SeqCst);
        let (mut most, mut beats, mut was, mut ticks) = ([0f32; 4], 0, 0.0, 0);
        let start = std::time::Instant::now();
        let result = listen(
            |levels| {
                (0..4).for_each(|i| most[i] = most[i].max(levels[i]));
                beats += (levels[3] > was) as i32;
                (was, ticks) = (levels[3], ticks + 1);
                ON.store(start.elapsed().as_secs() < 15, SeqCst);
            },
            || println!("open after {:?}", start.elapsed()),
        );
        println!("{result:?}: {ticks} ticks, {beats} beats in {:?}, loudest {most:?}", start.elapsed());
        assert!(result.is_ok() && most[..3].iter().all(|x| *x > 0.5) && beats > 5);
    }
}
