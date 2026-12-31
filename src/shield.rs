//! Secrets kept in memory for longer than a moment, as OpenSSH keeps private keys: encrypted, under a
//! key worked out from 16 KB of random bytes made at each start. Whoever gets at a piece of memory
//! (a leak, the swap file, a crash dump) needs all of those bytes too, and they are kept out of swap
//! and dumps where the system allows it. What `open` gives is wiped as soon as it's dropped.
//!
//! It doesn't stop a program that reads all of xtermium's memory as it runs: what opens a secret has
//! to be there as well.

use crate::vault::{self, Key};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use zeroize::Zeroizing;

/// Whole pages, also where a page is 16 KB (Macs), so that nothing else shares what is locked.
#[repr(C, align(16384))]
struct Bytes([u8; Bytes::SIZE]);

impl Bytes {
    const SIZE: usize = 16 * 1024;
}

static BYTES: OnceLock<Box<Bytes>> = OnceLock::new();

/// The key every `Shielded` is under. Worked out anew each time, so it's nowhere between two uses.
fn key() -> Key {
    let bytes = BYTES.get_or_init(|| {
        let mut b = Box::new(Bytes([0; Bytes::SIZE]));
        keep_in(&mut b.0);
        getrandom::fill(&mut b.0).expect("OS random number generator");
        b
    });
    let mut key = Key::default();
    Sha256::new_with_prefix(bytes.0).finalize_into((&mut *key).into());
    key
}

/// Asks the system to keep `block` out of the swap file and out of crash dumps. A no (a limit on locked
/// memory) changes nothing else.
fn keep_in(block: &mut [u8; Bytes::SIZE]) {
    let at = block.as_mut_ptr().cast::<std::ffi::c_void>();
    // SAFETY: `block` is whole pages of our own, which stay allocated until the process ends.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::{ErrorReporting::WerRegisterExcludedMemoryBlock, Memory::VirtualLock};
        let _ = VirtualLock(at, Bytes::SIZE);
        let _ = WerRegisterExcludedMemoryBlock(at, Bytes::SIZE as u32);
    }
    // SAFETY: as above.
    #[cfg(unix)]
    unsafe {
        libc::mlock(at, Bytes::SIZE);
        #[cfg(target_os = "linux")]
        libc::madvise(at, Bytes::SIZE, libc::MADV_DONTDUMP);
    }
}

/// A secret at rest in memory.
#[derive(Clone)]
pub struct Shielded(Vec<u8>);

impl Shielded {
    pub fn new(secret: &[u8]) -> Self {
        Self(vault::seal(&key(), "memory", secret))
    }

    pub fn open(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(vault::open(&key(), "memory", &self.0).expect("sealed by this run"))
    }

    /// The secret when it is a key of 32 bytes.
    pub fn open_key(&self) -> Key {
        vault::whole(&self.open()).expect("a key was shielded")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shielded_secret_shows_nothing_and_comes_back() {
        let secret = b"correct horse battery staple, 32+";
        let (a, b) = (Shielded::new(secret), Shielded::new(secret));
        assert!(!a.0.windows(8).any(|w| secret.windows(8).any(|s| s == w)));
        assert_ne!(a.0, b.0, "the same secret twice looks different");
        assert_eq!((a.open().as_slice(), b.clone().open().as_slice()), (&secret[..], &secret[..]));
        assert_eq!(*Shielded::new(&[7; 32]).open_key(), [7; 32]);
        assert!(Shielded::new(b"").open().is_empty());
    }
}
