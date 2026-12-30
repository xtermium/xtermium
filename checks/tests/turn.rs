//! turn.rs under loom: every order in which this process and the page can take their turns.
//! `RUSTFLAGS="--cfg loom" cargo test --release --test turn`
#![cfg(loom)]

use loom::cell::UnsafeCell;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering};
use loom::thread;
use xtermium_checks::turn;

/// Two frames through one slot: the page reads each whole or not at all. (loom fails the test when both
/// touch the slot at once, which is what a wrong ordering would let happen.)
#[test]
fn a_frame_is_never_read_half_written() {
    loom::model(|| {
        let slot = Arc::new((AtomicU32::new(0), UnsafeCell::new([0u8; 2])));
        let page = slot.clone();
        let page = thread::spawn(move || {
            // As ui/lib/shared.ts: told of a frame, it reads it and gives the slot back.
            for _ in 0..2 {
                if page.0.load(Ordering::Acquire) == 1 {
                    page.1.with(|p| {
                        let [a, b] = unsafe { *p };
                        assert!(a == b && a > 0, "half a frame: {a} {b}");
                    });
                    page.0.store(0, Ordering::Release);
                }
                thread::yield_now();
            }
        });
        for n in 1..=2 {
            if turn::ours(&slot.0) {
                slot.1.with_mut(|p| unsafe { *p = [n, n] });
                turn::give(&slot.0);
            }
            thread::yield_now();
        }
        page.join().unwrap();
    });
}
