#![no_main]
//! A telnet server's side of the connection.
use libfuzzer_sys::fuzz_target;
use xtermium_checks::telnet::Telnet;

fuzz_target!(|d: &[u8]| {
    let (mut out, mut reply) = (vec![], vec![]);
    Telnet::new("xterm-256color", (80, 24)).input(d, &mut out, &mut reply);
    assert!(out.len() <= d.len());
});
