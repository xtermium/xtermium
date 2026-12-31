//! What must hold for any input, tried on many (proptest shrinks one that fails to its smallest). A failing
//! one is kept in `properties.proptest-regressions`: commit it, and it's tried first from then on.
#![cfg(not(loom))]

use proptest::prelude::*;
use xtermium_checks::{picture, rdp_proto, telnet, vault};

/// Bytes that telnet and the clipboard give a meaning to, among any others.
fn pointed() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(prop_oneof![any::<u8>(), 240u8..=255, Just(b'\r'), Just(0), Just(24), Just(31)], 0..300)
}

proptest! {
    /// The server sends what it likes, cut into packets anywhere: the terminal gets the same.
    #[test]
    fn telnet_reads_alike_however_it_is_cut(data in pointed(), at in any::<prop::sample::Index>()) {
        let read = |parts: &[&[u8]]| {
            let mut t = telnet::Telnet::new("xterm", (80, 24));
            let (mut out, mut reply) = (vec![], vec![]);
            parts.iter().for_each(|p| t.input(p, &mut out, &mut reply));
            (out, reply)
        };
        let (a, b) = data.split_at(at.index(data.len() + 1));
        prop_assert_eq!(read(&[&data]), read(&[a, b]));
    }

    /// What is typed arrives as it was typed, a CR with the NUL that telnet wants after it.
    #[test]
    fn telnet_typing_arrives(data in pointed()) {
        let (mut out, mut reply) = (vec![], vec![]);
        telnet::Telnet::new("xterm", (80, 24)).input(&telnet::encode(&data, false), &mut out, &mut reply);
        let want: Vec<u8> = data.iter().flat_map(|&b| if b == b'\r' { vec![b, 0] } else { vec![b] }).collect();
        prop_assert_eq!(out, want);
        prop_assert!(reply.is_empty());
    }

    /// A picture crosses the clipboard as it was. (Alpha 0 all over means "none": it comes back opaque.)
    #[test]
    fn pictures_come_back(w in 1usize..40, h in 1usize..40, seed in any::<u8>()) {
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i as u8).wrapping_mul(31) ^ seed | u8::from(i % 4 == 3)).collect();
        prop_assert_eq!(picture::from_dib(&picture::to_dib(w, h, &px)), Some((w, h, px.clone())));
        prop_assert_eq!(picture::from_picture(&picture::to_png(w, h, &px)), Some((w, h, px)));
    }

    /// A desktop's bytes that are no picture, or no frame, harm nothing.
    #[test]
    fn odd_pictures_are_refused(mut d in prop::collection::vec(any::<u8>(), 0..200), bits in prop_oneof![Just(24u8), Just(32)], small in 0u8..9) {
        let _ = picture::from_picture(&d);
        picture::Picture::new(9, 7).paint(&d);
        // And one with a header that passes for a picture's.
        if d.len() >= 40 {
            d[..12].copy_from_slice(&[40, 0, 0, 0, small, 0, 0, 0, small, 0, 0, 0]);
            (d[14], d[15]) = (bits, 0);
            d[16..20].copy_from_slice(&[small & 3, 0, 0, 0]);
            if let Some((w, h, px)) = picture::from_dib(&d) {
                prop_assert_eq!(px.len(), w * h * 4);
            }
        }
    }

    /// Whatever comes down the helper's pipe is a message or an error.
    #[test]
    fn messages_read_or_fail(d in prop::collection::vec(any::<u8>(), 0..200), tag in 0u8..24) {
        let d = [&[tag][..], &d].concat();
        let _ = rdp_proto::ToHelper::read(&mut &d[..]);
        let _ = rdp_proto::FromHelper::read(&mut &d[..]);
    }

    #[test]
    fn dropped_files_come_through(x in any::<u16>(), y in any::<u16>(), paths in prop::collection::vec(".*", 0..5)) {
        let m = rdp_proto::ToHelper::Drop { x, y, paths };
        let mut b = vec![];
        m.write(&mut b).unwrap();
        prop_assert_eq!(rdp_proto::ToHelper::read(&mut &b[..]).unwrap(), m);
    }

    /// A sealed file opens to what it held, under its own name and key alone, and not once a bit of it changed.
    #[test]
    fn sealed_files_hold(key in any::<[u8; 32]>(), plain in prop::collection::vec(any::<u8>(), 0..300), at in any::<prop::sample::Index>(), bit in 0u32..8) {
        let mut sealed = vault::seal(&key, "sessions", &plain);
        prop_assert_eq!(vault::open(&key, "sessions", &sealed).unwrap(), plain);
        prop_assert!(vault::open(&key, "settings", &sealed).is_err());
        let i = at.index(sealed.len());
        sealed[i] ^= 1 << bit;
        prop_assert!(vault::open(&key, "sessions", &sealed).is_err());
    }

    #[test]
    fn hex_reads_back(b in prop::collection::vec(any::<u8>(), 0..64), text in ".{0,12}") {
        prop_assert_eq!(vault::unhex(&vault::hex(&b)).unwrap(), b);
        let _ = vault::unhex(&text);
    }
}
