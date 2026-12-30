//! xtermium's source files that need nothing else of it, or only what stands in for it below.
#![allow(dead_code)]

#[path = "../../src/picture.rs"]
pub mod picture;
#[path = "../../src/rdp_proto.rs"]
pub mod rdp_proto;
#[path = "../../src/telnet.rs"]
pub mod telnet;
#[path = "../../src/turn.rs"]
pub mod turn;
#[path = "../../src/vault.rs"]
pub mod vault;

/// What telnet.rs takes from ssh.rs.
pub mod ssh {
    pub enum Ctl {
        Input(Vec<u8>),
        Resize(u16, u16),
        Sftp(()),
        Cwd(()),
        Close,
    }

    #[derive(Debug)]
    pub struct Lost;

    impl std::fmt::Display for Lost {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("connection lost")
        }
    }

    impl std::error::Error for Lost {}
}
