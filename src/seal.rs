//! Seal (Settings › Security › Lock): locking that also takes the data key, the sessions and every saved
//! password out of reach, until the lock's password or the recovery passphrase is given. main.rs seals and
//! opens (`seal_now`, `open_sealed`); this has the key on disk and whether it is sealed.
//!
//! `seal.key`, beside `recovery.key`, is what opens it: a random key of its own wrapped under the lock's
//! password, and the data key under that. The system's credential store doesn't have the data key then, or a
//! restart would open everything. So changing the password wraps again, and a new data key (joining an
//! account) needs no password: the key of its own is at hand while xtermium is open.
//!
//! Nobody may lose their data by it, so at every moment something on the disk opens every file: the new
//! place of a key is written, read back and proved before the old one goes, and a change of the data key
//! names both in `seal.key` until each file has the new one (`settle`). Where a copy is left behind (a
//! crash, a power cut), the next opening puts it right.

use crate::config::{self, Kind};
use crate::shield::{self, Shielded};
use crate::vault::{self, Key, Recovery};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::thread::ThreadId;
use tokio::sync::watch;
use zeroize::Zeroizing;

const FILE: &str = "seal.key";
/// Wrong passwords in a row and when the last was, for the wait to go on after a restart. Plain, as the data
/// can't be read then; whoever can change it can try passwords on seal.key itself.
const TRIES: &str = "seal.tries";

/// What is said to whatever needs the data, a connection or a password while xtermium is sealed.
pub const CLOSED: &str = "xtermium is sealed. Unlock it on this computer first.";

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Closed;

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(CLOSED)
    }
}

impl std::error::Error for Closed {}

impl From<Closed> for String {
    fn from(_: Closed) -> Self {
        CLOSED.into()
    }
}

// ---- whether it is sealed ----

static SEALED: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));
/// Sealed since the start: nothing has been read yet.
static AT_START: AtomicBool = AtomicBool::new(false);

/// The thread that puts the data back (`within`).
static OPENING: Mutex<Option<ThreadId>> = Mutex::new(None);

pub fn sealed() -> bool {
    *SEALED.borrow()
}

/// Sealed, and not opened since xtermium started.
pub fn at_start() -> bool {
    sealed() && AT_START.load(Relaxed)
}

/// What reads or writes the data passes here first (`config::key`). Sealed until all of it is back: whoever
/// finds the key in place again must not find the sessions still missing, and save that.
pub fn check() -> Result<(), Closed> {
    let opening = || *OPENING.lock().unwrap() == Some(std::thread::current().id());
    if sealed() && !opening() { Err(Closed) } else { Ok(()) }
}

/// Runs `f`, which reads the data back, as if xtermium was open.
pub fn within<R>(f: impl FnOnce() -> R) -> R {
    *OPENING.lock().unwrap() = Some(std::thread::current().id());
    let r = f();
    *OPENING.lock().unwrap() = None;
    r
}

/// Waits until xtermium isn't sealed (any more).
pub async fn opened() {
    let _ = SEALED.subscribe().wait_for(|sealed| !sealed).await;
}

/// Whether a session can't be opened, or connected again, without what is sealed.
pub fn needed(kind: &Kind) -> bool {
    !matches!(
        kind,
        Kind::Shell { .. }
            | Kind::Serial { .. }
            | Kind::Telnet { .. }
            | Kind::Agent { .. }
            | Kind::Containers { via: None, .. }
    )
}

// ---- seal.key ----

/// `seal.key`, as it is written (TOML).
#[derive(Serialize, Deserialize)]
struct Keys {
    /// The `recovery.key` that belongs to a new data key, while it may not be in its place yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<String>,
    /// The key of its own, under the lock's password.
    password: Recovery,
    /// The data key first; more than one while files may still have the ones before it.
    #[serde(rename = "key")]
    data: Vec<Pair>,
}

#[derive(Serialize, Deserialize)]
struct Pair {
    /// A data key, under the key of its own.
    data: String,
    /// The key of its own, under that data key: the recovery passphrase gives the data key alone, and what it
    /// opens has to stay sealed by the password afterwards.
    own: String,
}

impl Pair {
    fn new(data: &Key, own: &Key) -> Self {
        let under = |k: &Key, name: &str, what: &Key| vault::hex(&vault::seal(k, name, what.as_slice()));
        Self { data: under(own, "seal data", data), own: under(data, "seal own", own) }
    }

    fn open(key: &Key, name: &str, text: &str) -> Option<Key> {
        vault::whole(&Zeroizing::new(vault::open(key, name, &vault::unhex(text).ok()?).ok()?))
    }
}

/// The password isn't the one.
#[derive(Debug)]
pub struct Wrong;

impl std::fmt::Display for Wrong {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Wrong password.")
    }
}

impl std::error::Error for Wrong {}

impl Keys {
    fn read(dir: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(dir.join(FILE)).context("seal.key can't be read")?;
        toml::from_str(&text).context("seal.key is damaged")
    }

    fn write(&self, dir: &Path) -> Result<()> {
        config::write_plain(&dir.join(FILE), toml::to_string_pretty(self)?.as_bytes())?;
        config::flush_name(&dir.join(FILE));
        Ok(())
    }

    fn own(&self, password: &str) -> Result<Key> {
        vault::unwrap(password, &self.password).map_err(|_| Wrong.into())
    }

    /// The same by a data key.
    fn own_by(&self, data: &Key) -> Option<Key> {
        self.data.iter().find_map(|p| Pair::open(data, "seal own", &p.own))
    }

    fn keys(&self, own: &Key) -> Result<Vec<Key>> {
        let keys = self.data.iter().map(|p| Pair::open(own, "seal data", &p.data)).collect::<Option<Vec<_>>>();
        keys.filter(|k| !k.is_empty()).context("seal.key is damaged")
    }
}

/// seal.key's own key, while xtermium is open.
static OWN: Mutex<Option<Shielded>> = Mutex::new(None);

fn own() -> Result<Key> {
    OWN.lock().unwrap().as_ref().and_then(Shielded::open_key).context("Seal isn't on")
}

/// Whether `dir`'s data is opened by seal.key.
pub fn there(dir: &Path) -> bool {
    dir.join(FILE).exists()
}

/// Whether locking seals. Also while the folder is away (its drive was taken out): that doesn't turn it off.
pub fn on() -> bool {
    there(&config::dir()) || OWN.lock().unwrap().is_some()
}

/// Whether `dir`'s seal.key is of data that was started over by an older xtermium, which doesn't know the file:
/// it is set aside then. Left there, it would ask for a password that opens nothing of the new data, whose key is
/// in the credential store and nowhere else.
pub fn left_over(dir: &Path) -> bool {
    if dir.join(config::RECOVERY).exists() {
        return false; // its passphrase opens what there is (`open_without`)
    }
    let keys = match Keys::read(dir) {
        // Not now: what it says may matter.
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() != std::io::ErrorKind::InvalidData) => {
            return false;
        }
        keys => keys.ok(),
    };
    let theirs = |k: &Key| config::opens(dir, k) == Some(true) && keys.as_ref().and_then(|s| s.own_by(k)).is_none();
    let over = config::stored_keys(dir).iter().any(theirs) && config::aside(dir, FILE).is_ok();
    if over {
        keep_tries(0, 0);
    }
    over
}

/// Seal on: the data key moves out of the credential store, into seal.key under the lock's `password`.
/// `passphrase` is the recovery one, or "": it's needed where recovery.key doesn't say what it opens.
pub fn turn_on(password: &str, passphrase: &str) -> Result<()> {
    let (dir, data) = (config::dir(), config::key()?);
    ensure!(!on(), "Seal is on already.");
    // With the key out of the credential store, a forgotten password would lose everything.
    ensure!(
        config::has_recovery(),
        "Seal needs a recovery passphrase first: it opens your data if you forget your password."
    );
    if !config::recovery_proved(&data) {
        ensure!(
            !passphrase.is_empty(),
            "Enter your recovery passphrase too: Seal has to know that it opens your data."
        );
        ensure!(
            config::recover(passphrase)? == data,
            "That recovery passphrase opens a key your data doesn't have any more. Set a new passphrase first."
        );
    }
    ensure!(
        config::keychain_reads(&dir),
        "The system's credential store can't be read now, so the key can't be taken out of it. Unlock it, then turn on Seal again."
    );
    let own = Key::new(vault::random());
    let made = Keys { recovery: None, password: vault::wrap(password, &own)?, data: vec![Pair::new(&data, &own)] };
    let proved = made.write(&dir).and_then(|()| {
        step(false)?;
        let back = Keys::read(&dir)?;
        let opens =
            back.keys(&back.own(password)?)?.first() == Some(&data) && back.own_by(&data).as_ref() == Some(&own);
        ensure!(opens, "seal.key doesn't open what it should");
        step(false)
    });
    // (The credential store still has the key: nothing is lost by taking a half-made one away.)
    if proved.is_ok() && !config::take_key_out(&dir, &data) && config::put_key(&dir, &data) {
        let _ = std::fs::remove_file(dir.join(FILE));
        bail!("The system's credential store doesn't let go of the key, so Seal can't be turned on.");
    }
    if let Err(e) = proved {
        let _ = std::fs::remove_file(dir.join(FILE));
        return Err(e);
    }
    step(false)?;
    *OWN.lock().unwrap() = Some(Shielded::new(own.as_slice()));
    config::set_kept(true);
    Ok(())
}

/// Seal off: the data key goes back to the credential store, and only then seal.key goes. Without such a store
/// the recovery passphrase will be what opens the data, so it has to be shown to be known: `passphrase`.
pub fn turn_off(passphrase: &str) -> Result<()> {
    if !on() {
        return Ok(());
    }
    let (dir, data) = (config::dir(), config::key()?);
    let kept = config::put_key(&dir, &data);
    if !kept && !config::recover(passphrase).is_ok_and(|k| k == data) {
        bail!(
            "This computer has nowhere else to keep the key: without Seal, xtermium asks for the recovery passphrase at every start. Enter it to go on."
        );
    }
    step(false)?;
    match std::fs::remove_file(dir.join(FILE)) {
        // Somebody deleted it.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && dir.exists() => {}
        r => r.context("seal.key can't be removed")?,
    }
    config::flush_name(&dir.join(FILE));
    config::set_kept(kept);
    *OWN.lock().unwrap() = None;
    keep_tries(0, 0);
    Ok(())
}

/// The lock has another password.
pub fn rewrap(password: &str) -> Result<()> {
    let dir = config::dir();
    let mut keys = Keys::read(&dir)?;
    keys.password = vault::wrap(password, &*own()?)?;
    keys.write(&dir)
}

/// The data key is about to become `new`, and `recovery` the recovery key: both keys are in seal.key from here
/// until every file has the new one.
pub fn changing(new: &Key, recovery: Option<&str>) -> Result<()> {
    let (dir, own) = (config::dir(), own()?);
    let mut keys = Keys::read(&dir)?;
    keys.data.insert(0, Pair::new(new, &own));
    keys.recovery = recovery.map(Into::into);
    keys.write(&dir)
}

/// It didn't become it: no file was changed.
pub fn unchanged() -> Result<()> {
    let dir = config::dir();
    let mut keys = Keys::read(&dir)?;
    ensure!(keys.data.len() > 1, "no change was begun");
    keys.data.remove(0);
    keys.recovery = None;
    keys.write(&dir)
}

/// A change of the data key was cut short (a full disk): some files may still have the one before it, until the
/// next opening gives them the new one.
pub fn halfway() -> bool {
    Keys::read(&config::dir()).is_ok_and(|k| k.data.len() > 1)
}

/// Every file has the new data key: seal.key names it alone again.
pub fn changed() -> Result<()> {
    let dir = config::dir();
    settle(&dir, &Keys::read(&dir)?, &own()?)
}

/// Finishes a change of the data key, however far it got: gives the new one to what still has an earlier one.
fn settle(dir: &Path, keys: &Keys, own: &Key) -> Result<()> {
    let data = keys.keys(own)?;
    let (new, old) = data.split_first().context("seal.key is damaged")?;
    if old.is_empty() {
        return Ok(());
    }
    for k in old {
        config::reseal(dir, k, new)?;
    }
    if let Some(text) = &keys.recovery {
        config::write_plain(&dir.join(config::RECOVERY), text.as_bytes())?;
    }
    step(false)?;
    Keys { recovery: None, password: keys.password.clone(), data: vec![Pair::new(new, own)] }.write(dir)
}

/// Another recovery key was just written: one still waiting to be (`changing`) is older.
pub fn recovery_written() -> Result<()> {
    let dir = config::dir();
    if !there(&dir) {
        return Ok(());
    }
    let mut keys = Keys::read(&dir)?;
    if keys.recovery.take().is_none() {
        return Ok(());
    }
    keys.write(&dir)
}

// ---- sealing and opening ----

/// At a start that finds seal.key: sealed, whatever the credential store has.
pub fn start() {
    shield::seal(None);
    AT_START.store(true, Relaxed);
    SEALED.send_replace(true);
}

/// An error when seal.key wouldn't bring back what is taken from memory: it can't be read now, or it is gone.
pub fn ready() -> Result<()> {
    let (data, own) = (config::key()?, own()?);
    ensure!(Keys::read(&config::dir())?.keys(&own)?.contains(&data), "seal.key doesn't have the key your data has");
    Ok(())
}

/// Why a locked xtermium couldn't be sealed, for the lock screen to say; "" when it was, or wasn't to be.
static TROUBLE: Mutex<String> = Mutex::new(String::new());

pub fn set_trouble(why: String) {
    *TROUBLE.lock().unwrap() = why;
}

pub fn trouble() -> String {
    TROUBLE.lock().unwrap().clone()
}

/// From here on nothing is saved, and no secret opens. The caller takes what else is private from memory.
pub fn close() -> Result<()> {
    let data = config::key()?;
    SEALED.send_replace(true);
    shield::seal(Some(&data));
    Ok(())
}

/// The data is back.
pub fn reopened() {
    AT_START.store(false, Relaxed);
    SEALED.send_replace(false);
}

/// What opens it.
pub enum With {
    Password(Zeroizing<String>),
    Passphrase(Zeroizing<String>),
}

/// Takes the data key back with the password or the recovery passphrase, and with it every secret in memory.
/// Still sealed for everyone else until `reopened`. What the person should know, if anything.
pub fn open(with: &With) -> Result<Option<String>> {
    let dir = config::dir();
    let keys = Keys::read(&dir);
    let found = match with {
        With::Password(p) => {
            let keys = keys.map_err(|e| e.context("Use the recovery passphrase"))?;
            let own = keys.own(p)?;
            Some((keys, own))
        }
        With::Passphrase(p) => {
            let data = config::recover(p)?;
            let found = keys.ok().and_then(|k| k.own_by(&data).map(|own| (k, own)));
            if found.is_none() {
                return open_without(&dir, data);
            }
            found
        }
    };
    let (keys, own) = found.context("seal.key is damaged")?;
    settle(&dir, &keys, &own)?;
    let all = keys.keys(&own)?;
    let mut data = all[0].clone();
    if at_start() && !fits(&dir, &data)? {
        // An older xtermium doesn't know seal.key: given the recovery passphrase it put the key in the credential
        // store, and may have changed it since (joining an account).
        let theirs = config::stored_keys(&dir).into_iter().find(|k| config::opens(&dir, k) == Some(true));
        data = theirs.context(
            "Your password is right, but an older xtermium gave your data another key. Use the recovery passphrase.",
        )?;
        Keys { recovery: None, password: keys.password, data: vec![Pair::new(&data, &own)] }.write(&dir)?;
    }
    // (In the middle of a change, the one in memory can be either.)
    ensure!(shield::unseal(&data) || all.iter().any(shield::unseal), "That isn't the key your data has now.");
    config::set_key(data.clone());
    *OWN.lock().unwrap() = Some(Shielded::new(own.as_slice()));
    config::set_kept(true);
    // Put back there by an older version, or left by a crash while Seal was turned on.
    let out = config::take_key_out(&dir, &data);
    keep_tries(0, 0);
    Ok((!out).then(|| "The key to your data may still be in the system's credential store, which can't be read or doesn't let go of it, so Seal doesn't protect your data fully. Unlock that store: xtermium tries again each time you open it.".into()))
}

/// Whether `data` opens the folder's files. An error while the disk gives none of them: what follows a wrong
/// guess here would set good files aside.
fn fits(dir: &Path, data: &Key) -> Result<bool> {
    match config::opens(dir, data) {
        None if config::any_files(dir) => bail!("Your data can't be read from the disk now. Try again in a moment."),
        opens => Ok(opens != Some(false)),
    }
}

/// The recovery passphrase gave a data key that seal.key doesn't name: it is damaged, or of another time. What
/// opens the files counts; seal.key is set aside and the key kept as without Seal.
fn open_without(dir: &Path, data: Key) -> Result<Option<String>> {
    ensure!(fits(dir, &data)?, "That passphrase opens a key your data doesn't have any more. Use your password.");
    ensure!(shield::unseal(&data), "That isn't the key your data has now.");
    config::set_kept(config::put_key(dir, &data));
    config::set_key(data);
    *OWN.lock().unwrap() = None;
    keep_tries(0, 0);
    if !there(dir) {
        return Ok(None);
    }
    config::aside(dir, FILE)?;
    Ok(Some("Seal is off now: its key file (seal.key) didn't open your data. Turn it on again in Settings › Security › Lock.".into()))
}

/// Starting over sets seal.key aside with the rest: open, with nothing in it.
pub fn start_over(data: &Key) {
    shield::unseal(data);
    *OWN.lock().unwrap() = None;
    keep_tries(0, 0);
}

/// Every file the folder has for it.
pub const FILES: [&str; 2] = [FILE, TRIES];

/// Wrong tries in a row, and when the last was (Unix seconds).
pub fn tries() -> (u32, u64) {
    let text = std::fs::read_to_string(config::dir().join(TRIES)).unwrap_or_default();
    let mut n = text.split_whitespace().map(str::parse::<u64>);
    match (n.next(), n.next()) {
        (Some(Ok(fails)), Some(Ok(at))) => (fails.try_into().unwrap_or(u32::MAX), at),
        _ => (0, 0),
    }
}

/// One that can't be written is still held until xtermium quits.
pub fn keep_tries(fails: u32, at: u64) {
    let file = config::dir().join(TRIES);
    if fails == 0 {
        let _ = std::fs::remove_file(file);
    } else {
        let _ = config::write_plain(&file, format!("{fails} {at}").as_bytes());
    }
}

/// Nothing, but where the tests cut the power or (`write`) fill the disk.
#[cfg(not(test))]
pub fn step(_write: bool) -> Result<()> {
    Ok(())
}
#[cfg(test)]
pub use tests::step;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::KeyState;
    use std::collections::BTreeMap;

    /// What happens at the `n`th `step` from now.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Trouble {
        /// The power goes: nothing after it is done, not even what cleans up after an error.
        Crash,
        /// The disk is full from there on.
        Full,
    }

    static TROUBLE: Mutex<Option<(ThreadId, Trouble, usize)>> = Mutex::new(None);

    pub fn step(write: bool) -> Result<()> {
        let mut trouble = TROUBLE.lock().unwrap();
        let Some((_, kind, n)) = trouble.as_mut().filter(|(t, ..)| *t == std::thread::current().id()) else {
            return Ok(());
        };
        match (*kind, *n) {
            (Trouble::Full, _) if !write => {}
            (Trouble::Full, 0) => bail!("the disk is full"),
            (Trouble::Crash, 0) => {
                *trouble = None;
                drop(trouble);
                std::panic::resume_unwind(Box::new("the power went"));
            }
            _ => *n -= 1,
        }
        Ok(())
    }

    /// Runs `f` with trouble at its `n`th step; None when that came before it was done.
    fn with_trouble<T>(kind: Trouble, n: usize, f: impl FnOnce() -> Result<T>) -> Option<T> {
        *TROUBLE.lock().unwrap() = Some((std::thread::current().id(), kind, n));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        *TROUBLE.lock().unwrap() = None;
        r.ok().and_then(Result::ok)
    }

    /// Whether this is test `name` in a process of its own, where it may seal: there is one xtermium a process,
    /// and the other tests use it side by side. Else it runs there, and this is false once it has passed.
    pub fn alone(name: &str) -> bool {
        const ALONE: &str = "XTERMIUM_TEST_ALONE";
        if std::env::var(ALONE).is_ok_and(|n| n == name) {
            return true;
        }
        let mut test = std::process::Command::new(std::env::current_exe().unwrap());
        let out = test.args([name, "--exact", "--nocapture"]).env(ALONE, name).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        false
    }

    const PASSWORD: &str = "correct horse";
    const PASSPHRASE: &str = "battery staple, twelve";
    fn one() -> Key {
        Key::new([1; 32])
    }

    /// An account's.
    fn two() -> Key {
        Key::new([2; 32])
    }

    fn password() -> With {
        With::Password(PASSWORD.to_string().into())
    }

    fn passphrase() -> With {
        With::Passphrase(PASSPHRASE.to_string().into())
    }

    /// Every file of the data folder, by name.
    pub fn files() -> BTreeMap<String, Vec<u8>> {
        let all = std::fs::read_dir(config::dir()).into_iter().flatten().flatten().filter(|e| e.path().is_file());
        all.map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect()
    }

    /// The data folder holds exactly `files`, and the credential store `key`.
    fn put(files: &BTreeMap<String, Vec<u8>>, key: Option<&Key>) {
        let dir = config::dir();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        config::forget_keys(&config::entries(&dir));
        if let Some(k) = key {
            assert!(config::put_key(&dir, k));
        }
    }

    /// The process ends, and another starts on the same folder: what is in memory now opens nothing any more.
    fn restart() -> KeyState {
        reopened();
        *OWN.lock().unwrap() = None;
        shield::seal(None);
        shield::unseal(&one());
        let state = config::init_key();
        if matches!(state, KeyState::Sealed) {
            start();
        }
        state
    }

    /// Opens a sealed one as main.rs does; the key it has then.
    fn open_up(with: &With) -> Result<Key> {
        open(with)?;
        let sessions = within(|| config::read("sessions"))?;
        assert!(config::key().is_err(), "nobody else has the key before the data is there");
        reopened();
        assert_eq!(sessions, "the sessions");
        config::key()
    }

    /// A folder with some data under key `one`, and a recovery passphrase.
    fn folder() -> BTreeMap<String, Vec<u8>> {
        put(&BTreeMap::new(), None);
        config::set_key(one());
        for (name, text) in [
            ("sessions", "the sessions"),
            ("settings", "the settings"),
            ("lock", ""),
            ("send-0123456789abcdef", "a list"),
        ] {
            config::write(name, text).unwrap();
        }
        config::set_recovery(PASSPHRASE, "").unwrap();
        assert!(config::put_key(&config::dir(), &one())); // gives the folder its id
        files()
    }

    fn all_there() {
        for (name, text) in
            [("sessions", "the sessions"), ("settings", "the settings"), ("send-0123456789abcdef", "a list")]
        {
            assert_eq!(config::read(name).unwrap(), text, "{name}");
        }
    }

    fn in_store() -> bool {
        config::stored_keys(&config::dir()).iter().any(|k| *k == one() || *k == two())
    }

    /// Wherever the power goes while Seal is turned on, or off again, the next start opens the data: by itself
    /// while the credential store has the key, with the password or the passphrase once it may not.
    #[test]
    fn turning_it_on_and_off_survives_a_crash_anywhere() {
        if !alone("seal::tests::turning_it_on_and_off_survives_a_crash_anywhere") {
            return;
        }
        let before = folder();
        let mut sealed = None;
        for n in 0.. {
            put(&before, Some(&one()));
            assert!(matches!(restart(), KeyState::Ready));
            let done = with_trouble(Trouble::Crash, n, || turn_on(PASSWORD, ""));
            assert!(there(&config::dir()) || in_store(), "step {n}: the key is somewhere");
            for with in [password(), passphrase()] {
                match restart() {
                    KeyState::Sealed => {
                        assert!(config::key().is_err() && at_start());
                        assert!(open_up(&with).unwrap() == one(), "step {n}");
                        assert!(!in_store() && on(), "step {n}: what the crash left is taken out");
                    }
                    KeyState::Ready => assert!(config::key().unwrap() == one() && !on(), "step {n}"),
                    KeyState::Locked { .. } => panic!("step {n}: no key"),
                }
                all_there();
            }
            if done.is_some() {
                assert!(n > 3, "the steps are looked at");
                sealed = Some(files());
                break;
            }
        }
        let sealed = sealed.unwrap();
        for n in 0.. {
            put(&sealed, None);
            restart();
            open_up(&password()).unwrap();
            let done = with_trouble(Trouble::Crash, n, || turn_off(""));
            match restart() {
                KeyState::Sealed => assert!(done.is_none() && open_up(&password()).unwrap() == one(), "step {n}"),
                KeyState::Ready => assert!(config::key().unwrap() == one() && !on(), "step {n}"),
                KeyState::Locked { .. } => panic!("step {n}: no key"),
            }
            all_there();
            if done.is_some() {
                assert!(in_store() && !on());
                break;
            }
        }
    }

    /// A full disk, or a credential store that lets nothing go, leaves it off, with everything as it was.
    #[test]
    fn turning_it_on_can_fail_and_changes_nothing() {
        if !alone("seal::tests::turning_it_on_can_fail_and_changes_nothing") {
            return;
        }
        let before = folder();
        assert!(with_trouble(Trouble::Full, 0, || turn_on(PASSWORD, "")).is_none());
        let as_it_was =
            || files().into_iter().filter(|(n, _)| !n.ends_with(".tmp")).collect::<BTreeMap<_, _>>() == before;
        assert!(as_it_was() && in_store() && !on());

        config::keychain::STUCK.store(true, Relaxed);
        assert!(turn_on(PASSWORD, "").is_err() && !on() && in_store());
        config::keychain::STUCK.store(false, Relaxed);
        all_there();

        // Without a passphrase a forgotten password would lose everything.
        std::fs::remove_file(config::dir().join(config::RECOVERY)).unwrap();
        assert!(turn_on(PASSWORD, "").unwrap_err().to_string().contains("recovery passphrase") && !on());
    }

    /// recovery.key has to open the data there is before the credential store gives the key up: it can be of the key
    /// the data had before, damaged, or from a version that doesn't say what it opens.
    #[test]
    fn the_passphrase_has_to_open_the_data_first() {
        if !alone("seal::tests::the_passphrase_has_to_open_the_data_first") {
            return;
        }
        folder();
        let file = config::dir().join(config::RECOVERY);
        let refused = |passphrase: &str| {
            let e = turn_on(PASSWORD, passphrase).unwrap_err().to_string();
            assert!(!on() && in_store(), "{e}");
            e
        };
        let good = std::fs::read_to_string(&file).unwrap();
        let of = |k: &Key| toml::to_string(&vault::wrap(PASSPHRASE, k).unwrap()).unwrap();
        for text in [of(&two()), good[..40].to_string(), String::new()] {
            std::fs::write(&file, &text).unwrap();
            refused("");
            refused(PASSPHRASE);
            // A first password then locks, and doesn't seal by itself.
            config::write("lock", "").unwrap();
            crate::lock::start();
            crate::lock::set(crate::lock::Change::Password { secret: PASSWORD.into() }, 0).unwrap();
            assert!(!on() && in_store());
        }
        // One that only the passphrase can tell of.
        let old = vault::Recovery { proof: None, ..toml::from_str(&good).unwrap() };
        std::fs::write(&file, toml::to_string(&old).unwrap()).unwrap();
        assert!(refused("").starts_with("Enter your recovery passphrase"));
        refused("another passphrase");
        turn_on(PASSWORD, PASSPHRASE).unwrap();
        assert!(on() && !in_store());
    }

    /// A credential store that is locked doesn't say that it has the key: Seal isn't turned on then, and an opening
    /// says that the key may still be there.
    #[test]
    fn a_locked_credential_store_isnt_an_empty_one() {
        if !alone("seal::tests::a_locked_credential_store_isnt_an_empty_one") {
            return;
        }
        let before = folder();
        let locked = |on| config::keychain::LOCKED.store(on, Relaxed);
        locked(true);
        assert!(turn_on(PASSWORD, "").unwrap_err().to_string().contains("credential store can't be read") && !on());
        locked(false);
        assert!(in_store() && files() == before);
        turn_on(PASSWORD, "").unwrap();
        assert!(config::put_key(&config::dir(), &one())); // (by an older version)
        for with in [password(), passphrase()] {
            restart();
            locked(true);
            assert!(open(&with).unwrap().is_some_and(|n| n.contains("credential store")));
            reopened();
            locked(false);
        }
        restart();
        assert!(open(&password()).unwrap().is_none() && !in_store());
    }

    /// The folder goes away, or only seal.key: Seal is on all the same, and nothing is taken from memory that
    /// couldn't be brought back. Turning it off still works.
    #[test]
    fn without_its_file_it_stays_on_and_doesnt_seal() {
        if !alone("seal::tests::without_its_file_it_stays_on_and_doesnt_seal") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        ready().unwrap();
        std::fs::remove_file(config::dir().join(FILE)).unwrap();
        assert!(on() && ready().is_err());
        turn_off("").unwrap();
        assert!(!on() && in_store() && matches!(restart(), KeyState::Ready));
        all_there();
    }

    /// A computer without a credential store: seal.key is what opens it, and the passphrase has to be known for
    /// that to be given up.
    #[test]
    fn without_a_credential_store() {
        if !alone("seal::tests::without_a_credential_store") {
            return;
        }
        let before = folder();
        config::keychain::NONE.store(true, Relaxed);
        put(&before, None);
        assert!(matches!(restart(), KeyState::Locked { recoverable: true }));
        config::unlock(PASSPHRASE).unwrap();
        assert!(config::no_keychain());
        turn_on(PASSWORD, "").unwrap();
        assert!(!config::no_keychain());
        restart();
        assert!(open_up(&password()).unwrap() == one());
        for wrong in ["", PASSWORD] {
            assert!(turn_off(wrong).is_err() && on());
        }
        turn_off(PASSPHRASE).unwrap();
        assert!(!on() && config::no_keychain());
        assert!(matches!(restart(), KeyState::Locked { recoverable: true }));
        config::unlock(PASSPHRASE).unwrap();
        all_there();
    }

    /// A wrong password or passphrase opens nothing and changes nothing, and the next try waits, also after a
    /// restart.
    #[test]
    fn a_wrong_password_opens_nothing_and_counts() {
        if !alone("seal::tests::a_wrong_password_opens_nothing_and_counts") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        let sealed = files();
        restart();
        crate::lock::start_sealed();
        assert!(crate::lock::is_locked());
        let wrong =
            || crate::lock::guess(|| open(&With::Password("wrong horse".to_string().into()))).unwrap_err().to_string();
        for _ in 0..5 {
            assert_eq!(wrong(), "Wrong password.");
            assert!(sealed.iter().all(|(n, b)| files()[n] == *b) && config::key().is_err());
        }
        assert_eq!(tries().0, 5);
        assert!(wrong().starts_with("Too many"));
        restart();
        crate::lock::start_sealed();
        assert!(wrong().starts_with("Too many"), "still waiting after a restart");
        assert!(open(&With::Passphrase(PASSWORD.to_string().into())).is_err() && config::key().is_err());
        // The passphrase doesn't wait for the password's tries, and ends them.
        assert!(open_up(&passphrase()).unwrap() == one());
        assert_eq!((tries().0, config::dir().join(TRIES).exists()), (0, false));
    }

    /// The data key changes (joining an account) with Seal on: wherever the power goes, the password opens
    /// everything afterwards, and so does the passphrase that the recovery key on the disk is under.
    #[test]
    fn a_new_data_key_survives_a_crash_anywhere() {
        if !alone("seal::tests::a_new_data_key_survives_a_crash_anywhere") {
            return;
        }
        const THEIRS: &str = "the account's passphrase";
        folder();
        turn_on(PASSWORD, "").unwrap();
        let (sealed, theirs) = (files(), toml::to_string(&vault::wrap(THEIRS, &two()).unwrap()).unwrap());
        let mut seen = (false, false);
        for n in 0.. {
            put(&sealed, None);
            restart();
            open_up(&password()).unwrap();
            let done = with_trouble(Trouble::Crash, n, || config::rekey(two(), Some(&theirs)));
            let crashed = files();
            // Each of the three ways in, from the folder as the crash left it.
            let mut opened = 0;
            for with in [password(), passphrase(), With::Passphrase(THEIRS.to_string().into())] {
                put(&crashed, None);
                assert!(matches!(restart(), KeyState::Sealed), "step {n}");
                let Ok(key) = open_up(&with) else { continue };
                opened += 1;
                all_there();
                let changed = key == two();
                assert!(changed || key == one(), "step {n}");
                (seen.0, seen.1) = (seen.0 | changed, seen.1 | !changed);
                // It is one thing or the other now, and the recovery key goes with it.
                assert_eq!(Keys::read(&config::dir()).unwrap().data.len(), 1, "step {n}");
                let goes = config::recover(if changed { THEIRS } else { PASSPHRASE });
                assert!(goes.is_ok_and(|k| k == key), "step {n}: the recovery key is of the data key");
                assert!(config::keys().unwrap().contains(&one()), "step {n}: earlier logs still open");
            }
            assert_eq!(opened, 2, "step {n}: the password, and one passphrase");
            if done.is_some() {
                break;
            }
        }
        assert_eq!(seen, (true, true));

        // A full disk: still open, and after a restart with room again all is well. Until then nobody is told that
        // there is nothing in a file, and writes that.
        let mut half = false;
        for n in 0..6 {
            put(&sealed, None);
            restart();
            open_up(&password()).unwrap();
            let _ = with_trouble(Trouble::Full, n, || config::rekey(two(), Some(&theirs)));
            half |= halfway();
            for name in ["sessions", "settings", "send-0123456789abcdef"] {
                assert!(config::read_to_change(name).map_or(halfway(), |text| !text.is_empty()), "step {n}: {name}");
            }
            restart();
            open_up(&password()).unwrap();
            all_there();
            turn_off("").unwrap();
            assert!(matches!(restart(), KeyState::Ready));
            all_there();
        }
        assert!(half, "one of them was cut short halfway");
    }

    /// An older xtermium doesn't know seal.key: given the passphrase it puts the key back in the credential
    /// store, and may change it.
    #[test]
    fn an_older_version_in_between() {
        if !alone("seal::tests::an_older_version_in_between") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        // It only opened the data.
        assert!(config::put_key(&config::dir(), &one()));
        assert!(matches!(restart(), KeyState::Sealed), "sealed, whatever the store has");
        assert!(open_up(&password()).unwrap() == one() && !in_store());

        // It joined an account, too.
        for (name, text) in [
            ("sessions", "the sessions"),
            ("settings", "the settings"),
            ("lock", ""),
            ("send-0123456789abcdef", "a list"),
        ] {
            config::write_plain(
                &config::dir().join(format!("{name}.xtm")),
                &vault::seal(&two(), name, text.as_bytes()),
            )
            .unwrap();
        }
        let theirs = toml::to_string(&vault::wrap(PASSPHRASE, &two()).unwrap()).unwrap();
        config::write_plain(&config::dir().join(config::RECOVERY), theirs.as_bytes()).unwrap();
        let changed = files();
        assert!(config::put_key(&config::dir(), &two()));
        restart();
        assert!(open_up(&password()).unwrap() == two() && !in_store(), "the store's key is taken over");
        restart();
        assert!(open_up(&password()).unwrap() == two(), "and kept in seal.key");
        // The store lost it since: the passphrase opens it, and Seal is off, seal.key kept aside.
        put(&changed, None);
        restart();
        assert!(open(&password()).unwrap_err().to_string().contains("recovery passphrase") && there(&config::dir()));
        assert!(open(&passphrase()).unwrap().unwrap().contains("Seal is off"));
        reopened();
        all_there();
        assert!(!on() && in_store() && config::dir().join("seal.key.unreadable").exists());
    }

    /// An older xtermium that had neither password nor passphrase started over, and leaves seal.key behind: what was
    /// kept since opens by its key in the credential store, and seal.key is set aside.
    #[test]
    fn an_older_version_that_started_over() {
        if !alone("seal::tests::an_older_version_that_started_over") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        let dir = config::dir();
        let sealed = std::fs::read(dir.join(FILE)).unwrap();
        // With seal.key's own key in the store (a crash as it was turned on) it is sealed all the same.
        std::fs::remove_file(dir.join(config::RECOVERY)).unwrap();
        assert!(config::put_key(&dir, &one()));
        assert!(matches!(restart(), KeyState::Sealed) && there(&dir));

        for (name, text) in [
            ("sessions", "the sessions"),
            ("settings", "the settings"),
            ("lock", ""),
            ("send-0123456789abcdef", "a list"),
        ] {
            config::write_plain(&dir.join(format!("{name}.xtm")), &vault::seal(&two(), name, text.as_bytes())).unwrap();
        }
        for file in [sealed, b"junk".to_vec()] {
            std::fs::write(dir.join(FILE), &file).unwrap();
            assert!(config::put_key(&dir, &two()));
            assert!(matches!(restart(), KeyState::Ready) && !on());
            assert!(config::key().unwrap() == two());
            all_there();
        }
        assert!(files().contains_key("seal.key.unreadable") && files().contains_key("seal.key.unreadable-2"));
    }

    /// seal.key damaged: the passphrase still opens everything.
    #[test]
    fn a_damaged_file_leaves_the_passphrase() {
        if !alone("seal::tests::a_damaged_file_leaves_the_passphrase") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        std::fs::write(config::dir().join(FILE), "junk").unwrap();
        assert!(matches!(restart(), KeyState::Sealed));
        assert!(open(&password()).unwrap_err().to_string().contains("recovery passphrase"));
        assert!(open_up(&passphrase()).unwrap() == one() && in_store());
        assert!(matches!(restart(), KeyState::Ready));
        all_there();
    }

    /// The lock's password changes with Seal on: one of the two opens it, whenever the power goes, and the lock
    /// then has the same one. With it gone, so is Seal.
    #[test]
    fn another_password() {
        use crate::lock::{Change, Proof};
        if !alone("seal::tests::another_password") {
            return;
        }
        const NEW: &str = "another horse";
        let set = |p: &str| crate::lock::set(Change::Password { secret: p.into() }, 0);
        let unlock = |p: &str| crate::lock::unlock(Proof::Password { secret: p.into() }, 0);
        folder();
        config::write("lock", "").unwrap();
        crate::lock::start();
        set(PASSWORD).unwrap();
        assert!(on(), "a first password, with a recovery passphrase there, seals");
        let sealed = files();
        for n in 0.. {
            put(&sealed, None);
            restart();
            open_up(&password()).unwrap();
            crate::lock::start();
            unlock(PASSWORD).unwrap();
            let done = with_trouble(Trouble::Crash, n, || set(NEW));
            restart();
            let new = open(&With::Password(NEW.to_string().into())).is_ok();
            assert!(new || open(&password()).is_ok(), "step {n}");
            assert!(new || done.is_none());
            within(crate::lock::start);
            reopened();
            let now = if new { NEW } else { PASSWORD };
            crate::lock::opened(Some(now));
            assert!(crate::lock::lock() && unlock(now).is_ok(), "step {n}: the lock has the same one");
            all_there();
            if done.is_some() {
                break;
            }
        }
        for n in 0..3 {
            let before = files();
            let done = with_trouble(Trouble::Full, n, || set(PASSWORD));
            assert!(done.is_some() || files()[FILE] == before[FILE], "a full disk changes neither");
            restart();
            let now = if done.is_some() { PASSWORD } else { NEW };
            open_up(&With::Password(now.to_string().into())).unwrap();
            crate::lock::start();
            crate::lock::opened(Some(now)); // (Where even the lock's old file couldn't be put back.)
            assert!(crate::lock::lock());
            unlock(now).unwrap();
            if done.is_some() {
                break;
            }
        }
        // A PIN confirms it's you, but doesn't open what is being sealed.
        crate::lock::set(Change::Pin { secret: "1234".into() }, 0).unwrap();
        let pin = || crate::lock::unlock(Proof::Pin { secret: "1234".into() }, 0);
        assert!(pin().is_ok());
        assert!(crate::lock::set(Change::After { after: "never".into() }, 0).is_err());
        assert!(crate::lock::lock() && pin().is_err());
        unlock(PASSWORD).unwrap();
        // The passphrase, changed: it opens the same.
        config::set_recovery(NEW, PASSPHRASE).unwrap();
        restart();
        assert!(open(&passphrase()).is_err() && open_up(&With::Passphrase(NEW.to_string().into())).unwrap() == one());
        crate::lock::start();
        unlock(PASSWORD).unwrap();
        set("").unwrap();
        assert!(!on() && in_store());
        assert!(
            crate::lock::set(Change::Seal { on: true, secret: PASSWORD.into(), passphrase: String::new() }, 0).is_err(),
            "no password"
        );
        assert!(matches!(restart(), KeyState::Ready));
        all_there();
    }

    /// Starting over from a sealed start sets seal.key aside with what it opens.
    #[test]
    fn starting_over() {
        if !alone("seal::tests::starting_over") {
            return;
        }
        folder();
        turn_on(PASSWORD, "").unwrap();
        let sealed = files();
        for n in 0.. {
            put(&sealed, None);
            restart();
            crate::lock::start_sealed();
            let done = with_trouble(Trouble::Crash, n, config::start_over);
            let aside = |f: &str| files().get(&format!("{f}.unreadable")).or(files().get(f)) == sealed.get(f);
            assert!(["sessions.xtm", "recovery.key", FILE].iter().all(|f| aside(f)), "step {n}: kept");
            if done.is_some() {
                reopened();
                assert!(!on() && config::key().is_ok() && config::read("sessions").unwrap().is_empty());
                break;
            }
            assert!(!matches!(restart(), KeyState::Locked { .. }), "step {n}");
        }
    }
}
