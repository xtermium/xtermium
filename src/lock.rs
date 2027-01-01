//! The lock (Settings › Security › Lock), for stepping away from the computer: every window hides
//! behind a lock screen until a password, a PIN, a passkey or Windows Hello opens it, while the
//! sessions keep running behind it. It locks on request (the `lock` action and the menus' Lock) and,
//! by the one choice in Settings, when xtermium starts and also after a while without input or when
//! the computer locks or sleeps, or never by itself. Its settings are `lock.xtm`, on this device only: hashes and
//! the passkey's public key, which never go to the UI. Changing them takes an unlock first, unless
//! none is set yet.
//!
//! With Seal (seal.rs), locking also takes the data out of reach, and then only the password opens it: a
//! PIN, a passkey and Windows Hello say who is there, but no key can be made of them.
//!
//! It guards automation too: while it's locked `automation::call` refuses every tool, for MCP
//! clients and the `xtermium` command line alike (only the MCP handshake and tool list answer), unless
//! `agents` says that they go on.

use crate::seal;
use crate::vault;
use anyhow::{Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How long an unlock lets the lock's settings change.
const CHANGES: Duration = Duration::from_secs(5 * 60);
/// How long a passkey has to answer its challenge.
const ANSWER: Duration = Duration::from_secs(3 * 60);

#[derive(Serialize, Deserialize, Default, Clone)]
struct Config {
    /// The password and the PIN as `vault::hash_secret` made them; "" for none.
    #[serde(default)]
    password: String,
    #[serde(default)]
    pin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passkey: Option<Passkey>,
    /// Windows Hello: a face, a fingerprint, or Windows' own PIN.
    #[serde(default)]
    biometrics: bool,
    /// Minutes without input before it locks; 0 for none.
    #[serde(default)]
    idle: u32,
    /// It locks when the computer locks or sleeps. Beside `idle`, not instead of it in one new
    /// field, so that an older version still reads the file.
    #[serde(default)]
    system: bool,
    /// It never locks by itself, not even at start.
    #[serde(default)]
    never: bool,
    /// AI assistants and the command line go on while it's locked. Not in a file from before there was this
    /// choice: an update loosens nothing.
    #[serde(default)]
    agents: bool,
    /// Wrong passwords and PINs in a row, and when the last one was (Unix seconds): kept, so that
    /// quitting doesn't end the wait.
    #[serde(default)]
    fails: u32,
    #[serde(default)]
    tried: u64,
}

/// How long the next try waits after `fails` wrong ones in a row.
fn wait_after(fails: u32) -> Option<Duration> {
    (fails >= 5).then(|| Duration::from_secs(30 << (fails - 5).min(5)))
}

/// What is left of that wait at `now`, for one that began at `tried`. Never more than the whole
/// wait, wherever the clock was set since.
fn wait_left(fails: u32, tried: u64, now: u64) -> Option<Duration> {
    wait_after(fails)?.checked_sub(Duration::from_secs(now.saturating_sub(tried))).filter(|d| !d.is_zero())
}

fn unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Config {
    fn any(&self) -> bool {
        !self.password.is_empty() || !self.pin.is_empty() || self.passkey.is_some() || self.biometrics
    }

    /// When it locks, as Settings' list says it: minutes without input, "system", "restart" or
    /// "never".
    fn after(&self) -> String {
        match (self.idle, self.system, self.never) {
            (0, true, _) => "system".into(),
            (0, _, true) => "never".into(),
            (0, ..) => "restart".into(),
            (minutes, ..) => minutes.to_string(),
        }
    }

    fn set_after(&mut self, after: &str) -> Result<()> {
        (self.idle, self.system, self.never) = match after {
            "system" => (0, true, false),
            "never" => (0, false, true),
            "restart" => (0, false, false),
            minutes => (minutes.parse::<u32>()?.clamp(1, 24 * 60), false, false),
        };
        Ok(())
    }

    fn at_start(&self) -> bool {
        self.any() && !self.never
    }

    /// Whether it locks by itself now: `idle` is the time without input, `slept` how long the
    /// computer has just slept (zero if it hasn't), `left` that it was just locked.
    fn due(&self, idle: Option<Duration>, slept: Duration, left: bool) -> bool {
        let after = Duration::from_secs(u64::from(self.idle) * 60);
        // Sleep counts toward a time by itself: the idle clock stands still in it (Linux), or the
        // key that woke the computer has already reset it.
        self.any()
            && (self.system && (left || !slept.is_zero())
                || self.idle > 0 && (slept >= after || idle.is_some_and(|i| i >= after)))
    }
}

/// A WebAuthn credential the window made (`navigator.credentials.create`).
#[derive(Serialize, Deserialize, Clone)]
struct Passkey {
    /// Its id, base64url.
    id: String,
    /// COSE algorithm: -7 ES256, -8 EdDSA, -257 RS256.
    alg: i32,
    /// The public key as a SubjectPublicKeyInfo, base64.
    key: String,
    /// The relying party id and origin it was made for: the window's.
    rp: String,
    origin: String,
}

#[derive(Default)]
struct State {
    config: Config,
    /// lock.xtm is there but couldn't be read, so `config` isn't what it says: nothing is saved over it.
    unread: bool,
    locked: bool,
    /// The last unlock: the lock's settings can change for a while after it.
    confirmed: Option<Instant>,
    /// The challenge a passkey is to sign, and when it was made.
    challenge: Option<(Vec<u8>, Instant)>,
    /// Until when the next try waits.
    wait: Option<Instant>,
    /// The last input the window reported: idle time where the OS doesn't tell (`os_idle`).
    active: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE.lock().unwrap().get_or_insert_with(Default::default))
}

/// The stored data can be read (xtermium started, or the recovery passphrase opened it): the
/// lock's settings load, and it locks if there is a way to unlock. Settings that can't be read are
/// set aside, and there is no lock then (not opening at all would shut the person out of their
/// data); returns what to tell them.
pub fn start() -> Option<String> {
    let read = crate::config::read("lock").and_then(|t| Ok(toml::from_str::<Config>(&t)?));
    let mut unread = false;
    let (mut config, notice) = match read {
        Ok(c) => (c, None),
        Err(e) => (
            Config::default(),
            Some(match crate::config::set_aside("lock") {
                Ok(kept) => format!(
                    "The lock settings couldn't be read ({e:#}), so there is no lock now: set it again in Settings › Security. The old file is kept as {kept}."
                ),
                Err(_) => {
                    unread = true;
                    format!(
                        "The lock settings couldn't be read ({e:#}), so xtermium doesn't lock by itself now. Restart it to try again."
                    )
                }
            }),
        ),
    };
    // The clock was set back since: the wait begins now, once, not again at every start.
    if config.tried > unix() {
        config.tried = unix();
        let _ = toml::to_string(&config).map(|t| crate::config::write("lock", &t));
    }
    let wait = wait_left(config.fails, config.tried, unix()).map(|d| Instant::now() + d);
    *STATE.lock().unwrap() =
        Some(State { locked: seal::sealed() || config.at_start(), config, unread, wait, active: Some(Instant::now()), ..Default::default() });
    notice
}

/// What the UI shows: the ways to unlock that are set (never their secrets) and the state.
#[derive(Serialize)]
pub struct Info {
    password: bool,
    pin: bool,
    /// The passkey's credential id and relying party, for `navigator.credentials.get`.
    passkey: Option<(String, String)>,
    biometrics: bool,
    /// Locking seals (seal.rs), and it is sealed now.
    seal: bool,
    sealed: bool,
    /// Why it isn't, though it was to be (`seal::trouble`); "" if nothing went wrong.
    trouble: String,
    /// Sealed since xtermium started: nothing runs behind the lock screen, and starting over is allowed.
    at_start: bool,
    /// There is a recovery passphrase, which Seal needs.
    recovery: bool,
    /// It is known to open the data; else turning on Seal takes it too.
    proved: bool,
    /// AI assistants go on while it's locked (`Config::agents`).
    agents: bool,
    /// When it locks by itself (`Config::after`).
    after: String,
    /// This computer says when it's locked, so "When the computer locks or sleeps" works fully.
    system: bool,
    locked: bool,
    /// Unlocked lately: the lock's settings can change now.
    confirmed: bool,
    /// Windows Hello is set up on this computer.
    hello: bool,
}

pub fn info() -> Info {
    let hello = hello_available();
    let system = screen_locked().is_some();
    let (seal, sealed, recovery) = (seal::on(), seal::sealed(), crate::config::has_recovery());
    let proved = crate::config::key().is_ok_and(|k| crate::config::recovery_proved(&k));
    with(|s| {
        let c = &s.config;
        Info {
            seal,
            sealed,
            trouble: seal::trouble(),
            at_start: sealed && seal::at_start(),
            recovery,
            proved,
            agents: c.agents,
            // (What opens seal.key, also where lock.xtm can't be read yet.)
            password: seal || sealed || !c.password.is_empty(),
            pin: !c.pin.is_empty(),
            passkey: c.passkey.as_ref().map(|p| (p.id.clone(), p.rp.clone())),
            biometrics: c.biometrics,
            after: c.after(),
            system,
            locked: s.locked,
            confirmed: !c.any() || s.confirmed.is_some_and(|t| t.elapsed() < CHANGES),
            hello,
        }
    })
}

/// Whether the person unlocked a moment ago, or there is no lock: they may change it, and take a saved
/// password out.
pub fn confirmed() -> bool {
    with(|s| !s.locked && (!s.config.any() || s.confirmed.is_some_and(|t| t.elapsed() < CHANGES)))
}

pub fn is_locked() -> bool {
    with(|s| s.locked)
}

/// Whether AI assistants and the command line go on while it's locked.
pub fn agents_go_on() -> bool {
    with(|s| s.config.agents)
}

/// Locks, if there is a way to unlock; says whether it's locked.
pub fn lock() -> bool {
    let sealed = seal::on() || seal::sealed();
    with(|s| {
        s.locked = sealed || s.config.any();
        s.confirmed = None;
        s.locked
    })
}

/// A start that finds seal.key: locked, with nothing of lock.xtm to go by but how many passwords were wrong.
pub fn start_sealed() {
    let (fails, tried) = seal::tries();
    // A clock set back since: as in `start`.
    let config = Config { fails, tried: tried.min(unix()), ..Default::default() };
    if config.tried != tried {
        seal::keep_tries(config.fails, config.tried);
    }
    let wait = wait_left(config.fails, config.tried, unix()).map(|d| Instant::now() + d);
    *STATE.lock().unwrap() =
        Some(State { locked: true, config, wait, active: Some(Instant::now()), ..Default::default() });
}

/// Lets `check` look at a password for what is sealed: not while the next try waits, and a wrong one
/// (`seal::Wrong`) counts as any other.
pub fn guess<T>(check: impl FnOnce() -> Result<T>) -> Result<T> {
    waited()?;
    let r = check();
    if r.as_ref().is_err_and(|e| e.is::<seal::Wrong>()) {
        count(false);
    }
    r
}

/// xtermium isn't sealed any more, and lock.xtm read again: unlocked, by `password` if it was that.
pub fn opened(password: Option<&str>) {
    // lock.xtm can be older than seal.key (a crash between the two, or it was lost): seal.key's is the one.
    let kept = with(|s| s.config.password.clone());
    let hash = password.filter(|p| !vault::check_secret(p, &kept)).and_then(|p| vault::hash_secret(p).ok());
    with(|s| {
        let before = s.config.fails;
        (s.locked, s.confirmed, s.wait, s.config.fails, s.config.tried) = (false, Some(Instant::now()), None, 0, 0);
        if hash.is_some() || before != 0 {
            s.config.password = hash.unwrap_or(std::mem::take(&mut s.config.password));
            keep(s);
        }
    });
}

/// The window saw input (keys, the pointer).
pub fn activity() {
    with(|s| s.active = Some(Instant::now()));
}

/// What the loop that locks by itself saw on its last turn.
#[derive(Default)]
pub struct Watch {
    /// The wall clock and the time awake (`awake`).
    at: Option<(SystemTime, Duration)>,
    /// The computer was locked.
    away: bool,
}

/// How long the computer slept between two readings of the wall clock and of a clock that stands
/// still in sleep; zero if it didn't. The slack is for a clock that is being set right.
fn slept(before: (SystemTime, Duration), now: (SystemTime, Duration)) -> Duration {
    let wall = now.0.duration_since(before.0).unwrap_or_default();
    let gap = wall.saturating_sub(now.1.saturating_sub(before.1));
    if gap > Duration::from_secs(15) { gap } else { Duration::ZERO }
}

/// One turn of the loop: locks when the choice in Settings says so; true when this locked it.
pub fn idle_check(watch: &mut Watch) -> bool {
    let now = (SystemTime::now(), awake());
    let slept = watch.at.replace(now).map_or(Duration::ZERO, |before| slept(before, now));
    // The system is asked only for the choice that needs it. Only the moment it locks counts: a
    // desktop that goes on saying "locked" doesn't lock xtermium again after each unlock.
    let away = with(|s| s.config.any() && s.config.system) && screen_locked() == Some(true);
    let left = away && !watch.away;
    watch.away = away;
    let idle = os_idle().or_else(|| with(|s| s.active.map(|a| a.elapsed())));
    with(|s| {
        let due = !s.locked && s.config.due(idle, slept, left);
        if due {
            (s.locked, s.confirmed) = (true, None);
        }
        due
    })
}

/// The computer is about to sleep: locks where the choice in Settings says so; true when this locked it.
#[cfg(any(windows, test))]
pub fn sleeping() -> bool {
    with(|s| {
        let due = !s.locked && s.config.any() && s.config.system;
        if due {
            (s.locked, s.confirmed) = (true, None);
        }
        due
    })
}

/// Has Windows run `f` each time before the computer sleeps, and wait for it: it gives about 2 seconds.
/// ponytail: Windows only. Elsewhere a sleep is seen as the computer wakes (`slept`), which memory written to
/// the disk meanwhile was not sealed for; logind's PrepareForSleep and macOS' willSleep would tell it before.
#[cfg(windows)]
pub fn before_sleep(f: impl Fn() + Send + Sync + 'static) {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PowerRegisterSuspendResumeNotification};
    use windows::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_APMSUSPEND};
    static TELL: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();
    unsafe extern "system" fn told(_: *const c_void, what: u32, _: *const c_void) -> u32 {
        if what == PBT_APMSUSPEND
            && let Some(f) = TELL.get()
        {
            // (A panic can't go through Windows.)
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        }
        0
    }
    if TELL.set(Box::new(f)).is_err() {
        return;
    }
    // For as long as xtermium runs, both of them.
    let to =
        Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(told), Context: std::ptr::null_mut() }));
    let mut registered = std::ptr::null_mut();
    let _ = unsafe {
        PowerRegisterSuspendResumeNotification(
            DEVICE_NOTIFY_CALLBACK,
            HANDLE(std::ptr::from_mut(to).cast()),
            &mut registered,
        )
    };
}

/// Time since some fixed moment, not counting sleep.
#[cfg(windows)]
fn awake() -> Duration {
    // `Instant` counts sleep on Windows.
    let mut time = 0;
    // 100 ns units. It only fails without somewhere to write.
    let _ = unsafe { windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut time) };
    Duration::from_nanos(time * 100)
}

/// On Linux and macOS `Instant` stands still in sleep.
#[cfg(not(windows))]
fn awake() -> Duration {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed()
}

/// Whether the computer's session is locked; None where the system doesn't say.
#[cfg(windows)]
fn screen_locked() -> Option<bool> {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
        WTSSessionInfoEx,
    };
    let mut info = windows::core::PWSTR::null();
    let mut len = 0;
    unsafe {
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut len).ok()?;
        let flags = (len as usize >= size_of::<WTSINFOEXW>())
            .then(|| (*info.0.cast::<WTSINFOEXW>()).Data.WTSInfoExLevel1.SessionFlags);
        WTSFreeMemory(info.0.cast());
        flags.map(|f| f as u32 == WTS_SESSIONSTATE_LOCK)
    }
}

#[cfg(target_os = "macos")]
fn screen_locked() -> Option<bool> {
    use std::ffi::{c_char, c_void};
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        if session.is_null() {
            return None;
        }
        // 0x08000100: UTF-8. The key is there only while the screen is locked.
        let key = CFStringCreateWithCString(std::ptr::null(), c"CGSSessionScreenIsLocked".as_ptr(), 0x0800_0100);
        let locked = !CFDictionaryGetValue(session, key).is_null();
        CFRelease(key);
        CFRelease(session);
        Some(locked)
    }
}

/// logind's `LockedHint` and the screen saver, by whichever name the desktop gives it. Nothing is
/// started to answer (`NO_AUTO_START`).
#[cfg(target_os = "linux")]
fn screen_locked() -> Option<bool> {
    use gtk::{gio, glib::Variant, prelude::*};
    let ask = |bus: gio::BusType, name: &str, path: &str, face: &str, method: &str, args: Option<&Variant>| {
        let bus = gio::bus_get_sync(bus, gio::Cancellable::NONE).ok()?;
        let reply = bus.call_sync(
            Some(name),
            path,
            face,
            method,
            args,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            500,
            gio::Cancellable::NONE,
        );
        Some(reply.ok()?.child_value(0))
    };
    let hint = ("org.freedesktop.login1.Session", "LockedHint").to_variant();
    let logind = ask(
        gio::BusType::System,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&hint),
    )
    .and_then(|v| v.as_variant()?.get::<bool>());
    // A false hint is no answer: logind has one even where no lock program ever sets it.
    if logind == Some(true) {
        return logind;
    }
    ["freedesktop", "gnome", "cinnamon", "mate", "xfce"].iter().find_map(|desktop| {
        let name = format!("org.{desktop}.ScreenSaver");
        let path = format!("/org/{desktop}/ScreenSaver");
        ask(gio::BusType::Session, &name, &path, &name, "GetActive", None)?.get::<bool>()
    })
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn screen_locked() -> Option<bool> {
    None
}

/// A new challenge for a passkey to sign (an unlock) or to be made with, base64url.
pub fn challenge() -> String {
    let c = vault::random::<32>().to_vec();
    let text = URL_SAFE_NO_PAD.encode(&c);
    with(|s| s.challenge = Some((c, Instant::now())));
    text
}

fn taken_challenge() -> Result<Vec<u8>> {
    with(|s| s.challenge.take()).filter(|(_, at)| at.elapsed() < ANSWER).map(|(c, _)| c).ok_or_else(|| anyhow!("The passkey took too long. Try again."))
}

/// How the UI proves it's you.
#[derive(Deserialize)]
#[serde(tag = "with", rename_all = "lowercase")]
pub enum Proof {
    Password { secret: String },
    Pin { secret: String },
    /// A passkey's answer to `challenge()`: authenticator data, client data and signature, base64.
    Passkey { auth: String, client: String, sig: String },
    Biometrics,
}

/// Checks `proof`, then unlocks; the lock's settings can change for a while after. `hwnd`: the
/// window Windows Hello's question belongs to. Wrong passwords and PINs make the next try wait,
/// more each time from the fifth.
pub fn unlock(proof: Proof, hwnd: isize) -> Result<()> {
    let config = waited()?;
    // Locking with Seal on is sealing, also in the moment before it is done.
    let password = matches!(proof, Proof::Password { .. });
    ensure!(password || !(is_locked() && seal::on()), "{NEEDS_PASSWORD}");
    // Not a wrong try: there is nothing to guess, and it would make the first try at one set later wait.
    match &proof {
        Proof::Password { .. } => ensure!(!config.password.is_empty(), "No password is set."),
        Proof::Pin { .. } => ensure!(!config.pin.is_empty(), "No PIN is set."),
        _ => {}
    }
    let (ok, wrong) = match &proof {
        Proof::Password { secret } => (vault::check_secret(secret, &config.password), "Wrong password."),
        Proof::Pin { secret } => (vault::check_secret(secret, &config.pin), "Wrong PIN."),
        Proof::Passkey { auth, client, sig } => {
            let p = config.passkey.as_ref().ok_or_else(|| anyhow!("No passkey is set."))?;
            let key = STANDARD.decode(&p.key)?;
            assertion(p.alg, &key, &p.rp, &p.origin, &taken_challenge()?, &STANDARD.decode(auth)?, &STANDARD.decode(client)?, &STANDARD.decode(sig)?)?;
            (true, "")
        }
        Proof::Biometrics => {
            ensure!(config.biometrics, "Windows Hello isn't on.");
            (hello(hwnd)?, "Windows Hello didn't confirm it's you.")
        }
    };
    if ok || matches!(proof, Proof::Password { .. } | Proof::Pin { .. }) {
        count(ok);
    }
    ensure!(ok, "{wrong}");
    Ok(())
}

/// What is said to a PIN, a passkey or Windows Hello while xtermium is sealed.
pub const NEEDS_PASSWORD: &str = "xtermium is sealed: only your password or the recovery passphrase opens it.";

/// The settings as they are, unless the next try has to wait.
fn waited() -> Result<Config> {
    with(|s| match s.wait.filter(|w| *w > Instant::now()) {
        Some(w) => Err(anyhow!("Too many tries. Try again in {} s.", (w - Instant::now()).as_secs() + 1)),
        None => Ok(s.config.clone()),
    })
}

/// A right try unlocks, a wrong one makes the next wait.
fn count(ok: bool) {
    with(|s| {
        let before = s.config.fails;
        if ok {
            (s.locked, s.confirmed, s.wait, s.config.fails, s.config.tried) = (false, Some(Instant::now()), None, 0, 0);
        } else {
            (s.config.fails, s.config.tried) = (s.config.fails.saturating_add(1), unix());
            s.wait = wait_after(s.config.fails).map(|d| Instant::now() + d);
        }
        if s.config.fails != before {
            keep(s);
        }
    });
}

/// Writes what only has to outlive a restart; where it can't be written it is still held until xtermium quits.
fn keep(s: &State) {
    if seal::sealed() {
        return seal::keep_tries(s.config.fails, s.config.tried);
    }
    if s.unread {
        return;
    }
    let _ = toml::to_string(&s.config).map_err(Into::into).and_then(|t| crate::config::write("lock", &t));
}

/// A passkey just made in the window: its id (base64url), algorithm, public key and client
/// data (base64).
#[derive(Deserialize)]
pub struct NewPasskey {
    id: String,
    alg: i32,
    key: String,
    client: String,
}

/// A change to how it locks. An empty secret removes that way to unlock.
#[derive(Deserialize)]
#[serde(tag = "set", rename_all = "lowercase")]
pub enum Change {
    Password { secret: String },
    Pin { secret: String },
    Passkey { passkey: Option<NewPasskey> },
    Biometrics { on: bool },
    /// When it locks by itself (`Config::after`).
    After {
        after: String,
    },
    /// Whether locking seals. `secret`: the lock's password to turn it on; the recovery passphrase to turn it
    /// off on a computer with no credential store (`seal::turn_off` says so), else "". `passphrase`: the recovery
    /// one to turn it on, where it isn't known to open the data (`Info::proved`).
    Seal {
        on: bool,
        secret: String,
        #[serde(default)]
        passphrase: String,
    },
    /// AI assistants go on while it's locked.
    Agents {
        on: bool,
    },
}

pub fn set(change: Change, hwnd: isize) -> Result<()> {
    seal::check()?;
    let mut config = with(|s| {
        ensure!(
            !s.unread,
            "The lock settings couldn't be read, so nothing is saved over them. Restart xtermium to try again."
        );
        let free = !s.config.any() || s.confirmed.is_some_and(|t| t.elapsed() < CHANGES);
        free.then(|| s.config.clone()).ok_or_else(|| anyhow!("Confirm it's you first."))
    })?;
    let before = config.clone();
    // The password that seal.key is to open with from now on.
    let mut password = None;
    match change {
        Change::Password { secret } if secret.is_empty() => {
            // Nothing would open it.
            seal::turn_off("").map_err(|e| e.context("Turn Seal off first"))?;
            config.password.clear();
        }
        Change::Password { secret } => {
            ensure!(secret.chars().count() >= 8, "Use a password of at least 8 characters.");
            config.password = vault::hash_secret(&secret)?;
            if !before.any() {
                config.set_after(if screen_locked().is_some() { "system" } else { "15" })?;
            }
            password = Some(secret);
        }
        Change::Pin { secret } if secret.is_empty() => config.pin.clear(),
        Change::Pin { secret } => {
            ensure!((4..=12).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_digit()), "A PIN is 4 to 12 digits.");
            config.pin = vault::hash_secret(&secret)?;
        }
        Change::Passkey { passkey: None } => config.passkey = None,
        Change::Passkey { passkey: Some(p) } => {
            let client: serde_json::Value = serde_json::from_slice(&STANDARD.decode(&p.client)?)?;
            let asked = URL_SAFE_NO_PAD.encode(taken_challenge()?);
            ensure!(client["type"] == "webauthn.create" && client["challenge"] == asked.as_str(), "The passkey answered another request.");
            let origin = client["origin"].as_str().unwrap_or_default().to_string();
            let rp = reqwest::Url::parse(&origin).ok().and_then(|u| u.host_str().map(String::from)).ok_or_else(|| anyhow!("The passkey came from no address."))?;
            ensure!([-7, -8, -257].contains(&p.alg) && spki_key(&STANDARD.decode(&p.key)?).is_some(), "This kind of passkey isn't supported.");
            config.passkey = Some(Passkey { id: p.id, alg: p.alg, key: p.key, rp, origin });
        }
        Change::Biometrics { on: true } => {
            ensure!(hello(hwnd)?, "Windows Hello didn't confirm it's you.");
            config.biometrics = true;
        }
        Change::Biometrics { on: false } => config.biometrics = false,
        Change::After { after } => {
            config.set_after(&after)?;
            ensure!(!config.never || !seal::on(), "{NOT_NEVER}");
        }
        Change::Seal { on: false, secret, .. } => return seal::turn_off(&secret),
        Change::Seal { on: true, secret, passphrase } => {
            ensure!(!config.password.is_empty(), "Set a password for the lock first.");
            ensure!(!config.never, "{NOT_NEVER}");
            ensure!(vault::check_secret(&secret, &config.password), "Wrong password.");
            return seal::turn_on(&secret, &passphrase);
        }
        Change::Agents { on } => config.agents = on,
    }
    let first = !before.any() && config.any();
    config.agents |= first;
    crate::config::write("lock", &toml::to_string(&config)?)?;
    if let Some(secret) = password {
        if seal::on() {
            if let Err(e) = seal::rewrap(&secret) {
                // Both or none. (Where this can't be written either, `opened` goes by seal.key.)
                let _ = toml::to_string(&before).map_err(Into::into).and_then(|t| crate::config::write("lock", &t));
                return Err(e);
            }
        } else if first && crate::config::has_recovery() {
            // What can't be sealed is locked; Settings shows which it is.
            let _ = seal::turn_on(&secret, "");
        }
    }
    with(|s| {
        // The first way to unlock: the next changes need no unlock first either, for a while.
        if !s.config.any() {
            s.confirmed = Some(Instant::now());
        }
        s.config = config;
    });
    Ok(())
}

/// Without asking at start, nothing would open what is sealed.
const NOT_NEVER: &str =
    "With Seal, xtermium asks for your password when it starts: \"Never\" and Seal don't go together.";

/// Checks a passkey's answer (WebAuthn assertion): the client data asked for this challenge
/// from this origin, the authenticator data is for this relying party with the user present and
/// verified, and the signature over both checks out with the public key.
#[allow(clippy::too_many_arguments)]
fn assertion(alg: i32, spki: &[u8], rp: &str, origin: &str, challenge: &[u8], auth: &[u8], client: &[u8], sig: &[u8]) -> Result<()> {
    let c: serde_json::Value = serde_json::from_slice(client)?;
    ensure!(c["type"] == "webauthn.get" && c["challenge"] == URL_SAFE_NO_PAD.encode(challenge).as_str(), "The passkey answered another request.");
    ensure!(c["origin"] == origin, "The passkey answered another window.");
    ensure!(auth.len() >= 37 && auth[..32] == Sha256::digest(rp.as_bytes())[..], "The passkey is for another place.");
    // Flags: user present (1) and verified (4), as `userVerification: "required"` asked.
    ensure!(auth[32] & 0x05 == 0x05, "The passkey didn't check it's you.");
    use ring::signature::{ECDSA_P256_SHA256_ASN1, ED25519, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey, VerificationAlgorithm};
    let how: &'static dyn VerificationAlgorithm = match alg {
        -7 => &ECDSA_P256_SHA256_ASN1,
        -8 => &ED25519,
        -257 => &RSA_PKCS1_2048_8192_SHA256,
        _ => bail!("This kind of passkey isn't supported."),
    };
    let key = spki_key(spki).ok_or_else(|| anyhow!("The passkey's public key is damaged."))?;
    let signed = [auth, &Sha256::digest(client)[..]].concat();
    UnparsedPublicKey::new(how, key).verify(&signed, sig).map_err(|_| anyhow!("The passkey's signature doesn't check out."))
}

/// The key inside a SubjectPublicKeyInfo (DER): SEQUENCE { AlgorithmIdentifier, BIT STRING },
/// the bit string's bytes: an EC point, an Ed25519 key, or an RSAPublicKey, as ring takes them.
fn spki_key(der: &[u8]) -> Option<&[u8]> {
    /// One DER element: its tag, its contents, and what follows it.
    fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, b) = b.split_first()?;
        let (&first, mut b) = b.split_first()?;
        let len = if first < 0x80 {
            usize::from(first)
        } else {
            let n = usize::from(first & 0x7f);
            if n > 2 || b.len() < n {
                return None;
            }
            let len = b[..n].iter().fold(0, |a, x| a << 8 | usize::from(*x));
            b = &b[n..];
            len
        };
        (b.len() >= len).then(|| (tag, &b[..len], &b[len..]))
    }
    let (0x30, seq, _) = tlv(der)? else { return None };
    let (0x30, _, rest) = tlv(seq)? else { return None };
    let (0x03, bits, _) = tlv(rest)? else { return None };
    bits.strip_prefix(&[0])
}

/// How long since the last key press or pointer move anywhere on this computer.
#[cfg(windows)]
fn os_idle() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe { GetLastInputInfo(&mut last) }.as_bool().then(|| Duration::from_millis(u64::from(unsafe { GetTickCount() }.wrapping_sub(last.dwTime))))
}

#[cfg(target_os = "macos")]
fn os_idle() -> Option<Duration> {
    // A website or console tab's input never reaches the page's `lock_activity`: ask the system.
    Some(crate::coop::idle())
}

/// Linux has no one call for this: the input xtermium saw itself (`activity`).
#[cfg(not(any(windows, target_os = "macos")))]
fn os_idle() -> Option<Duration> {
    None
}

/// Asks Windows Hello (face, fingerprint or Windows' PIN) over window `hwnd`; true if it's you.
#[cfg(windows)]
fn hello(hwnd: isize) -> Result<bool> {
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    let interop = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
    let ask: windows_future::IAsyncOperation<UserConsentVerificationResult> =
        unsafe { interop.RequestVerificationForWindowAsync(windows::Win32::Foundation::HWND(hwnd as _), &"Unlock xtermium".into())? };
    Ok(ask.join()? == UserConsentVerificationResult::Verified)
}

#[cfg(not(windows))]
fn hello(_: isize) -> Result<bool> {
    bail!("Windows Hello is only on Windows.")
}

/// Windows Hello is set up here. Asked once: it takes a moment.
fn hello_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows::Security::Credentials::UI::{UserConsentVerifier, UserConsentVerifierAvailability};
            UserConsentVerifier::CheckAvailabilityAsync().and_then(|a| a.join()).is_ok_and(|a| a == UserConsentVerifierAvailability::Available)
        }
        #[cfg(not(windows))]
        false
    })
}

/// Held by the tests that lock and unlock: there's one lock, and tests run side by side.
#[cfg(test)]
pub static TESTING: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    /// The wait after wrong tries goes on after a restart, and a damaged lock.xtm is set aside and said.
    #[test]
    fn the_wait_and_a_damaged_file_outlive_a_restart() {
        assert_eq!(wait_left(4, 100, 100), None);
        assert_eq!(wait_left(5, 100, 110), Some(Duration::from_secs(20)));
        assert_eq!(wait_left(5, 100, 130), None, "waited out while xtermium was closed");
        assert_eq!(
            wait_left(5, 1000, 10),
            Some(Duration::from_secs(30)),
            "the clock set back: no longer than the wait"
        );
        assert_eq!(wait_left(u32::MAX, 0, 0), Some(Duration::from_secs(960)));

        let _one = TESTING.lock().unwrap();
        crate::ssh::tests::test_home();
        let file = crate::config::dir().join("lock.xtm");
        let _ = std::fs::remove_file(&file);
        assert_eq!(start(), None, "none set");
        set(Change::Pin { secret: "1234".into() }, 0).unwrap();
        let wrong = || unlock(Proof::Pin { secret: "0000".into() }, 0).unwrap_err().to_string();
        start();
        for _ in 0..5 {
            assert_eq!(wrong(), "Wrong PIN.");
        }
        start();
        assert!(wrong().starts_with("Too many"), "still waiting after a restart");
        let kept = || toml::from_str::<Config>(&crate::config::read("lock").unwrap()).unwrap().tried;
        let later = Config { tried: unix() + 9000, ..with(|s| s.config.clone()) };
        crate::config::write("lock", &toml::to_string(&later).unwrap()).unwrap();
        start();
        assert!(kept() <= unix(), "a clock set back starts the wait once");

        crate::config::write_plain(&file, b"random bytes").unwrap();
        assert!(start().is_some_and(|n| n.contains("lock.xtm.unreadable")));
        assert!(!is_locked() && !file.exists());
        assert_eq!(start(), None, "said once");
        *STATE.lock().unwrap() = None;
    }

    /// Held by another program as it is read, lock.xtm is neither taken for none nor written over, whoever unlocks.
    #[cfg(windows)]
    #[test]
    fn a_held_file_isnt_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        if !seal::tests::alone("lock::tests::a_held_file_isnt_written_over") {
            return;
        }
        crate::ssh::tests::test_home();
        let file = crate::config::dir().join("lock.xtm");
        start();
        set(Change::Password { secret: "correct horse".into() }, 0).unwrap();
        set(Change::Pin { secret: "1234".into() }, 0).unwrap();
        let before = std::fs::read(&file).unwrap();
        {
            let _held = std::fs::File::options().read(true).share_mode(0).open(&file).unwrap();
            assert!(start().unwrap().contains("Restart"));
        }
        opened(Some("correct horse"));
        count(false);
        count(true);
        assert!(set(Change::Agents { on: false }, 0).is_err() && std::fs::read(&file).unwrap() == before);
        assert_eq!(start(), None);
        assert!(info().pin);
    }

    /// Only the choice that says so locks as the computer goes to sleep, and once.
    #[test]
    fn it_locks_before_the_computer_sleeps() {
        if !seal::tests::alone("lock::tests::it_locks_before_the_computer_sleeps") {
            return;
        }
        for (after, locks) in [("system", true), ("5", false), ("never", false)] {
            let mut config = Config { pin: "x".into(), ..Default::default() };
            config.set_after(after).unwrap();
            *STATE.lock().unwrap() = Some(State { config, ..Default::default() });
            assert_eq!((sleeping(), is_locked(), sleeping()), (locks, locks, false), "{after}");
        }
    }

    /// A lock.xtm from an older version keeps its meaning, and each choice says whether it locks
    /// at start, after a time without input, or with the computer.
    #[test]
    fn each_choice_of_when_it_locks() {
        let read = |t: &str| toml::from_str::<Config>(t).unwrap();
        let old = read("pin = \"x\"\nidle = 0\n");
        assert_eq!((old.after().as_str(), old.at_start()), ("restart", true), "what was \"Never\" locked at start");
        assert_eq!(read("pin = \"x\"\nidle = 10\n").after(), "10", "a number off the list stays");

        let (hour, long, none) = (Duration::from_secs(3600), Some(Duration::from_secs(3600)), Duration::ZERO);
        for (choice, start, idle, system) in [
            ("5", true, true, false),
            ("240", true, false, false),
            ("system", true, false, true),
            ("restart", true, false, false),
            ("never", false, false, false),
        ] {
            let mut c = Config { pin: "x".into(), ..Default::default() };
            c.set_after(choice).unwrap();
            let c = read(&toml::to_string(&c).unwrap());
            assert_eq!(c.after(), choice);
            assert_eq!(
                (c.at_start(), c.due(long, none, false), c.due(None, none, true)),
                (start, idle, system),
                "{choice}"
            );
            assert_eq!(c.due(Some(hour * 4), none, false), c.idle > 0, "{choice}");
            // Ten minutes asleep, and the key that woke it: a shorter time has passed, a longer one hasn't.
            assert_eq!(c.due(Some(none), hour / 6, false), choice == "5" || system, "{choice}");
        }
        assert!(Config::default().set_after("soon").is_err());
        assert!(!Config { system: true, ..Default::default() }.due(None, hour, true), "nothing to unlock with");
    }

    /// A lock from before Seal keeps all it had: it only locks, and assistants stop with it. A first password
    /// sets up the new defaults; what comes after it changes nothing else.
    #[test]
    fn an_older_lock_keeps_what_it_has() {
        if !seal::tests::alone("lock::tests::an_older_lock_keeps_what_it_has") {
            return;
        }
        crate::ssh::tests::test_home();
        std::fs::create_dir_all(crate::config::dir()).unwrap();
        crate::config::set_recovery("a passphrase long enough", "").unwrap();
        let hash = vault::hash_secret("correct horse").unwrap();
        let old = format!("password = \"{hash}\"\npin = \"\"\nidle = 10\nsystem = false\nnever = false\nfails = 0\n");
        crate::config::write("lock", &old).unwrap();
        assert_eq!(start(), None);
        let now = || (info().after, info().seal, info().agents);
        assert_eq!((is_locked(), now()), (true, ("10".into(), false, false)));
        let password = |p: &str| unlock(Proof::Password { secret: p.into() }, 0);
        password("correct horse").unwrap();
        set(Change::Password { secret: "another horse".into() }, 0).unwrap();
        set(Change::Pin { secret: "1234".into() }, 0).unwrap();
        assert_eq!(now(), ("10".into(), false, false));
        // Seal, by the person's own choice, with the password to do it.
        let seal_on = |p: &str| set(Change::Seal { on: true, secret: p.into(), passphrase: String::new() }, 0);
        assert!(seal_on("correct horse").is_err() && !info().seal);
        seal_on("another horse").unwrap();
        assert_eq!(now(), ("10".into(), true, false));
        set(Change::Seal { on: false, secret: String::new(), passphrase: String::new() }, 0).unwrap();
        assert!(!info().seal);

        for (change, recovery, expect) in [
            (Change::Password { secret: "correct horse".into() }, true, true),
            (Change::Password { secret: "correct horse".into() }, false, false),
            (Change::Pin { secret: "1234".into() }, true, false),
        ] {
            seal::turn_off("").unwrap();
            crate::config::write("lock", "").unwrap();
            start();
            let file = crate::config::dir().join("recovery.key");
            let _ = std::fs::remove_file(&file);
            if recovery {
                crate::config::set_recovery("a passphrase long enough", "").unwrap();
            }
            let first = matches!(change, Change::Password { .. });
            set(change, 0).unwrap();
            let after = if !first {
                "restart"
            } else if screen_locked().is_some() {
                "system"
            } else {
                "15"
            };
            assert_eq!(now(), (after.into(), expect, true));
        }
    }

    #[test]
    fn sleep_shows_as_the_wall_clock_running_ahead() {
        let at =
            |wall: u64, awake: u64| (std::time::UNIX_EPOCH + Duration::from_secs(wall), Duration::from_secs(awake));
        assert!(slept(at(100, 50), at(110, 60)).is_zero(), "an ordinary turn");
        assert!(slept(at(100, 50), at(400, 350)).is_zero(), "a loop held up");
        assert_eq!(slept(at(100, 50), at(700, 61)), Duration::from_secs(589), "ten minutes asleep");
        assert!(slept(at(700, 50), at(100, 60)).is_zero(), "the clock set back");
    }

    /// Starting over would take lock.xtm away with the rest, so not past the lock screen.
    #[test]
    fn no_starting_over_while_locked() {
        let _one = TESTING.lock().unwrap();
        crate::ssh::tests::test_home();
        let file = crate::config::dir().join("lock.xtm");
        let _ = std::fs::remove_file(&file);
        start();
        set(Change::Pin { secret: "1234".into() }, 0).unwrap();
        assert!(lock());
        assert!(crate::config::start_over().is_err() && file.exists());
        let _ = std::fs::remove_file(&file);
        *STATE.lock().unwrap() = None;
    }

    /// A passkey's answer passes with the right key, challenge, origin and flags, and fails when
    /// any of them is off; SubjectPublicKeyInfo comes apart into the key ring checks with.
    #[test]
    fn passkey_answers_are_checked() {
        let rng = SystemRandom::new();
        let (rp, origin, challenge) = ("tauri.localhost", "http://tauri.localhost", [7u8; 32]);
        let client = |kind: &str, ch: &[u8], from: &str| {
            serde_json::to_vec(&serde_json::json!({ "type": kind, "challenge": URL_SAFE_NO_PAD.encode(ch), "origin": from })).unwrap()
        };
        let auth = |rp: &str, flags: u8| [&Sha256::digest(rp.as_bytes())[..], &[flags, 0, 0, 0, 1]].concat();
        let signed = |a: &[u8], c: &[u8]| [a, &Sha256::digest(c)[..]].concat();

        let ec = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap().as_ref(), &rng).unwrap();
        let ec_spki = [&vault::unhex("3059301306072a8648ce3d020106082a8648ce3d030107034200").unwrap()[..], ec.public_key().as_ref()].concat();
        let ed = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
        let ed_spki = [&vault::unhex("302a300506032b6570032100").unwrap()[..], ed.public_key().as_ref()].concat();
        assert_eq!(spki_key(&ec_spki), Some(ec.public_key().as_ref()));
        assert_eq!(spki_key(&ed_spki), Some(ed.public_key().as_ref()));
        assert!(spki_key(&ec_spki[..40]).is_none() && spki_key(b"").is_none());

        let (a, c) = (auth(rp, 0x05), client("webauthn.get", &challenge, origin));
        let ec_sig = ec.sign(&rng, &signed(&a, &c)).unwrap();
        let ed_sig = ed.sign(&signed(&a, &c));
        assert!(assertion(-7, &ec_spki, rp, origin, &challenge, &a, &c, ec_sig.as_ref()).is_ok());
        assert!(assertion(-8, &ed_spki, rp, origin, &challenge, &a, &c, ed_sig.as_ref()).is_ok());
        assert!(assertion(-8, &ed_spki, rp, origin, &[8; 32], &a, &c, ed_sig.as_ref()).is_err(), "another challenge");
        assert!(assertion(-8, &ed_spki, rp, "http://evil.localhost", &challenge, &a, &c, ed_sig.as_ref()).is_err(), "another origin");
        assert!(assertion(-8, &ed_spki, "evil.localhost", origin, &challenge, &a, &c, ed_sig.as_ref()).is_err(), "another relying party");
        assert!(assertion(-7, &ed_spki, rp, origin, &challenge, &a, &c, ed_sig.as_ref()).is_err(), "another algorithm");
        let mut bad = ed_sig.as_ref().to_vec();
        bad[0] ^= 1;
        assert!(assertion(-8, &ed_spki, rp, origin, &challenge, &a, &c, &bad).is_err(), "a changed signature");
        let unverified = auth(rp, 0x01);
        let sig = ed.sign(&signed(&unverified, &c));
        assert!(assertion(-8, &ed_spki, rp, origin, &challenge, &unverified, &c, sig.as_ref()).is_err(), "user not verified");

        let h = vault::hash_secret("1234").unwrap();
        assert!(vault::check_secret("1234", &h) && !vault::check_secret("1235", &h) && !vault::check_secret("1234", "junk"));
    }
}
