#![no_main]
//! The pipe between xtermium and its RDP helper, both ways: what reads is written back the same.
use libfuzzer_sys::fuzz_target;
use xtermium_checks::rdp_proto::{FromHelper, ToHelper};

fuzz_target!(|d: &[u8]| {
    let mut b = vec![];
    if let Ok(m) = FromHelper::read(&mut &d[..]) {
        m.write(&mut b).unwrap();
        assert_eq!(FromHelper::read(&mut &b[..]).unwrap(), m);
    }
    b.clear();
    if let Ok(m) = ToHelper::read(&mut &d[..]) {
        m.write(&mut b).unwrap();
        assert_eq!(ToHelper::read(&mut &b[..]).unwrap(), m);
    }
});
