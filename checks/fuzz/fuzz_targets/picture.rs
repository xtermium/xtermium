#![no_main]
//! A picture copied on a desktop, and a frame of it.
use libfuzzer_sys::fuzz_target;
use xtermium_checks::picture::{Picture, from_picture};

fuzz_target!(|d: &[u8]| {
    if let Some((w, h, px)) = from_picture(d) {
        assert_eq!(px.len(), w * h * 4);
    }
    Picture::new(33, 17).paint(d);
});
