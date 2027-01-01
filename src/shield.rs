//! Secrets kept in memory for longer than a moment, as OpenSSH keeps private keys: encrypted, under a
//! key worked out from 16 KB of random bytes made at each start. Whoever gets at a piece of memory
//! (a leak, the swap file, a crash dump) needs all of those bytes too, and they are kept out of swap
//! and dumps where the system allows it. What `open` gives is wiped as soon as it's dropped.
//!
//! It doesn't stop a program that reads all of xtermium's memory as it runs: what opens a secret has
//! to be there as well.

use crate::vault::{self, Key};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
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
    // By reference: given by value, all of them would be copied to the stack and left there.
    Sha256::new_with_prefix(&bytes.0[..]).finalize_into((&mut *key).into());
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
        self.read().expect("sealed by this run")
    }

    fn read(&self) -> Option<Zeroizing<Vec<u8>>> {
        vault::open(&key(), "memory", &self.0).ok().map(Zeroizing::new)
    }

    /// The secret when it is a key of 32 bytes.
    pub fn open_key(&self) -> Key {
        vault::whole(&self.open()).expect("a key was shielded")
    }
}

/// A saved password or token, encrypted for as long as it's kept and opened only to be used. Copying
/// one, or asking whether there is one, opens nothing. In the files it is the plain text a String
/// would be (they are encrypted as a whole); the page gets marks instead (shown.rs).
#[derive(Clone, Default)]
pub struct Secret(Option<Shielded>);

impl Secret {
    /// One whose bytes changed since it was made.
    #[cfg(test)]
    pub fn damaged() -> Self {
        let mut s: Self = "secret".into();
        s.0.as_mut().unwrap().0[30] ^= 1;
        s
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The plain text, to be dropped as soon as it's used. "" for one that is damaged: what it opens
    /// then refuses it, which is better than ending the app.
    pub fn open(&self) -> Zeroizing<String> {
        self.plain().unwrap_or_default()
    }

    /// None for one that is damaged.
    fn plain(&self) -> Option<Zeroizing<String>> {
        let Some(sealed) = &self.0 else { return Some(Default::default()) };
        let mut bytes = sealed.read()?;
        String::from_utf8(std::mem::take(&mut *bytes)).ok().map(Zeroizing::new)
    }

    /// Takes out the characters `keep` refuses; sealed anew only if there were any.
    pub fn retain(&mut self, keep: impl Fn(char) -> bool) {
        let mut text = self.open();
        if !text.chars().all(&keep) {
            text.retain(keep);
            *self = text.as_str().into();
        }
    }

    /// `text`, which is to be shown, with "…" wherever it has this in it.
    pub fn hide_in(&self, text: String) -> String {
        let secret = self.open();
        if secret.is_empty() { text } else { text.replace(secret.as_str(), "…") }
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        Self((!text.is_empty()).then(|| Shielded::new(text.as_bytes())))
    }
}

/// Wipes the text it is given.
impl From<String> for Secret {
    fn from(text: String) -> Self {
        Zeroizing::new(text).as_str().into()
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            // A copy is the same to the last byte; of two lengths, or damaged, none is the other.
            (Some(a), Some(b)) => {
                a.0 == b.0
                    || a.0.len() == b.0.len()
                        && matches!((self.plain(), other.plain()), (Some(a), Some(b)) if crate::automation::same(a.as_bytes(), b.as_bytes()))
            }
            _ => false,
        }
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// A damaged one is an error: written as "", it would be lost in the file too.
impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let text = self.plain().ok_or_else(|| serde::ser::Error::custom("a password in memory is damaged"))?;
        to.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from).map(Self::from)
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

    #[test]
    fn a_secret_is_the_text_it_was_made_of_and_shows_nothing() {
        let (a, b) = (Secret::from("hunter2 \u{e9}"), Secret::from("hunter2 \u{e9}".to_string()));
        assert_eq!(a.open().as_str(), "hunter2 \u{e9}");
        assert!(
            a == b && a == a.clone() && a != "hunter3 \u{e9}".into() && a != "hunter".into() && a != Secret::default()
        );
        assert_eq!(format!("{a:?} {:?}", Secret::default()), "Secret Secret");
        assert_eq!(a.hide_in("no hunter2 \u{e9} here".into()), "no … here");

        let none = Secret::from("");
        assert!(none.0.is_none() && none.is_empty() && none == Secret::default() && none.open().is_empty());
        assert_eq!(none.hide_in("as it was".into()), "as it was");

        let mut c = Secret::from("a\u{7}b");
        c.retain(|c| !c.is_control());
        assert_eq!(c.open().as_str(), "ab");
        c.retain(|_| false);
        assert!(c.0.is_none());
    }

    #[test]
    fn a_secret_is_written_and_read_as_a_string() {
        for text in ["", "p", "qu\"ote\\ \u{e9}\n'''"] {
            let (string, secret) = ([("p", text)], [("p", Secret::from(text))]);
            let (string, secret): (std::collections::BTreeMap<_, _>, std::collections::BTreeMap<_, _>) =
                (string.into(), secret.into());
            let json = serde_json::to_string(&string).unwrap();
            assert_eq!(serde_json::to_string(&secret).unwrap(), json);
            assert_eq!(toml::to_string_pretty(&secret).unwrap(), toml::to_string_pretty(&string).unwrap());
            assert!(
                serde_json::from_str::<std::collections::BTreeMap<&str, Secret>>(&json).unwrap()["p"] == text.into()
            );
        }
        assert!(serde_json::from_str::<Secret>("1").is_err() && serde_json::from_str::<Secret>("null").is_err());
    }

    /// It opens as nothing, equals nothing else and isn't written over the one in the file.
    #[test]
    fn a_damaged_secret_ends_nothing() {
        let mut bad = Secret::from("hunter2");
        bad.0.as_mut().unwrap().0[30] ^= 1;
        assert!(bad.open().is_empty() && bad != Secret::from("hunter2") && bad == bad.clone());
        assert!(serde_json::to_string(&bad).is_err());
    }

    /// What a Store holds of a password, after it was read from its file, copied and resolved for a
    /// session. The user's name is found the same way: the walk looks where it should.
    #[test]
    fn a_password_in_a_store_is_nowhere_as_it_is() {
        use crate::config::{Endpoint, Store};
        let text =
            "[[credential]]\nid = \"c1\"\nname = \"n\"\nuser = \"some-admin\"\npassword = \"correct horse battery\"";
        let store: Store = toml::from_str(text).unwrap();
        let copy = store.clone();
        let mut ep = Endpoint { credential: "c1".into(), ..Default::default() };
        copy.resolve_endpoint(&mut ep);
        let sealed = |s: &Secret| s.0.as_ref().unwrap().0.clone();
        let (a, b, c) = (&store.credentials[0], &copy.credentials[0], ep.password.as_ref().unwrap());
        let held = [a.user.as_bytes(), &sealed(&a.password), &sealed(&b.password), &sealed(c)].concat();
        let found = |what: &[u8]| held.windows(what.len()).any(|w| w == what);
        assert!(found(b"some-admin"));
        assert!(!b"correct horse battery".windows(6).any(found));
        // (A Secret is that buffer's place and length, and nothing else.)
        assert_eq!(size_of::<Secret>(), size_of::<Vec<u8>>());
        assert_eq!(c.open().as_str(), "correct horse battery");
    }
}
