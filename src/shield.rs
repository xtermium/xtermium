//! Secrets kept in memory for longer than a moment, as OpenSSH keeps private keys: encrypted, under a
//! key worked out from 16 KB of random bytes made at each start. Whoever gets at a piece of memory
//! (a leak, the swap file, a crash dump) needs all of those bytes too, and they are kept out of swap
//! and dumps where the system allows it. What `open` gives is wiped as soon as it's dropped.
//!
//! There are two such blocks. Sealing xtermium (seal.rs) encrypts the first under the data key and wipes
//! it: from then on nothing under it opens, wherever it is held, until the data key brings the block back.
//! The second is never sealed. It's for what has to go on meanwhile (`lasting`), and what is made while
//! the first is away goes under it too.
//!
//! It doesn't stop a program that reads all of xtermium's memory as it runs: what opens a secret has
//! to be there as well, unless xtermium is sealed.

use crate::vault::{self, Key};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex, RwLock};
use zeroize::{Zeroize, Zeroizing};

/// The program's allocator: what is freed is zeroed first. On its way to a `Secret` a password goes through
/// buffers nobody here holds (a file's decrypted text, the page's message, the parsers' own copies), and freed
/// memory keeps its content until something else is written there. It reaches what Rust allocates, not what the
/// webview and the system's libraries do.
pub struct Wiping<A = System>(pub A);

#[global_allocator]
static MEMORY: Wiping = Wiping(System);

// Safety: every call goes on to the allocator inside, and `dealloc` writes only to the block it is given, which
// its owner has let go of. `realloc` is the trait's own (a new block, a copy, `dealloc`): the system's could move
// the block and leave the old one as it was.
unsafe impl<A: GlobalAlloc> GlobalAlloc for Wiping<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { self.0.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { self.0.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe {
            at.write_bytes(0, layout.size());
            // So that the compiler doesn't drop zeros that nobody reads.
            std::hint::black_box(at);
            self.0.dealloc(at, layout)
        }
    }
}

/// Whole pages, also where a page is 16 KB (Macs), so that nothing else shares what is locked.
#[repr(C, align(16384))]
struct Bytes([u8; Bytes::SIZE]);

impl Bytes {
    const SIZE: usize = 16 * 1024;

    fn random() -> Box<Self> {
        let mut b = Box::new(Bytes([0; Bytes::SIZE]));
        keep_in(&mut b.0);
        getrandom::fill(&mut b.0).expect("OS random number generator");
        b
    }

    /// The key that what is under this block is encrypted with. Worked out anew each time, so it's nowhere
    /// between two uses.
    fn key(&self) -> Key {
        let mut key = Key::default();
        // By reference: given by value, all of them would be copied to the stack and left there.
        Sha256::new_with_prefix(&self.0[..]).finalize_into((&mut *key).into());
        key
    }
}

/// The block that sealing takes away.
struct Main {
    bytes: Box<Bytes>,
    /// Set while it's away: the block under the data key, or nothing at a start that finds xtermium sealed,
    /// when nothing is under it yet.
    away: Option<Vec<u8>>,
}

static MAIN: LazyLock<RwLock<Main>> = LazyLock::new(|| RwLock::new(Main { bytes: Bytes::random(), away: None }));
static LASTING: LazyLock<Box<Bytes>> = LazyLock::new(Bytes::random);

/// The first block's key; None while it's sealed.
fn main_key() -> Option<Key> {
    let main = MAIN.read().unwrap();
    main.away.is_none().then(|| main.bytes.key())
}

/// Takes the first block away, to come back with `data_key` alone (`unseal`). At a start there is none to
/// bring back: None.
pub fn seal(data_key: Option<&Key>) {
    let mut main = MAIN.write().unwrap();
    if main.away.is_none() {
        main.away = Some(data_key.map_or_else(Vec::new, |k| vault::seal(k, "block", &main.bytes.0)));
        main.bytes.0.zeroize();
    }
}

/// Brings it back, and with it everything that was under it. False when `data_key` isn't the one it went with.
pub fn unseal(data_key: &Key) -> bool {
    let mut main = MAIN.write().unwrap();
    let Some(away) = &main.away else { return true };
    if away.is_empty() {
        getrandom::fill(&mut main.bytes.0).expect("OS random number generator");
    } else {
        let Ok(bytes) = vault::open(data_key, "block", away).map(Zeroizing::new) else { return false };
        main.bytes.0.copy_from_slice(&bytes);
    }
    main.away = None;
    true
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

/// A secret at rest in memory. Its last byte says which block it is under.
#[derive(Clone)]
pub struct Shielded(Vec<u8>);

/// Why a secret doesn't open.
#[derive(Debug, PartialEq)]
enum Shut {
    Sealed,
    /// Its bytes changed since it was made.
    Damaged,
}

impl Shielded {
    /// Out of reach while xtermium is sealed, unless it is sealed already.
    pub fn new(secret: &[u8]) -> Self {
        main_key().map_or_else(|| Self::lasting(secret), |k| Self::under(&k, false, secret))
    }

    /// One that opens while xtermium is sealed too.
    pub fn lasting(secret: &[u8]) -> Self {
        Self::under(&LASTING.key(), true, secret)
    }

    fn under(key: &Key, lasting: bool, secret: &[u8]) -> Self {
        let mut sealed = vault::seal(key, "memory", secret);
        sealed.push(lasting.into());
        Self(sealed)
    }

    fn read(&self) -> Result<Zeroizing<Vec<u8>>, Shut> {
        let (lasting, sealed) = self.0.split_last().ok_or(Shut::Damaged)?;
        let key = if *lasting == 1 { LASTING.key() } else { main_key().ok_or(Shut::Sealed)? };
        vault::open(&key, "memory", sealed).map(Zeroizing::new).map_err(|_| Shut::Damaged)
    }

    /// None while xtermium is sealed.
    pub fn open(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.read().ok()
    }

    /// The secret when it is a key of 32 bytes.
    pub fn open_key(&self) -> Option<Key> {
        vault::whole(&self.open()?)
    }
}

/// What a log would have written while xtermium is sealed: each row by itself, encrypted under the block
/// that stays, until the log can take it. Gone if xtermium ends before that.
pub struct Waiting {
    /// The whole log's text, where sealing found some of it not written yet; the rows come after it.
    whole: Mutex<Option<Shielded>>,
    rows: Mutex<VecDeque<Shielded>>,
}

impl Waiting {
    pub const fn new() -> Self {
        Self { whole: Mutex::new(None), rows: Mutex::new(VecDeque::new()) }
    }

    /// At most `max` rows, the newest.
    pub fn push(&self, row: &impl Serialize, max: usize) {
        let text = Zeroizing::new(serde_json::to_vec(row).unwrap_or_default());
        let mut rows = self.rows.lock().unwrap();
        rows.push_back(Shielded::lasting(&text));
        let over = rows.len().saturating_sub(max);
        rows.drain(..over);
    }

    pub fn take<T: DeserializeOwned>(&self) -> Vec<T> {
        let rows = std::mem::take(&mut *self.rows.lock().unwrap());
        rows.iter().filter_map(|r| serde_json::from_slice(&r.read().ok()?).ok()).collect()
    }

    pub fn keep(&self, whole: &str) {
        *self.whole.lock().unwrap() = Some(Shielded::lasting(whole.as_bytes()));
    }

    pub fn whole(&self) -> Option<String> {
        let whole = self.whole.lock().unwrap().take()?;
        String::from_utf8(std::mem::take(&mut *whole.read().ok()?)).ok()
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

    /// The plain text, to be dropped as soon as it's used. An error while xtermium is sealed, never "": that
    /// would be sent as a password, and the saved one forgotten as wrong. "" for one that is damaged: what it
    /// opens then refuses it, which is better than ending the app.
    pub fn open(&self) -> Result<Zeroizing<String>, crate::seal::Closed> {
        match self.plain() {
            Err(Shut::Sealed) => Err(crate::seal::Closed),
            plain => Ok(plain.unwrap_or_default()),
        }
    }

    fn plain(&self) -> Result<Zeroizing<String>, Shut> {
        let Some(sealed) = &self.0 else { return Ok(Default::default()) };
        let mut bytes = sealed.read()?;
        String::from_utf8(std::mem::take(&mut *bytes)).map(Zeroizing::new).map_err(|_| Shut::Damaged)
    }

    /// The same one under the block that stays, for what goes on while xtermium is sealed. One that doesn't
    /// open stays as it is.
    pub fn lasting(&self) -> Self {
        match self.0.as_ref().map(Shielded::read) {
            Some(Ok(text)) => Self(Some(Shielded::lasting(&text))),
            _ => self.clone(),
        }
    }

    /// Takes out the characters `keep` refuses; encrypted anew only if there were any.
    pub fn retain(&mut self, keep: impl Fn(char) -> bool) {
        let Ok(mut text) = self.open() else { return };
        if !text.chars().all(&keep) {
            text.retain(keep);
            *self = text.as_str().into();
        }
    }

    /// `text`, which is to be shown, with "…" wherever it has this in it; nothing of it while this can't be
    /// opened to be looked for.
    pub fn hide_in(&self, text: String) -> String {
        let Ok(secret) = self.open() else { return "…".into() };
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
                        && matches!((self.plain(), other.plain()), (Ok(a), Ok(b)) if crate::automation::same(a.as_bytes(), b.as_bytes()))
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

/// One that doesn't open is an error: written as "", it would be lost in the file too.
impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let text = self.plain().map_err(|why| {
            serde::ser::Error::custom(match why {
                Shut::Sealed => crate::seal::CLOSED,
                Shut::Damaged => "a password in memory is damaged",
            })
        })?;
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

    /// What the allocator underneath gets back, also from a buffer that grew, has nothing of what it held.
    #[test]
    fn freed_memory_is_empty() {
        struct Looks(Mutex<Vec<u8>>);
        unsafe impl GlobalAlloc for Looks {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                unsafe { System.alloc_zeroed(layout) }
            }
            unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
                unsafe {
                    self.0.lock().unwrap().extend(std::slice::from_raw_parts(at, layout.size()));
                    System.dealloc(at, layout)
                }
            }
        }
        let (memory, small) = (Wiping(Looks(Mutex::default())), Layout::array::<u8>(64).unwrap());
        unsafe {
            let at = memory.alloc(small);
            at.write_bytes(7, 64);
            let grown = memory.realloc(at, small, 4096);
            assert_eq!(*grown.add(63), 7, "what it held came along");
            memory.dealloc(grown, Layout::array::<u8>(4096).unwrap());
        }
        assert_eq!(*memory.0.0.lock().unwrap(), vec![0; 64 + 4096]);
    }

    #[test]
    fn a_shielded_secret_shows_nothing_and_comes_back() {
        let secret = b"correct horse battery staple, 32+";
        let (a, b) = (Shielded::new(secret), Shielded::new(secret));
        assert!(!a.0.windows(8).any(|w| secret.windows(8).any(|s| s == w)));
        assert_ne!(a.0, b.0, "the same secret twice looks different");
        assert_eq!((a.open().unwrap().as_slice(), b.clone().open().unwrap().as_slice()), (&secret[..], &secret[..]));
        assert_eq!(*Shielded::new(&[7; 32]).open_key().unwrap(), [7; 32]);
        assert!(Shielded::new(b"").open().unwrap().is_empty());
    }

    #[test]
    fn a_secret_is_the_text_it_was_made_of_and_shows_nothing() {
        let (a, b) = (Secret::from("hunter2 \u{e9}"), Secret::from("hunter2 \u{e9}".to_string()));
        assert_eq!(a.open().unwrap().as_str(), "hunter2 \u{e9}");
        assert!(
            a == b && a == a.clone() && a != "hunter3 \u{e9}".into() && a != "hunter".into() && a != Secret::default()
        );
        assert_eq!(format!("{a:?} {:?}", Secret::default()), "Secret Secret");
        assert_eq!(a.hide_in("no hunter2 \u{e9} here".into()), "no … here");

        let none = Secret::from("");
        assert!(none.0.is_none() && none.is_empty() && none == Secret::default() && none.open().unwrap().is_empty());
        assert_eq!(none.hide_in("as it was".into()), "as it was");

        let mut c = Secret::from("a\u{7}b");
        c.retain(|c| !c.is_control());
        assert_eq!(c.open().unwrap().as_str(), "ab");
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
        assert!(bad.open().unwrap().is_empty() && bad != Secret::from("hunter2") && bad == bad.clone());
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
        assert_eq!(c.open().unwrap().as_str(), "correct horse battery");
    }
}
