//! Sending files and folders to one person, straight between the two apps. The sync server only
//! brings them together (docs/api.md "Sending files": a passcode, the sender's yes, each side's
//! address); the files travel over iroh, QUIC end to end encrypted between the two endpoint ids,
//! through our relay when no direct path opens, and never touch the server. Sending needs Pro,
//! receiving only an account. docs/sync.md "Sending files" has the protocol.
//!
//! The sender stands listening and the receiver always dials. One bi-stream carries the messages
//! (`Ctl`), one uni-stream from the sender the files, one after the other with no round trip in
//! between (`send_files::Frame`). Both sides keep what is needed to carry on after a dropped
//! connection or a restart, sealed like the rest: `send.xtm` (the sends) and `send-<id>.xtm`
//! (one's list of files). Separate from Co-op: its own server session, endpoint and protocol.
//! No tool and no CLI word reaches any of it: assistants and scripts can't send or receive.

use crate::coop::{self, Node};
use crate::send_files::{self as files, Ack, Conflict, Entry, Frame, Sink, Trouble};
use crate::config;
use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream, presets};
use iroh::{Endpoint, RelayProtocolVersion, SecretKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::async_runtime::{JoinHandle, spawn, spawn_blocking};
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};

type Res<T> = Result<T, String>;

const ALPN: &[u8] = b"xtermium/send/1";
/// What this app speaks of the protocol, in each side's `Hello`.
const VERSION: u8 = 1;
/// The largest control message: a batch of the list, or where to carry on from.
const MAX_CTL: usize = 8 << 20;
/// Entries of the list per message.
const BATCH: usize = 500;
/// The most one data frame on the wire carries while the relay paces it.
const RELAY_PIECE: usize = 32 << 10;
/// How often a waiting send is asked about, and a connected one.
const POLL: Duration = Duration::from_secs(2);
const POLL_CONNECTED: Duration = Duration::from_secs(30);
/// The relay lets an endpoint in for a day from when the server last heard of it.
const REGISTER_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const WAIT: Duration = Duration::from_secs(20);
/// How often the UI hears of progress, and the state is saved.
const TICK: Duration = Duration::from_millis(250);
const SAVE_EVERY: u32 = 8;
/// What the speed is measured over.
const SPEED_OVER: Duration = Duration::from_secs(5);
/// Times a file that doesn't match its hash is sent again before it is given up.
const AGAIN: u8 = 2;

// Why a connection was closed, in the QUIC close code.
const PAUSED: u32 = 1;
const CANCELLED: u32 = 2;
const FINISHED: u32 = 3;
const REFUSED: u32 = 4;
const BROKEN: u32 = 5;

const PAUSED_THERE: &str = "Paused on the other side.";
const AWAY: &str = "The connection was lost. Trying again.";
const DISK_FULL: &str = "The disk is full. Free some space, then resume.";
const LIED: &str = "The other side sent something that isn't allowed, so the transfer stopped.";
const GONE: &str = "That send isn't in the list any more.";
/// The sentence the server answers with for a send that is over (a 404).
const ENDED_THERE: &str = "That send has ended.";
const SIGN_IN: &str = "Sign in to send or receive files.";
const BLOCKED: &str = "A file in that folder has the name of one of the folders being sent. Pick another folder.";

/// Development and test builds can be held to the relay, as a network that lets nothing through
/// directly would, and be told their disk is nearly full. Release builds read neither.
fn test_env(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { std::env::var(name).ok() } else { None }
}

// ---- what is kept ----

/// One send as `send.xtm` keeps it, on both sides.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
struct Saved {
    id: String,
    /// This computer sends; else it receives.
    send: bool,
    /// Unix seconds: the server drops the session then.
    expires: u64,
    paused: bool,
    /// Why it stopped by itself (a full disk), until it is resumed.
    why: String,
    /// How far it got, for the list after a restart.
    reached: u64,
    /// "" while it can go on; else "done", "cancelled", "declined" or "ended".
    over: String,
    peer: String,
    peer_image: Option<String>,
    /// The receiver: the person said yes, and where to.
    accepted: bool,
    folder: String,
    conflict: Conflict,
    /// The sender: where each picked thing is here, by its name in the list.
    roots: BTreeMap<String, PathBuf>,
    /// Indices that are finished with, as ranges: arrived, or left as they were here.
    done: Vec<(u32, u32)>,
    /// Files given up on, with why.
    failed: Vec<(u32, String)>,
    /// What was left out when picking.
    skipped: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Index {
    #[serde(default)]
    send: Vec<Saved>,
}

struct State {
    saved: Saved,
    entries: Arc<Vec<Entry>>,
    /// The list as it is shown: each entry's path as the receiver writes it (never the other side's
    /// raw names), the picked things, how many there are, and the files and bytes in all.
    names: Arc<Vec<String>>,
    tops: Vec<Top>,
    tops_n: usize,
    files: usize,
    total: u64,
    /// The message a failed look at the server left, to take back once one works.
    lost: String,
    done: BTreeSet<u32>,
    /// "waiting", "asked", "declined", "connecting", "offered" or "running" (`Saved::over` and
    /// `paused` go before it, see `view`).
    phase: &'static str,
    passcode: Option<(String, u64)>,
    message: String,
    way: Option<&'static str>,
    conn: Option<Connection>,
    /// The sender: who was let in, by endpoint id.
    receiver: Option<String>,
    current: String,
    seen: VecDeque<(Instant, u64)>,
}

impl State {
    /// Takes the list, with `send_files::targets` of it.
    fn list(&mut self, entries: Vec<Entry>, targets: &[PathBuf]) {
        let names: Vec<String> = targets.iter().map(|t| t.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("/")).collect();
        // By name, not by neighbours: the other side's list may be in any order.
        let mut at: HashMap<&str, usize> = HashMap::new();
        let mut tops: Vec<Top> = vec![];
        for (e, name) in entries.iter().zip(&names) {
            let name = name.split('/').next().unwrap_or_default();
            let next = at.len();
            let i = *at.entry(name).or_insert(next);
            if i == tops.len() && i < 200 {
                tops.push(Top { name: name.into(), dir: e.dir, size: 0 });
            }
            if let Some(t) = tops.get_mut(i) {
                t.size += e.size;
            }
        }
        self.tops_n = at.len();
        self.tops = tops;
        self.files = entries.iter().filter(|e| !e.dir).count();
        self.total = entries.iter().fold(0, |n, e| n.saturating_add(e.size));
        self.names = Arc::new(names);
        self.entries = Arc::new(entries);
    }
}

struct Session {
    id: String,
    send: bool,
    st: Mutex<State>,
    wake: Notify,
    /// Bytes of files finished with and of the one in flight.
    bytes: Arc<AtomicU64>,
    /// Bytes that went over the wire in this run, for the speed.
    wire: AtomicU64,
    task: Mutex<Option<JoinHandle<()>>>,
}

static ALL: Mutex<Vec<Arc<Session>>> = Mutex::new(Vec::new());
static LOADED: AtomicBool = AtomicBool::new(false);
/// One limit for everything this app sends through the relay.
static PACER: Mutex<Option<files::Pacer>> = Mutex::new(None);

impl Session {
    fn new(saved: Saved, entries: Vec<Entry>, phase: &'static str) -> Arc<Self> {
        let done = files::unranged(&saved.done, entries.len());
        let bytes = saved.reached.max(done.iter().map(|&i| entries[i as usize].size).sum());
        let message = saved.why.clone();
        let targets = files::targets(&entries).unwrap_or_default();
        let s = Arc::new(Self {
            id: saved.id.clone(),
            send: saved.send,
            wake: Notify::new(),
            bytes: Arc::new(AtomicU64::new(bytes)),
            wire: AtomicU64::new(0),
            task: Mutex::new(None),
            st: Mutex::new(State {
                saved,
                entries: Arc::default(),
                names: Arc::default(),
                tops: vec![],
                tops_n: 0,
                files: 0,
                total: 0,
                lost: String::new(),
                done,
                phase,
                passcode: None,
                message,
                way: None,
                conn: None,
                receiver: None,
                current: String::new(),
                seen: VecDeque::new(),
            }),
        });
        s.st().list(entries, &targets);
        s
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap()
    }

    fn over(&self) -> bool {
        !self.st().saved.over.is_empty()
    }

    fn paused(&self) -> bool {
        self.st().saved.paused
    }

    /// Ends it here: `how` is the word for the list.
    fn finish(&self, how: &str) {
        let mut st = self.st();
        if st.saved.over.is_empty() {
            st.saved.over = how.into();
            st.message.clear();
        }
        st.way = None;
        st.passcode = None;
        drop(st);
        self.wake.notify_one();
    }

    /// Stops with a sentence until the person resumes.
    fn halt(&self, why: &str) {
        let mut st = self.st();
        st.saved.paused = true;
        st.saved.why = why.into();
        st.message = why.into();
        st.way = None;
    }

    fn tell(&self, message: &str) {
        self.st().message = message.into();
    }

    /// Pause and Cancel close the connection there is. Pressed while one was being made they found
    /// none, so each new one is looked at before it does any work.
    fn stopped(&self, conn: &Connection) -> Res<()> {
        let code = match &self.st().saved {
            s if s.over == "cancelled" => CANCELLED,
            s if s.paused => PAUSED,
            _ => return Ok(()),
        };
        conn.close(code.into(), b"");
        Err(AWAY.into())
    }

    fn close(&self, code: u32) {
        if let Some(c) = self.st().conn.take() {
            c.close(code.into(), b"");
        }
    }

    /// Waits for `d`, or until the person does something to this send.
    async fn nap(&self, d: Duration) {
        let _ = tokio::time::timeout(d, self.wake.notified()).await;
    }

    fn start(self: &Arc<Self>, handle: AppHandle, ep: Option<Endpoint>) {
        let s = self.clone();
        let task = if s.send { spawn(sending(handle, s, ep)) } else { spawn(receiving(handle, s, ep)) };
        *self.task.lock().unwrap() = Some(task);
    }
}

fn find(id: &str) -> Res<Arc<Session>> {
    ALL.lock().unwrap().iter().find(|s| s.id == id).cloned().ok_or_else(|| GONE.into())
}

fn add(s: Arc<Session>) {
    ALL.lock().unwrap().push(s);
}

fn all() -> Vec<Arc<Session>> {
    ALL.lock().unwrap().clone()
}

fn index_text() -> String {
    let send = all().into_iter().map(|s| {
        let st = s.st();
        let mut saved = st.saved.clone();
        saved.done = files::ranges(&st.done);
        saved.reached = s.bytes.load(Relaxed);
        saved
    });
    toml::to_string(&Index { send: send.collect() }).unwrap_or_default()
}

fn list_name(id: &str) -> String {
    format!("send-{id}")
}

fn keep_list(id: &str, entries: &[Entry]) -> Res<()> {
    let text = serde_json::to_string(entries).map_err(|e| e.to_string())?;
    config::write(&list_name(id), &text).map_err(|e| format!("The list of files couldn't be saved: {e}"))
}

/// Saves the index at once, for what must not be lost to a crash a moment later.
fn save() {
    if LOADED.load(Relaxed) {
        let _ = config::write("send", &index_text());
    }
}

/// Whether files are on their way, or wait for the other person: they go on while xtermium is locked or sealed.
pub fn going_on() -> bool {
    all().iter().any(|s| !s.over() && !s.paused())
}

/// xtermium is being sealed: how far each got, while it can be written. What they do from here on is written
/// once it's open again (`keeper` tries all along).
pub fn sealing() {
    save();
}

/// The sends kept from before, once their file can be read.
fn load(handle: &AppHandle) -> bool {
    if config::key().is_err() {
        return false;
    }
    let Ok(text) = config::read("send") else { return false };
    let index: Index = toml::from_str(&text).unwrap_or_default();
    for mut saved in index.send {
        if saved.id.len() != 16 || !saved.id.bytes().all(|b| b.is_ascii_hexdigit()) || find(&saved.id).is_ok() {
            continue;
        }
        if now() > saved.expires && saved.over.is_empty() {
            saved.over = "ended".into();
        }
        let list: Option<Vec<Entry>> = config::read(&list_name(&saved.id)).ok().and_then(|t| serde_json::from_str(&t).ok());
        if saved.send && list.is_none() && saved.over.is_empty() {
            saved.over = "ended".into();
        }
        let phase = if saved.send { "waiting" } else { "connecting" };
        let s = Session::new(saved, list.unwrap_or_default(), phase);
        add(s.clone());
        if !s.over() {
            s.start(handle.clone(), None);
        }
    }
    true
}

/// Loads the sends once xtermium's data is open, tells the UI what changes (the `send` event) and
/// keeps the file.
pub fn keeper(handle: AppHandle) {
    spawn(async move {
        let (mut shown, mut saved, mut n) = (String::from("[]"), String::new(), 0u32);
        loop {
            tokio::time::sleep(TICK).await;
            if !LOADED.load(Relaxed) {
                if !load(&handle) {
                    continue;
                }
                saved = index_text();
                LOADED.store(true, Relaxed);
            }
            let views = views();
            let now = serde_json::to_string(&views).unwrap_or_default();
            if now != shown {
                shown = now;
                let _ = handle.emit("send", views);
            }
            n += 1;
            if n % SAVE_EVERY == 0 {
                let text = index_text();
                if text != saved && config::write("send", &text).is_ok() {
                    saved = text;
                }
            }
        }
    });
}

/// xtermium is quitting: what is needed to carry on is written, and the other sides hear at once.
pub fn quitting() {
    save();
    for s in all() {
        s.close(BROKEN);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---- what the UI sees ----

#[derive(Serialize, Clone)]
pub struct Top {
    name: String,
    dir: bool,
    size: u64,
}

#[derive(Serialize, Clone)]
pub struct View {
    id: String,
    /// "send" or "receive".
    role: &'static str,
    /// "waiting", "asked", "connecting", "offered", "running", "paused", "done", "declined",
    /// "cancelled" or "ended".
    state: String,
    /// The other person, and their picture.
    peer: String,
    image: Option<String>,
    passcode: Option<String>,
    passcode_until: u64,
    expires: u64,
    /// The first 200 picked things, and how many there are.
    top: Vec<Top>,
    tops: usize,
    files: usize,
    bytes: u64,
    files_done: usize,
    bytes_done: u64,
    /// Bytes a second over the last few seconds, and the seconds left at that speed.
    speed: u64,
    eta: Option<u64>,
    /// "direct" or "relay" while connected.
    way: Option<&'static str>,
    current: String,
    folder: String,
    /// What was left out when picking (links, special files), and files given up on: the first 50
    /// of each.
    skipped: Vec<String>,
    skips: usize,
    failed: Vec<String>,
    failures: usize,
    message: String,
}

fn view(s: &Session) -> View {
    let mut st = s.st();
    let done_bytes = s.bytes.load(Relaxed);
    let wire = s.wire.load(Relaxed);
    let at = Instant::now();
    st.seen.push_back((at, wire));
    while st.seen.front().is_some_and(|f| at - f.0 > SPEED_OVER) {
        st.seen.pop_front();
    }
    let running = st.phase == "running" && st.saved.over.is_empty() && !st.saved.paused;
    let speed = st.seen.front().filter(|f| running && at - f.0 >= Duration::from_secs(1)).map_or(0, |f| ((wire - f.1) as f64 / (at - f.0).as_secs_f64()) as u64);
    let saved = &st.saved;
    let state = if !saved.over.is_empty() { saved.over.clone() } else if saved.paused { "paused".into() } else { st.phase.to_string() };
    let bytes = st.total;
    let failed = saved.failed.iter().take(50).map(|(i, why)| format!("{}: {why}", st.names.get(*i as usize).map_or("", |n| n))).collect();
    View {
        id: s.id.clone(),
        role: if s.send { "send" } else { "receive" },
        eta: (speed > 0).then(|| bytes.saturating_sub(done_bytes) / speed),
        speed,
        state,
        peer: saved.peer.clone(),
        image: saved.peer_image.clone(),
        passcode: st.passcode.as_ref().map(|p| p.0.clone()),
        passcode_until: st.passcode.as_ref().map_or(0, |p| p.1),
        expires: saved.expires,
        top: st.tops.clone(),
        tops: st.tops_n,
        files: st.files,
        bytes,
        files_done: st.done.iter().filter(|&&i| st.entries.get(i as usize).is_some_and(|e| !e.dir)).count(),
        bytes_done: done_bytes.min(bytes),
        way: if running { st.way } else { None },
        current: if running { st.current.clone() } else { String::new() },
        folder: saved.folder.clone(),
        skipped: saved.skipped.iter().take(50).cloned().collect(),
        skips: saved.skipped.len(),
        failed,
        failures: saved.failed.len(),
        message: st.message.clone(),
    }
}

fn views() -> Vec<View> {
    all().iter().map(|s| view(s)).collect()
}

// ---- the wire ----

/// A message on the control stream, both ways.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Ctl {
    Hello { version: u8 },
    /// The sender: a batch of the list.
    Entries(Vec<Entry>),
    /// The sender: the list is whole.
    Listed,
    /// The receiver said yes: leave out `skip`, and carry each file of `have` on from there.
    Start { skip: Vec<(u32, u32)>, have: Vec<(u32, u64)> },
    Done(u32),
    Bad(u32),
    Failed(u32, String),
    /// Every file is finished with.
    Finished,
}

async fn write_ctl<W: AsyncWrite + Unpin>(w: &mut W, m: &Ctl) -> Res<()> {
    let body = postcard::to_allocvec(m).map_err(|e| e.to_string())?;
    w.write_all(&(body.len() as u32).to_be_bytes()).await.map_err(|e| e.to_string())?;
    w.write_all(&body).await.map_err(|e| e.to_string())
}

/// `n` bytes, taking memory only as they really arrive: a length alone commits nothing.
async fn read_exactly<R: AsyncRead + Unpin>(r: &mut R, n: usize) -> Res<Vec<u8>> {
    let mut body = Vec::with_capacity(n.min(files::PIECE));
    r.take(n as u64).read_to_end(&mut body).await.map_err(|e| e.to_string())?;
    if body.len() == n { Ok(body) } else { Err("A message was cut short.".into()) }
}

async fn read_ctl<R: AsyncRead + Unpin>(r: &mut R) -> Res<Ctl> {
    let n = r.read_u32().await.map_err(|e| e.to_string())? as usize;
    if n > MAX_CTL {
        return Err("A message was bigger than allowed.".into());
    }
    postcard::from_bytes(&read_exactly(r, n).await?).map_err(|e| e.to_string())
}

/// A frame of the file stream: a tag, a u32 length and that many bytes.
async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, f: &Frame) -> Res<()> {
    let body;
    let (tag, bytes): (u8, &[u8]) = match f {
        Frame::Start { index, offset } => {
            body = [&index.to_be_bytes()[..], &offset.to_be_bytes()].concat();
            (1, &body)
        }
        Frame::Data(d) => (2, d),
        Frame::End { hash } => (3, hash),
        Frame::Fail { index, why } => {
            body = [&index.to_be_bytes()[..], why.as_bytes()].concat();
            (4, &body)
        }
    };
    let mut head = [tag; 5];
    head[1..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    w.write_all(&head).await.map_err(|e| e.to_string())?;
    w.write_all(bytes).await.map_err(|e| e.to_string())
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Res<Frame> {
    let tag = r.read_u8().await.map_err(|e| e.to_string())?;
    let n = r.read_u32().await.map_err(|e| e.to_string())? as usize;
    if n > files::MAX_DATA {
        return Err("A message was bigger than allowed.".into());
    }
    let b = read_exactly(r, n).await?;
    let odd = || "A message wasn't understood.".to_string();
    let index = || b.get(..4).map(|x| u32::from_be_bytes(x.try_into().unwrap())).ok_or_else(odd);
    Ok(match tag {
        1 => Frame::Start { index: index()?, offset: u64::from_be_bytes(b.get(4..).and_then(|x| x.try_into().ok()).ok_or_else(odd)?) },
        2 => Frame::Data(b),
        3 => Frame::End { hash: b.try_into().map_err(|_| odd())? },
        4 => Frame::Fail { index: index()?, why: String::from_utf8_lossy(&b[4..]).into_owned() },
        _ => return Err(odd()),
    })
}

// ---- the connection ----

/// A fresh endpoint: our relay and nothing else, no discovery. The sender's listens.
async fn open(handle: &AppHandle, listen: bool) -> Res<(Endpoint, Node)> {
    let key = SecretKey::generate();
    coop::register(handle, &key).await.map_err(ours)?;
    // The newest relay protocol only, as Co-op's (`coop::bind`).
    let mut b = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .relay_mode(coop::relay()?)
        .min_relay_protocol_version(RelayProtocolVersion::V3);
    if listen {
        b = b.alpns(vec![ALPN.to_vec()]);
    }
    if test_env("XTERMIUM_SEND_RELAY_ONLY").is_some() {
        b = b.clear_ip_transports();
    }
    let ep = b.bind().await.map_err(|e| format!("A connection couldn't be opened: {e}"))?;
    let node = coop::node_of(&ep).await;
    Ok((ep, node))
}

/// The relay keeps letting `ep` in only while the server hears of it.
async fn register_again(handle: &AppHandle, ep: &Endpoint, at: &mut Instant) {
    if at.elapsed() > REGISTER_EVERY && coop::register(handle, ep.secret_key()).await.is_ok() {
        *at = Instant::now();
    }
}

async fn api(handle: &AppHandle, method: reqwest::Method, path: String, body: Option<serde_json::Value>) -> Res<serde_json::Value> {
    coop::call(handle, method, &path, body).await.map_err(|e| ours(coop::said(&e)))
}

/// Co-op's own sentence for "signed out" doesn't fit here.
fn ours(e: String) -> String {
    if e == coop::SIGN_IN { SIGN_IN.into() } else { e }
}

#[derive(Deserialize)]
struct ApiSide {
    #[serde(default)]
    name: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    node: Option<Node>,
}

#[derive(Deserialize)]
struct ApiSend {
    state: String,
    sender: ApiSide,
    #[serde(default)]
    receiver: Option<ApiSide>,
    #[serde(default)]
    passcode: Option<String>,
    #[serde(default)]
    passcode_until: u64,
    #[serde(default)]
    expires: u64,
}

/// Asks the server about `s` and notes who is on the other side. None when there is no answer;
/// the message says why.
async fn poll(handle: &AppHandle, s: &Session) -> Option<ApiSend> {
    let v = match api(handle, reqwest::Method::GET, format!("/v1/send/{}", s.id), None).await {
        Ok(v) => v,
        Err(e) if e == ENDED_THERE => {
            ended(s);
            return None;
        }
        Err(e) => {
            if now() > s.st().saved.expires {
                ended(s);
            } else {
                let mut st = s.st();
                st.message = e.clone();
                st.lost = e;
            }
            return None;
        }
    };
    let a: ApiSend = serde_json::from_value(v).ok()?;
    let other = if s.send { a.receiver.as_ref() } else { Some(&a.sender) };
    let mut st = s.st();
    if !st.lost.is_empty() && st.message == st.lost {
        st.message.clear();
    }
    st.lost.clear();
    if let Some(p) = other {
        st.saved.peer = coop::line(&p.name);
        st.saved.peer_image = p.image.clone();
    }
    if a.expires > 0 {
        st.saved.expires = a.expires;
    }
    drop(st);
    Some(a)
}

/// The server says it is over: finished when nothing is left, else ended.
fn ended(s: &Session) {
    let all_in = {
        let st = s.st();
        // With folders only there is nothing to tell done from turned down.
        st.files > 0 && (0..st.entries.len() as u32).all(|i| st.entries[i as usize].dir || st.done.contains(&i))
    };
    s.finish(if all_in { "done" } else { "ended" });
}

async fn end_there(handle: &AppHandle, id: &str) {
    let _ = api(handle, reqwest::Method::DELETE, format!("/v1/send/{id}"), None).await;
}

// ---- sending ----

async fn sending(handle: AppHandle, s: Arc<Session>, mut ep: Option<Endpoint>) {
    let mut registered = Instant::now();
    let mut polled: Option<Instant> = None;
    let mut serving: Option<JoinHandle<()>> = None;
    while !s.over() {
        let Some(e) = &ep else {
            match open(&handle, true).await {
                Ok((new, node)) => match api(&handle, reqwest::Method::POST, format!("/v1/send/{}/node", s.id), Some(serde_json::json!({ "node": node }))).await {
                    Ok(_) => {
                        s.tell("");
                        registered = Instant::now();
                        ep = Some(new);
                    }
                    Err(m) if m == ENDED_THERE => ended(&s),
                    Err(m) => {
                        s.tell(&m);
                        s.nap(Duration::from_secs(5)).await;
                    }
                },
                Err(m) => {
                    s.tell(&m);
                    s.nap(Duration::from_secs(5)).await;
                }
            }
            continue;
        };
        register_again(&handle, e, &mut registered).await;
        if polled.is_none_or(|t| t.elapsed() >= every(&s)) {
            polled = Some(Instant::now());
            look(&handle, &s).await;
            continue;
        }
        tokio::select! {
            incoming = e.accept() => {
                let Some(incoming) = incoming else { ep = None; continue };
                let (handle, s, previous) = (handle.clone(), s.clone(), serving.take());
                serving = Some(spawn(async move {
                    if let Some(conn) = admit(&handle, &s, incoming).await {
                        if let Some(p) = previous {
                            p.abort();
                        }
                        serve(&handle, &s, conn).await;
                    }
                }));
            }
            _ = s.wake.notified() => polled = None,
            _ = tokio::time::sleep(POLL) => {}
        }
    }
    if let Some(e) = ep {
        // Lets the close that ends it reach the other side first.
        let _ = tokio::time::timeout(Duration::from_secs(3), e.close()).await;
    }
    drop(serving);
}

/// How often a send is asked about. Often only while someone may be about to act (a passcode that
/// works, a person asking), and less often with many going: the server limits an address to 300
/// requests a minute.
fn every(s: &Session) -> Duration {
    let soon = {
        let st = s.st();
        st.phase == "asked" || (st.phase == "waiting" && st.passcode.as_ref().is_some_and(|p| p.1 > now()))
    };
    if !soon {
        return POLL_CONNECTED;
    }
    let going = all().iter().filter(|s| s.send && !s.over()).count();
    POLL * going.div_ceil(4).max(1) as u32
}

/// One look at the server while sending.
async fn look(handle: &AppHandle, s: &Session) {
    let Some(a) = poll(handle, s).await else { return };
    let mut st = s.st();
    st.receiver = a.receiver.as_ref().and_then(|r| r.node.as_ref()).map(|n| n.id.clone());
    st.passcode = a.passcode.map(|c| (c, a.passcode_until));
    let connected = st.conn.as_ref().is_some_and(|c| c.close_reason().is_none());
    st.phase = match a.state.as_str() {
        "waiting" => "waiting",
        "asked" => "asked",
        "declined" => "declined",
        // Approved: "offered" while they look at the list, "running" once they said yes (`serve`).
        "approved" if !connected => "connecting",
        "approved" => st.phase,
        _ => {
            drop(st);
            return ended(s);
        }
    };
}

/// The connection of the one person let in; anyone else is turned away.
async fn admit(handle: &AppHandle, s: &Session, incoming: Incoming) -> Option<Connection> {
    let conn = tokio::time::timeout(WAIT, incoming).await.ok()?.ok()?;
    let who = conn.remote_id().to_string();
    if s.st().receiver.as_deref() != Some(&who) {
        // They may have just been let in, or have a new address after a restart.
        look(handle, s).await;
    }
    if s.st().receiver.as_deref() != Some(&who) {
        conn.close(REFUSED.into(), b"");
        return None;
    }
    if s.paused() {
        conn.close(PAUSED.into(), b"");
        return None;
    }
    Some(conn)
}

/// Sends to a connection that was let in, until it is finished or the connection ends.
async fn serve(handle: &AppHandle, s: &Arc<Session>, conn: Connection) {
    s.st().conn = Some(conn.clone());
    let result = send_over(s, &conn).await;
    match result {
        Ok(()) => {
            s.finish("done");
            save();
            end_there(handle, &s.id).await;
            conn.close(FINISHED.into(), b"");
        }
        Err(e) => dropped(s, &conn, &e).await,
    }
    let mut st = s.st();
    if st.conn.as_ref().is_some_and(|c| c.stable_id() == conn.stable_id()) {
        st.conn = None;
        st.way = None;
    }
}

/// What a connection that ended means here.
async fn dropped(s: &Session, conn: &Connection, error: &str) {
    let code = coop::close_code(conn).await;
    conn.close(BROKEN.into(), b"");
    if s.over() || s.paused() {
        return;
    }
    match code {
        Some(CANCELLED) => s.finish("cancelled"),
        Some(PAUSED) => s.tell(PAUSED_THERE),
        Some(REFUSED) => s.tell("The other side didn't let this computer in."),
        _ if error == LIED => s.halt(LIED),
        _ => s.tell(AWAY),
    }
    let mut st = s.st();
    st.phase = "connecting";
}

enum Job {
    File(u32, u64),
    Give(u32),
}

async fn send_over(s: &Arc<Session>, conn: &Connection) -> Res<()> {
    s.stopped(conn)?;
    let late = |_| "The other side didn't answer.".to_string();
    let (mut tx, mut rx) = tokio::time::timeout(WAIT, conn.accept_bi()).await.map_err(late)?.map_err(|e| e.to_string())?;
    let hello = tokio::time::timeout(WAIT, read_ctl(&mut rx)).await.map_err(late)??;
    if !matches!(hello, Ctl::Hello { version: 1.. }) {
        return Err(LIED.into());
    }
    write_ctl(&mut tx, &Ctl::Hello { version: VERSION }).await?;
    let (entries, roots) = {
        let mut st = s.st();
        st.phase = "offered";
        st.message.clear();
        (st.entries.clone(), st.saved.roots.clone())
    };
    for batch in entries.chunks(BATCH) {
        write_ctl(&mut tx, &Ctl::Entries(batch.to_vec())).await?;
    }
    write_ctl(&mut tx, &Ctl::Listed).await?;
    // As long as the person takes to say yes.
    let Ctl::Start { skip, have } = read_ctl(&mut rx).await? else { return Err(LIED.into()) };

    let mut done = files::unranged(&skip, entries.len());
    done.extend((0..entries.len() as u32).filter(|&i| entries[i as usize].dir));
    let mut left: BTreeSet<u32> = (0..entries.len() as u32).filter(|i| !done.contains(i)).collect();
    let have: BTreeMap<u32, u64> = have.into_iter().filter(|(i, at)| left.contains(i) && *at <= entries[*i as usize].size).collect();
    let skipped: u64 = done.iter().map(|&i| entries[i as usize].size).sum();
    s.bytes.store(skipped + have.values().sum::<u64>(), Relaxed);
    {
        let mut st = s.st();
        st.done = done;
        st.saved.failed.clear();
        st.phase = "running";
    }

    let (jobs, job_rx) = std::sync::mpsc::channel::<Job>();
    for &i in &left {
        jobs.send(Job::File(i, have.get(&i).copied().unwrap_or(0))).map_err(|e| e.to_string())?;
    }
    let (frames, mut frame_rx) = mpsc::channel::<Frame>(16);
    let reader = spawn_blocking({
        let entries = entries.clone();
        move || {
            for job in job_rx {
                let listening = match job {
                    Job::File(i, at) => {
                        let e = &entries[i as usize];
                        match files::source(&roots, &e.path) {
                            Some(p) => files::produce(&p, i, e.size, at, &mut |f| frames.blocking_send(f).is_ok()),
                            None => frames.blocking_send(Frame::Fail { index: i, why: "It isn't there any more.".into() }).is_ok(),
                        }
                    }
                    Job::Give(i) => frames.blocking_send(Frame::Fail { index: i, why: "It didn't arrive whole, three times.".into() }).is_ok(),
                };
                if !listening {
                    break;
                }
            }
        }
    });
    // The answers are read by a task of their own: a half-read message must not be dropped.
    // Bounded, so a receiver that floods answers while not reading the files is held back.
    let (answers, mut answer_rx) = mpsc::channel::<Res<Ctl>>(8);
    let listener = spawn(async move {
        loop {
            let m = read_ctl(&mut rx).await;
            let end = m.is_err() || matches!(m, Ok(Ctl::Finished));
            if answers.send(m).await.is_err() || end {
                break;
            }
        }
        rx
    });

    let mut out: Option<SendStream> = None;
    let mut tries: BTreeMap<u32, u8> = BTreeMap::new();
    let mut way_at: Option<Instant> = None;
    // The file on the wire, and those sent whole: only these can be answered with "send it again".
    let (mut on_wire, mut sent) = (0, BTreeSet::new());
    let result = loop {
        tokio::select! {
            biased;
            m = answer_rx.recv() => {
                let m = match m {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => break Err(e),
                    None => break Err(AWAY.to_string()),
                };
                match m {
                    Ctl::Done(i) if left.remove(&i) => {
                        s.st().done.insert(i);
                    }
                    Ctl::Failed(i, why) if left.remove(&i) => {
                        let mut st = s.st();
                        st.done.insert(i);
                        st.saved.failed.push((i, files::plain(&why)));
                    }
                    Ctl::Bad(i) if left.contains(&i) && sent.remove(&i) => {
                        let n = tries.entry(i).or_default();
                        *n = n.saturating_add(1);
                        let job = if *n > AGAIN { Job::Give(i) } else { Job::File(i, 0) };
                        s.bytes.fetch_sub(entries[i as usize].size.min(s.bytes.load(Relaxed)), Relaxed);
                        if jobs.send(job).is_err() {
                            break Err(AWAY.to_string());
                        }
                    }
                    Ctl::Finished => break Ok(()),
                    _ => break Err(LIED.to_string()),
                }
            }
            f = frame_rx.recv() => {
                let Some(f) = f else { break Err(AWAY.to_string()) };
                if out.is_none() {
                    out = Some(conn.open_uni().await.map_err(|e| e.to_string())?);
                }
                let w = out.as_mut().unwrap();
                if way_at.is_none_or(|t| t.elapsed() > TICK) {
                    way_at = Some(Instant::now());
                    s.st().way = coop::route(conn).map(|r| r.0);
                }
                if let Frame::Start { index, .. } = f {
                    on_wire = index;
                    let mut st = s.st();
                    st.current = st.names.get(index as usize).cloned().unwrap_or_default();
                }
                let end = matches!(f, Frame::End { .. });
                if let Err(e) = put(s, w, f).await {
                    break Err(e);
                }
                if end {
                    sent.insert(on_wire);
                }
            }
        }
    };
    // Frees the reading thread, blocked on a full channel or waiting for a file to do.
    drop((frame_rx, jobs));
    if let (true, Some(mut w)) = (result.is_ok(), out) {
        let _ = w.finish();
    }
    listener.abort();
    let _ = reader.await;
    result
}

/// Writes one frame, data in small pieces at the relay's speed while the path goes through it.
async fn put(s: &Session, w: &mut SendStream, f: Frame) -> Res<()> {
    let Frame::Data(d) = f else { return write_frame(w, &f).await };
    // Until iroh has picked a way it counts as the relay's.
    let relayed = s.st().way != Some("direct");
    if !relayed {
        let n = d.len() as u64;
        write_frame(w, &Frame::Data(d)).await?;
        s.bytes.fetch_add(n, Relaxed);
        s.wire.fetch_add(n, Relaxed);
        return Ok(());
    }
    for piece in d.chunks(RELAY_PIECE) {
        let wait = PACER.lock().unwrap().get_or_insert_default().wait(piece.len(), true, Instant::now());
        tokio::time::sleep(wait).await;
        write_frame(w, &Frame::Data(piece.to_vec())).await?;
        s.bytes.fetch_add(piece.len() as u64, Relaxed);
        s.wire.fetch_add(piece.len() as u64, Relaxed);
    }
    Ok(())
}

// ---- receiving ----

async fn receiving(handle: AppHandle, s: Arc<Session>, mut ep: Option<Endpoint>) {
    let mut registered = Instant::now();
    let mut after = POLL;
    while !s.over() {
        if s.paused() {
            s.wake.notified().await;
            continue;
        }
        let Some(a) = poll(&handle, &s).await else {
            if !s.over() {
                s.nap(Duration::from_secs(5)).await;
            }
            continue;
        };
        let node = match a.state.as_str() {
            "approved" => a.sender.node,
            "declined" => {
                s.finish("declined");
                continue;
            }
            "ended" => {
                ended(&s);
                continue;
            }
            _ => {
                s.st().phase = "asked";
                s.nap(POLL).await;
                continue;
            }
        };
        let attempt = async {
            if ep.is_none() {
                let (new, mine) = open(&handle, false).await?;
                api(&handle, reqwest::Method::POST, format!("/v1/send/{}/node", s.id), Some(serde_json::json!({ "node": mine }))).await?;
                registered = Instant::now();
                ep = Some(new);
            }
            let e = ep.as_ref().unwrap();
            register_again(&handle, e, &mut registered).await;
            let addr = node.ok_or(AWAY)?.addr(&coop::relay_url(std::env::var("XTERMIUM_COOP_RELAY").ok())?)?;
            tokio::time::timeout(WAIT, e.connect(addr, ALPN)).await.map_err(|_| AWAY.to_string())?.map_err(|_| AWAY.to_string())
        };
        if s.st().phase == "asked" {
            s.st().phase = "connecting";
        }
        match attempt.await {
            Ok(conn) => {
                s.st().conn = Some(conn.clone());
                let started = Instant::now();
                match receive(&s, &conn).await {
                    Ok(()) => {
                        s.finish("done");
                        save();
                        // The sender closes once it has the word; ending it there too is harmless.
                        let _ = tokio::time::timeout(Duration::from_secs(10), conn.closed()).await;
                        end_there(&handle, &s.id).await;
                    }
                    Err(e) => dropped(&s, &conn, &e).await,
                }
                let mut st = s.st();
                st.conn = None;
                st.way = None;
                if started.elapsed() > Duration::from_secs(30) {
                    after = POLL;
                }
            }
            Err(e) => s.tell(&e),
        }
        if !s.over() && !s.paused() {
            s.nap(after).await;
            after = (after * 2).min(Duration::from_secs(15));
        }
    }
    if let Some(e) = ep {
        let _ = tokio::time::timeout(Duration::from_secs(3), e.close()).await;
    }
}

/// One connection's work: the list, the person's yes, then the files.
async fn receive(s: &Arc<Session>, conn: &Connection) -> Res<()> {
    s.stopped(conn)?;
    let late = |_| "The other side didn't answer.".to_string();
    let (mut tx, mut rx) = tokio::time::timeout(WAIT, conn.open_bi()).await.map_err(late)?.map_err(|e| e.to_string())?;
    write_ctl(&mut tx, &Ctl::Hello { version: VERSION }).await?;
    let hello = tokio::time::timeout(WAIT, read_ctl(&mut rx)).await.map_err(late)??;
    if !matches!(hello, Ctl::Hello { version: 1.. }) {
        return Err(LIED.into());
    }
    let entries = read_list(&mut rx).await?;
    let (entries, targets) = spawn_blocking(move || files::targets(&entries).map(|t| (entries, t))).await.map_err(|e| e.to_string())?.map_err(|_| LIED.to_string())?;
    let known = s.st().entries.clone();
    if known.is_empty() {
        keep_list(&s.id, &entries)?;
        s.st().list(entries, &targets);
    } else if *known != entries {
        return Err(LIED.into());
    }
    let entries = s.st().entries.clone();
    // Nothing is written before the person says where.
    while !s.st().saved.accepted {
        {
            let mut st = s.st();
            st.phase = "offered";
            st.message.clear();
        }
        tokio::select! {
            _ = s.wake.notified() => {
                if s.over() || s.paused() {
                    return Err(AWAY.into());
                }
            }
            _ = conn.closed() => return Err(AWAY.into()),
        }
    }
    let (dest, conflict, done) = {
        let mut st = s.st();
        st.phase = "running";
        st.message.clear();
        // What failed on an earlier connection is asked for again: skipped, the sender would
        // forget it and report that everything arrived.
        for (i, _) in std::mem::take(&mut st.saved.failed) {
            st.done.remove(&i);
        }
        (PathBuf::from(&st.saved.folder), st.saved.conflict, st.done.clone())
    };
    if !dest.is_dir() {
        s.halt("The folder to save into isn't there. Connect its drive, then resume.");
        return Err(AWAY.into());
    }
    let mut sink = Sink::new(dest, tag(&s.id), entries.clone(), targets, conflict, &done);
    sink.room = test_env("XTERMIUM_SEND_DISK").and_then(|v| v.parse().ok());
    let bytes = s.bytes.clone();
    let (sink, have) = spawn_blocking(move || {
        sink.make_dirs();
        let have = sink.offsets();
        bytes.store(sink.bytes, Relaxed);
        (sink, have)
    })
    .await
    .map_err(|e| e.to_string())?;
    write_ctl(&mut tx, &Ctl::Start { skip: files::ranges(&done), have }).await?;

    let (frames, frame_rx) = mpsc::channel::<Frame>(16);
    let (acks, mut ack_rx) = mpsc::unbounded_channel::<Ctl>();
    let writer = spawn_blocking({
        let s = s.clone();
        move || write_down(&s, sink, frame_rx, acks)
    });
    let reader = if writer_has_nothing(s, &entries) {
        None
    } else {
        let (s, conn) = (s.clone(), conn.clone());
        Some(spawn(async move {
            let Ok(mut r) = conn.accept_uni().await else { return };
            let mut way_at: Option<Instant> = None;
            while let Ok(f) = read_frame(&mut r).await {
                if way_at.is_none_or(|t| t.elapsed() > TICK) {
                    way_at = Some(Instant::now());
                    s.st().way = coop::route(&conn).map(|r| r.0);
                }
                if let Frame::Data(d) = &f {
                    s.wire.fetch_add(d.len() as u64, Relaxed);
                }
                if frames.send(f).await.is_err() {
                    break;
                }
            }
        }))
    };
    let mut written = Ok(());
    while let Some(ack) = ack_rx.recv().await {
        if written.is_ok() {
            written = write_ctl(&mut tx, &ack).await;
        }
    }
    let sink = writer.await.map_err(|e| e.to_string())?;
    if let Some(r) = reader {
        r.abort();
    }
    match sink {
        Ok(sink) if sink.left.is_empty() => {
            spawn_blocking(move || sink.finish_dirs()).await.map_err(|e| e.to_string())?;
            write_ctl(&mut tx, &Ctl::Finished).await?;
            let _ = tx.finish();
            Ok(())
        }
        Ok(_) => Err(AWAY.into()),
        Err(Trouble::Full) => {
            s.halt(DISK_FULL);
            conn.close(PAUSED.into(), b"");
            Err(DISK_FULL.into())
        }
        Err(Trouble::Lied(what)) => {
            eprintln!("send: the other side sent {what}");
            Err(LIED.into())
        }
    }
}

fn writer_has_nothing(s: &Session, entries: &[Entry]) -> bool {
    let st = s.st();
    (0..entries.len() as u32).all(|i| entries[i as usize].dir || st.done.contains(&i))
}

/// The writing thread: every frame onto disk, until all files are finished with or the frames end.
fn write_down(s: &Session, mut sink: Sink, mut frames: mpsc::Receiver<Frame>, acks: mpsc::UnboundedSender<Ctl>) -> Result<Sink, Trouble> {
    while !sink.left.is_empty() {
        let Some(f) = frames.blocking_recv() else { break };
        // One lock at a time: a guard taken in an `if let`'s condition lives through its block.
        if let Frame::Start { index, .. } = f {
            let mut st = s.st();
            st.current = st.names.get(index as usize).cloned().unwrap_or_default();
        }
        let ack = sink.take(f)?;
        s.bytes.store(sink.bytes, Relaxed);
        let ack = match ack {
            Some(Ack::Done(i)) => {
                s.st().done.insert(i);
                Ctl::Done(i)
            }
            Some(Ack::Failed(i, why)) => {
                let mut st = s.st();
                st.done.insert(i);
                st.saved.failed.push((i, why.clone()));
                drop(st);
                Ctl::Failed(i, why)
            }
            Some(Ack::Bad(i)) => Ctl::Bad(i),
            None => continue,
        };
        let _ = acks.send(ack);
    }
    Ok(sink)
}

async fn read_list(rx: &mut RecvStream) -> Res<Vec<Entry>> {
    let mut entries: Vec<Entry> = vec![];
    let mut paths = 0;
    loop {
        match tokio::time::timeout(WAIT, read_ctl(rx)).await.map_err(|_| AWAY)?? {
            Ctl::Entries(batch) => {
                paths += batch.iter().map(|e| e.path.len()).sum::<usize>();
                if batch.is_empty() || entries.len() + batch.len() > files::MAX_ENTRIES || paths > files::MAX_PATHS {
                    return Err(LIED.into());
                }
                entries.extend(batch);
            }
            Ctl::Listed => return Ok(entries),
            _ => return Err(LIED.into()),
        }
    }
}

/// What this send's partial files carry in their names.
fn tag(id: &str) -> String {
    id.chars().take(8).collect()
}

// ---- commands ----

#[tauri::command]
pub fn send_list() -> Vec<View> {
    views()
}

/// How many transfers are running now: what quitting would interrupt, and the quiet count.
#[tauri::command]
pub fn send_running() -> usize {
    all().iter().filter(|s| {
        let st = s.st();
        st.phase == "running" && st.saved.over.is_empty() && !st.saved.paused && st.conn.is_some()
    }).count()
}

fn ready() -> Res<()> {
    if LOADED.load(Relaxed) { Ok(()) } else { Err("xtermium is still opening your data. Try again in a moment.".into()) }
}

/// The server's answer to starting a send or asking for a new code.
#[derive(Deserialize)]
struct ApiCode {
    id: String,
    passcode: String,
    passcode_until: u64,
    expires: u64,
}

fn code_of(v: serde_json::Value) -> Res<ApiCode> {
    let c: ApiCode = serde_json::from_value(v).map_err(|_| "The sync server's answer wasn't understood.".to_string())?;
    if c.id.len() == 16 && c.id.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(c) } else { Err("The sync server's answer wasn't understood.".into()) }
}

/// Starts sending these files and folders of this computer: the answer's id is in the list, with
/// the code to give the other person. Needs Pro; the server says so.
#[tauri::command]
pub async fn send_start(handle: AppHandle, paths: Vec<String>) -> Res<String> {
    ready()?;
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let picked = spawn_blocking(move || files::walk(&paths)).await.map_err(|e| e.to_string())??;
    let (ep, node) = open(&handle, true).await?;
    let made = code_of(api(&handle, reqwest::Method::POST, "/v1/send".into(), Some(serde_json::json!({ "node": node }))).await?)?;
    if let Err(e) = keep_list(&made.id, &picked.entries) {
        end_there(&handle, &made.id).await;
        return Err(e);
    }
    let saved = Saved { id: made.id.clone(), send: true, expires: made.expires, roots: picked.roots, skipped: picked.skipped, ..Saved::default() };
    let s = Session::new(saved, picked.entries, "waiting");
    s.st().passcode = Some((made.passcode, made.passcode_until));
    add(s.clone());
    save();
    s.start(handle, Some(ep));
    Ok(made.id)
}

/// A new code for a send nobody was let into: the old one stops working.
#[tauri::command]
pub async fn send_passcode(handle: AppHandle, id: String) -> Res<()> {
    let s = find(&id)?;
    let made = code_of(api(&handle, reqwest::Method::POST, format!("/v1/send/{}/passcode", s.id), None).await?)?;
    let mut st = s.st();
    st.passcode = Some((made.passcode, made.passcode_until));
    st.phase = "waiting";
    st.saved.peer.clear();
    st.saved.peer_image = None;
    drop(st);
    s.wake.notify_one();
    Ok(())
}

/// The sender's yes or no to the person asking.
#[tauri::command]
pub async fn send_approve(handle: AppHandle, id: String, yes: bool) -> Res<()> {
    let s = find(&id)?;
    let a = poll(&handle, &s).await.ok_or_else(|| s.st().message.clone())?;
    let v = api(&handle, reqwest::Method::GET, format!("/v1/send/{}", s.id), None).await?;
    // The id of who the person saw asking, so a yes never lands on someone else.
    let user = v["receiver"]["id"].as_str().filter(|u| coop::id_ok(u) && a.receiver.as_ref().is_some_and(|r| coop::line(&r.name) == s.st().saved.peer)).ok_or("That person is not waiting to receive.")?.to_string();
    let state = if yes { "approved" } else { "declined" };
    api(&handle, reqwest::Method::POST, format!("/v1/send/{}/receiver", s.id), Some(serde_json::json!({ "user": user, "state": state }))).await?;
    s.st().phase = if yes { "connecting" } else { "declined" };
    s.wake.notify_one();
    Ok(())
}

/// Receive files: the code the sender gave. The list then says who sends; the files are offered
/// once they approve.
#[tauri::command]
pub async fn send_join(handle: AppHandle, passcode: String) -> Res<String> {
    ready()?;
    let code: String = passcode.chars().filter(|c| !c.is_whitespace() && *c != '-').flat_map(char::to_uppercase).collect();
    if code.is_empty() {
        return Err("Type the code.".into());
    }
    let (ep, node) = open(&handle, false).await?;
    let v = api(&handle, reqwest::Method::POST, "/v1/send/join".into(), Some(serde_json::json!({ "passcode": code, "node": node }))).await?;
    let id = v["id"].as_str().filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("The sync server's answer wasn't understood.")?.to_string();
    // Typed again while waiting, or a new code after a no: the server now has this new address for
    // the same send, so what was here for it (never accepted: such a send takes no code) starts over.
    if let Ok(old) = find(&id) {
        if let Some(t) = old.task.lock().unwrap().take() {
            t.abort();
        }
        old.close(BROKEN);
        ALL.lock().unwrap().retain(|x| x.id != id);
        config::remove(&list_name(&id));
    }
    let saved = Saved { id: id.clone(), expires: now() + 7 * 86400, ..Saved::default() };
    let s = Session::new(saved, vec![], "asked");
    poll(&handle, &s).await;
    add(s.clone());
    save();
    s.start(handle, Some(ep));
    Ok(id)
}

/// What is offered, and the folder chosen for it.
fn offered(s: &Session, folder: &str) -> Res<(PathBuf, Arc<Vec<Entry>>)> {
    let st = s.st();
    if s.send || st.entries.is_empty() || st.saved.accepted || !st.saved.over.is_empty() {
        return Err("There is nothing to accept.".into());
    }
    let dest = PathBuf::from(folder);
    if !dest.is_absolute() || !dest.is_dir() {
        return Err("Pick a folder to save into.".into());
    }
    Ok((dest, st.entries.clone()))
}

/// How many of the offered files are already in `folder`: more than none is a question first.
#[tauri::command]
pub async fn send_check(id: String, folder: String) -> Res<usize> {
    let s = find(&id)?;
    let (dest, entries) = offered(&s, &folder)?;
    Ok(there(dest, entries).await?.len())
}

/// The offered files that are in `dest` already; refused when a file is where a folder goes.
async fn there(dest: PathBuf, entries: Arc<Vec<Entry>>) -> Res<BTreeSet<u32>> {
    spawn_blocking(move || {
        let targets = files::targets(&entries)?;
        if files::blocked(&dest, &entries, &targets) {
            return Err(BLOCKED.into());
        }
        Ok(files::existing(&dest, &entries, &targets))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The receiver's yes: into `folder`, and what to do with files that are there already.
#[tauri::command]
pub async fn send_accept(id: String, folder: String, conflict: Conflict) -> Res<()> {
    let s = find(&id)?;
    let (dest, entries) = offered(&s, &folder)?;
    let mut existing = there(dest, entries.clone()).await?;
    if conflict != Conflict::Skip {
        existing.clear();
    }
    {
        let mut st = s.st();
        s.bytes.fetch_add(existing.iter().map(|&i| entries[i as usize].size).sum(), Relaxed);
        st.done.extend(existing);
        st.saved.accepted = true;
        st.saved.folder = folder;
        st.saved.conflict = conflict;
        st.phase = "running";
    }
    save();
    s.wake.notify_one();
    Ok(())
}

/// Pauses a transfer, or carries it on.
#[tauri::command]
pub fn send_pause(id: String, on: bool) -> Res<()> {
    let s = find(&id)?;
    if s.over() {
        return Ok(());
    }
    {
        let mut st = s.st();
        st.saved.paused = on;
        st.saved.why.clear();
        st.message.clear();
    }
    if on {
        s.close(PAUSED);
    }
    s.wake.notify_one();
    save();
    Ok(())
}

/// Opens the folder a receive was saved into.
#[tauri::command]
pub fn send_reveal(handle: AppHandle, id: String) -> Res<()> {
    let folder = find(&id)?.st().saved.folder.clone();
    if !PathBuf::from(&folder).is_dir() {
        return Err("Pick a folder to save into.".into());
    }
    handle.opener().open_path(folder, None::<&str>).map_err(|e| e.to_string())
}

/// Cancels a send that is going, or takes a finished one off the list. `remove_partials` also
/// deletes the half-received files (the UI asks first).
#[tauri::command]
pub async fn send_cancel(handle: AppHandle, id: String, remove_partials: bool) -> Res<()> {
    let s = find(&id)?;
    let was_over = s.over();
    s.finish("cancelled");
    s.close(CANCELLED);
    let task = s.task.lock().unwrap().take();
    if let Some(t) = task {
        let _ = tokio::time::timeout(Duration::from_secs(10), t).await;
    }
    let (folder, entries) = {
        let st = s.st();
        (st.saved.folder.clone(), st.entries.clone())
    };
    if remove_partials && !s.send && !folder.is_empty() {
        let tag = tag(&s.id);
        let _ = spawn_blocking(move || files::targets(&entries).map(|t| files::remove_parts(&PathBuf::from(folder), &t, &tag))).await;
    }
    ALL.lock().unwrap().retain(|x| x.id != id);
    config::remove(&list_name(&id));
    save();
    if !was_over {
        end_there(&handle, &id).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messages_and_frames_travel_and_have_limits() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        let entry = Entry { path: "a/b".into(), dir: false, size: 3, mtime: 1, exec: true };
        for m in [Ctl::Hello { version: 1 }, Ctl::Entries(vec![entry]), Ctl::Listed, Ctl::Start { skip: vec![(0, 2)], have: vec![(3, 9)] }, Ctl::Failed(1, "no".into())] {
            write_ctl(&mut a, &m).await.unwrap();
            assert_eq!(read_ctl(&mut b).await.unwrap(), m);
        }
        for f in [Frame::Start { index: 7, offset: 1 << 40 }, Frame::Data(vec![1, 2]), Frame::End { hash: [9; 32] }, Frame::Fail { index: 2, why: "gone".into() }] {
            write_frame(&mut a, &f).await.unwrap();
            assert_eq!(read_frame(&mut b).await.unwrap(), f);
        }
        // Lengths past the limits are refused before anything is read into memory…
        a.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        assert!(read_ctl(&mut b).await.is_err());
        a.write_all(&[2, 255, 255, 255, 255]).await.unwrap();
        assert!(read_frame(&mut b).await.is_err());
        // …and so are an unknown tag, a short Start and a cut-off message.
        a.write_all(&[9, 0, 0, 0, 0]).await.unwrap();
        assert!(read_frame(&mut b).await.is_err());
        a.write_all(&[1, 0, 0, 0, 1, 7]).await.unwrap();
        assert!(read_frame(&mut b).await.is_err());
        a.write_all(&[2, 0, 0, 0, 9, 1]).await.unwrap();
        drop(a);
        assert!(read_frame(&mut b).await.is_err());
    }

    /// One connection of an accepted receive whose first file failed earlier, against a sender
    /// played here over this computer's own network: what the receiver asks to have skipped, or
    /// None when it never asked for anything.
    async fn asked_to_skip(paused: bool) -> Option<Vec<(u32, u32)>> {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let bind = || Endpoint::builder(presets::Minimal).relay_mode(iroh::RelayMode::Disabled);
        let sender = bind().alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
        let receiver = bind().bind().await.unwrap();
        let port = sender.bound_sockets().into_iter().find(|s| s.is_ipv4()).unwrap().port();
        let to = iroh::EndpointAddr::new(sender.id()).with_ip_addr(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
        let entries: Vec<Entry> =
            ["a", "b"].map(|p| Entry { path: p.into(), dir: false, size: 1, mtime: 0, exec: false }).into();
        let theirs = tokio::spawn({
            let (sender, entries) = (sender.clone(), entries.clone());
            async move {
                let conn = sender.accept().await?.await.ok()?;
                let (mut tx, mut rx) = conn.accept_bi().await.ok()?;
                read_ctl(&mut rx).await.ok()?;
                for m in [Ctl::Hello { version: VERSION }, Ctl::Entries(entries), Ctl::Listed] {
                    write_ctl(&mut tx, &m).await.ok()?;
                }
                let Ctl::Start { skip, .. } = read_ctl(&mut rx).await.ok()? else { return None };
                conn.close(BROKEN.into(), b"");
                Some(skip)
            }
        });
        let conn = receiver.connect(to, ALPN).await.unwrap();
        let folder = std::env::temp_dir().join(format!("xtermium-send-{}-skip-{paused}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let saved = Saved {
            id: "0123456789abcdef".into(),
            accepted: true,
            paused,
            folder: folder.to_string_lossy().into(),
            done: vec![(0, 0)],
            failed: vec![(0, "why".into())],
            ..Saved::default()
        };
        let s = Session::new(saved, entries, "connecting");
        assert!(receive(&s, &conn).await.is_err());
        let skip = tokio::time::timeout(WAIT, theirs).await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(folder);
        skip
    }

    #[tokio::test]
    async fn a_new_connection_keeps_a_pause_and_asks_again_for_what_failed() {
        assert_eq!(asked_to_skip(true).await, None, "paused while connecting: nothing is asked for");
        assert_eq!(asked_to_skip(false).await, Some(vec![]), "the failed file is not skipped");
    }

    /// What is shown is what would be written, once per picked thing, in whatever order it was listed.
    #[test]
    fn the_offer_shows_safe_names_once_each() {
        let e = |path: &str, dir| Entry { path: path.into(), dir, size: u64::from(!dir), mtime: 0, exec: false };
        let list = vec![e("a", true), e("photo\u{202e}gpj.exe", false), e("a/x", false)];
        let s = Session::new(Saved::default(), list, "offered");
        let v = view(&s);
        assert_eq!(v.top.iter().map(|t| (t.name.as_str(), t.size)).collect::<Vec<_>>(), [("a", 1), ("photo_gpj.exe", 1)]);
        assert_eq!((v.tops, v.files, v.bytes), (2, 2, 2));
    }

    /// A kept send comes back from its file as it was.
    #[test]
    fn what_is_kept_reads_back() {
        let saved = Saved {
            id: "0123456789abcdef".into(),
            send: true,
            expires: 5,
            roots: BTreeMap::from([("r (2)".into(), PathBuf::from("x"))]),
            done: vec![(0, 3), (9, 9)],
            failed: vec![(4, "why".into())],
            conflict: Conflict::Skip,
            ..Saved::default()
        };
        let text = toml::to_string(&Index { send: vec![saved.clone()] }).unwrap();
        let back = toml::from_str::<Index>(&text).unwrap().send.remove(0);
        assert_eq!(format!("{back:?}"), format!("{saved:?}"));
    }
}
