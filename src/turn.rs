//! Whose turn a piece of shared memory is: a word before it is 0 while this process may write there, and 1
//! from when it is written until the page has read it (pane.rs; the page's half is ui/lib/shared.ts). The
//! orderings are what keeps a half-written frame from being read: checks/tests/turn.rs has loom try every
//! order two threads can take, with its own `AtomicU32` in place of the real one.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(loom)]
use loom::sync::atomic::{AtomicU32, Ordering};
#[cfg(not(loom))]
use std::sync::atomic::{AtomicU32, Ordering};

/// Whether this process may write there: what the page read is behind it.
pub fn ours(turn: &AtomicU32) -> bool {
    turn.load(Ordering::Acquire) == 0
}

/// Written: the page's now.
pub fn give(turn: &AtomicU32) {
    turn.store(1, Ordering::Release);
}
